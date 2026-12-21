// SPDX-License-Identifier: GPL-3.0-or-later
//! Reuse only the arithmetic of the old D4/D8 experiment. Each 32-byte
//! view keeps its own writer interval and is published before the next.
//! No grouping of protection domains. No source snapshot or deferred copy.
use crate::host::bm4_lab::Stripes;
use std::sync::{
    OnceLock,
    atomic::{AtomicU64, Ordering::Relaxed},
};

static COPIED: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
fn select(config: usize, count: u64) -> usize {
    match (config, count) {
        (12, 8..) => 8,
        (12, 4..) => 4,
        (4 | 8, _) => config,
        _ => 0,
    }
}

fn width() -> usize {
    static VALUE: OnceLock<usize> = OnceLock::new();
    *VALUE.get_or_init(
        || match std::env::var("AKITO_BM4_DESCRIPTOR_WALK").as_deref() {
            Ok("views4") => 4,
            Ok("views8") => 8,
            Ok("views") => 12,
            _ => 0,
        },
    )
}

pub(crate) fn report() {
    let w = width();
    if w != 0 {
        let [four, eight] = COPIED.each_ref().map(|c| c.swap(0, Relaxed));
        tracing::info!("BM4 view walk mode={w} four={four} eight={eight}");
    }
}

fn eligible(map: Stripes, dst: u64, src: u64, count: u64, step: u64, lanes: usize) -> bool {
    matches!(
        map,
        Stripes::Fine | Stripes::Fine2048 | Stripes::Fine4096 | Stripes::Fine8192
    ) && matches!(lanes, 4 | 8)
        && step == 32
        && count >= lanes as u64
        && (dst | src) & 31 == 0
        && src != 0
        && dst != 0
        && dst.checked_add(count.saturating_mul(32)).is_some()
        && src.checked_add(count.saturating_mul(32)).is_some()
}

// In each aligned group of W slots the individual hash differs by XOR
// of the low slot bits only. Recompute at every boundary including for
// partial leading/trailing groups and reverse traversal. No address sort.
#[inline(always)]
fn walk<const W: u64>(
    map: Stripes,
    dst: u64,
    n: u64,
    back: bool,
    mut write: impl FnMut(u64, usize),
) {
    debug_assert!(W == 4 || W == 8);
    let mut done = 0;
    while done < n {
        let first = if back { n - done - 1 } else { done };
        let slot = (dst >> 5) + first;
        let low = slot & (W - 1);
        let base = map.index((slot - low) << 5);
        let len = (n - done).min(if back { low + 1 } else { W - low });
        for i in 0..len {
            let (k, lane) = if back {
                (first - i, low - i)
            } else {
                (first + i, low + i)
            };
            let index = base ^ (lane as usize);
            debug_assert_eq!(index, map.index(dst + 32 * k));
            write(32 * k, index);
        }
        done += len;
    }
}

