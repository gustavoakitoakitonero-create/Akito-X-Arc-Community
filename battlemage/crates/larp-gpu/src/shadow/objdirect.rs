//! `LARP_OBJECT_DIRECT=1` (opt-in, default off; originally by Nipeno,
//! `RicerBoy/DropItLikeItsHot#289`, GPL-3.0): a buffer
//! object's copy in card memory the CPU maps (`Shadow::uploaded_copy`), and
//! the whole object written there in place at a write lock's close, where
//! that is as safe as the queued upload it replaces.
//!
//! The rule is the fed heap's (`crate::heapfeed::direct_begin_write`), with
//! the object as its one stripe: the newest submission whose take of the
//! queued uploads (`owned_sends`) took an upload of the copy, or pending
//! while one waits for a take; and the first submission that can see the
//! newest write in place, numbered by the host submissions' cut
//! (the shared cut epoch). A close's upload is queued as before
//! while a queued upload of the copy has not run or a submission in flight
//! is the first to see the copy's newest write in place. The decision is
//! made under `OWNED_SENDS` (so in order with the uploads queued around it)
//! and counted in `heapfeed`'s writing epoch (`direct_begin_write` /
//! `direct_end_write`) so any submission cut waits until the copy finishes
//! and drains write-combining buffers. The bytes are written under the copy's
//! own lock with `OWNED_SENDS` let go.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

use super::{OWNED_SENDS, Shadow};

/// A copy's mark while an upload of it waits for a take.
const PENDING: u64 = u64::MAX;

/// What a buffer object's copy in card memory the CPU maps has.
pub(super) struct Direct {
    /// Where the CPU maps the copy's buffer (`len` bytes at least).
    pub(super) credit: Option<Credit>,
    map: usize,
    /// The newest submission whose take took an upload of the copy
    /// ([`PENDING`] while one waits), and the first one that can see its
    /// newest write in place.
    marks: [AtomicU64; 2],
    /// Held while bytes are written in place (and by the check), so two
    /// closes write in turn. Taken with `OWNED_SENDS` held, in that order only.
    lock: Mutex<()>,
}

impl Direct {
    pub(super) fn new(map: *mut u8) -> Direct {
        Direct { credit: None, map: map as usize, marks: [AtomicU64::new(0), AtomicU64::new(0)], lock: Mutex::new(()) }
    }
}

/// RAII guard keeping `heapfeed`'s writing epoch active while an in-place
/// object copy writes into mapped card memory and drains WC buffers on drop.
struct WriteEpochGuard(u64);

impl WriteEpochGuard {
    fn enter(direct: &Direct, finished: u64) -> Option<Self> {
        crate::heapfeed::direct_begin_write(&direct.marks[0], &direct.marks[1], finished).map(Self)
    }
}

impl Drop for WriteEpochGuard {
    fn drop(&mut self) {
        crate::heapfeed::direct_end_write(self.0);
    }
}

/// `LARP_OBJECT_DIRECT`: since the last line, closes written in place
/// (count, bytes), and queued instead because the marks did not allow it
/// (count, bytes).
static COUNTS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// An upload of `shadow` was queued (under `OWNED_SENDS`): pending until a
/// take.
pub(super) fn queued(shadow: &Shadow) {
    if let Some(d) = &shadow.object_direct {
        d.marks[0].store(PENDING, Relaxed);
    }
}

/// Submission `number` took the queued uploads, `shadow`'s among them
/// (under `OWNED_SENDS`; a take empties the list).
pub(super) fn taken(shadow: &Shadow, number: u64) {
    if let Some(d) = &shadow.object_direct {
        d.marks[0].store(number, Relaxed);
    }
}

