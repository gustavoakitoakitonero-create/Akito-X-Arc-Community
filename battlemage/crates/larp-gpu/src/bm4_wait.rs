// SPDX-License-Identifier: GPL-3.0-or-later
//! DX12 descriptor contention on the Akito BM4 branch.
//! Adapted from VODKA v0.9.0-rc.3 descriptor.rs and LARP More Better.
//! Keep the BM2 reader and the individual counter map on the default path.
use std::sync::{
    OnceLock,
    atomic::{AtomicU64, Ordering},
};

pub(super) const PENDING: u64 = (1 << 16) - 1;
const SLEEPERS: u64 = PENDING + 1;
pub(super) const VERSION: u64 = SLEEPERS * 2;
const LIMIT: u32 = 128;
const FIRST: u32 = 64;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Policy {
    Legacy,
    Wake,
    Yield4,
}

fn choose(value: Option<&str>) -> Policy {
    match value {
        Some("wake") => Policy::Wake,
        Some("yield4") => Policy::Yield4,
        _ => Policy::Legacy,
    }
}

pub(crate) fn policy() -> Policy {
    static POLICY: OnceLock<Policy> = OnceLock::new();
    *POLICY.get_or_init(|| choose(std::env::var("AKITO_BM4_DESC_WAIT").ok().as_deref()))
}

// The writer count keeps all 16 bits. The counter now has 47 high bits
// for complete writes. The flag never participates in deciding "writable".
#[inline]
pub(super) fn publish(word: &AtomicU64) {
    let prior = word.fetch_add(VERSION - 1, Ordering::Release);
    if prior & (PENDING | SLEEPERS) == (SLEEPERS | 1) {
        wake(word);
    }
}

#[cold]
fn wake(word: &AtomicU64) {
    // A new write after the release is fine. All woken readers will validate
    // again, or re-arm against the new generation if that write is pending.
    word.fetch_and(!SLEEPERS, Ordering::Release);
    crate::fence::wake_address(word.as_ptr().cast());
}

fn arm(word: &AtomicU64, seen: u64) -> Option<u64> {
    if seen & PENDING == 0 {
        return None;
    }
    let expected = seen | SLEEPERS;
    if expected == seen
        || word
            .compare_exchange(seen, expected, Ordering::Relaxed, Ordering::Relaxed)
            .is_ok()
    {
        Some(expected)
    } else {
        None
    }
}

#[cold]
fn until_changed(word: &AtomicU64, seen: u64) {
    let Some(expected) = arm(word, seen) else {
        return;
    };
    let tick = std::time::Instant::now();
    // SAFETY: the counter and local comparison word stay aligned and live
    // throughout this synchronous wait. Treat a wake as a retry, never data.
    let signalled = unsafe {
        crate::fence::wait_on_address(
            word.as_ptr().cast(),
            std::ptr::from_ref(&expected).cast(),
            8,
            1,
        )
    };
    crate::host::bm4_lab::waited(tick.elapsed().as_micros() as u64, signalled);
}

#[inline]
fn should_yield(mode: Policy, turn: u32) -> bool {
    mode == Policy::Yield4 && (FIRST..LIMIT).contains(&turn) && turn.is_multiple_of(16)
}

// Invoked on a failed read only. No environment lookup on a clean descriptor.
// If the generation just changed and the writers are gone, reread immediately.
#[inline]
pub(super) fn backoff(mode: Policy, word: &AtomicU64, seen: u64, spins: &mut u32) {
    debug_assert_ne!(mode, Policy::Legacy);
    if *spins >= LIMIT {
        if seen & PENDING != 0 {
            until_changed(word, seen);
        }
        *spins = 0;
    }
    *spins += 1;
    if should_yield(mode, *spins) {
        std::thread::yield_now();
    } else {
        std::hint::spin_loop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Barrier, atomic::fence};
    #[test]
    fn bm4_wait_opt_in_and_bounds() {
        for bad in [
            None,
            Some(""),
            Some("four"),
            Some("eight"),
            Some("8192"),
            Some("0"),
        ] {
            assert_eq!(choose(bad), Policy::Legacy);
        }
        assert_eq!(choose(Some("wake")), Policy::Wake);
        assert_eq!(choose(Some("yield4")), Policy::Yield4);
        for mode in [Policy::Legacy, Policy::Wake, Policy::Yield4] {
            let calls: Vec<_> = (0..=4096).filter(|&i| should_yield(mode, i)).collect();
            if mode == Policy::Yield4 {
                assert_eq!(calls, [64, 80, 96, 112]);
            } else {
                assert!(calls.is_empty());
            }
        }
    }

    #[test]
    fn bm4_wait_exact_version_and_last_writer() {
        let word = AtomicU64::new(2);
        let stale = word.load(Ordering::Acquire);
        publish(&word);
        assert_eq!(arm(&word, stale), None);
        assert_eq!(arm(&word, VERSION + 1), Some(VERSION + 1 + SLEEPERS));
        word.fetch_add(1, Ordering::Relaxed);
        publish(&word);
        assert_eq!(word.load(Ordering::Acquire), VERSION * 2 + 1 + SLEEPERS);
        publish(&word);
        assert_eq!(word.load(Ordering::Acquire), VERSION * 3);
        assert_eq!(arm(&word, VERSION * 3), None);
        word.store(u64::MAX - VERSION + 2, Ordering::Relaxed);
        publish(&word);
        assert_eq!(word.load(Ordering::Acquire), 0);
    }

    #[test]
    fn bm4_wait_competing_readers_resume_after_publish() {
        for mode in [Policy::Wake, Policy::Yield4] {
            let word = AtomicU64::new(1);
            let start = Barrier::new(9);
            let pair = [AtomicU64::new(0), AtomicU64::new(0)];
            std::thread::scope(|scope| {
                for _ in 0..8 {
                    scope.spawn(|| {
                        let mut turns = 0;
                        start.wait();
                        for _ in 0..8192 {
                            let before = word.load(Ordering::Acquire);
                            if before & PENDING == 0 {
                                let a = pair[0].load(Ordering::Relaxed);
                                let b = pair[1].load(Ordering::Relaxed);
                                fence(Ordering::Acquire);
                                if before == word.load(Ordering::Relaxed) {
                                    assert_eq!((a, b), (19, 23));
                                    return;
                                }
                            }
                            backoff(mode, &word, before, &mut turns);
                        }
                        panic!("stale reader");
                    });
                }
                pair[0].store(19, Ordering::Relaxed);
                start.wait();
                let t = std::time::Instant::now();
                while word.load(Ordering::Acquire) & SLEEPERS == 0 && t.elapsed().as_secs() < 2 {
                    std::thread::yield_now();
                }
                let waiting = word.load(Ordering::Acquire);
                pair[1].store(23, Ordering::Relaxed);
                publish(&word);
                assert_eq!(waiting, SLEEPERS | 1);
            });
            assert_eq!(word.load(Ordering::Acquire), VERSION);
        }
    }
}
