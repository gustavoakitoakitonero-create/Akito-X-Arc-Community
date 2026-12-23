// SPDX-License-Identifier: GPL-3.0-or-later
//! Allocation-free common cases for title occlusion queries.
//! Retain the original host segments, result type, landing order and unknown answers.
use super::Answers;
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    Base,
    Census,
    Stream,
}

fn parse(s: Option<&str>) -> Mode {
    match s {
        Some("census") => Mode::Census,
        Some("stream") => Mode::Stream,
        _ => Mode::Base,
    }
}

pub(crate) fn mode() -> Mode {
    static MODE: OnceLock<Mode> = OnceLock::new();
    *MODE.get_or_init(|| parse(std::env::var("AKITO_BM4_OCCLUSION").ok().as_deref()))
}

/// Hold the first slot in the query. Drain empties the slot and keeps the
/// capacity for later segments when a title list is cut. Slot zero is valid.
pub(crate) struct Slots {
    head: Option<u32>,
    rest: Vec<u32>,
    streamed: bool,
}
impl Slots {
    pub(super) fn new(streamed: bool) -> Self {
        Self {
            head: None,
            rest: Vec::new(),
            streamed,
        }
    }
    pub(super) fn push(&mut self, slot: u32) {
        if self.streamed && self.head.is_none() {
            debug_assert!(self.rest.is_empty());
            self.head = Some(slot);
        } else {
            self.rest.push(slot);
        }
    }
    pub(super) fn drain(&mut self) -> impl Iterator<Item = u32> + '_ {
        self.head.take().into_iter().chain(self.rest.drain(..))
    }
}

/// An independent Arc keeps the storage live for the full iteration, even
/// for a no-host resolve. The list retains its own reference as before.
pub(crate) enum Addresses {
    Table(std::vec::IntoIter<usize>),
    Range(Arc<Answers>, Range<u32>),
}
impl Addresses {
    pub(super) fn new(owner: &Arc<Answers>, r: Range<u32>, streamed: bool) -> Self {
        if streamed {
            Self::Range(Arc::clone(owner), r)
        } else {
            Self::Table(r.map(|i| owner.answer(i)).collect::<Vec<_>>().into_iter())
        }
    }
}
impl Iterator for Addresses {
    type Item = usize;
    fn next(&mut self) -> Option<usize> {
        match self {
            Self::Table(i) => i.next(),
            Self::Range(owner, r) => r.next().map(|i| owner.answer(i)),
        }
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        match self {
            Self::Table(i) => i.size_hint(),
            Self::Range(_, r) => r.size_hint(),
        }
    }
}
impl ExactSizeIterator for Addresses {}

// All counters are observational. They never participate in query lifetime,
// resource barriers or the test for visibility. Collect cumulative values
// so the reader can use deltas strictly inside the measurement window.
static METERS: [AtomicU64; 9] = [const { AtomicU64::new(0) }; 9];
pub(super) fn resolve(kind: u32, n: u32) {
    if mode() != Mode::Base {
        match kind {
            super::OCCLUSION => {
                METERS[0].fetch_add(1, Ordering::Relaxed);
                METERS[1].fetch_add(n as u64, Ordering::Relaxed);
            }
            super::BINARY_OCCLUSION => {
                METERS[2].fetch_add(n as u64, Ordering::Relaxed);
            }
            _ => {}
        }
    }
}
pub(super) fn finish(segments: u32, fallback: bool) {
    if mode() != Mode::Base {
        METERS[if fallback {
            3
        } else if segments == 1 {
            4
        } else {
            5
        }]
        .fetch_add(1, Ordering::Relaxed);
    }
}
pub(super) fn landed(value: u64) {
    if mode() != Mode::Base {
        // OLD is a conservative sentinel, but a genuine sample count could
        // have the same value. Do not infer an object count from this band.
        METERS[if value == 0 {
            6
        } else if value == super::OLD {
            7
        } else {
            8
        }]
        .fetch_add(1, Ordering::Relaxed);
    }
}
pub(crate) fn report() {
    let selected = mode();
    if selected == Mode::Base {
        return;
    }
    let [
        requests,
        counts,
        binary,
        fallback,
        single,
        other,
        zero,
        old,
        positive,
    ] = std::array::from_fn(|j| METERS[j].load(Ordering::Relaxed));
    tracing::info!(
        "BM4 occlusion mode={selected:?} requests={requests} counts={counts} binary={binary} fallback={fallback} single={single} other={other} zero={zero} old={old} positive={positive}"
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn choice_is_explicit() {
        for v in [None, Some(""), Some("1"), Some("off"), Some("Stream")] {
            assert_eq!(parse(v), Mode::Base)
        }
        assert_eq!(parse(Some("stream")), Mode::Stream);
        assert_eq!(parse(Some("census")), Mode::Census);
    }
    #[test]
    fn cuts_and_slot_reuse() {
        for enabled in [true, false] {
            let mut s = Slots::new(enabled);
            for n in [0, 1, 0, 1, 2, 4, 5, 8, 256, 2048, 3, 0, 1] {
                let ids: Vec<u32> = (0..n).map(|j: u32| j.wrapping_mul(65535)).collect();
                for &id in &ids {
                    s.push(id);
                }
                assert_eq!(s.drain().collect::<Vec<_>>(), ids);
                assert_eq!(s.drain().count(), 0);
            }
            s.push(u32::MAX);
            s.push(0);
            assert_eq!(s.drain().collect::<Vec<_>>(), [u32::MAX, 0]);
        }
    }
    #[test]
    fn one_slot_never_allocates() {
        let mut s = Slots::new(true);
        for n in 0..10000 {
            s.push(n);
            assert_eq!(s.rest.capacity(), 0);
            assert!(s.drain().eq([n]));
        }
    }
    fn owner() -> Arc<Answers> {
        Arc::new(Answers {
            words: (0..257)
                .map(|i| [AtomicU64::new(i), AtomicU64::new(0)])
                .collect(),
        })
    }
    #[test]
    fn clipped_ranges_match_the_original_addresses() {
        let owner = owner();
        for a in [0u32, 1, 30, 129, 255, 256, 257, 258, u32::MAX] {
            for n in [0, 1, 2, 8, 32, 256, 1024, u32::MAX] {
                let r = a..a.saturating_add(n).min(257);
                let mut left = Addresses::new(&owner, r.clone(), false);
                let mut right = Addresses::new(&owner, r, true);
                loop {
                    assert_eq!(left.len(), right.len());
                    let x = left.next();
                    assert_eq!(x, right.next());
                    if x.is_none() {
                        break;
                    }
                }
            }
        }
    }
    #[test]
    fn resolve_holds_its_answers() {
        let a = owner();
        let weak = Arc::downgrade(&a);
        let address = a.answer(128);
        let mut r = Addresses::new(&a, 128..129, true);
        drop(a);
        assert_eq!(weak.strong_count(), 1);
        assert_eq!(r.next(), Some(address));
        drop(r);
        assert!(weak.upgrade().is_none());
    }
}
