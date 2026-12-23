// SPDX-License-Identifier: GPL-3.0-or-later
//! Opt-in stage accounting at BM2 submission boundaries, inspired by VODKA
//! f7c3f47 (#4915, Blaue Gurke and hodenbaer). All clocks are on the CPU.
//! No allocation, I/O or GPU queries on the submission path.
use std::sync::{
    OnceLock,
    atomic::{AtomicU64, Ordering::Relaxed},
};
use std::time::Instant;

const LABELS: [&str; 19] = [
    "plan",
    "blocked",
    "begin",
    "ask",
    "steps",
    "prelude",
    "flush",
    "snapshot",
    "pieces",
    "textures",
    "small",
    "before",
    "execute",
    "after",
    "sync",
    "sweep",
    "lock",
    "nested",
    "admission",
];
const N: usize = LABELS.len();
static NS: [AtomicU64; N] = [const { AtomicU64::new(0) }; N];
static CALLS: AtomicU64 = AtomicU64::new(0);
// WHY_MOST is shared by list backpressure and low card diff capacity.
// Separate the two without modifying either predicate or wait.
static LIMITS: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];
pub(super) fn gate_start() -> Option<Instant> {
    enabled().then(Instant::now)
}
pub(super) fn gate_end(start: Option<Instant>, lists: bool) {
    if let Some(start) = start {
        let i = if lists { 0 } else { 2 };
        LIMITS[i].fetch_add(1, Relaxed);
        LIMITS[i + 1].fetch_add(start.elapsed().as_nanos() as u64, Relaxed);
    }
}
pub(super) fn count_lists(n: usize) {
    if enabled() {
        LIMITS[4].fetch_add(n as u64, Relaxed);
    }
}

#[inline]
pub(super) fn enabled() -> bool {
    static FLAG: OnceLock<bool> = OnceLock::new();
    *FLAG.get_or_init(|| std::env::var("AKITO_BM4_SUBMIT_TIMES").as_deref() == Ok("1"))
}

pub(super) struct Clock {
    now: Option<(Instant, usize)>,
}

impl Clock {
    #[inline]
    pub(super) fn new(stage: usize) -> Self {
        let now = enabled().then(|| (Instant::now(), stage));
        if stage == 0 && now.is_some() {
            CALLS.fetch_add(1, Relaxed);
        }
        Self { now }
    }
    #[inline]
    pub(super) fn to(&mut self, next: usize) {
        if let Some((last, stage)) = self.now {
            let end = Instant::now();
            NS[stage].fetch_add(end.duration_since(last).as_nanos() as u64, Relaxed);
            self.now = (next < N).then_some((end, next));
        }
    }
}

impl Drop for Clock {
    #[inline]
    fn drop(&mut self) {
        self.to(N);
    }
}

// A single periodic emission from the existing meter. CPU relay times are a
// decomposition of existing waits, not an extra term in the frame time.

