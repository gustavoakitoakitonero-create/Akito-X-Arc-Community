//! `LARP_HEAP_DIRECT=1` (opt-in, default off; originally by Nipeno,
//! `RicerBoy/DropItLikeItsHot#289`, GPL-3.0): the fed heap's
//! card buffer in card memory the CPU maps (GPU_UPLOAD, `Shadow::fed_copy`),
//! and an announcement written into it in place where that is as safe as
//! the queued copy it replaces.
//!
//! The queued copy (`Feed::queue`) puts the bytes up on the copy queue just
//! ahead of the next submission, and every submission waits for the copy
//! queue (`Host::behind_copies`): 3.6 ms of the graphics queue's idle a
//! frame in the PR's test scene (RTX 4070 Ti SUPER, 2560x1440). Written in
//! place, the bytes need no copy and no wait.
//!
//! The cut. A queued copy goes with the first host submission that takes
//! the feed's copies after it was queued (`heapfeed::take_for_send` or
//! `send`, inside `Host::submit`, under the submission lock). Since 1.3 the
//! title's `ExecuteCommandLists` usually returns before that: its calls wait
//! in submit-ahead's line (`crate::submitahead`) or on a queue held at a
//! wait for a memory value (`crate::queue`), and `Host::submit` runs later
//! on `larp-submit-ahead`. So the moment that decides which submission sees
//! a queued copy is the host submission's cut, not the title's call. Writes
//! in place are numbered by the same moment: [`cut`] is called in every
//! `Host::submit` right after its last take of the feed's copies, under the
//! feed's lock. Fed-heap copies finish under that lock, and the cut waits
//! for every registered object write decided before it. A write in place decided before submission `n`'s cut is seen
//! by `n` whole, exactly as a copy queued then would be.
//!
//! Per [`SPAN`]-byte stripe of the heap, two marks, each a host submission
//! number:
//! - `COPY`: the submission whose cut took the newest queued copy into the
//!   stripe, or [`PENDING`] while that copy waits for a cut. Its copy has run
//!   once that submission has finished (`crate::host::finished`). Until then
//!   a write in place could be overwritten by that older copy, so the stripe
//!   is queued.
//! - `DIRECT`: the first submission that can see the stripe's newest write
//!   in place: the one after the newest cut when the write was decided. While
//!   that submission is cut and not finished, a write in place could change
//!   bytes it reads, so the stripe is queued instead, as today: its copy goes
//!   with the next cut.
//!
//! Title submissions waiting in submit-ahead's line (or held at a memory
//! wait) are not counted as in flight, on purpose: none of them is cut yet,
//! so a write in place before their cut reaches each of them whole, and the
//! queued copy that would replace it would be taken by the very same cut and
//! reach the same submission. The line counts the writes in place made while
//! such calls waited ([`line`]).
//!
//! Needs GPU upload heaps: Windows 11 24H2 or later with a large BAR (on
//! 22H2 and 23H2 the runtime has none, and the heap is fed through the copy
//! queue whatever the switch says).

use std::sync::atomic::{AtomicU64, Ordering::Acquire, Ordering::Relaxed, Ordering::Release};
use std::sync::{Mutex, OnceLock};

/// Bytes of a stripe: the heap's title range is cut into stripes of this
/// size from address 0. 1 KiB (vs 64 KiB) eliminates false-sharing `CopyPending`
/// cascades among ~200 B writes (~2.8 MB RAM for a 174 MB fed heap).
const SPAN: usize = 1 << 10;
fn span_for(raw: Option<&str>) -> usize {
    raw.and_then(|s| s.trim().parse().ok())
        .filter(|v: &usize| (64..=65536).contains(v) && v.is_power_of_two()).unwrap_or(SPAN)
}
fn span_shift() -> u32 {
    static SHIFT: OnceLock<u32> = OnceLock::new();
    *SHIFT.get_or_init(|| {
        let span = span_for(std::env::var("LARP_HEAP_DIRECT_SPAN").ok().as_deref());
        tracing::info!(span, "BM4 ReBAR stripe size in bytes");
        span.trailing_zeros()
    })
}
#[test]
fn bm4_stripe_bounds() {
    assert_eq!(span_for(Some("128")),128);
    for invalid in ["0","16","127","131072","bad"] { assert_eq!(span_for(Some(invalid)),SPAN); }
}

