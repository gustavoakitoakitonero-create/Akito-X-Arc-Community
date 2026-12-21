// SPDX-License-Identifier: GPL-3.0-or-later
//! Optional B580 DIRECT recording budget. Weights are empirical, based on
//! the CNF-Larp v4.1 observations in LarpCity #2246, not allocator bytes.
//! Continue through this fork's existing Part and query handover machinery.
use super::*;
use super::arc_direct_times::{Cause, Timer};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

const PART_LIMIT: usize = 64;
// B580 QA.9, list 54973 reached the last ordinary part with 2,127
// breadcrumb operations. Use larger, bounded overflow parts through
// the existing close/replay/query handover path. No queue or CPU wait.
const TAIL_LIMIT: usize = 40;

fn tail_limit(max: u32, parts: usize, enabled: bool, headroom: usize) -> Option<u32> {
    (enabled && matches!(max, 256 | 384 | 512 | 768 | 1024) && (PART_LIMIT..PART_LIMIT + TAIL_LIMIT).contains(&parts)
        && headroom > 1).then_some(max.max(512))
}

fn tail_enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var("LARP_ARC_DIRECT_TAIL").as_deref()==Ok("bounded-40"))
}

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
            .filter(|v| (32..=2048).contains(v))
            .unwrap_or(0);
        if n != 0 && crate::host::initialized_arc_b580() == Some(true) {
            tracing::info!(
                units = n,
                mesh_units = weight(10),
                "B580: continue long DIRECT recordings on fresh lists"
            );
            n
        } else {
            0
        }
    })
}

pub(super) fn weight(kind: u32) -> u32 {
    if kind != 10 { return 4; }
    static MESH: OnceLock<u32> = OnceLock::new();
    *MESH.get_or_init(|| mesh_units(std::env::var("LARP_ARC_MESH_UNITS").ok().as_deref()))
}

// Weight applies only when limit() admits the B580 DIRECT path. No
// assumption about the actual allocator page layout or shader complexity.
fn mesh_units(value: Option<&str>) -> u32 {
    if value == Some("16") { 16 } else { 8 }
}

#[inline]
pub(super) fn before(this: This, units: u32) {
    account(this, units, false, |_| false);
}

#[inline]
pub(super) fn before_mesh(this: This) {
    account(this, weight(10), true, |l| {
        l.state.lock().unwrap_or_else(|e| e.into_inner()).arc_span_candidate()
    });
}

// Isolate list and query handover without a guest PSO. Mesh shader output is
// checked separately by the native physical arc-mesh-pair fixture.
#[cfg(test)]
pub(super) fn test_mesh_charge(this: This) {
    account(this, weight(10), true, |_| true);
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
    let ordinary = list.arc_span.ordinary(list.earlier.len());
    let pressure_at_decision = if ordinary { 0 } else { crate::pressure::background() };
    let tail = if ordinary { None } else {
        tail_limit(max, list.earlier.len()+1, tail_enabled(), pressure_at_decision)
    };
    let max = tail.unwrap_or(max);
    if list.arc_units + units > max && (ordinary || tail.is_some()) {
        let before = list.earlier.len();
        continue_direct(list, if tail.is_some() { Cause::Tail } else { Cause::Ordinary });
        if tail.is_some() && list.earlier.len() > before {
            static TAIL: AtomicU64 = AtomicU64::new(0);
            let continued = TAIL.fetch_add(1, Ordering::Relaxed) + 1;
            if continued.is_power_of_two() {
                tracing::info!(continued, parts=list.earlier.len()+1, max,
                    "B580 DIRECT bounded tail continued");
            }
        }
    } else if direct && list.arc_span.due(size) && crate::pressure::background() > 1
        && list.earlier.len() < PART_LIMIT - 1
    {
        // The state lock must be dropped before flush_kept and replay.
        if matches(list) {
            let before = list.earlier.len();
            let calls = list.arc_span.direct;
            continue_direct(list, Cause::Selective);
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
    if list.arc_units + units > max {
        static MISSED: AtomicU64 = AtomicU64::new(0);
        let over = MISSED.fetch_add(1, Ordering::Relaxed) + 1;
        if timing() {
            let parts = list.earlier.len() + 1;
            let eligible = !ordinary && tail_limit(max, parts, tail_enabled(), 2).is_some();
            arc_direct_times::over_budget(eligible && pressure_at_decision <= 1);
        }
        if over.is_power_of_two() {
            tracing::warn!(over, parts=list.earlier.len()+1, "Arc DIRECT recording over budget");
        }
    }
    list.arc_units = (list.arc_units + units).min(max);
}

fn timing() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("LARP_ARC_SUBMIT_TIMES").as_deref() == Ok("1")
        && crate::host::on_vkd3d())
}

pub(crate) fn report_continuations() {
    if crate::host::initialized_arc_b580() != Some(true) || !timing() || limit() == 0 {
        return;
    }
    // Swap before tracing. Totals include parallel list workers.
    let t = arc_direct_times::take();
    let [fresh_ns, flush_ns, handover_ns, close_ns, replay_ns] = t.ns;
    tracing::info!(budget = limit(), cuts = t.cuts, tail = t.tail, selective = t.selective,
        untouched = t.untouched, no_spare = t.no_spare, over_ops = t.over_ops,
        pressure_ops = t.pressure_ops, fresh_ns, flush_ns, handover_ns,
        close_ns, replay_ns, max_ns = t.max_ns, "Arc DIRECT continuations");
}

#[cold]
fn continue_direct(list: &mut List, cause: Cause) {
    let Some(previous) = list.host.as_ref() else {
        return;
    };
    let mut timer = timing().then(Timer::start);
    if previous.untouched() {
        if let Some(t) = timer { t.skip(true); }
        list.arc_units = 0;
        list.arc_span.new_part();
        return;
    }
    let Some(next) = fresh_list() else {
        if let Some(t) = timer { t.skip(false); }
        // The existing open recording is untouched on failure.
        static WARN: std::sync::Once = std::sync::Once::new();
        WARN.call_once(|| tracing::warn!("Arc: no spare DIRECT list, keep current recording"));
        return;
    };
    Timer::mark(&mut timer, 0);
    list.state
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .flush_kept(previous);
    Timer::mark(&mut timer, 1);
    let open = crate::query::hand_over(previous);
    Timer::mark(&mut timer, 2);
    previous.close();
    Timer::mark(&mut timer, 3);
    let units = list.arc_units;
    continue_recording(list, next, open);
    if let Some(t) = timer { t.finish(cause); }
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
    assert_eq!(weight(10),mesh_units(std::env::var("LARP_ARC_MESH_UNITS").ok().as_deref()));
    for kind in [0, 1, 2] {
        assert_eq!(weight(kind), 4);
    }
}

#[test]
fn arc_mesh_weight_is_opt_in_and_bounded() {
    assert_eq!(256/mesh_units(Some("16")),16);
    for v in [None,Some("8"),Some("32"),Some("0"),Some("invalid")] {
        assert_eq!(256/mesh_units(v),32);
    }
}

#[test]
fn arc9r_tail_limits_keep_original_recording_under_pressure() {
    for (budget, parts, enabled, capacity) in [
        (256,63,true,4),(256,104,true,32),(256,64,true,1),
        (256,64,false,32),(128,65,true,32),(0,64,true,4)
    ] { assert_eq!(tail_limit(budget,parts,enabled,capacity),None); }
    assert_eq!(tail_limit(256,64,true,2),Some(512));
    assert_eq!(tail_limit(256,103,true,2),Some(512));
    assert_eq!(tail_limit(1024,64,true,2),Some(1024));
}
