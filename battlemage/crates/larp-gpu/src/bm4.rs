// SPDX-License-Identifier: GPL-3.0-or-later
//! Opt-in, native B580 only. Pack snapshots at submission, never read
//! write-combined memory or re-read live title memory at submission.
use super::{Made, Piece, Queued, Staging, Want, take};

pub(super) fn enabled() -> bool {
    cfg!(target_os = "windows")
        && crate::host::is_intel()
        && crate::host::host_device_id() == 0xe20b
        && matches!(
            std::env::var("AKITO_BM4_PACK").as_deref(),
            Ok("1" | "adaptive" | "compact" | "hybrid")
        )
}

type Span = (usize, usize);

struct Reservation {
    piece: Piece,
    len: usize,
}

// SAFETY: the mapping belongs to Staging. Only the holder of the feed lock
// uses it. Its waiting count is held until drain transfers it to a submission.
unsafe impl Send for Reservation {}

pub(super) struct Packed {
    shadow: Vec<u8>,
    // Keep the historical union of GPU-owned ranges, in title addresses.
    protected: Vec<Span>,
    base: usize,
    spans: Vec<Span>,
    slots: Vec<Reservation>,
    free: usize,
    limit: usize,
    hybrid: bool,
}

fn compact(spans: &mut Vec<Span>, blocked: &[Span], mut extra: usize) {
    spans.sort_unstable();
    let mut n = 0;
    for i in 0..spans.len() {
        let (a, b) = spans[i];
        if n != 0 {
            let end = spans[n - 1].1;
            let gap = a.saturating_sub(end);
            if gap == 0
                || (gap <= 2048
                    && gap <= extra
                    && !blocked.iter().any(|&(lo, hi)| lo < a && hi > end))
            {
                spans[n - 1].1 = end.max(b);
                extra -= gap;
                continue;
            }
        }
        spans[n] = (a, b);
        n += 1;
    }
    spans.truncate(n);
}

// The VODKA scatter policy avoids transmitting unused bytes. Keep
// snapshot ownership, historical protected ranges, and the hybrid large
// upload path unchanged. Select only for the measured Xe2 transport.
fn pack_budget(hybrid: bool, free: usize, spans: usize, exact: bool) -> usize {
    if hybrid && exact && (128..=16384).contains(&spans) {
        0
    } else {
        free
    }
}

fn scatter_exact() -> bool {
    static ACTIVE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ACTIVE.get_or_init(|| {
        std::env::var("AKITO_BM4_B580_SCATTER").as_deref() == Ok("wide32")
            && std::env::var("AKITO_BM4_SCATTER_GAPS").as_deref() == Ok("exact")
    })
}

// The early, opportunistic path uses the copy queue. Keep only the first
// dense packed chunk available for the normal submission. In-flight checks,
// mandatory submission cuts, the second boundary and the fences are unchanged.
fn dense_first(bytes: u64, spans: usize, staged: usize) -> bool {
    let chunk = super::EARLY_BYTES;
    (chunk..2 * chunk).contains(&bytes)
        && staged == 0
        && (128..=16384).contains(&spans)
        && bytes <= (spans as u64) * 4096
}

impl Packed {
    pub(super) fn hold_first(&self, staged: usize, bytes: u64) -> bool {
        static MODE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if !self.hybrid
            || self.protected.is_empty()
            || !dense_first(bytes, self.spans.len(), staged)
        {
            return false;
        }
        let hold = *MODE.get_or_init(|| {
            std::env::var("AKITO_BM4_B580_SCATTER").as_deref() == Ok("wide32")
                && std::env::var("AKITO_BM4_SCATTER_FIRST").as_deref() == Ok("packed")
        });
        crate::host::bm4_lab::first_chunk(hold, bytes);
        hold
    }

    pub(super) fn new(len: usize) -> Option<Self> {
        if len == 0 || len > 256 << 20 {
            return None;
        }
        let mut shadow = Vec::new();
        shadow.try_reserve_exact(len).ok()?;
        shadow.resize(len, 0);
        tracing::info!(
            scatter_exact = scatter_exact(),
            "BM4 pack: enabled, CPU mirror {} bytes, protected GPU ranges",
            len
        );
        Some(Self {
            shadow,
            protected: Vec::new(),
            base: 0,
            spans: Vec::new(),
            slots: Vec::new(),
            free: 0,
            hybrid: std::env::var("AKITO_BM4_PACK").as_deref() == Ok("hybrid"),
            limit: match std::env::var("AKITO_BM4_PACK").as_deref() {
                Ok("adaptive" | "hybrid") => 2048,
                Ok("compact") => 256,
                _ => 0,
            },
        })
    }