/// `LARP_HEAP_DIRECT=1` (opt-in, default off): whether the fed heap is requested
/// in CPU-mapped card memory (`D3D12_HEAP_TYPE_GPU_UPLOAD`). Hosts without GPU
/// upload heaps fall back to the copy queue regardless. Read once.
pub(crate) fn wanted() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| larp_core::switch::on("LARP_HEAP_DIRECT"))
}

/// Whether the fed heap may be made in CPU-mapped card memory: requires
/// D3D12 GPU upload heap support (`D3D12_FEATURE_D3D12_OPTIONS16::GPUUploadHeapSupported`).
pub(crate) fn mapped_heap_allowed(upload_heaps: bool) -> bool {
    upload_heaps
}

/// A stripe's `COPY` mark while its newest queued copy waits for a cut.
const PENDING: u64 = u64::MAX;

/// Whether a write in place is safe for a stripe whose marks are `copy` and
/// `direct`, with submissions up to `cut` cut and up to `finished` done.
///
/// `seen_in_flight` specifically guards the first viewer (`direct = cut + 1` at
/// decision time) while it is cut and unfinished, preventing a second write in
/// the same window from stomping bytes before that viewer finishes reading
/// them. Once that first viewer finishes (`direct <= finished`), a later
/// write matches the existing copy-queue contract (copy-queue uploads likewise
/// do not wait for unrelated in-flight graphics submissions).
pub(crate) fn may_write(copy: u64, direct: u64, finished: u64, cut: u64) -> bool {
    let copy_landed = copy <= finished;
    let seen_in_flight = direct > finished && direct <= cut;
    copy_landed && !seen_in_flight
}

/// Why a range may not be written in place ([`Marks::check`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Verdict {
    InPlace,
    /// A queued copy into a stripe has not run (or not been cut).
    CopyPending,
    /// A submission in flight is the first to see a stripe's newest write in place.
    InFlight,
}

/// The two marks of every stripe of the heap.
struct Marks {
    copy: Box<[AtomicU64]>,
    direct: Box<[AtomicU64]>,
}

fn stripes_of(from: usize, to: usize) -> std::ops::RangeInclusive<usize> {
    let shift = span_shift();
    (from >> shift)..=((to - 1) >> shift)
}

impl Marks {
    /// For a heap of `heap_len` bytes whose first fill is queued: every
    /// stripe waits for its cut.
    fn new(heap_len: usize) -> Marks {
        let stripes = heap_len.div_ceil(1usize << span_shift());
        Marks {
            copy: (0..stripes).map(|_| AtomicU64::new(PENDING)).collect(),
            direct: (0..stripes).map(|_| AtomicU64::new(0)).collect(),
        }
    }

    /// Heap offsets `[from, to)` (`from < to`) against submissions cut up to
    /// `cut` and finished up to `finished`.
    fn check(&self, from: usize, to: usize, finished: u64, cut: u64) -> Verdict {
        let mut verdict = Verdict::InPlace;
        for s in stripes_of(from, to) {
            let (Some(c), Some(d)) = (self.copy.get(s), self.direct.get(s)) else { return Verdict::CopyPending };
            let (c, d) = (c.load(Relaxed), d.load(Relaxed));
            if !may_write(c, d, finished, cut) {
                if c > finished {
                    return Verdict::CopyPending;
                }
                verdict = Verdict::InFlight;
            }
        }
        verdict
    }

    /// `[from, to)` written in place with submissions up to `cut` cut: the
    /// next one is the first to see it. Always called under `FEED`'s lock.
    fn wrote(&self, from: usize, to: usize, cut: u64) {
        let next = cut + 1;
        for s in stripes_of(from, to) {
            if let Some(d) = self.direct.get(s)
                && d.load(Relaxed) < next
            {
                d.store(next, Relaxed);
            }
        }
    }

    /// `[from, to)` queued for a copy: pending until a cut takes it.
    fn queued(&self, from: usize, to: usize) {
        for s in stripes_of(from, to) {
            if let Some(c) = self.copy.get(s) {
                c.store(PENDING, Relaxed);
            }
        }
    }

