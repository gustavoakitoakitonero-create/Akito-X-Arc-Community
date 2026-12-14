// SPDX-License-Identifier: GPL-3.0-or-later
//! B580 single-record diagnostic. Keep the normal clamp bytecode unchanged.
use super::*;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

static CHECKED: AtomicU64 = AtomicU64::new(0);
static REJECTED: AtomicU64 = AtomicU64::new(0);

// Limit the extra compute pass to one recorded pipeline label for A/B runs.
// The label is a diagnostic selector, never an ABI or correctness assumption.
enum Scope {
    Off,
    All,
    Pair(String),
}

fn scope(raw: &str, arc: bool) -> Scope {
    if !arc { return Scope::Off; }
    if raw == "1" { return Scope::All; }
    if let Some((mesh, pixel)) = raw.strip_prefix("pair=").and_then(|s| s.split_once(','))
        && [mesh, pixel].iter().all(|s| s.len() == 16 && s.bytes().all(|c| c.is_ascii_hexdigit()))
    {
        return Scope::Pair(format!("[mesh {mesh}, pixel {pixel}]").to_ascii_lowercase());
    }
    Scope::Off
}

fn selection() -> &'static Scope {
    static SCOPE: OnceLock<Scope> = OnceLock::new();
    SCOPE.get_or_init(|| {
        let Ok(raw) = std::env::var("LARP_ARC_MESH_VALIDATE") else { return Scope::Off };
        let mode = scope(&raw, host().is_some_and(|h| h.is_arc_b580()));
        match &mode {
            Scope::Off => tracing::warn!("Arc mesh validation inactive: unsupported adapter or selector"),
            Scope::All => tracing::info!("Arc mesh validation requested (single record, stride 12)"),
            Scope::Pair(pair) => tracing::info!(%pair, "Arc mesh validation limited to one pair"),
        }
        mode
    })
}

pub(crate) fn enabled() -> bool {
    !matches!(selection(), Scope::Off)
}

pub(crate) fn selected(name: &str) -> bool {
    match selection() {
        Scope::Off => false,
        Scope::All => true,
        Scope::Pair(pair) => {
            static HIT: std::sync::Once = std::sync::Once::new();
            static OTHER: std::sync::Once = std::sync::Once::new();
            if pair == name {
                HIT.call_once(|| tracing::info!(name, "Arc validation selected mesh pair"));
                true
            } else {
                OTHER.call_once(|| tracing::info!(name, "Arc mesh using original path outside pair"));
                false
            }
        }
    }
}

#[test]
fn arc_mesh_scope_is_exact_and_adapter_specific() {
    let sample = "pair=9f1f95875944d82a,F710ED8F1038035E";
    let Scope::Pair(p) = scope(sample, true) else { panic!() };
    assert_eq!(p, "[mesh 9f1f95875944d82a, pixel f710ed8f1038035e]");
    assert!(matches!(scope("1", true), Scope::All));
    assert!(matches!(scope("1", false), Scope::Off));
    assert!(matches!(scope(sample, false), Scope::Off));
    for bad in ["", "0", "pair=,", "pair=a,b", &sample[..sample.len()-1], &format!("{sample}Z")] {
        assert!(matches!(scope(bad, true), Scope::Off));
    }
}

pub(crate) fn landed(list: u64, checked: u32, rejected: u32) {
    if checked == 0 && rejected == 0 {
        return;
    }
    let total = CHECKED.fetch_add(u64::from(checked), Ordering::Relaxed);
    if total == 0 {
        tracing::info!(list, checked, "Arc mesh validation: first completed list");
    } else if total / 10000 != (total + u64::from(checked)) / 10000 {
        tracing::info!(
            list,
            checked_total = total + u64::from(checked),
            rejected_before_list = REJECTED.load(Ordering::Relaxed),
            "Arc mesh validation: progress"
        );
    }
    if rejected != 0 {
        let prior = REJECTED.fetch_add(u64::from(rejected), Ordering::Relaxed);
        if prior == 0 || (prior + u64::from(rejected)).ilog2() != prior.ilog2() {
            tracing::error!(
                list,
                checked,
                rejected,
                rejected_total = prior + u64::from(rejected),
                "Arc mesh validation: out-of-spec DispatchMesh arguments, run invalid for gameplay"
            );
        }
    }
}

// https://microsoft.github.io/DirectX-Specs/d3d/MeshShader.html
// Counts must be below 64K and their product at most 2^22. Once each
// component fits in 16 bits, x*y fits in a uint. Do not multiply by z.
// Only this pass consumes the previously unused words 3 and 4 of the budget.
const VALIDATOR: &str = r#"
cbuffer Record : register(b0) {
    uint kind, stride, records, args_offset, has_count, count_offset;
};
StructuredBuffer<uint> src : register(t0);
StructuredBuffer<uint> counts : register(t1);
RWStructuredBuffer<uint> dst : register(u0);
RWStructuredBuffer<uint> stats : register(u1);
[numthreads(1,1,1)]
void main() {
    if ((has_count & 1u) != 0u) {
        if (counts[count_offset / 4u] == 0u) {
            dst[0] = 0; dst[1] = 0; dst[2] = 0;
            return;
        }
    }
    uint i = args_offset / 4u;
    uint3 g = uint3(src[i], src[i+1u], src[i+2u]);
    uint was;
    InterlockedAdd(stats[3], 1u, was);
    if (any(g > 65535u) || (g.z != 0u && g.x * g.y > 4194304u / max(1u, g.z))) {
        InterlockedAdd(stats[4], 1u, was);
        g = uint3(0,0,0);
    }
    dst[0] = g.x; dst[1] = g.y; dst[2] = g.z;
}
"#;

