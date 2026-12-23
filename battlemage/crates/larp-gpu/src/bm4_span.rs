// SPDX-License-Identifier: GPL-3.0-or-later
//! Akito BM4. Gaps that fail the byte budget, protected interval or
//! maximum run test can never become eligible by growing adjacent runs.
//! Reject each such gap once. Keep the exact greedy threshold and address
//! order of the original packer. No new allocation inside the feed lock.

use super::Span;

/// All incoming half-open intervals are inside the same shadow. Equal
/// starts can be in any order because we take the union before padding.
fn union(spans: &mut Vec<Span>) -> usize {
    if spans.is_empty() {
        return 0;
    }
    spans.sort_unstable_by_key(|s| s.0);
    let (mut left, mut right) = spans[0];
    let mut count = 0;
    let mut bytes = 0;
    for i in 1..spans.len() {
        let (a, b) = spans[i];
        if a <= right {
            right = right.max(b);
        } else {
            bytes += right - left;
            spans[count] = (left, right);
            count += 1;
            (left, right) = (a, b);
        }
    }
    spans[count] = (left, right);
    spans.truncate(count + 1);
    bytes + (right - left)
}

pub(super) fn plan(
    spans: &mut Vec<Span>,
    protected: &[Span],
    free: usize,
    limit: usize,
) -> (usize, usize) {
    let distinct = union(spans);
    let budget = free.min(1 << 20).min(distinct / 2);
    if protected.is_empty() || budget == 0 || spans.len() < 2 {
        return (distinct, 0);
    }
    let mut left = budget;
    let mut previous = 0;
    // If the lowest outstanding gap is > the next threshold, skip that
    // entire pass. A merge removes one boundary. It leaves the two exterior
    // boundaries intact and cannot create a new gap or shrink an old one.
    let mut smallest = 1;
    for threshold in [64, 256, 1024, 2048] {
        if threshold > limit || left < smallest {
            break;
        }
        if threshold < smallest {
            continue;
        }
        let mut pos = 0;
        let mut n = 1;
        smallest = usize::MAX;
        for i in 1..spans.len() {
            let (a, b) = spans[i];
            let (lo, hi) = spans[n - 1];
            let gap = a - hi;
            // `left` can only decrease, the protected set is immutable,
            // and the joined span would only increase on a later pass.
            if gap > previous && gap <= left && b - lo <= 256 << 10 {
                if gap > threshold {
                    smallest = smallest.min(gap);
                } else {
                    while pos < protected.len() && protected[pos].1 <= hi {
                        pos += 1;
                    }
                    if pos == protected.len() || protected[pos].0 >= a {
                        spans[n - 1].1 = b;
                        left -= gap;
                        continue;
                    }
                }
            }
            if i != n {
                spans[n] = (a, b);
            }
            n += 1;
        }
        spans.truncate(n);
        previous = threshold;
    }
    (distinct, budget - left)
}