    /// Submission `number`'s cut took the copies into `[at, at + len)` of
    /// `ranges`: every copy queued so far (a take empties the feed's list, all
    /// under its lock), so each stripe's newest copy is among them.
    fn sent(&self, ranges: impl Iterator<Item = (u64, u64)>, number: u64) {
        for (at, len) in ranges.filter(|&(_, len)| len > 0) {
            for s in stripes_of(at as usize, (at + len) as usize) {
                if let Some(c) = self.copy.get(s) {
                    c.store(number, Relaxed);
                }
            }
        }
    }

    #[cfg(test)]
    fn sent_with_pending(
        &self,
        ranges: impl Iterator<Item = (u64, u64)>,
        pending: impl Iterator<Item = (u64, u64)>,
        number: u64,
    ) {
        self.sent(ranges, number);
        for (at, len) in pending {
            self.queued(at as usize, (at + len) as usize);
        }
    }
}

static MARKS: OnceLock<Marks> = OnceLock::new();

/// The newest host submission past its cut ([`cut_locked`]). Set under the
/// feed's lock when the mapped fed heap is active, and under EPOCH_LOCK.
static CUT: AtomicU64 = AtomicU64::new(0);

/// Leaf lock synchronizing object-write decisions (under `OWNED_SENDS`)
/// with submission cuts ([`cut_locked`]). Never held across copies or waits.
/// Fed-heap writes and cuts already serialize under the feed lock.
static EPOCH_LOCK: Mutex<()> = Mutex::new(());

/// Raised at each cut under [`EPOCH_LOCK`]; writes in place decided before a
/// cut are counted in [`WRITING`] by its parity until their bytes are written.
static EPOCH: AtomicU64 = AtomicU64::new(0);
static WRITING: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Writes in place and bytes; announcements queued instead because of a
/// mark (copy pending, submission in flight) and bytes; writes in place made
/// while title calls waited in submit-ahead's line; since the last line.
static COUNTS: [AtomicU64; 7] = [const { AtomicU64::new(0) }; 7];

/// Whether writes in place are in use (the heap is in card memory the CPU
/// maps and was filled): one load.
pub(super) fn in_use() -> bool {
    MARKS.get().is_some()
}

/// The heap's `heap_len` bytes went up whole by a queued copy (the first
/// fill): every stripe waits for its cut.
pub(super) fn start(heap_len: usize) {
    let _ = MARKS.set(Marks::new(heap_len));
}

/// Heap offsets `[from, to)` (`from < to`): whether they may be written in
/// place now. Under the feed's lock. Counted.
pub(super) fn may(from: usize, to: usize) -> bool {
    let Some(m) = MARKS.get() else { return false };
    let verdict = m.check(from, to, crate::host::finished(), CUT.load(Relaxed));
    let bytes = (to - from) as u64;
    match verdict {
        Verdict::InPlace => {}
        Verdict::CopyPending => {
            COUNTS[2].fetch_add(1, Relaxed);
            COUNTS[3].fetch_add(bytes, Relaxed);
        }
        Verdict::InFlight => {
            COUNTS[4].fetch_add(1, Relaxed);
            COUNTS[5].fetch_add(bytes, Relaxed);
        }
    }
    verdict == Verdict::InPlace
}

/// Heap offsets `[from, to)` are to be written in place: marked, under the
/// feed's lock.
pub(super) fn wrote(from: usize, to: usize) {
    COUNTS[0].fetch_add(1, Relaxed);
    COUNTS[1].fetch_add((to - from) as u64, Relaxed);
    if let Some(m) = MARKS.get() {
        m.wrote(from, to, CUT.load(Relaxed));
    }
}

/// Heap offsets `[from, to)` were queued for a copy. Under the feed's lock.
pub(super) fn queued(from: usize, to: usize) {
    if let Some(m) = MARKS.get() {
        m.queued(from, to);
    }
}

/// Submission `number`'s take of the queued copies (heap offsets `at..at +
/// len`). Under the feed's lock.
pub(super) fn sent(queued: &[super::Queued], number: u64) {
    if let Some(m) = MARKS.get() {
        m.sent(queued.iter().map(|q| (q.at, q.len)), number);
    }
}

