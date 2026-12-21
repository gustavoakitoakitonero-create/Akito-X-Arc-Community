// SPDX-License-Identifier: GPL-3.0-or-later
//! Adapted from skuza-oss/vodka 3d4510e6bf377cf91907358d29ed9bfcf3e93c6c
//! (skuzadev). Keep the separate generation-aware commitment tracker.
use super::{Physical, physical};
use std::sync::{
    OnceLock,
    atomic::{AtomicUsize, Ordering::Relaxed},
};
static REGISTRATIONS: AtomicUsize = AtomicUsize::new(0);
static PRUNED: AtomicUsize = AtomicUsize::new(0);
static RELEASES: AtomicUsize = AtomicUsize::new(0);
static FORGOTTEN: AtomicUsize = AtomicUsize::new(0);
pub(super) fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("AKITO_BM4_XMEM").as_deref() == Ok("prune"))
}
// Reuse is proof only for overlapping physical placement metadata.
// Preserve adjacent allocations and never release any host memory here.
fn insert(p: &mut Physical, base: usize, len: usize) -> usize {
    let Some(end) = base.checked_add(len).filter(|&end| end > base) else {
        return 0;
    };
    let ranges = &mut p.reservations;
    let mut stale = 0;
    if let Some((&at, &bytes)) = ranges.range(..base).next_back()
        && bytes > base - at
    {
        ranges.remove(&at);
        stale += 1;
    }
    // Rare path: no Vec collection or second allocation in the allocator.
    while let Some((&at, _)) = ranges.range(base..end).next() {
        ranges.remove(&at);
        stale += 1;
    }
    ranges.insert(base, len);
    stale
}
fn release(p: &mut Physical, base: usize, free: impl FnOnce() -> bool) -> (bool, bool) {
    let freed = free();
    (freed, freed && p.reservations.remove(&base).is_some())
}
pub(super) fn register(base: usize, len: usize) {
    if !enabled() {
        physical().reservations.insert(base, len);
        return;
    }
    let stale = insert(&mut physical(), base, len);
    let n = REGISTRATIONS.fetch_add(1, Relaxed) + 1;
    let cleaned = PRUNED.fetch_add(stale, Relaxed) + stale;
    if n.is_power_of_two() || stale > 0 {
        tracing::info!("BM4 XMem registered={n} pruned={cleaned}");
    }
}
pub(super) fn free32(base: usize, free: impl FnOnce() -> bool) -> bool {
    if !enabled() {
        return free();
    }
    // Serialize just the release and erasure against new registration.
    // The optional title accounting wrapper takes its snapshots outside
    // this section. No lock is nested with the generation-aware registry.
    let (freed, removed) = release(&mut physical(), base, free);
    let n = RELEASES.fetch_add(1, Relaxed) + 1;
    let forgotten = FORGOTTEN.fetch_add(removed as usize, Relaxed) + removed as usize;
    if n.is_power_of_two() || removed || !freed {
        tracing::info!("BM4 XMem releases={n} removed={forgotten} success={freed}");
    }
    freed
}
#[cfg(test)]
mod tests {
    use super::super::PAGE;
    use super::*;
    #[test]
    fn bm4_xmem_both_edges_and_reuse() {
        let mut p = Physical::default();
        for (base, n) in [(1, 1), (2, 3), (5, 1), (6, 3), (9, 1)] {
            assert_eq!(insert(&mut p, base * PAGE, n * PAGE), 0);
        }
        assert_eq!(insert(&mut p, 3 * PAGE, 5 * PAGE), 3);
        assert_eq!(p.reservations.len(), 3);
        assert_eq!(p.wanted(PAGE), Some(0));
        assert_eq!(p.wanted(2 * PAGE), None);
        assert_eq!(p.wanted(7 * PAGE), Some(4));
        assert_eq!(p.wanted(8 * PAGE), None);
        assert_eq!(p.wanted(9 * PAGE), Some(0));
        assert_eq!(insert(&mut p, 3 * PAGE, PAGE), 1);
        assert_eq!(p.wanted(4 * PAGE), None);
    }
    #[test]
    fn bm4_xmem_remove_after_success_only() {
        let mut p = Physical::default();
        insert(&mut p, PAGE, 2 * PAGE);
        insert(&mut p, 3 * PAGE, PAGE);
        assert_eq!(release(&mut p, PAGE, || false), (false, false));
        assert_eq!(p.wanted(2 * PAGE), Some(1));
        assert_eq!(release(&mut p, 2 * PAGE, || true), (true, false));
        assert_eq!(release(&mut p, PAGE, || true), (true, true));
        assert_eq!(p.wanted(PAGE), None);
        assert_eq!(p.wanted(3 * PAGE), Some(0));
        insert(&mut p, PAGE, PAGE);
        assert_eq!(p.wanted(2 * PAGE), None);
        assert_eq!(insert(&mut p, PAGE, 0), 0);
        assert_eq!(insert(&mut p, PAGE, usize::MAX), 0);
        assert_eq!(p.wanted(PAGE), Some(0));
    }
    #[test]
    fn bm4_xmem_matches_disjoint_interval_model() {
        let mut p = Physical::default();
        let mut live = Vec::<(usize, usize)>::new();
        for i in 1..2048usize {
            let start = 1 + i * 71 % 127;
            let n = 1 + i * 17 % 13;
            let before = live.len();
            live.retain(|&(a, b)| b <= start || a >= start + n);
            assert_eq!(insert(&mut p, start * PAGE, n * PAGE), before - live.len());
            live.push((start, start + n));
            assert_eq!(p.reservations.len(), live.len());
            for a in 1..142 {
                assert_eq!(
                    p.wanted(a * PAGE),
                    live.iter()
                        .find(|&&(l, r)| l <= a && a < r)
                        .map(|&(l, _)| a - l)
                );
            }
        }
    }
}