// Admission runs under Host::submitted, before sending the title lists.
// The landing thread can drain the line independently. A batch
// above the watermark is admitted only by itself, never split or truncated.
static ADMIT: [AtomicU64; 7] = [const { AtomicU64::new(0) }; 7];
fn reserve_enabled() -> bool {
    static FLAG: OnceLock<bool> = OnceLock::new();
    *FLAG.get_or_init(|| {
        matches!(
            std::env::var("AKITO_BM4_ADMIT").as_deref(),
            Ok("before" | "prepared")
        ) && super::is_intel()
            && super::host_device_id() == 0xe20b
    })
}
// Submitting this batch is still exclusive. Preparation may overlap
// *older* lists only. Recheck list capacity before the first group goes
// to ExecuteCommandLists. The present copy keeps its entry guard.
pub(super) fn after_prepare(queue: usize) -> bool {
    static MODE: OnceLock<bool> = OnceLock::new();
    delayed(
        queue,
        reserve_enabled()
            && *MODE.get_or_init(|| std::env::var("AKITO_BM4_ADMIT").as_deref() == Ok("prepared")),
    )
}
fn delayed(queue: usize, requested: bool) -> bool {
    queue == crate::queues::GRAPHICS && requested
}
#[test]
fn bm4_admit_once_per_late_batch() {
    for q in [crate::queues::GRAPHICS, crate::queues::COMPUTE] {
        for requested in [false, true] {
            let defer = delayed(q, requested);
            assert_eq!(defer, q == crate::queues::GRAPHICS && requested);
            for n in [1, 26, 30, 34, 196, 256, 257] {
                for before in 0..=super::LATE_MOST {
                    for after in [0, before / 2, before] {
                        let held = if defer { after } else { before };
                        if fits(held, n) {
                            assert!(after + n <= n.max(super::LATE_MOST));
                        }
                        if fits(before, n) {
                            assert!(fits(held, n));
                        }
                    }
                }
            }
        }
    }
}
fn fits_with(held: usize, next: usize, limit: usize) -> bool {
    held <= limit.saturating_sub(next)
}
fn fits(held: usize, next: usize) -> bool {
    fits_with(held, next, super::late_most())
}
pub(super) fn admit(next: usize) {
    if next == 0 || !reserve_enabled() {
        return;
    }
    let before = super::line().lists;
    ADMIT[0].fetch_add(1, Relaxed);
    ADMIT[1].fetch_max(before.saturating_add(next) as u64, Relaxed);
    if !fits(before, next) {
        // Existing relay_wait checks the predicate again under the queue
        // lock. No LINE guard is held while calling it.
        let started = Instant::now();
        super::relay_wait(super::WHY_MOST, |line| fits(line.lists, next));
        ADMIT[2].fetch_add(1, Relaxed);
        ADMIT[3].fetch_add(started.elapsed().as_nanos() as u64, Relaxed);
    }
}
pub(super) fn admitted(held: usize, next: usize) {
    if !reserve_enabled() {
        return;
    }
    ADMIT[4].fetch_max(held as u64, Relaxed);
    let limit = super::late_most();
    if next > limit {
        ADMIT[5].fetch_add(1, Relaxed);
    }
    if held > limit.max(next) {
        ADMIT[6].fetch_add(1, Relaxed);
    }
}
fn admission_report(frames: f64) {
    if !reserve_enabled() {
        return;
    }
    let [checked, before, waited, ns, after, single, bad] =
        ADMIT.each_ref().map(|c| c.swap(0, Relaxed));
    tracing::info!(
        "BM4 admit frames={frames:.0} checked={checked} candidate_peak={before} waits={waited} waited_ns={ns} admitted_peak={after} oversize_alone={single} violations={bad}"
    );
}
#[test]
fn bm4_reserve_replays_93719_through_93722_with_present() {
    use std::collections::VecDeque;
    let mut line = VecDeque::new();
    let (mut n, mut peak) = (0, 0);
    let mut released = Vec::new();
    for count in [196, 26, 30, 34, 1] {
        while !fits(n, count) {
            let front = line.pop_front().unwrap();
            n -= front;
            released.push(front);
        }
        n += count;
        line.push_back(count);
        peak = peak.max(n);
    }
    assert_eq!(peak, 252);
    assert_eq!(released, vec![196]);
    assert_eq!(n, 91);
    released.extend(line);
    assert_eq!(released, vec![196, 26, 30, 34, 1]);
}
#[test]
fn bm4_reserve_keeps_full_batches_and_isolates_oversize() {
    for pending in 0..=512 {
        for incoming in 1..=512 {
            assert_eq!(
                fits(pending, incoming),
                pending == 0 || pending + incoming <= super::LATE_MOST
            );
        }
    }
    assert!(fits(0, usize::MAX));
    assert!(!fits(1, usize::MAX));
    assert!(!fits(usize::MAX, 1));
}

