// SPDX-License-Identifier: GPL-3.0-or-later
//! B580 QA, PID 8264. Split only fresh staging arenas. No ring wrap,
//! relocation or change to the last-reference rule of a placed buffer.
use super::{Kind, pools};
use std::sync::{
    OnceLock,
    atomic::{AtomicU64, Ordering::Relaxed},
};

const M: u64 = 1 << 20;
#[derive(Default, Clone, Copy)]
pub(super) struct Plan {
    pub best: bool,
    pub wait: bool,
    classes: bool,
}

pub(super) fn plan() -> Plan {
    static PLAN: OnceLock<Plan> = OnceLock::new();
    if !super::arc_pc::coalesce() {
        return Plan::default();
    }
    *PLAN.get_or_init(|| {
        let (best, wait, classes) = match std::env::var("LARP_ARC_UPLOAD_PLAN").as_deref() {
            Ok("best") => (true, false, false),
            Ok("wait") => (false, true, false),
            Ok("classes") => (false, false, true),
            Ok("adaptive") => (true, true, true),
            _ => (false, false, false),
        };
        Plan {
            best,
            wait,
            classes,
        }
    })
}
pub(super) fn refill_budget() -> std::time::Duration {
    // Only callers replacing the SAME arena stand to save a whole allocation
    // by waiting longer. Independent, non-splittable requests keep 32 ms.
    if plan().classes && super::arc_pc::retention().arena == 0 {
        std::time::Duration::from_millis(128)
    } else {
        budget()
    }
}
fn size(normal: u64, largest: u64, tight: bool) -> u64 {
    // 8 MiB is the largest individual suballocation, including alignment.
    match (largest, tight) {
        (n, _) if n >= normal => normal,
        (n, _) if n >= 16 * M => 16 * M,
        (n, _) if n >= 8 * M => 8 * M,
        (_, true) => 16 * M,
        _ => normal,
    }
}
pub(crate) fn arena(normal: u64) -> u64 {
    if !plan().classes {
        return normal;
    }
    let largest = pools()[Kind::Upload as usize]
        .heaps
        .iter()
        .flatten()
        .flat_map(|h| h.free.values())
        .copied()
        .max()
        .unwrap_or_default();
    let n = size(normal, largest, super::arc_pc::retention().arena == 0);
    STATS[if n == 8 * M {
        0
    } else if n == 16 * M {
        1
    } else {
        2
    }]
    .fetch_add(1, Relaxed);
    n
}
pub(super) fn budget() -> std::time::Duration {
    let ms = if plan().wait {
        if super::arc_pc::retention().arena == 0 || crate::pressure::pending_bytes() >= 64 * M {
            128
        } else {
            64
        }
    } else {
        32
    };
    std::time::Duration::from_millis(ms)
}
// Monotonic: arena8,16,32; timeouts (arena, heap); committed fallback
// attempts <=32 MiB, bytes; total waiting us; successful upload heap bytes.
pub(super) static STATS: [AtomicU64; 9] = [const { AtomicU64::new(0) }; 9];
pub(crate) fn counters() -> [u64; 9] {
    STATS.each_ref().map(|x| x.load(Relaxed))
}
pub(crate) fn fallback(bytes: u64) {
    if bytes <= super::MOST {
        STATS[5].fetch_add(1, Relaxed);
        STATS[6].fetch_add(bytes, Relaxed);
    }
}

#[test]
fn arena_classes_cover_aligned_cuts() {
    for (largest, low, expected) in [
        (32, true, 32),
        (23, false, 16),
        (12, false, 8),
        (8, true, 8),
        (7, false, 32),
        (0, true, 16),
    ] {
        assert_eq!(size(32 * M, largest * M, low), expected * M);
    }
}

#[cfg(test)]
static STALL: AtomicU64 = AtomicU64::new(0);
#[cfg(test)]
pub(super) fn delay_one_grow() {
    let ms = STALL.swap(0, Relaxed);
    if ms != 0 {
        std::thread::sleep(std::time::Duration::from_millis(ms))
    }
}