/// Validates an object write and registers its epoch under the same lock as CUT.
pub(super) fn begin_object_write(copy: &AtomicU64, latest: &AtomicU64, finished: u64) -> Option<u64> {
    let _guard = EPOCH_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let cut = CUT.load(Relaxed);
    if !may_write(copy.load(Relaxed), latest.load(Relaxed), finished, cut) {
        return None;
    }
    let epoch = EPOCH.load(Relaxed);
    latest.store(cut + 1, Relaxed);
    WRITING[(epoch & 1) as usize].fetch_add(1, Release);
    Some(epoch)
}

/// The `n` registered writes of `epoch` have their bytes in the card
/// buffer. The fence drains the processor's write-combining buffers first.
pub(super) fn written(epoch: u64, n: usize) {
    std::sync::atomic::fence(std::sync::atomic::Ordering::SeqCst);
    WRITING[(epoch & 1) as usize].fetch_sub(n as u64, Release);
}

/// Begins a single in-place write (used by `LARP_OBJECT_DIRECT` under
/// `OWNED_SENDS`) so submission cuts wait until its bytes are copied and fenced.
#[cfg(test)]
pub(super) fn begin_write() -> u64 {
    let _guard = EPOCH_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let epoch = EPOCH.load(Relaxed);
    WRITING[(epoch & 1) as usize].fetch_add(1, Release);
    epoch
}

/// Completes a single registered in-place write.
pub(super) fn end_write(epoch: u64) {
    written(epoch, 1);
}

/// Submission `number` is past its last take of queued copies and buffer-object
/// uploads: from here on a write in place is first seen by the next submission.
/// Returns the epoch whose in-flight writes the cut waits for ([`wait_written`]).
pub(super) fn cut_locked(number: u64) -> u64 {
    let _g = EPOCH_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    CUT.fetch_max(number, Relaxed);
    EPOCH.fetch_add(1, Relaxed)
}

/// Waits until the writes in place of `epoch` (decided before its cut) have
/// their bytes in the card buffer: a short spin, then yields. The feed's
/// lock is not held.
pub(super) fn wait_written(epoch: u64) {
    let writing = &WRITING[(epoch & 1) as usize];
    for _ in 0..2_000 {
        if writing.load(Acquire) == 0 {
            return;
        }
        std::hint::spin_loop();
    }
    while writing.load(Acquire) != 0 {
        std::thread::yield_now();
    }
}

/// The meter's line (`heapfeed::line`), when in use.
pub(super) fn line(frames: f64) {
    let c: [u64; 7] = std::array::from_fn(|i| COUNTS[i].swap(0, Relaxed));
    if MARKS.get().is_none() {
        return;
    }
    let all = c[0] + c[2] + c[4];
    tracing::info!(
        "the fed graphics heap written in place (LARP_HEAP_DIRECT=1) per frame: {:.0} ranges ({:.2} MB); \
         queued instead, a copy into the stripe still pending {:.1} ({:.3} MB), \
         the stripe seen by a submission in flight {:.1} ({:.3} MB); {:.2} % in place",
        c[0] as f64 / frames,
        c[1] as f64 / 1e6 / frames,
        c[2] as f64 / frames,
        c[3] as f64 / 1e6 / frames,
        c[4] as f64 / frames,
        c[5] as f64 / 1e6 / frames,
        if all == 0 { 0.0 } else { 100.0 * c[0] as f64 / all as f64 },
    );
}

#[cfg(test)]
pub(crate) fn test_epoch_guard() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
mod tests {
    use super::{Marks, PENDING, SPAN, Verdict, mapped_heap_allowed, may_write};
    use super::super::{Feed, uploads_made};
    use crate::staging::Staging;
    #[cfg(feature = "diagnostics")]
    use super::super::Follow;