/// The close of a write lock on the buffer object whose copy `shadow` is in
/// card memory the CPU maps. If no queued upload of the copy is still to run
/// and no submission in flight is the first to see its newest write in place
/// (`crate::heapfeed::direct_begin_write`), the write's mark is set under
/// `OWNED_SENDS` and the copy's own lock, `OWNED_SENDS` let go and title
/// memory's bytes written into the copy: true. False (nothing done): the
/// caller queues the upload as before.
pub(super) fn written(shadow: &Arc<Shadow>) -> bool {
    let (Some(d), Some(object)) = (&shadow.object_direct, &shadow.uploaded) else { return false };
    let len = shadow.len as usize;
    let sends = OWNED_SENDS.lock().unwrap_or_else(|e| e.into_inner());
    let writing = d.lock.lock().unwrap_or_else(|e| e.into_inner());
    let Some(write_epoch) = WriteEpochGuard::enter(d, crate::host::finished()) else {
        COUNTS[2].fetch_add(1, Relaxed);
        COUNTS[3].fetch_add(len as u64, Relaxed);
        return false;
    };
    #[cfg(feature = "diagnostics")]
    check::written(shadow);
    drop(sends);
    // SAFETY: the copy is mapped whole at `map`, `len` bytes at least;
    // written only under `lock`.
    let into = unsafe { std::slice::from_raw_parts_mut(d.map as *mut u8, len) };
    // Diagnostics builds' check hashes what goes up: read beside, not from
    // the copy (write-combined).
    #[cfg(feature = "diagnostics")]
    {
        let mut beside = vec![0u8; len];
        if !crate::host::read_title(shadow.start as *const u8, &mut beside) {
            beside.fill(0);
        }
        into.copy_from_slice(&beside);
        crate::bufobj::sent(object, crate::bufobj::Sent::Close, &beside);
    }
    #[cfg(not(feature = "diagnostics"))]
    {
        if !crate::host::read_title(shadow.start as *const u8, into) {
            into.fill(0);
        }
        crate::bufobj::sent(object, crate::bufobj::Sent::Close, into);
    }
    // Drops `write_epoch` first (`SeqCst` fence + epoch decrement), then unlocks.
    drop(write_epoch);
    drop(writing);
    COUNTS[0].fetch_add(1, Relaxed);
    COUNTS[1].fetch_add(len as u64, Relaxed);
    true
}

/// Diagnostics, `LARP_OBJECT_DIRECT`: buffer objects' copies written in
/// place against title memory. An object with no write lock open, still in
/// its class (no GPU writes), and no queued upload of its copy still to run
/// has a copy equal to title memory, unless the title wrote it without a
/// lock (`crate::bufobj`'s check counts those). Up to [`check::EACH`]
/// copies a submission, in turn, under each copy's lock.
#[cfg(feature = "diagnostics")]
pub(crate) mod check {
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    use std::sync::{Arc, Mutex, Weak};

    use super::Shadow;

    /// Copies compared a submission at most.
    pub(crate) const EACH: usize = 16;

    /// The copies written in place so far, by address.
    static COPIES: Mutex<Vec<(usize, Weak<Shadow>)>> = Mutex::new(Vec::new());
    static NEXT: AtomicU64 = AtomicU64::new(0);
    /// Since the last line: compared, passed over (lock open, left, upload
    /// pending), differing copies, differing bytes.
    static COUNTS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

    /// `shadow` was written in place: compared from now on.
    pub(super) fn written(shadow: &Arc<Shadow>) {
        let at = Arc::as_ptr(shadow) as usize;
        let mut copies = COPIES.lock().unwrap_or_else(|e| e.into_inner());
        if !copies.iter().any(|(a, w)| *a == at && w.strong_count() > 0) {
            copies.retain(|(_, w)| w.strong_count() > 0);
            copies.push((at, Arc::downgrade(shadow)));
        }
    }

