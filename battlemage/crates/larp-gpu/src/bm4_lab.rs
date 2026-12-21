// SPDX-License-Identifier: GPL-3.0-or-later
//! Scoped BM4 experiments on the BM2 renderer. See scripts/bm4/NOTICE.md.
//! No fence is advanced by these decisions. All ownership stays in the
//! original renderer. Each choice is fixed for the process lifetime.
use std::sync::{
    OnceLock,
    atomic::{AtomicU64, Ordering::Relaxed},
};

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub(crate) enum Stripes {
    Classic,
    Fine,
    Fine2048,
    Fine4096,
    Fine8192,
    #[allow(dead_code)]
    Four,
    #[allow(dead_code)]
    Eight,
}
pub(crate) fn layout() -> Stripes {
    static VALUE: OnceLock<Stripes> = OnceLock::new();
    // The first descriptor may precede device selection. Never change a
    // reader's map after a writer has acquired its guard. QA selects the GPU.
    *VALUE.get_or_init(|| requested(std::env::var("AKITO_BM4_DESCRIPTORS").ok().as_deref()))
}

// After the B580 device removal in the eight-wide trial, do not permit
// any coarsening in a runtime process, even via inherited settings.
// Keep the models solely for the offline collision and overlap tests.
fn requested(value: Option<&str>) -> Stripes {
    match value {
        Some("fine" | "fine1024") => Stripes::Fine,
        Some("fine2048") => Stripes::Fine2048,
        Some("fine4096") => Stripes::Fine4096,
        Some("fine8192") => Stripes::Fine8192,
        _ => Stripes::Classic,
    }
}
impl Stripes {
    #[inline(always)]
    pub(crate) fn index(self, handle: u64) -> usize {
        let slot = (handle >> 5) as usize;
        let (shift, bits) = match self {
            Self::Classic => return slot & 63,
            Self::Fine => (0, 10),
            Self::Fine2048 => (0, 11),
            Self::Fine4096 => (0, 12),
            Self::Fine8192 => (0, 13),
            Self::Four => (2, 10),
            Self::Eight => (3, 12),
        };
        let group = slot >> shift;
        (group ^ (group >> bits) ^ (group >> (2 * bits))) & ((1 << bits) - 1)
    }
    #[inline]
    pub(crate) fn run(self, addr: u64, step: u64, remaining: u64, back: bool) -> u64 {
        let slots = match self {
            Self::Eight => 8,
            Self::Four => 4,
            _ => return 1,
        };
        if !matches!(step, 16 | 32) || !addr.is_multiple_of(step) {
            return 1;
        }
        let group = 32 * slots / step;
        let within = addr / step % group;
        remaining.min(if back { within + 1 } else { group - within })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Plan {
    Classic,
    Adaptive,
    Light,
    Progress,
    Relay,
    Reuse,
}
pub(crate) fn planner() -> Plan {
    static PLAN: OnceLock<Plan> = OnceLock::new();
    *PLAN.get_or_init(|| match std::env::var("AKITO_BM4_PREP").as_deref() {
        Ok("adaptive") => Plan::Adaptive,
        // KR05 recorded a driver access violation. Keep this model offline.
        Ok("reuse") => Plan::Reuse,
        Ok("relay") => Plan::Relay,
        Ok("light") => Plan::Light,
        _ => Plan::Classic,
    })
}
impl Plan {
    /// GetCompletedValue is a hint. Falling back to one normal submission
    /// is always legal. Never count a device-removed sentinel as completion.
    pub(crate) fn minimum(self, sent: u64, done: impl FnOnce() -> u64) -> Option<u64> {
        if matches!(self, Self::Classic | Self::Reuse) {
            return Some(96);
        }
        let done = if sent == 0 { 0 } else { done() };
        if done == u64::MAX {
            return None;
        }
        let depth = sent.saturating_sub(done);
        match (self, depth) {
            (Self::Adaptive, 0) => Some(256),
            (Self::Adaptive, 1) => Some(512),
            (Self::Light, 0) => Some(96),
            (Self::Light, 1) => Some(256),
            _ => None,
        }
    }
}
// Only count actual retries. No global atomic increments on successful reads.
// Separate counters to avoid sharing cache lines with unrelated writers.
#[repr(align(128))]
struct Count(AtomicU64);
static DATA: [Count; 25] = [const { Count(AtomicU64::new(0)) }; 25];
#[inline]
fn bump(i: usize, n: u64) {
    if n > 0 {
        DATA[i].0.fetch_add(n, Relaxed);
    }
}
#[inline]
pub(crate) fn retry() {
    bump(0, 1);
}
#[inline]
pub(crate) fn sleep() {
    bump(1, 1);
}
#[inline]
pub(crate) fn saved(n: u64) {
    bump(2, n);
}
pub(crate) fn decision(why: usize) {
    bump(3 + why, 1);
}
pub(crate) fn copies(input: usize, output: usize, bytes: usize, padding: usize, elapsed: u64) {
    for (i, n) in [input, output, bytes, padding].into_iter().enumerate() {
        bump(8 + i, n as u64);
    }
    bump(12, elapsed);
}
pub(crate) fn first_chunk(hold: bool, bytes: u64) {
    bump(22, 1);
    if hold {
        bump(23, 1);
        bump(24, bytes);
    }
}
pub(crate) fn send(n: usize, bytes: u64) {
    bump(13, n as u64);
    bump(14, bytes);
}
// Scheduling state only. The queue's submission lock serializes calls.
// The previous watermark must be observed on this queue, never on its peer.
#[derive(Default)]
struct Advance {
    finished: AtomicU64,
    outstanding: AtomicU64,
}
impl Advance {
    const fn fresh() -> Self {
        Self {
            finished: AtomicU64::new(u64::MAX),
            outstanding: AtomicU64::new(0),
        }
    }
    fn threshold(&self, sent: u64, done: u64) -> Option<u64> {
        if done == u64::MAX || done > sent {
            self.finished.store(u64::MAX, Relaxed);
            self.outstanding.store(0, Relaxed);
            return None;
        }
        let depth = sent - done;
        let last = self.finished.load(Relaxed);
        let previous_depth = self.outstanding.load(Relaxed);
        self.finished.store(done, Relaxed);
        self.outstanding.store(depth, Relaxed);
        match depth {
            0 => Some(96),
            1 => Some(256),
            _ if done > last && depth <= previous_depth => Some(512),
            _ => None,
        }
    }
}
// The relay already reads both host fences. Cache the observed values for
// scheduling only. Ownership and list retirement never use these snapshots.
// Acquire-release carries only a hint. A stale sample can skip a split.
static LAST: [AtomicU64; 2] = [const { AtomicU64::new(u64::MAX) }; 2];
pub(crate) fn sample(completed: [u64; 2]) {
    if planner() != Plan::Relay {
        return;
    }
    for (out, n) in LAST.iter().zip(completed) {
        out.store(n, std::sync::atomic::Ordering::Release);
    }
}
fn relay_minimum(history: &Advance, sent: u64, done: u64) -> Option<u64> {
    if done == 0 || done > sent || done == u64::MAX || sent - done > 2 {
        // Invalid, missing, or too old. Never infer a completed flight.
        history.threshold(sent, u64::MAX);
        return None;
    }
    history.threshold(sent, done)
}
pub(crate) fn choose(
    policy: Plan,
    queue: usize,
    sent: u64,
    done: impl FnOnce() -> u64,
) -> Option<u64> {
    if policy == Plan::Relay {
        static HISTORY: [Advance; 2] = [const { Advance::fresh() }; 2];
        let last = LAST.get(queue)?.load(std::sync::atomic::Ordering::Acquire);
        let result = relay_minimum(&HISTORY[queue], sent, last);
        if result == Some(512) {
            bump(15, 1);
        }
        return result;
    }
    if policy != Plan::Progress {
        return policy.minimum(sent, done);
    }
    static HISTORY: [Advance; 2] = [const { Advance::fresh() }; 2];
    let result = HISTORY[queue].threshold(sent, if sent == 0 { 0 } else { done() });
    if result == Some(512) {
        bump(15, 1);
    }
    result
}
pub(crate) fn reuse_hit(reused: bool) {
    bump(16, u64::from(reused));
}

pub(crate) fn streamed(n: usize) {
    bump(17, 1);
    bump(18, n as u64);
}
pub(crate) fn waited(us: u64, signalled: bool) {
    bump(19, 1);
    bump(20, us);
    if !signalled {
        bump(21, 1);
    }
}
pub(crate) fn line(frames: f64) {
    if frames <= 0.0 {
        return;
    }
    static LOG: OnceLock<bool> = OnceLock::new();
    if !*LOG.get_or_init(|| std::env::var("AKITO_BM4_FRAMES").as_deref() == Ok("1")) {
        return;
    }
    crate::texevents::bm4_video::report(frames);
    super::copy_stream::bm4_copy::report(frames);
    super::bm4_scatter::report(frames);
    crate::copyback::buffers::bm4_readback::report();
    crate::list::bm4_mesh_cost::report();
    crate::descriptor::bm4_lanes::report();
    crate::barriers::bm4_transitions::report();
    #[cfg(not(feature = "diagnostics"))]
    crate::rt::bm4_tlas_report(frames);
    let a = DATA
        .each_ref()
        .map(|c| c.0.swap(0, Relaxed) as f64 / frames);
    tracing::info!(
        "BM4 lab stripes={:?} prep={:?} retry={:.3} sleep={:.4} guards_saved={:.2} depth_skip={:.2} light={:.2} readback={:.2} blocked={:.2} split={:.2} spans={:.2} regions={:.2} data_MB={:.3} padding_KB={:.2} pack_us={:.2} copies={:.2} sent_MB={:.3} forward={:.3} reuse={:.3} big_writes={:.3} big_MB={:.3} desc_wait={:?} parks={:.5} parked_us={:.4} timeouts={:.5} dense_first={:.4} held_first={:.4} held_MB={:.4}",
        layout(),
        planner(),
        a[0],
        a[1],
        a[2],
        a[3],
        a[4],
        a[5],
        a[6],
        a[7],
        a[8],
        a[9],
        a[10] / 1e6,
        a[11] / 1e3,
        a[12] / 1e3,
        a[13],
        a[14] / 1e6,
        a[15],
        a[16],
        a[17],
        a[18] / 1e6,
        crate::descriptor::bm4_wait::policy(),
        a[19],
        a[20],
        a[21],
        a[22],
        a[23],
        a[24] / 1e6
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bm4_relay_never_polls_or_reclaims() {
        let v = Advance::fresh();
        assert_eq!(relay_minimum(&v, 4, 0), None);
        assert_eq!(relay_minimum(&v, 4, 5), None);
        assert_eq!(relay_minimum(&v, 4, u64::MAX), None);
        assert_eq!(relay_minimum(&v, 5, 2), None);
        assert_eq!(relay_minimum(&v, 5, 3), None);
        assert_eq!(relay_minimum(&v, 5, 3), None);
        assert_eq!(relay_minimum(&v, 6, 4), Some(512));
        assert_eq!(relay_minimum(&v, 6, 5), Some(256));
        assert_eq!(relay_minimum(&v, 6, 6), Some(96));
        assert_eq!(relay_minimum(&v, 9, 7), None);
        assert_eq!(choose(Plan::Relay, 0, 0, || panic!()), None);
        assert_eq!(choose(Plan::Relay, 1, 0, || panic!()), None);
        assert_eq!(choose(Plan::Relay, 2, 1, || panic!()), None);
    }

    #[test]
    fn bm4_progress_requires_a_moving_queue_and_no_growth() {
        let h = Advance::fresh();
        let b = Advance::fresh();
        assert_eq!(h.threshold(12, 2), None);
        assert_eq!(h.threshold(12, 2), None);
        assert_eq!(b.threshold(15, 7), None);
        assert_eq!(h.threshold(15, 6), Some(512));
        assert_eq!(h.threshold(16, 7), Some(512));
        assert_eq!(h.threshold(19, 8), None);
        assert_eq!(h.threshold(19, u64::MAX), None);
        assert_eq!(h.threshold(20, 10), None);
        assert_eq!(h.threshold(20, 21), None);
        assert_eq!(h.threshold(20, 12), None);
        assert_eq!(h.threshold(20, 19), Some(256));
        assert_eq!(h.threshold(20, 20), Some(96));
        assert_eq!(h.threshold(8, 0), None);
        assert_eq!(choose(Plan::Reuse, 0, 9, || panic!()), Some(96));
        assert_eq!(choose(Plan::Progress, 1, 0, || panic!()), Some(96));
    }
    #[test]
    fn bm4_v3_grouping_is_quarantined() {
        for item in [
            None,
            Some("four"),
            Some("eight"),
            Some("8"),
            Some(""),
            Some("adaptive"),
        ] {
            assert_eq!(requested(item), Stripes::Classic);
        }
        assert_eq!(requested(Some("fine")), Stripes::Fine);
    }

    #[test]
    fn bm4_individual_counters_preserve_each_write_and_slot() {
        for (name, slots) in [
            ("fine", 1024),
            ("fine2048", 2048),
            ("fine4096", 4096),
            ("fine8192", 8192),
        ] {
            let layout = requested(Some(name));
            for high in [0, 1, 13, 557, 65536, 1048576] {
                let mut hit = vec![false; slots];
                for k in 0..slots {
                    let addr = ((high * slots + k) * 32) as u64;
                    let n = layout.index(addr);
                    assert!(n < slots && !hit[n]);
                    hit[n] = true;
                    assert_eq!(layout.index(addr + 16), n);
                    for step in [16, 32] {
                        assert_eq!(layout.run(addr, step, 64, false), 1);
                        assert_eq!(layout.run(addr, step, 64, true), 1);
                    }
                }
            }
        }
        for banned in ["four", "eight", "4", "8", "grouped", "4096", "fine16384"] {
            assert_eq!(requested(Some(banned)), Stripes::Classic);
        }
    }
    #[test]
    fn bm4_v3_fine_preserves_legacy_separation_for_neighbors() {
        let test = requested(Some("fine"));
        for page in 0..1024u64 {
            let mut seen = [false; 1024];
            for offset in 0..64 {
                let i = test.index(page * 2048 + offset * 32);
                assert!(!seen[i]);
                seen[i] = true;
            }
        }
    }

    #[test]
    fn bm4_stripe_mapping_is_stable_and_bounded() {
        for (mode, width, n) in [
            (Stripes::Classic, 1, 64),
            (Stripes::Fine, 1, 1024),
            (Stripes::Fine2048, 1, 2048),
            (Stripes::Fine4096, 1, 4096),
            (Stripes::Fine8192, 1, 8192),
            (Stripes::Four, 4, 1024),
            (Stripes::Eight, 8, 4096),
        ] {
            for slot in 0..65536u64 {
                let addr = slot * 32;
                assert!(mode.index(addr) < n);
                assert_eq!(mode.index(addr), mode.index(addr + 16));
                assert_eq!(mode.index(addr), mode.index((slot / width) * width * 32));
                if mode != Stripes::Classic {
                    assert_ne!(mode.index(addr), mode.index(addr + 2048));
                }
            }
        }
    }
    #[test]
    fn bm4_runs_cover_each_slot_once_and_agree_with_memmove() {
        for mode in [Stripes::Four, Stripes::Eight] {
            for step in [16u64, 32] {
                for (src, dst, count) in
                    [(1, 3, 46), (7, 2, 37), (0, 0, 32), (6, 9, 1), (16, 0, 14)]
                {
                    let mut a: Vec<_> = (0..72).collect();
                    let mut expected = a.clone();
                    expected.copy_within(src..src + count, dst);
                    let back = src < dst && src + count > dst;
                    let mut k = 0;
                    while k < count {
                        let at = if back { count - 1 - k } else { k };
                        let guard = step * (dst + at) as u64;
                        let run = mode.run(guard, step, (count - k) as u64, back) as usize;
                        assert!(run > 0);
                        for i in k..k + run {
                            let off = if back { count - 1 - i } else { i };
                            assert_eq!(mode.index(guard), mode.index(step * (dst + off) as u64));
                            a[dst + off] = a[src + off];
                        }
                        k += run;
                    }
                    assert_eq!(a, expected);
                }
            }
            assert_eq!(mode.run(3, 32, 7, false), 1);
            assert_eq!(mode.run(0, 0, 7, false), 1);
        }
    }
    #[test]
    fn bm4_prep_never_waits_or_treats_removal_as_completion() {
        assert_eq!(Plan::Classic.minimum(9, || panic!()), Some(96));
        assert_eq!(Plan::Adaptive.minimum(0, || panic!()), Some(256));
        assert_eq!(Plan::Adaptive.minimum(9, || 10), Some(256));
        assert_eq!(Plan::Adaptive.minimum(9, || 8), Some(512));
        assert_eq!(Plan::Adaptive.minimum(9, || 7), None);
        assert_eq!(Plan::Adaptive.minimum(9, || u64::MAX), None);
        assert_eq!(Plan::Light.minimum(9, || 9), Some(96));
        assert_eq!(Plan::Light.minimum(9, || 8), Some(256));
        assert_eq!(Plan::Light.minimum(9, || 7), None);
    }
}