    pub(super) fn protect(&mut self, spans: &[Span]) {
        self.protected.extend_from_slice(spans);
        compact(&mut self.protected, &[], 0);
    }

    pub(super) fn snapshot(&mut self, base: usize, from: usize, to: usize, dst: *mut u8) {
        self.base = base;
        let bytes = &mut self.shadow[from - base..to - base];
        take(from, bytes.as_mut_ptr(), bytes.len());
        // SAFETY: dst is a separate dedicated upload cut of exactly this size.
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), dst, bytes.len()) };
    }

    pub(super) fn add(
        &mut self,
        staging: &mut Staging,
        made: &mut Option<Made>,
        base: usize,
        from: usize,
        to: usize,
    ) -> Result<(), Want> {
        let len = to - from;
        // Reserve before observing the title. The usual retry path creates
        // memory with the lock released. Never allocate on the host at drain.
        if self.free < len {
            let size = len.max(if self.slots.is_empty() {
                128 << 10
            } else {
                1 << 20
            });
            let piece = staging.cut_from(size as u64, made)?;
            debug_assert!(piece.arena.is_some());
            self.slots.push(Reservation { piece, len: size });
            self.free += size;
        }
        self.base = base;
        self.free -= len;
        let bytes = &mut self.shadow[from - base..to - base];
        take(from, bytes.as_mut_ptr(), len);
        self.spans.push((from, to));
        Ok(())
    }

    pub(super) fn drain(&mut self, staging: &mut Staging, out: &mut Vec<Queued>, number: u64) {
        self.drain_into(staging,out,number,None);
    }
    pub(super) fn drain_into(&mut self, staging: &mut Staging, out: &mut Vec<Queued>, number: u64,
        shared: Option<&mut super::CutRefs>) {
        if self.spans.is_empty() {
            return;
        }
        // No padding across a range that the card may have ever written.
        // Never introduce a gap until the frame heaps have been reported.
        let extra = if self.protected.is_empty() {
            0
        } else {
            pack_budget(self.hybrid, self.free, self.spans.len(), scatter_exact())
        };
        let started = std::time::Instant::now();
        let before = self.spans.len();
        let existing = out.len();
        let (data, padding) = if self.limit != 0 {
            if use_span_planner(self.hybrid) {
                let before = self.spans.len();
                let bytes = bm4_span::plan(&mut self.spans, &self.protected, extra, self.limit);
                if before >= 128 {
                    static OBSERVED: std::sync::Once = std::sync::Once::new();
                    OBSERVED.call_once(|| tracing::info!(
                        before, after = self.spans.len(), "BM4 CPU span planner active"
                    ));
                }
                bytes
            } else {
                adapt(&mut self.spans, &self.protected, extra, self.limit)
            }
        } else {
            compact(&mut self.spans, &self.protected, extra);
            (self.spans.iter().map(|&(a, b)| b - a).sum(), 0)
        };
        let mut shared=shared.filter(|_| self.hybrid
            && self.slots.iter().all(|r|r.piece.arena.is_some()));
        if let Some(ref mut cuts)=shared {
            if !cuts.reserve(self.spans.len(),self.slots.len()){shared=None;}
        }
        let mut slot = 0;
        let mut used = 0;
        for (mut from, end) in self.spans.drain(..) {
            while from < end {
                let r = &self.slots[slot];
                let count = (end - from).min(r.len - used);
                let at = from - self.base;
                let bytes = &self.shadow[at..at + count];
                // SAFETY: [used, used+count) lies within this reserved mapped
                // piece. It cannot be recycled until the submission completes.
                unsafe {
                    std::ptr::copy_nonoverlapping(bytes.as_ptr(), r.piece.data.add(used), count)
                };
                if let Some(ref mut cuts)=shared {
                    cuts.push(slot, &r.piece.buffer, r.piece.offset + used as u64, at as u64, count as u64);
                } else {
                out.push(Queued {
                    buffer: r.piece.buffer.clone(),
                    arena: r.piece.arena,
                    offset: r.piece.offset + used as u64,
                    at: at as u64,
                    len: count as u64,
                    pieces: 0,
                });
                }
                from += count;
                used += count;
                if used == r.len {
                    used = 0;
                    slot += 1;
                }
            }
        }
        // Multiple commands can borrow one cut. Account for every cut exactly
        // once, including unused capacity, under the original submission fence.
        for r in self.slots.drain(..) {
            staging.taken(r.piece.arena, number);
        }
        self.free = 0;
        crate::host::bm4_lab::copies(
            before,
            out.len() - existing + shared.as_deref().map_or(0,|x|x.len()),
            data,
            padding,
            started.elapsed().as_nanos() as u64,
        );
    }
}