    #[test]
    fn feed_copies_overlap_before_unlock() {
        let _serial = super::test_epoch_guard();
        super::start(SPAN);
        let marks = super::MARKS.get().unwrap();
        marks.sent([(0, SPAN as u64)].into_iter(), 0);
        let mut backing = [0u8; 16];
        let mut feed = Feed {
            heap: None,
            bm4: None,
            early_pending: false,
            direct: backing.as_mut_ptr() as usize,
            queued: Vec::new(),
            staging: Staging::new("upload memory of the fed graphics heap", uploads_made),
            cards_own: Vec::new(),
            #[cfg(feature = "diagnostics")]
            regions: Vec::new(),
            #[cfg(feature = "diagnostics")]
            model: None,
            #[cfg(feature = "diagnostics")]
            follow: Follow::new(),
        };
        let first = [1u8; 8];
        let second = [2u8; 8];
        let first_at = first.as_ptr() as usize;
        let second_at = second.as_ptr() as usize;
        assert!(feed.put_direct(first_at, first_at, first_at + 8));
        assert_eq!(&backing[..8], &first);
        assert!(feed.put_direct(second_at - 4, second_at, second_at + 8));
        assert_eq!(&backing[..12], &[1, 1, 1, 1, 2, 2, 2, 2, 2, 2, 2, 2]);
        marks.queued(0, 8);
        assert!(!super::may(0, 8));
    }

    #[test]
    fn partial_flush_keeps_unflushed_sibling_pending() {
        let marks = Marks::new(SPAN);
        marks.sent([(0, SPAN as u64)].into_iter(), 1);
        marks.queued(0, 8);
        marks.queued(16, 24);
        marks.sent_with_pending([(0, 8)].into_iter(), [(16, 8)].into_iter(), 2);
        assert_eq!(marks.check(0, 24, 2, 2), Verdict::CopyPending);
        marks.sent([(16, 8)].into_iter(), 3);
        assert_eq!(marks.check(0, 24, 3, 3), Verdict::InPlace);
    }

    #[test]
    fn object_registration_uses_the_cut_it_is_counted_against() {
        use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
        let _serial = super::test_epoch_guard();
        let copy = AtomicU64::new(0);
        let latest = AtomicU64::new(0);
        let cut = super::CUT.load(Relaxed) + 1;
        let previous_epoch = super::cut_locked(cut);
        super::wait_written(previous_epoch);
        let epoch = super::begin_object_write(&copy, &latest, cut).unwrap();
        assert_eq!(latest.load(Relaxed), cut + 1);
        assert_eq!(epoch, previous_epoch + 1);
        super::end_write(epoch);
        let next_epoch = super::cut_locked(cut + 1);
        super::wait_written(next_epoch);
        assert!(super::begin_object_write(&copy, &latest, cut).is_none());
        assert_eq!(super::WRITING[(next_epoch.wrapping_add(1) & 1) as usize].load(Relaxed), 0);
    }

    #[test]
    fn a_pending_copy_keeps_the_stripe_queued() {
        // Copy cut by submission 10; 9 finished: not yet run.
        assert!(!may_write(10, 0, 9, 9));
        assert!(!may_write(10, 0, 9, 12));
        // 10 finished: the copy has run.
        assert!(may_write(10, 0, 10, 12));
        // Not cut yet: never landed, whatever has finished.
        assert!(!may_write(PENDING, 0, u64::MAX - 1, u64::MAX - 1));
    }

    #[test]
    fn a_submission_in_flight_that_sees_the_stripe_keeps_it_queued() {
        // Written in place for submission 7, which is cut (7) and not finished (6).
        assert!(!may_write(0, 7, 6, 7));
        // Not yet cut (waiting in submit-ahead's line, say): more writes for it are fine.
        assert!(may_write(0, 7, 6, 6));
        // Finished: fine.
        assert!(may_write(0, 7, 7, 9));
    }

    #[test]
    fn untouched_stripes_are_written_in_place() {
        assert!(may_write(0, 0, 0, 0));
        assert!(may_write(3, 2, 5, 8));
    }

    #[test]
    fn a_copy_not_cut_yet_holds_past_finished_submissions() {
        let m = Marks::new(4 * SPAN);
        m.sent([(0, 4 * SPAN as u64)].into_iter(), 10);
        m.queued(SPAN + 5, SPAN + 9);
        assert_eq!(m.check(SPAN, SPAN + 16, 11, 11), Verdict::CopyPending);
        assert_eq!(m.check(0, 16, 11, 11), Verdict::InPlace);
        m.sent([((SPAN + 5) as u64, 4)].into_iter(), 12);
        assert_eq!(m.check(SPAN, SPAN + 16, 11, 12), Verdict::CopyPending);
        assert_eq!(m.check(SPAN, SPAN + 16, 12, 12), Verdict::InPlace);
        // A range over two stripes is held by either.
        assert_eq!(m.check(SPAN - 4, SPAN + 4, 11, 12), Verdict::CopyPending);
    }

