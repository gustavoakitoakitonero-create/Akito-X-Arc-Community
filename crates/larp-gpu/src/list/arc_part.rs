// SPDX-License-Identifier: GPL-3.0-or-later
//! Optional B580 DIRECT recording budget. Weights are empirical, based on
//! the CNF-Larp v4.1 observations in LarpCity #2246, not allocator bytes.
//! Continue through this fork's existing Part and query handover machinery.
use super::*;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

const PART_LIMIT: usize = 64;

// Separate opt-in for the direct DispatchMesh group from incident 13676.
// Never take a part away from the ordinary budget, discard a draw or wait on
// another queue. Additional allocator and query pressure must stay bounded.
const EXTRA_LIMIT: u8 = 16;

#[derive(Default)]
pub(super) struct Span {
    direct: u8,
    extra: u8,
}

impl Span {
    pub(super) fn new_part(&mut self) {
        self.direct = 0;
    }
    fn ordinary(&self, earlier: usize) -> bool {
        earlier.saturating_sub(self.extra as usize) < PART_LIMIT - 1
    }
    fn due(&self, size: u8) -> bool {
        size > 0 && self.direct >= size && self.extra < EXTRA_LIMIT
    }
}

fn mesh_limit() -> u8 {
    static SIZE: OnceLock<u8> = OnceLock::new();
    *SIZE.get_or_init(|| {
        if !crate::pipeline::arc_trace::visibility() { return 0; }
        let n = std::env::var("LARP_ARC_DIRECT_MESH_SPAN")
            .ok().and_then(|v| v.parse().ok()).filter(|n| matches!(n, 8 | 16 | 24)).unwrap_or(0);
        if n > 0 {
            tracing::info!(size=n, extra=EXTRA_LIMIT, "Arc selective direct mesh span");
        }
        n
    })
}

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
    account(this, units, false, |_| false);
}

#[inline]
pub(super) fn before_mesh(this: This) {
    account(this, 8, true, |l| {
        l.state.lock().unwrap_or_else(|e| e.into_inner()).arc_span_candidate()
    });
}

// Isolate list and query handover without a guest PSO. Mesh shader output is
// checked separately by the native physical arc-mesh-pair fixture.
#[cfg(test)]
pub(super) fn test_mesh_charge(this: This) {
    account(this, 8, true, |_| true);
}

#[inline]
fn account(this: This, units: u32, direct: bool, matches: impl FnOnce(&List) -> bool) {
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
    let size = if direct { mesh_limit() } else { 0 };
    if list.arc_units + units > max && list.arc_span.ordinary(list.earlier.len()) {
        continue_direct(list);
    } else if direct && list.arc_span.due(size) && crate::pressure::background() > 1
        && list.earlier.len() < PART_LIMIT - 1
    {
        // The state lock must be dropped before flush_kept and replay.
        if matches(list) {
            let before = list.earlier.len();
            let calls = list.arc_span.direct;
            continue_direct(list);
            if list.earlier.len() != before {
                list.arc_span.extra += 1;
                static EXTRA: AtomicU64 = AtomicU64::new(0);
                let cuts = EXTRA.fetch_add(1, Ordering::Relaxed) + 1;
                if cuts.is_power_of_two() {
                    tracing::info!(cuts, calls, size, parts=list.earlier.len()+1,
                        "Arc selective mesh continuation");
                }
            }
        }
    }
    if size != 0 {
        list.arc_span.direct = list.arc_span.direct.saturating_add(1);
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
        list.arc_span.new_part();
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
fn arc_span_preserves_original_budget_and_caps_extra_parts() {
    let mut span = Span::default();
    for _ in 0..EXTRA_LIMIT {
        for n in 0..8 {
            span.direct = n;
            assert!(!span.due(8));
        }
        span.direct += 1;
        assert!(span.due(8));
        assert!(!span.due(0) && !span.due(16));
        span.extra += 1;
        span.new_part();
        assert_eq!(span.direct, 0);
    }
    span.direct = u8::MAX;
    assert!(!span.due(8));
    assert!(span.ordinary(PART_LIMIT - 2 + EXTRA_LIMIT as usize));
    assert!(!span.ordinary(PART_LIMIT - 1 + EXTRA_LIMIT as usize));
    assert!(!Span::default().ordinary(PART_LIMIT - 1));
}

#[test]
fn arc_indirect_cost_uses_command_kind() {
    assert_eq!(weight(10), 8);
    for kind in [0, 1, 2] {
        assert_eq!(weight(kind), 4);
    }
}