// The CPU mirror can be stale in a streamed interval. Prohibit every
// future bridge over those bytes, including bridges across frame boundaries.
// The input is the sorted disjoint union maintained by protect().
fn forbid_padding(ranges: &mut Vec<Span>, mut lo: usize, mut hi: usize) {
    let left = ranges.partition_point(|&(_, end)| end < lo);
    let mut right = left;
    while right < ranges.len() && ranges[right].0 <= hi {
        lo = lo.min(ranges[right].0);
        hi = hi.max(ranges[right].1);
        right += 1;
    }
    if left == right {
        ranges.insert(left, (lo, hi));
    } else {
        ranges[left] = (lo, hi);
        ranges.drain(left + 1..right);
    }
}

// Staging an independent large write before the batch is legal only when it
// cannot cross an earlier deferred write. Later packed writes still run last.
fn independent(pending: &[Span], from: usize, to: usize) -> bool {
    from < to && !pending.iter().any(|&(a, b)| a < to && from < b)
}
impl Packed {
    pub(super) fn streamable(&self, from: usize, to: usize) -> bool {
        self.hybrid
            && (16 << 10..=4 << 20).contains(&(to - from))
            && !self.protected.is_empty()
            && independent(&self.spans, from, to)
    }
    pub(super) fn streamed(&mut self, from: usize, to: usize) {
        forbid_padding(&mut self.protected, from, to);
        crate::host::bm4_lab::streamed(to - from);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bm4_protected_history_and_hard_limit() {
        let mut spans = vec![(18, 25), (29, 33), (0, 4), (9, 11), (17, 20), (4, 8)];
        compact(&mut spans, &[(11, 17)], 4);
        assert_eq!(spans, [(0, 11), (17, 25), (29, 33)]);
        let mut spans = vec![(1, 3), (2052, 2064)];
        compact(&mut spans, &[], 9000);
        assert_eq!(spans.len(), 2);
    }
    #[test]
    fn bm4_repeated_writes_respect_gpu_bytes() {
        let mut seed = 17_u32;
        let mut next = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 8) as usize
        };
        let mut cpu = [0u8; 8192];
        let mut expected = cpu;
        let mut actual = cpu;
        for frame in 1..=100u8 {
            let protected = [(123, 291), (5000, 5020)];
            for (a, b) in protected {
                expected[a..b].fill(frame);
                actual[a..b].fill(frame);
            }
            let mut announced = 0;
            let mut spans = Vec::new();
            for _ in 0..230 {
                let a = next() % 8000;
                let b = a + (next() % 191) + 1;
                for (x, y) in super::super::outside(a, b, &protected) {
                    let val = next() as u8;
                    cpu[x..y].fill(val);
                    expected[x..y].fill(val);
                    announced += y - x;
                    spans.push((x, y));
                }
            }
            let extra = next() % 1000;
            compact(&mut spans, &protected, extra);
            assert!(spans.iter().map(|&(a, b)| b - a).sum::<usize>() <= announced + extra);
            for (a, b) in spans {
                assert!(!protected.iter().any(|&(x, y)| x < b && y > a));
                actual[a..b].copy_from_slice(&cpu[a..b]);
            }
            assert_eq!(actual, expected);
        }
    }
}