pub(crate) fn validate(
    list: &HostList,
    src: (&ID3D12Resource, u64),
    count: Option<(&ID3D12Resource, u64)>,
) -> Option<(ID3D12Resource, u64)> {
    static VALIDATION: OnceLock<Option<Clamp>> = OnceLock::new();
    let spec = (10, 12, 1);
    let size = validate_layout(spec, src.1, count.map(|(_, offset)| offset))?;
    let c = VALIDATION
        .get_or_init(|| {
            make_from(&host()?.device, VALIDATOR)
                .inspect_err(|e| tracing::error!(error = %e, "Arc mesh validator unavailable"))
                .ok()
        })
        .as_ref()?;
    let budget = list.budget()?;
    let (dst, at) = list.indirect_slot(size)?;
    clamp_into_at(list, c, (&dst, at), budget, src, count, spec, 0).then_some((dst, at))
}

#[test]
#[ignore = "isolated B580 test, LARP_ARC_MESH_VALIDATE=1"]
fn arc_validate_mesh_records_b580() {
    use crate::hostmem::Pool;
    use windows::core::Interface;
    let gpu = host().unwrap();
    assert!(gpu.is_arc_b580() && enabled());
    let debug = std::env::var_os("LARP_D3D12_DEBUG").is_some();
    let info = debug.then(|| gpu.device.cast::<ID3D12InfoQueue>().unwrap());
    assert_eq!(gpu.log_messages(), None);
    let list = gpu.new_list().unwrap();
    let cases: [([u32; 3], Option<u32>); 15] = [
        ([1, 1, 1], None),
        ([65535, 1, 1], Some(1)),
        ([1, 65535, 1], None),
        ([1, 1, 65535], None),
        ([256, 256, 64], Some(2)),
        ([2049, 2048, 1], None),
        ([256, 256, 65], None),
        ([65535, 65535, 65535], None),
        ([65536, 1, 1], None),
        ([1, 65536, 1], None),
        ([1, 1, 65536], None),
        ([u32::MAX; 3], Some(0)),
        ([u32::MAX; 3], Some(1)),
        ([65535, 65535, 0], None),
        ([13, 17, 23], Some(1)),
    ];
    let (src, data) = gpu.upload_buffer(Pool::Bind, 1024).unwrap();
    let (output, mapped) = gpu.shared_buffer(Pool::Bind, 1024).unwrap();
    let mut expected = Vec::new();
    let mut records = Vec::new();
    let (mut checked, mut rejected) = (0u64, 0u64);
    // SAFETY: mapped buffers remain alive throughout this synchronous submission.
    // No invalid record is ever sent to DispatchMesh, only to the validation CS.
    unsafe {
        mapped.write_bytes(0xa5, 1024);
        for (i, (g, count)) in cases.into_iter().enumerate() {
            let offset = 16 * i;
            let ptr = data.add(offset).cast::<u32>();
            ptr.write(count.unwrap_or(0));
            std::ptr::copy_nonoverlapping(g.as_ptr(), ptr.add(1), 3);
            let dims_ok = g.iter().all(|&n| n < 65536);
            let valid = dims_ok && g.into_iter().map(u64::from).product::<u64>() <= 1 << 22;
            let active = count != Some(0);
            checked += u64::from(active);
            rejected += u64::from(active && !valid);
            expected.push(if active && valid { g } else { [0; 3] });
            let input = (&src, offset as u64 + 4);
            let (scratch, at) =
                validate(&list, input, count.map(|_| (&src, offset as u64))).unwrap();
            assert_eq!(at, i as u64 * 12);
            records.push((scratch, at));
        }
        crate::barriers::wait(&list, crate::barriers::Wait::CopyBefore);
        for (i, (scratch, at)) in records.iter().enumerate() {
            list.list
                .CopyBufferRegion(&output, i as u64 * 16, scratch, *at, 12);
        }
        list.close();
        if let Some(q) = &info {
            assert_eq!(q.GetNumStoredMessages(), 0);
        }
        gpu.execute(&[&list]);
        gpu.device.GetDeviceRemovedReason().unwrap();
        for (i, g) in expected.iter().enumerate() {
            let ptr = mapped.add(16 * i).cast::<u32>();
            assert_eq!(
                std::array::from_fn::<_, 3, _>(|j| ptr.add(j).read_volatile()),
                *g,
                "case {i}"
            );
            assert_eq!(ptr.add(3).read_volatile(), 0xa5a5a5a5);
            assert_eq!(
                data.add(16 * i + 4).cast::<[u32; 3]>().read_volatile(),
                cases[i].0
            );
            assert_eq!(
                data.add(16 * i).cast::<u32>().read_volatile(),
                cases[i].1.unwrap_or(0)
            );
        }
    }
    assert_eq!(CHECKED.load(Ordering::Relaxed), checked);
    assert_eq!(REJECTED.load(Ordering::Relaxed), rejected);
    assert_eq!(gpu.log_messages(), None);
    println!(
        "B580 mesh inputs={} checked={checked} rejected={rejected} debug={debug}",
        cases.len()
    );
}
