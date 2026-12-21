// SPDX-License-Identifier: GPL-3.0-or-later
//! Local Akito scene-off diagnostic from crates/larp-gpu/src/rt.rs.
//! Uses Battlemage's empty DXR TLAS and preserves submission-ordered size responses.
use super::*;
/// `LARP_RT=off` keeps the DXR bindings valid with an empty TLAS.
fn bm4_empty_requested(raw: &str) -> bool {
    raw.trim().eq_ignore_ascii_case("off")
}

pub(super) fn off() -> bool {
    static OFF: OnceLock<bool> = OnceLock::new();
    *OFF.get_or_init(|| {
        let value = std::env::var("LARP_RT").unwrap_or_default();
        match value.trim().to_ascii_lowercase().as_str() {
            _ if bm4_empty_requested(&value) => {
                tracing::info!("host ray tracing: LARP_RT=off, rays trace against an empty TLAS");
                true
            }
            "" | "hardware" => false,
            value => {
                tracing::warn!(value, "host ray tracing: invalid LARP_RT, using hardware");
                false
            }
        }
    })
}

/// Minimum aligned size for the title's bookkeeping while BVH builds are off.
pub(super) const OFF_SIZE: u64 = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BYTE_ALIGNMENT as u64;
pub(super) static OFF_SLOTS: Mutex<BTreeSet<u64>> = Mutex::new(BTreeSet::new());

// The empty TLAS is still a DXR resource. Do not force-disable the adapter,
// fabricate DXR support or silently drop dispatches when a build is absent.
pub(super) fn bm4_no_rt_active(r: &Ready) {
    static ACTIVE: std::sync::Once = std::sync::Once::new();
    if r.empty_gpu != 0 {
        ACTIVE.call_once(|| tracing::info!("BM4 RT empty scene active"));
    }
}

#[cfg(test)]
#[test]
fn bm4_no_rt_requires_explicit_off() {
    assert!(bm4_empty_requested(" OfF "));
    for s in ["", "false", "hardware", "0", "no", "off2"] {
        assert!(!bm4_empty_requested(s));
    }
    assert_eq!(OFF_SIZE, 256);
}

/// Answers compacted-size requests on the same submission without recording a BVH build.
pub(super) fn answer_off(list: usize, count: u64, descs: u64) {
    let asks: Vec<_> = (0..count)
        .map(|i| descs + i * 80)
        .filter(|&d| read::<u64>(d).is_some_and(|dest| dest != 0))
        .flat_map(post_asks)
        .collect();
    if asks.is_empty() {
        return;
    }
    let done = crate::list::with_recording(list as crate::object::This, |l, _| {
        for dest in asks {
            if crate::pieces::holds(dest, 8) {
                crate::pieces::refused(crate::pieces::Refused::PostBuild, dest, 8);
                continue;
            }
            if !crate::regions::owned(dest as usize, 8) {
                C[C_POST_NO_COPY].fetch_add(1, Ordering::Relaxed);
                continue;
            }
            crate::bufobj::destination(dest as usize, 8);
            l.defer_write(dest as *mut u8, crate::queue::Written::Value(OFF_SIZE), 8);
            OFF_SLOTS
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(dest);
            C[C_POST_GIVEN].fetch_add(1, Ordering::Relaxed);
        }
    });
    if done.is_none() {
        C[C_NO_LIST].fetch_add(1, Ordering::Relaxed);
    }
}

#[cfg(test)]
#[test]
#[ignore = "Intel B580 isolated device and explicit LARP_RT=off"]
fn bm4_no_rt_b580_empty_tlas() {
    assert!(off());
    assert!(crate::host::host().is_some());
    assert!(crate::host::is_intel_vendor());
    assert_eq!(pool_bytes(), 1 << 20);
    let ready = make_ready().expect("empty scene DXR initialization");
    assert_ne!(ready.empty_gpu, 0);
    assert_eq!(ready.empty_gpu % OFF_SIZE, 0);
    assert_ne!(ready.counts_gpu, 0);
    bm4_no_rt_active(&ready);
    eprintln!("BM4 B580 empty TLAS ready aligned=256 pool=1048576");
}