// Select the cheapest gaps first, independent of address order. B580 DMA
// benefits from larger runs, but the 10700K also pays for every padding byte
// copied out of the cache. A dense flush may use at most 1 MiB of slack.
// No stitching across any known GPU-written range, including older flips.
fn adapt(spans: &mut Vec<Span>, protected: &[Span], free: usize, limit: usize) -> (usize, usize) {
    compact(spans, &[], 0);
    let distinct: usize = spans.iter().map(|(a, b)| b - a).sum();
    if protected.is_empty() || free == 0 || spans.len() < 2 {
        return (distinct, 0);
    }
    let budget = free.min(1 << 20).min(distinct / 2);
    let mut left = budget;
    for max_gap in [64, 256, 1024, 2048] {
        if max_gap > limit || left == 0 {
            break;
        }
        let mut n = 1;
        let mut pos = 0;
        for i in 1..spans.len() {
            let (a, b) = spans[i];
            let (lo, hi) = spans[n - 1];
            let gap = a - hi;
            if gap <= max_gap && gap <= left && b - lo <= 256 << 10 {
                while pos < protected.len() && protected[pos].1 <= hi {
                    pos += 1;
                }
                if pos == protected.len() || protected[pos].0 >= a {
                    spans[n - 1].1 = b;
                    left -= gap;
                    continue;
                }
            }
            spans[n] = (a, b);
            n += 1;
        }
        spans.truncate(n);
    }
    (distinct, budget - left)
}

#[cfg(test)]
mod adaptive_tests {
    use super::*;
    #[test]
    fn bm4_first_chunk_requires_dense_spans_and_preserves_the_next_send() {
        let n = super::super::EARLY_BYTES;
        assert!(!dense_first(n - 1, 1024, 0));
        assert!(dense_first(n, 128, 0));
        assert!(!dense_first(n + 1, 128, 0));
        assert!(!dense_first(n, 127, 0));
        assert!(!dense_first(n, 128, 1));
        assert!(dense_first(2 * n - 1, 256, 0));
        assert!(!dense_first(2 * n, 16384, 0));
        assert!(!dense_first(n, 16385, 0));
        assert!(!dense_first(u64::MAX, usize::MAX, 0));
        let mut pending = false;
        let mut opportunities = 0;
        for i in 1..=2048u64 {
            let bytes = 1024 * i;
            pending |= super::super::crossed_chunk(bytes - 1024, 1024);
            if std::mem::take(&mut pending) && !dense_first(bytes, i as usize, 0) {
                opportunities += 1;
            }
        }
        assert_eq!(opportunities, 3);
    }

    #[test]
    fn bm4_scatter_exact_does_not_write_padding_or_reopen_protected_bytes() {
        for (hybrid, n, active, want) in [
            (false, 128, true, 4096),
            (true, 128, false, 4096),
            (true, 127, true, 4096),
            (true, 128, true, 0),
            (true, 16384, true, 0),
            (true, 16385, true, 4096),
        ] {
            assert_eq!(pack_budget(hybrid, 4096, n, active), want);
        }
        let mut spans: Vec<_> = (0..512).rev().map(|i| (32 * i, 32 * i + 16)).collect();
        spans.extend([(64, 80), (68, 72)]);
        let free = pack_budget(true, 1 << 20, spans.len(), true);
        let (total, extra) = adapt(&mut spans, &[(16, 32), (80, 96)], free, 2048);
        assert_eq!((total, extra, spans.len()), (8192, 0, 512));
        for (i, &(start, end)) in spans.iter().enumerate() {
            assert_eq!((start, end), (i * 32, i * 32 + 16));
        }
    }

