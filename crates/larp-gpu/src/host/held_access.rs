// SPDX-License-Identifier: GPL-3.0-or-later
// Akito X Arc. Cross-queue dependency model adapted from mihalij, LarpCity #6545
// (e01e2162c4b753fecc9c948b24e70324eef49811). Local compact list journal.
use super::{Reuse, Touch};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum HeldAccess {
    Read,
    Write,
}

struct Span {
    copy: usize,
    kind: HeldAccess,
    start: usize,
    end: usize,
}

#[derive(Default)]
pub(super) struct HeldRanges(Vec<Span>);

impl HeldRanges {
    pub(super) fn record(&mut self, copy: usize, kind: HeldAccess, from: u64, len: u64) {
        if len == 0 {
            return;
        }
        // Invalid wrapping extents must not turn into a missing dependency.
        let (start, end) = match from.checked_add(len) {
            Some(end) => (from as usize, end as usize),
            None => (0, usize::MAX),
        };
        if let Some(last) = self.0.last_mut()
            && last.copy == copy
            && last.kind == kind
            && start <= last.end
            && last.start <= end
        {
            last.start = last.start.min(start);
            last.end = last.end.max(end);
            return;
        }
        self.0.push(Span { copy, kind, start, end });
    }

    // Passive QA read. A matching allocation alone is insufficient. Never
    // use a conservative overflow sentinel as evidence of a real binding.
    pub(super) fn covers_read(&self, copy: usize, from: u64, len: u64) -> bool {
        let Some(end) = from.checked_add(len) else { return false };
        len != 0 && self.0.iter().rev().any(|s| {
            s.kind == HeldAccess::Read && s.copy == copy
                && !(s.start == 0 && s.end == usize::MAX)
                && s.start as u64 <= from && end <= s.end as u64
        })
    }

    pub(super) fn append_to(&self, touch: &mut Touch) {
        // Touch::of joins these with non-held accesses from all lists before meet().
        for span in &self.0 {
            let map = match span.kind {
                HeldAccess::Read => &mut touch.reads,
                HeldAccess::Write => &mut touch.writes,
            };
            map.entry(span.copy).or_default().push((span.start, span.end));
        }
    }

    pub(super) fn clear(&mut self) {
        self.0.reuse();
    }
}

// Regression tests target the submission decision, including reads on either queue.
#[cfg(test)]
mod tests {
    use super::{HeldAccess::*, *};
    use crate::host::{Deferred, across, meet};
    use crate::queues::GRAPHICS;

    fn snapshot(j: &HeldRanges) -> Touch {
        let mut t = Touch::default();
        j.append_to(&mut t);
        for v in t.reads.values_mut().chain(t.writes.values_mut()) {
            *v = crate::shadow::joined(std::mem::take(v));
        }
        t
    }

    #[test]
    fn vk04_packed_read_must_be_covered_by_a_live_range() {
        let mut ranges = HeldRanges::default();
        ranges.record(7, Write, 0, 4096);
        ranges.record(8, Read, 0, 4096);
        ranges.record(7, Read, 32, 64);
        ranges.record(7, Read, 96, 32);
        ranges.record(9, Read, u64::MAX - 3, 16);
        assert!(ranges.covers_read(7, 32, 96));
        assert!(ranges.covers_read(7, 124, 4));
        for (copy, start, len) in [(7,31,4),(7,125,4),(7,33,0),(9,0,4),(8,u64::MAX,4)] {
            assert!(!ranges.covers_read(copy,start,len));
        }
        ranges.clear();
        assert!(!ranges.covers_read(7, 32, 96));
    }

    #[test]
    fn accesses_use_exact_intersections_in_both_directions() {
        for (lhs, rhs, conflict) in [(Read, Read, false), (Read, Write, true), (Write, Read, true), (Write, Write, true)] {
            for key in [1, 2] {
                for start in 0..55 {
                    for len in [0, 1, 7, 33] {
                        let mut a = HeldRanges::default();
                        for (lo, n) in [(40, 4), (11, 3), (8, 12), (12, 1), (20, 2), (9, 0)] {
                            a.record(1, lhs, lo, n);
                        }
                        let mut b = HeldRanges::default();
                        b.record(key, rhs, start, len);
                        let (a, b) = (snapshot(&a), snapshot(&b));
                        let expected = conflict && key == 1 && (start..start + len)
                            .any(|p| (8..22).contains(&p) || (40..44).contains(&p));
                        assert_eq!(meet(&a, &b).order, expected);
                        assert_eq!(meet(&b, &a).order, expected);
                    }
                }
            }
        }
    }

    #[test]
    fn replay_and_reset_preserve_latest_conflicting_fence_only() {
        let mut d = Deferred::default();
        d.held_ranges.record(1, Read, 0, 32);
        d.held_ranges.record(1, Write, 8, 8);
        let before = snapshot(&d.held_ranges);
        let replay = snapshot(&d.held_ranges);
        d.clear();
        let empty = snapshot(&d.held_ranges);
        let mut other = HeldRanges::default();
        other.record(1, Read, 15, 1);
        let t = snapshot(&other);
        let flights = [(2, Some(&before)), (4, Some(&replay)), (5, Some(&empty))];
        assert_eq!(across(GRAPHICS, &t, &flights, 0, 0).0, 4);
        assert!(!meet(&empty, &t).order);
        other.record(9, Write, u64::MAX - 2, 4);
        assert_eq!(snapshot(&other).writes[&9], [(0, usize::MAX)]);
    }
}