// SAFETY: the caller owns the same live descriptor spans as copy_simple.
// All slot data accesses, including overlap, follow its original order.
pub(super) unsafe fn try_copy(
    map: Stripes,
    dst: u64,
    src: u64,
    count: u32,
    step: u64,
    back: bool,
) -> bool {
    let n = u64::from(count);
    let w = select(width(), n);
    if !eligible(map, dst, src, n, step, w) {
        return false;
    }
    let write = |at: u64, index: usize| {
        let _guard = super::writing_counter(&super::STRIPE[index].0);
        // SAFETY: exactly one valid 32-byte destination, correct overlap order.
        unsafe { std::ptr::copy((src + at) as *const u8, (dst + at) as *mut u8, 32) };
    };
    if w == 8 {
        walk::<8>(map, dst, n, back, write)
    } else {
        walk::<4>(map, dst, n, back, write)
    }
    COPIED[usize::from(w == 8)].fetch_add(n, Relaxed);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    const MAPS: [Stripes; 4] = [
        Stripes::Fine,
        Stripes::Fine2048,
        Stripes::Fine4096,
        Stripes::Fine8192,
    ];
    #[test]
    fn bm4_individual_walk_bounds() {
        for (n, expected) in [(0, 0), (3, 0), (4, 4), (7, 4), (8, 8), (65536, 8)] {
            assert_eq!(select(12, n), expected);
            assert_eq!(select(0, n), 0);
        }
        for w in [4, 8] {
            assert!(!eligible(Stripes::Classic, 32, 64, 32, 32, w));
            for m in MAPS {
                assert!(eligible(m, 32, 64, 32, 32, w));
                for (dst, src, count, step) in [
                    (0, 32, 32, 32),
                    (32, 0, 32, 32),
                    (40, 64, 32, 32),
                    (32, 80, 32, 32),
                    (32, 64, 3, 32),
                    (32, 64, 32, 16),
                    (32, 64, 32, 128),
                    (u64::MAX - 31, 64, 32, 32),
                ] {
                    assert!(!eligible(m, dst, src, count, step, w));
                }
            }
        }
    }
    fn overlap<const W: u64>() {
        for m in MAPS {
            for base in [0x1000, 0xffe0, 0x1fff_a0, 0x2000_0000_0000u64 - 256] {
                for src in 0usize..10 {
                    for dst in 0usize..10 {
                        for n in 1..=33usize {
                            let mut a: [usize; 48] = std::array::from_fn(|i| i + 1);
                            let mut b = a;
                            b.copy_within(src..src + n, dst);
                            let mut seen = 0;
                            let back = dst > src && dst < src + n;
                            let addr = base + 32 * dst as u64;
                            walk::<W>(m, addr, n as u64, back, |at, index| {
                                assert_eq!(index, m.index(addr + at));
                                let k = at as usize / 32;
                                assert_eq!(k, if back { n - 1 - seen } else { seen });
                                seen += 1;
                                a[dst + k] = a[src + k];
                            });
                            assert_eq!(seen, n);
                            assert_eq!(a, b);
                        }
                    }
                }
            }
        }
    }
    #[test]
    fn bm4_individual_walk_forward_backward_and_all_boundaries() {
        overlap::<4>();
        overlap::<8>();
    }
    fn stress<const W: u64>(m: Stripes) {
        use super::super::{bm4_wait, writing_counter};
        use std::sync::{
            Barrier,
            atomic::{
                Ordering::{Acquire, Release},
                fence,
            },
        };
        const GROUPS: usize = 8;
        const VIEWS: usize = 17;
        const ROUNDS: usize = 3072;
        static COUNTERS: [AtomicU64; 8192] = [const { AtomicU64::new(0) }; 8192];
        let words: [[AtomicU64; 4]; GROUPS * VIEWS] =
            std::array::from_fn(|_| std::array::from_fn(|_| AtomicU64::new(0)));
        let start = Barrier::new(GROUPS * 2);
        let reads = AtomicU64::new(0);
        let retries = AtomicU64::new(0);
        let active = AtomicU64::new(GROUPS as u64);
        // Groups use distinct records, including deliberate hash collisions
        // with other groups. There is at most one writer of a given record.
        let base = |t: usize| 0x8000_0000u64 + (t as u64) * 0x0200_0000 - 128;
        let before = COUNTERS.iter().map(|v| v.load(Relaxed)).sum::<u64>();
        std::thread::scope(|scope| {
            for t in 0..GROUPS {
                let (data, start, active, reads, retries) =
                    (&words, &start, &active, &reads, &retries);
                scope.spawn(move || {
                    start.wait();
                    for seq in 1..=ROUNDS {
                        walk::<W>(m, base(t), VIEWS as u64, seq % 2 == 1, |at, hash| {
                            assert_eq!(hash, m.index(base(t) + at));
                            let _guard = writing_counter(&COUNTERS[hash]);
                            let row = &data[t * VIEWS + at as usize / 32];
                            for item in row {
                                item.store(seq as u64, Relaxed);
                            }
                        });
                    }
                    active.fetch_sub(1, Release);
                });
                scope.spawn(move || {
                    start.wait();
                    let (mut seen, mut retry) = (0, 0);
                    for _ in 0..ROUNDS * 512 {
                        if seen >= ROUNDS && active.load(Acquire) == 0 {
                            break;
                        }
                        let k = (seen as usize) % VIEWS;
                        let stripe = &COUNTERS[m.index(base(t) + 32 * k as u64)];
                        let a = stripe.load(Acquire);
                        if a & bm4_wait::PENDING == 0 {
                            let v: [u64; 4] =
                                std::array::from_fn(|j| data[t * VIEWS + k][j].load(Relaxed));
                            fence(Acquire);
                            if stripe.load(Relaxed) == a {
                                assert_eq!(v, [v[0]; 4], "mixed descriptor at t={t} k={k}");
                                seen += 1;
                                continue;
                            }
                        }
                        retry += 1;
                        std::hint::spin_loop();
                    }
                    assert!(seen >= ROUNDS);
                    reads.fetch_add(seen as u64, Relaxed);
                    retries.fetch_add(retry, Relaxed);
                });
            }
        });
        let written = (GROUPS * VIEWS * ROUNDS) as u64;
        assert_eq!(
            COUNTERS.iter().map(|v| v.load(Relaxed)).sum::<u64>() - before,
            written * bm4_wait::VERSION
        );
        assert!(
            COUNTERS
                .iter()
                .all(|v| v.load(Relaxed) & bm4_wait::PENDING == 0)
        );
        assert!(
            words
                .iter()
                .flatten()
                .all(|v| v.load(Relaxed) == ROUNDS as u64)
        );
        eprintln!(
            "individual width={W} map={m:?} writes={written} reads={} retries={} mixed=0",
            reads.load(Relaxed),
            retries.load(Relaxed)
        );
    }

    #[test]
    fn bm4_individual_walk_sixteen_threads() {
        for m in MAPS {
            stress::<4>(m);
            stress::<8>(m);
        }
    }
}