    #[test]
    fn bm4_adaptive_prefers_shortest_and_respects_history() {
        let mut s = vec![
            (0, 1024),
            (1536, 2600),
            (2616, 3000),
            (3500, 3900),
            (3904, 4080),
        ];
        let (n, pad) = adapt(&mut s, &[(3000, 3500)], 520, 2048);
        assert_eq!(pad, 20);
        assert_eq!(n, 3048);
        assert_eq!(s, [(0, 1024), (1536, 3000), (3500, 4080)]);
        let mut s = vec![(0, 32), (34, 64)];
        assert_eq!(adapt(&mut s, &[], 128, 2048), (62, 0));
        assert_eq!(s.len(), 2);
    }
    #[test]
    fn bm4_adaptive_stays_in_reserved_upload_memory() {
        let mut state = 0x74abe735u32;
        let mut next = || {
            state = state.wrapping_mul(747796405).wrapping_add(2891336453);
            (state >> 9) as usize
        };
        let mut mirror = [0u8; 8192];
        let mut result = mirror;
        let mut reference = mirror;
        let mut historical = Vec::new();
        for k in 1..=160u8 {
            let a = next() % 8000;
            let blocked = [(a, a + 64)];
            historical.extend(blocked);
            compact(&mut historical, &[], 0);
            reference[a..a + 64].fill(k);
            result[a..a + 64].fill(k);
            let mut s = Vec::new();
            let mut pending = 0;
            for _ in 0..96 {
                let at = next() % 8000;
                for (x, y) in super::super::outside(at, at + next() % 171 + 1, &blocked) {
                    let byte = next() as u8;
                    mirror[x..y].fill(byte);
                    reference[x..y].fill(byte);
                    pending += y - x;
                    s.push((x, y));
                }
            }
            let free = next() % 4096;
            let (n, pad) = adapt(&mut s, &historical, free, 2048);
            assert!(n <= pending && pad <= free.min(1 << 20) && pad <= n / 2);
            assert_eq!(n + pad, s.iter().map(|&(x, y)| y - x).sum::<usize>());
            for (x, y) in s {
                result[x..y].copy_from_slice(&mirror[x..y]);
            }
            assert_eq!(result, reference);
        }
    }
    #[test]
    fn bm4_adaptive_span_and_batch_budget() {
        let mut s = vec![(0, 250000), (250032, 280000)];
        assert_eq!(adapt(&mut s, &[(300000, 300001)], 100, 2048), (279968, 0));
        let mut s: Vec<_> = (0..1300).map(|i| (8192 * i, 8192 * i + 6144)).collect();
        let (_, pad) = adapt(&mut s, &[(20000000, 20000001)], 8 << 20, 2048);
        assert!(pad > 0 && pad <= 1 << 20);
    }
}

#[cfg(test)]
mod hybrid_tests {
    use super::*;
    #[test]
    fn bm4_stream_forbids_stale_gaps_and_retains_neighbors() {
        let mut protected = vec![(10, 20), (40, 60), (85, 90)];
        forbid_padding(&mut protected, 20, 40);
        assert_eq!(protected, [(10, 60), (85, 90)]);
        forbid_padding(&mut protected, 15, 41);
        forbid_padding(&mut protected, 66, 70);
        forbid_padding(&mut protected, 1, 4);
        assert_eq!(protected, [(1, 4), (10, 60), (66, 70), (85, 90)]);
        let mut spans = vec![(60, 66), (70, 75), (77, 82), (83, 85)];
        adapt(&mut spans, &protected, 4096, 2048);
        assert_eq!(spans, [(60, 66), (70, 85)]);
        assert!(independent(&spans, 66, 70));
        assert!(!independent(&spans, 69, 71));
        assert!(!independent(&spans, 60, 86));
        assert!(!independent(&spans, 61, 62));
    }

    #[test]
    fn bm4_stream_batches_match_serial_order_over_frames() {
        let mut seed = 0xabcd53u32;
        let mut next = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            seed as usize
        };
        const N: usize = 8192;
        let mut reference = vec![0u8; N];
        let mut shadow = reference.clone();
        let mut gpu = reference.clone();
        let mut blocked = vec![(1, 5)];
        let mut fast = 0;
        let mut fallback = 0;
        for f in 1..100 {
            // A GPU write is never a legal source of gap padding.
            let pos = next() % (N - 37);
            forbid_padding(&mut blocked, pos, pos + 37);
            reference[pos..pos + 37].fill(244);
            gpu[pos..pos + 37].fill(244);
            let mut pending = Vec::new();
            for i in 0..48 {
                let from = next() % (N - 361);
                let end = from + ((next() >> 5) % 360) + 1;
                let v = (f + i) as u8;
                reference[from..end].fill(v);
                if end - from >= 192 && independent(&pending, from, end) {
                    fast += 1;
                    forbid_padding(&mut blocked, from, end);
                    gpu[from..end].fill(v);
                } else {
                    if end - from >= 192 {
                        fallback += 1;
                    }
                    pending.push((from, end));
                    shadow[from..end].fill(v);
                }
            }
            let _ = adapt(&mut pending, &blocked, 1 << 20, 2048);
            for (a, b) in pending {
                gpu[a..b].copy_from_slice(&shadow[a..b]);
            }
            assert_eq!(gpu, reference);
        }
        assert!(fast > 0 && fallback > 0);
    }
}

#[path = "bm4_span.rs"]
mod bm4_span;

fn use_span_planner(hybrid: bool) -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    hybrid && *ON.get_or_init(|| std::env::var("AKITO_BM4_SPAN").as_deref() == Ok("ordered"))
}

#[cfg(test)]
mod span_checks {
    use super::*;
    include!("bm4_span_test.rs");
}
