// SPDX-License-Identifier: GPL-3.0-or-later
//! Arc Xe2 experiment. Weight an indirect shadow execution before recording
//! it rather than charging only the PSO change. Record-cost rule adapted from
//! larponarc/larponarc 3142124, crates/larp-gpu/src/list.rs (GPLv3).
//! The full ExecuteIndirect call, including a dynamic counter, remains intact.
use super::{List, This};
use std::sync::{
    OnceLock,
    atomic::{AtomicU64, Ordering::Relaxed},
};
static STATS: [AtomicU64; 9] = [const { AtomicU64::new(0) }; 9];
const SHADOW: &str = "9b330a4c15bc3e97";
fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var("AKITO_BM4_MESH_WEIGHT").as_deref() == Ok("shadow")
            && crate::host::is_intel()
            && crate::host::host_device_id() == 0xe20b
    })
}
fn weight(first: u32, max: u32) -> u32 {
    first
        .max(16)
        .saturating_add(max.saturating_sub(1).saturating_mul(4))
}
// Match the translated stage, never a draw index, a human-readable tag or
// the order recorded by DRED. A list may contain many unrelated pipelines.
#[inline]
pub(super) fn charge(this: This, max: u32, counter: bool) -> bool {
    if max == 0 || this.is_null() || !enabled() {
        return false;
    }
    let limit = super::list_cut();
    if limit == 0 {
        return false;
    }
    // SAFETY: like charge_list, called by the unique recorder, with no
    // outstanding list/state borrows. Release the state guard before a cut.
    let list = unsafe { &mut *this.cast_mut().cast::<List>() };
    if list.host.is_none() {
        return false;
    }
    let matched = {
        let state = list.state.lock().unwrap_or_else(|e| e.into_inner());
        state.bm4_indirect_mesh_matches(SHADOW)
    };
    if !matched {
        return false;
    }
    let unit = weight(super::list_cut_mesh(), max);
    let before = list.earlier.len();
    match super::decide_cut(list.cut_units, unit, limit, true) {
        super::CutDecision::Keep(next) => list.cut_units = next,
        super::CutDecision::Cut { .. } => super::cut_long_list(list, unit),
    }
    STATS[0].fetch_add(1, Relaxed);
    STATS[1].fetch_add(u64::from(max), Relaxed);
    STATS[2].fetch_max(u64::from(max), Relaxed);
    STATS[3].fetch_add(u64::from(counter), Relaxed);
    STATS[4].fetch_add(u64::from(list.earlier.len() > before), Relaxed);
    STATS[5].fetch_max(u64::from(list.cut_units), Relaxed);
    STATS[6].fetch_add(
        u64::from(list.cut_units >= super::effective_cut_limit(limit, true)),
        Relaxed,
    );
    true
}
pub(super) fn ran(ok: bool, kept: bool) {
    STATS[7].fetch_add(u64::from(kept), Relaxed);
    STATS[8].fetch_add(u64::from(!ok), Relaxed);
}
pub(crate) fn report() {
    if !enabled() {
        return;
    }
    let [
        calls,
        records,
        peak,
        counters,
        cuts,
        units,
        over,
        kept,
        failed,
    ] = STATS.each_ref().map(|v| v.swap(0, Relaxed));
    tracing::info!(
        "BM4 shadow weight shader={SHADOW} calls={calls} records={records} max_records={peak} counters={counters} cuts={cuts} max_units={units} over={over} kept={kept} failed={failed}"
    );
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bm4_mesh_charge_is_saturating_and_preserves_cost_floor() {
        for n in [1u32, 2, 3, 16, 32, 42, 128, 65536, u32::MAX] {
            for first in [4u32, 8, 16, 24, 256] {
                assert_eq!(
                    weight(first, n),
                    (u64::from(first.max(16)) + 4 * u64::from(n - 1)).min(u32::MAX as u64) as u32
                );
            }
        }
    }
    #[test]
    fn bm4_mesh_charge_bounds_36_kept_indirect_calls_without_dropping_work() {
        use super::super::{CutDecision, decide_cut, effective_cut_limit};
        let mut parts = vec![Vec::new()];
        let mut used = 8;
        for i in 0..36 {
            match decide_cut(used, weight(16, 1), 192, true) {
                CutDecision::Keep(n) => used = n,
                CutDecision::Cut { next_units } => {
                    used = next_units;
                    parts.push(Vec::new());
                }
            }
            parts.last_mut().unwrap().push(i);
            assert!(used < effective_cut_limit(192, true));
        }
        assert_eq!(parts.iter().map(Vec::len).collect::<Vec<_>>(), [9, 9, 9, 9]);
        assert_eq!(
            parts.into_iter().flatten().collect::<Vec<_>>(),
            (0..36).collect::<Vec<_>>()
        );
    }
}