// Isolated test: the game may only issue 1-slot copies. Exercise both
// descriptor-copy widths and the scalar tail on real mapped upload memory.
// Read back bytes after the B580 copy completes, including untouched guards.
// These are synthetic records, never bound for a draw.
#[cfg(test)]
#[test]
#[ignore = "isolated B580 D3D12 descriptor transport"]
fn bm4_individual_walk_b580_bytes() {
    use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
    use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
    use windows::core::Interface;
    const SLOT: usize = 32;
    const SIZE: usize = 4096;
    #[repr(align(128))]
    struct Aligned([u8; SIZE]);
    assert_eq!(width(), 12);
    assert_eq!(crate::host::bm4_lab::layout(), Stripes::Fine);
    let h = crate::host::host().expect("D3D12");
    assert!(crate::host::is_intel() && crate::host::host_device_id() == 0xe20b);
    let device = &h.device;
    let (upload, dst) = h
        .upload_buffer(crate::hostmem::Pool::Upload, SIZE as u64)
        .unwrap();
    assert!(!dst.is_null() && (dst as usize).is_multiple_of(SLOT));
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: SIZE as u64,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        ..Default::default()
    };
    let nil = std::ptr::null();
    // SAFETY: private aligned source and destination, both live for each
    // complete copy. No heap of the title exists in this isolated process.
    // Resources, list and allocator outlive the signal. The CPU does not
    // write mapped upload storage while any command still references it.
    unsafe {
        let ty = D3D12_COMMAND_LIST_TYPE_DIRECT;
        let queue: ID3D12CommandQueue = device
            .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                Type: ty,
                ..Default::default()
            })
            .unwrap();
        let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
        for seq in 1..=3u64 {
            let src = Aligned(std::array::from_fn(|k| {
                ((k * 31 + seq as usize * 27 + k / 43) % 251) as u8
            }));
            let mut expected = [0xa5u8; SIZE];
            dst.write_bytes(0xa5, SIZE);
            for c in &COPIED {
                c.store(0, Relaxed);
            }
            let cases = [
                (1usize, 2usize),
                (7, 4),
                (13, 7),
                (23, 8),
                (34, 9),
                (50, 17),
                (79, 33),
            ];
            for (off, count) in cases {
                let start = off * SLOT;
                let n = count * SLOT;
                let from = (off + 1) * SLOT;
                super::copy_simple(
                    nil,
                    count as u32,
                    dst.add(start) as u64,
                    src.0.as_ptr().add(from) as u64,
                    super::VIEWS_KIND,
                );
                expected[start..start + n].copy_from_slice(&src.0[from..from + n]);
            }
            let counts = COPIED.each_ref().map(|a| a.load(Relaxed));
            assert_eq!(counts, [11, 67]);
            let mut out: Option<ID3D12Resource> = None;
            device
                .CreateCommittedResource(
                    &D3D12_HEAP_PROPERTIES {
                        Type: D3D12_HEAP_TYPE_READBACK,
                        ..Default::default()
                    },
                    D3D12_HEAP_FLAG_NONE,
                    &desc,
                    D3D12_RESOURCE_STATE_COPY_DEST,
                    None,
                    &mut out,
                )
                .unwrap();
            let out = out.unwrap();
            let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(ty).unwrap();
            let list: ID3D12GraphicsCommandList = device
                .CreateCommandList(0, ty, &allocator, None::<&ID3D12PipelineState>)
                .unwrap();
            list.CopyBufferRegion(&out, 0, &upload, 0, SIZE as u64);
            list.Close().unwrap();
            queue.ExecuteCommandLists(&[Some(list.cast().unwrap())]);
            queue.Signal(&fence, seq).unwrap();
            let event = CreateEventW(None, false, false, None).unwrap();
            let done = fence
                .SetEventOnCompletion(seq, event)
                .map(|_| WaitForSingleObject(event, 10_000));
            CloseHandle(event).unwrap();
            assert_eq!(done.unwrap(), WAIT_OBJECT_0);
            device.GetDeviceRemovedReason().unwrap();
            assert_eq!(fence.GetCompletedValue(), seq);
            let mut mapped = std::ptr::null_mut();
            out.Map(
                0,
                Some(&D3D12_RANGE {
                    Begin: 0,
                    End: SIZE,
                }),
                Some(&mut mapped),
            )
            .unwrap();
            assert!(!mapped.is_null());
            let data = std::slice::from_raw_parts(mapped.cast::<u8>(), SIZE);
            let differences = data.iter().zip(&expected).filter(|(a, b)| a != b).count();
            out.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
            eprintln!(
                "B580 descriptor bytes seq={seq} bytes={SIZE} four=11 eight=67 scalar=2 differences={differences}"
            );
            assert_eq!(differences, 0);
        }
    }
}
