// SPDX-License-Identifier: GPL-3.0-or-later
//! Optional B580 DIRECT recording budget. Weights are empirical, based on
//! the CNF-Larp v4.1 observations in LarpCity #2246, not allocator bytes.
//! Continue through this fork's existing Part and query handover machinery.
use super::*;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

const PART_LIMIT: usize = 64;

#[inline]
fn limit() -> u32 {
    static UNITS: OnceLock<u32> = OnceLock::new();
    *UNITS.get_or_init(|| {
        let n = std::env::var("LARP_ARC_LIST_BUDGET")
            .ok()
            .and_then(|v| v.parse::<u32>().ok())
            .filter(|v| (32..=1024).contains(v))
            .unwrap_or(0);
        if n != 0 && crate::host::initialized_arc_b580() == Some(true) {
            tracing::info!(
                units = n,
                "B580: continue long DIRECT recordings on fresh lists"
            );
            n
        } else {
            0
        }
    })
}

pub(super) fn weight(kind: u32) -> u32 {
    if kind == 10 { 8 } else { 4 }
}

#[inline]
pub(super) fn before(this: This, units: u32) {
    let max = limit();
    if max == 0 || this.is_null() || thin::is_front(this) {
        return;
    }
    // SAFETY: only on the recording thread, before taking references to the
    // current native recording. A thin stream is charged on its back list.
    let list = unsafe { &mut *this.cast_mut().cast::<List>() };
    if list.kind != 0 || list.host.is_none() {
        return;
    }
    if list.arc_units + units > max && list.earlier.len() < PART_LIMIT - 1 {
        continue_direct(list);
    }
    list.arc_units = (list.arc_units + units).min(max);
}

#[cold]
fn continue_direct(list: &mut List) {
    let Some(previous) = list.host.as_ref() else {
        return;
    };
    if previous.untouched() {
        list.arc_units = 0;
        return;
    }
    let Some(next) = fresh_list() else {
        // The existing open recording is untouched on failure.
        static WARN: std::sync::Once = std::sync::Once::new();
        WARN.call_once(|| tracing::warn!("Arc: no spare DIRECT list, keep current recording"));
        return;
    };
    list.state
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .flush_kept(previous);
    let open = crate::query::hand_over(previous);
    previous.close();
    let units = list.arc_units;
    continue_recording(list, next, open);
    static CUTS: AtomicU64 = AtomicU64::new(0);
    let cuts = CUTS.fetch_add(1, Ordering::Relaxed) + 1;
    if cuts.is_power_of_two() {
        tracing::info!(
            cuts,
            units,
            parts = list.earlier.len() + 1,
            "Arc: continued DIRECT list"
        );
    }
}

#[test]
fn arc_indirect_cost_uses_command_kind() {
    assert_eq!(weight(10), 8);
    for kind in [0, 1, 2] {
        assert_eq!(weight(kind), 4);
    }
}