pub(super) fn emit(frames: f64, waits: &[f64]) {
    if !enabled() || frames <= 0.0 || waits.len() < 11 {
        return;
    }
    admission_report(frames);
    use std::fmt::Write;
    let v = LIMITS
        .each_ref()
        .map(|x| x.swap(0, Relaxed) as f64 / frames);
    let mut row = format!(
        " cap_calls={:.5} cap_ms={:.5} diff_calls={:.5} diff_ms={:.5} sent_lists={:.3}",
        v[0],
        v[1] / 1e6,
        v[2],
        v[3] / 1e6,
        v[4]
    );
    for (i, name) in LABELS.iter().enumerate() {
        let ms = NS[i].swap(0, Relaxed) as f64 / 1e6 / frames;
        let _ = write!(&mut row, " {name}={ms:.5}");
    }
    tracing::info!(
        "BM4 submit samples={frames:.0} submissions={:.3}{row} wait_sync={:.4} wait_pool={:.4} wait_value={:.4} wait_stale={:.4} wait_read={:.4} wait_run={:.4} wait_lists={:.4} wait_fence={:.4}",
        CALLS.swap(0, Relaxed) as f64 / frames,
        waits[super::WHY_SYNC],
        waits[super::WHY_POOL],
        waits[super::WHY_VALUE],
        waits[super::WHY_STALE],
        waits[super::WHY_READ],
        waits[super::WHY_RUN],
        waits[super::WHY_MOST],
        waits[super::WHY_FENCE]
    );
}

#[test]
fn bm4_submit_stages_close_only_once() {
    let mut timer = Clock {
        now: Some((Instant::now(), 0)),
    };
    timer.to(1);
    assert_eq!(timer.now.unwrap().1, 1);
    timer.to(N);
    assert!(timer.now.is_none());
    timer.to(3);
    assert!(timer.now.is_none());
    assert_eq!(LABELS[12], "execute");
    assert_eq!(LABELS[15], "sweep");
    assert_eq!(LABELS[16], "lock");
    assert_eq!(LABELS[17], "nested");
}

impl super::Host {
    /// Construct a fresh list only. This function has no path to in-flight
    /// lists or title resources. The lease is held by the warm-up batch.
    pub(crate) fn bm4_empty_list(
        &self,
    ) -> windows::core::Result<(super::HostList, crate::allocators::Lease)> {
        let mut list = self.new_closed_list()?;
        let lease = crate::allocators::open(crate::allocators::DIRECT, &list.cmd)?;
        // SAFETY: fresh, private, recording, never submitted. No state to drain.
        unsafe { list.cmd.Close()? };
        lease.closed();
        list.mark_title();
        Ok((list, lease))
    }
}

#[test]
fn bm4_late_most_parse_and_fits_invariants() {
    assert_eq!(super::parse_late_most(None, true), 256);
    assert_eq!(super::parse_late_most(Some("512"), false), 256);
    assert_eq!(super::parse_late_most(Some("256"), true), 256);
    assert_eq!(super::parse_late_most(Some("384"), true), 384);
    assert_eq!(super::parse_late_most(Some("512"), true), 512);
    assert_eq!(super::parse_late_most(Some("768"), true), 768);
    assert_eq!(super::parse_late_most(Some("1024"), true), 1024);
    assert_eq!(super::parse_late_most(Some("128"), true), 256);
    assert_eq!(super::parse_late_most(Some("1025"), true), 256);
    assert_eq!(super::parse_late_most(Some("abc"), true), 256);

    for limit in [256usize, 384, 512, 768] {
        for held in [0usize, 1, 60, 196, 255, 256, 384, 512, 768] {
            for next in [1usize, 26, 30, 34, 196, 256, 512, 768, 769] {
                assert_eq!(
                    fits_with(held, next, limit),
                    held == 0 || held + next <= limit
                );
            }
        }
    }
    // Replay veranda batch sequence [196, 26, 30, 34, 1] (total=287):
    // Under 512, zero waits are required and peak is 287 <= 512.
    let mut n = 0usize;
    let mut waits = 0usize;
    for count in [196usize, 26, 30, 34, 1] {
        if !fits_with(n, count, 512) {
            waits += 1;
            n = 0;
        }
        n += count;
    }
    assert_eq!(waits, 0);
    assert_eq!(n, 287);
}