    /// At a submission: the next copies compared.
    pub(crate) fn sweep() {
        let picked: Vec<Arc<Shadow>> = {
            let copies = COPIES.lock().unwrap_or_else(|e| e.into_inner());
            if copies.is_empty() {
                return;
            }
            let from = NEXT.fetch_add(EACH as u64, Relaxed) as usize;
            (0..EACH.min(copies.len())).filter_map(|k| copies[(from + k) % copies.len()].1.upgrade()).collect()
        };
        let finished = crate::host::finished();
        for copy in picked {
            let (Some(object), Some(d)) = (&copy.uploaded, &copy.object_direct) else { continue };
            let pending = d.marks[0].load(Relaxed) > finished;
            if object.lock_open() || !object.in_class() || pending {
                COUNTS[1].fetch_add(1, Relaxed);
                continue;
            }
            let len = copy.len as usize;
            let _writing = d.lock.lock().unwrap_or_else(|e| e.into_inner());
            let mut card = vec![0u8; len];
            // SAFETY: the copy is mapped whole at `map`; read only, under
            // its lock (no write in place meanwhile).
            unsafe { std::ptr::copy_nonoverlapping(d.map as *const u8, card.as_mut_ptr(), len) };
            let mut title = vec![0u8; len];
            if !crate::host::read_title(copy.start as *const u8, &mut title) {
                COUNTS[1].fetch_add(1, Relaxed);
                continue;
            }
            COUNTS[0].fetch_add(1, Relaxed);
            let differ = card.iter().zip(&title).filter(|(a, b)| a != b).count() as u64;
            if differ > 0 {
                COUNTS[2].fetch_add(1, Relaxed);
                COUNTS[3].fetch_add(differ, Relaxed);
            }
        }
    }

    /// The line, since the last one.
    pub(super) fn line() {
        let [compared, passed, copies, bytes] = std::array::from_fn(|i| COUNTS[i].swap(0, Relaxed));
        if compared + passed > 0 {
            tracing::debug!(
                "buffer objects' copies written in place against title memory (LARP_OBJECT_DIRECT): {compared} compared, \
                 {passed} passed over (a lock open, left the class or an upload pending), {copies} differing ({bytes} bytes)"
            );
        }
    }
}

/// `LARP_OBJECT_DIRECT`'s line with the frame line, when in use.
pub(crate) fn line(frames: f64) {
    if super::taken_direct_wanted() {
        let c = TAKEN.each_ref().map(|x| x.swap(0, Relaxed) as f64 / frames);
        tracing::info!("BM4 taken GPU_UPLOAD: first {:.2} close {:.2} direct_MB {:.4} fallback {:.2} fallback_MB {:.4} live_MiB {:.1}",
            c[0], c[1], c[2]/1e6, c[3], c[4]/1e6, LIVE.load(Relaxed) as f64 / 1048576.);
    }
    if !crate::bufobj::direct_wanted() {
        return;
    }
    #[cfg(feature = "diagnostics")]
    check::line();
    let c: [u64; 4] = std::array::from_fn(|i| COUNTS[i].swap(0, Relaxed));
    let all = c[0] + c[2];
    tracing::info!(
        "buffer objects written in place at their closes (LARP_OBJECT_DIRECT=1) per frame: {:.1} ({:.2} MB); queued \
         instead, an upload pending or a submission in flight saw it {:.1} ({:.2} MB); {:.1} % in place",
        c[0] as f64 / frames,
        c[1] as f64 / 1e6 / frames,
        c[2] as f64 / frames,
        c[3] as f64 / 1e6 / frames,
        if all == 0 { 0.0 } else { 100.0 * c[0] as f64 / all as f64 },
    );
}

#[cfg(test)]
mod tests {
    use super::{Direct, PENDING, WriteEpochGuard};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    #[test]
    fn direct_marks_gate_in_place_writes_across_queued_and_taken_uploads() {
        let mut backing = [0u8; 64];
        let d = Direct::new(backing.as_mut_ptr());
        assert!(crate::heapfeed::direct_may_write(
            d.marks[0].load(Ordering::Relaxed),
            d.marks[1].load(Ordering::Relaxed),
            0,
            0,
        ));
        d.marks[0].store(PENDING, Ordering::Relaxed);
        assert!(!crate::heapfeed::direct_may_write(
            d.marks[0].load(Ordering::Relaxed),
            d.marks[1].load(Ordering::Relaxed),
            100,
            100,
        ));
        d.marks[0].store(5, Ordering::Relaxed);
        assert!(!crate::heapfeed::direct_may_write(
            d.marks[0].load(Ordering::Relaxed),
            d.marks[1].load(Ordering::Relaxed),
            4,
            5,
        ));
        assert!(crate::heapfeed::direct_may_write(
            d.marks[0].load(Ordering::Relaxed),
            d.marks[1].load(Ordering::Relaxed),
            5,
            6,
        ));
    }