#[test]
#[ignore = "B580 isolated real allocations and D3D info queue, no submission"]
fn arc_fragment_28820() {
    use crate::host::{host, private_bytes};
    use windows::Win32::Graphics::Direct3D12::ID3D12InfoQueue;
    use windows::core::Interface;
    let h = host().unwrap();
    assert!(h.is_arc_b580() && super::arc_pc::coalesce());
    let q: ID3D12InfoQueue = h.device.cast().unwrap();
    super::arc_pc::replay_fragment_pressure();
    let snapshot = || super::spare_snapshot().unwrap()[Kind::Upload as usize];
    assert_eq!(super::heap_size_of(Kind::Upload), 64 * M);
    assert_eq!(snapshot()[0], 0);
    let allocate = |n| {
        h.upload_buffer(crate::hostmem::Pool::Diagnostics, n)
            .unwrap()
            .0
    };
    let mut held = vec![];
    let mut holes = vec![];
    for i in 0..3 {
        let extent = if i == 2 { 12 * M + 7 * M / 8 } else { 23 * M };
        holes.push(allocate(23 * M));
        held.push(allocate(9 * M));
        holes.push(allocate(extent));
        held.push(allocate(32 * M - extent));
    }
    drop(holes);
    let before = snapshot();
    assert_eq!(before, [127 * M + 7 * M / 8, 0, 23 * M, 0]);
    let start = counters();
    let private = private_bytes();
    let commit = crate::pipeline::avail_memory_headroom().unwrap().0;
    let barrier = std::sync::Barrier::new(11);
    let peak = AtomicU64::new(0);
    let active = AtomicU64::new(0);
    let delay = std::env::var("ARC_TEST_STALL")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    STALL.store(delay, Relaxed);
    let kind = std::env::var("ARC_TEST_CASE").unwrap();
    let jobs = std::thread::scope(|scope| {
        let joins: Vec<_> = (0..11)
            .map(|_| {
                scope.spawn(|| {
                    barrier.wait();
                    peak.fetch_max(active.fetch_add(1, Relaxed) + 1, Relaxed);
                    let t = std::time::Instant::now();
                    let (buf, at, len) = match kind.as_str() {
                        "shared" => crate::texevents::arc_fragment_cut(),
                        "arenas" => {
                            let n = arena(32 * M);
                            (allocate(n), 0, n)
                        }
                        "exact" => (allocate(32 * M), 0, 32 * M),
                        _ => panic!(),
                    };
                    active.fetch_sub(1, Relaxed);
                    (buf, at, len, t.elapsed().as_micros())
                })
            })
            .collect();
        joins
            .into_iter()
            .map(|j| j.join().unwrap())
            .collect::<Vec<_>>()
    });
    let peak_private = private_bytes();
    let live = snapshot();
    let live_commit = crate::pipeline::avail_memory_headroom().unwrap().0;
    let end = counters();
    let delta = std::array::from_fn::<_, 9, _>(|i| end[i] - start[i]);
    let mut ranges: Vec<_> = jobs
        .iter()
        .map(|(b, off, n, _)| {
            // SAFETY: owned, live buffer queried within bounds.
            let (base, size) = unsafe { (b.GetGPUVirtualAddress(), b.GetDesc().Width) };
            assert!(*off + n <= size && base != 0);
            (base + off, base + off + n)
        })
        .collect();
    for b in &held {
        // SAFETY: these are still live and must not overlap the new cuts.
        let (base, size) = unsafe { (b.GetGPUVirtualAddress(), b.GetDesc().Width) };
        ranges.push((base, base + size));
    }
    ranges.sort_unstable();
    assert!(ranges.windows(2).all(|v| v[0].1 <= v[1].0));
    let max = jobs.iter().map(|j| j.3).max().unwrap();
    drop(jobs);
    if kind == "shared" {
        crate::texevents::arc_release_test_arena();
    }
    drop(held);
    let idle = snapshot();
    assert_eq!(idle, [64 * M, 64 * M, 64 * M, 0]);
    assert_eq!(crate::pressure::pending_bytes(), 0);
    let after = private_bytes();
    // SAFETY: hardware debug queue from this test's device.
    let msgs = unsafe { q.GetNumStoredMessages() };
    println!(
        "arc28820 plan={} case={kind} stall={delay} heaps={} private={} live={} after={} commit={} live_commit={} free={} largest={} wait_us={} max_us={max} timeouts={} committed={} peak={} idle={} msgs={msgs} stats={delta:?}",
        std::env::var("LARP_ARC_UPLOAD_PLAN").unwrap(),
        delta[8] / (64 * M),
        private,
        peak_private,
        after,
        commit,
        live_commit,
        live[0],
        live[2],
        delta[7],
        delta[3] + delta[4],
        delta[5],
        peak.load(Relaxed),
        idle[0]
    );
    assert_eq!(msgs, 0);
    if plan().classes && kind == "shared" {
        assert_eq!(delta[8], 0);
        assert_eq!(delta[5], 0);
    }
}