    #[test]
    fn the_first_fill_holds_every_stripe_until_it_has_run() {
        let m = Marks::new(3 * SPAN + 1);
        assert_eq!(m.check(0, 1, 50, 50), Verdict::CopyPending);
        assert_eq!(m.check(3 * SPAN, 3 * SPAN + 1, 50, 50), Verdict::CopyPending);
        m.sent([(0, (3 * SPAN + 1) as u64)].into_iter(), 51);
        assert_eq!(m.check(0, 3 * SPAN + 1, 50, 51), Verdict::CopyPending);
        assert_eq!(m.check(0, 3 * SPAN + 1, 51, 51), Verdict::InPlace);
        // Past the heap: not in place.
        assert_eq!(m.check(4 * SPAN, 4 * SPAN + 1, 51, 51), Verdict::CopyPending);
    }

    #[test]
    fn a_write_in_place_holds_its_stripe_while_its_first_viewer_runs() {
        let m = Marks::new(2 * SPAN);
        m.sent([(0, 2 * SPAN as u64)].into_iter(), 1);
        // Written with submissions cut up to 7: 8 sees it first.
        m.wrote(10, 20, 7);
        // 8 not cut (its call waits in submit-ahead's line): still in place.
        assert_eq!(m.check(0, 30, 7, 7), Verdict::InPlace);
        // 8 cut and running: queued.
        assert_eq!(m.check(0, 30, 7, 8), Verdict::InFlight);
        // The other stripe is free.
        assert_eq!(m.check(SPAN, SPAN + 30, 7, 8), Verdict::InPlace);
        // 8 finished.
        assert_eq!(m.check(0, 30, 8, 9), Verdict::InPlace);
        // A copy queued meanwhile wins over the in-flight reason.
        m.wrote(10, 20, 9);
        m.queued(0, 4);
        assert_eq!(m.check(0, 30, 9, 10), Verdict::CopyPending);
    }

    #[test]
    fn the_first_viewer_is_the_queued_copys_submission_under_submit_ahead() {
        let m = Marks::new(SPAN);
        let mut x = 0x2545_F491_4F6C_DD1Du64;
        let (mut cut, mut calls) = (0u64, 0u64);
        let mut line: std::collections::VecDeque<u64> = std::collections::VecDeque::new();
        let mut waiting: Vec<(u64, Option<u64>)> = Vec::new();
        let mut seen_by_waiting_call = 0;
        for _ in 0..20_000 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            match x % 7 {
                0 | 1 => {
                    calls += 1;
                    line.push_back(calls);
                }
                2..=4 if !line.is_empty() || x.is_multiple_of(5) => {
                    let call = line.pop_front();
                    cut += 1;
                    for (marked, oldest) in waiting.drain(..) {
                        assert_eq!(marked, cut, "the queued copy would go with cut {cut}");
                        if oldest.is_some() {
                            assert_eq!(call, oldest, "a call made before the write gets its bytes");
                            seen_by_waiting_call += 1;
                        }
                    }
                }
                _ => {
                    m.wrote(0, 8, cut);
                    waiting.push((m.direct[0].load(std::sync::atomic::Ordering::Relaxed), line.front().copied()));
                }
            }
        }
        assert!(seen_by_waiting_call > 0);
    }

    #[test]
    fn no_upload_heaps_falls_back_to_the_copy_queue() {
        assert!(!mapped_heap_allowed(false));
        assert!(mapped_heap_allowed(true));
    }

    #[test]
    fn wait_written_blocks_until_in_flight_write_finishes() {
        let _serial = super::test_epoch_guard();
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;

        let epoch = super::begin_write();
        let cut_epoch = super::cut_locked(1);
        assert_eq!(cut_epoch, epoch);

        let done = Arc::new(AtomicBool::new(false));
        let done_bg = Arc::clone(&done);
        let writer = std::thread::spawn(move || {
            done_bg.store(true, Ordering::Release);
            super::end_write(epoch);
        });

        super::wait_written(cut_epoch);
        assert!(done.load(Ordering::Acquire), "wait_written returned before the writer finished");
        writer.join().unwrap();
    }
}