    #[test]
    fn write_epoch_guard_holds_submission_cut_until_copy_finishes() {
        let _serial = crate::heapfeed::direct_test_epoch_guard();
        let mut backing = [0u8; 8];
        let direct = Direct::new(backing.as_mut_ptr());
        let guard = WriteEpochGuard::enter(&direct, 0).unwrap();
        let finished = Arc::new(AtomicBool::new(false));
        let finished_bg = Arc::clone(&finished);
        let writer = std::thread::spawn(move || {
            let _guard = guard;
            finished_bg.store(true, Ordering::Release);
        });

        crate::heapfeed::direct_cut_and_wait_for_test(10);
        assert!(finished.load(Ordering::Acquire), "cut proceeded while an object write was still in progress");
        writer.join().unwrap();
    }
}

// BM4 adaptation of krullen12's later taken-buffer experiment, issue #1.
static LIVE: AtomicU64 = AtomicU64::new(0);
static TAKEN: [AtomicU64;5] = [const { AtomicU64::new(0) };5];
pub(super) struct Credit(u64);
impl Drop for Credit {
    fn drop(&mut self) { LIVE.fetch_sub(self.0, Relaxed); }
}
pub(super) fn reserve(size:u64) -> Option<Credit> {
    if size==0 || size>16<<20 { return None; }
    LIVE.fetch_update(Relaxed,Relaxed,|v| v.checked_add(size).filter(|&n| n<=1<<30)).ok()?;
    Some(Credit(size))
}
pub(super) fn taken_write(shadow: &Arc<Shadow>, first: bool) -> bool {
    let Some(d)=shadow.object_direct.as_ref() else {return false};
    if d.credit.is_none() || !shadow.taken || shadow.readback.is_some() {return false}
    let fallback = || {
        TAKEN[3].fetch_add(1,Relaxed);
        TAKEN[4].fetch_add(shadow.len,Relaxed);
        false
    };
    let sends=OWNED_SENDS.lock().unwrap_or_else(|e| e.into_inner());
    let _writer=d.lock.lock().unwrap_or_else(|e| e.into_inner());
    // The owning entry and the writer may both hold a reference. Any
    // additional live list or flight uses the original queued path.
    if !first && Arc::strong_count(shadow)>2 {return fallback()}
    let Some(epoch)=WriteEpochGuard::enter(d,crate::host::finished()) else {return fallback()};
    drop(sends);
    // SAFETY: this exclusively held GPU_UPLOAD mapping spans the whole
    // rounded allocation and is kept alive by shadow until the fence lands.
    let dst=unsafe { std::slice::from_raw_parts_mut(d.map as *mut u8,shadow.len as usize) };
    if !crate::host::read_title(shadow.start as *const u8,dst) {dst.fill(0)}
    drop(epoch);
    TAKEN[usize::from(!first)].fetch_add(1,Relaxed);
    TAKEN[2].fetch_add(shadow.len,Relaxed);
    true
}
#[test]
fn bm4_taken_size_and_credit() {
    let before=LIVE.load(Relaxed);
    assert!(reserve(0).is_none());
    assert!(reserve((16<<20)+1).is_none());
    let piece=reserve(16<<20).unwrap();
    assert_eq!(LIVE.load(Relaxed), before+(16<<20));
    drop(piece);
    assert_eq!(LIVE.load(Relaxed),before);
}
