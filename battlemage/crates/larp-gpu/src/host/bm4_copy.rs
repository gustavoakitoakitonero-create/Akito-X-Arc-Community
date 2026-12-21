// SPDX-License-Identifier: GPL-3.0-or-later
//! Akito DX12. Adapted from VODKA 0.9.0-rc.3 host/copy_stream.rs
//! (b0c053da7b81), with alias checks and protection for existing joins.
//! Only affects the CPU planner. No changes to any barriers or fence values.
use super::Info;
use std::sync::{
    OnceLock,
    atomic::{AtomicU64, Ordering::Relaxed},
};

const DESTINATIONS: usize = 8;
const MIN_BATCH: usize = 16;
static COUNT: [AtomicU64; 7] = [const { AtomicU64::new(0) }; 7];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Decision {
    Direct,
    Invalid,
    Order,
    Many,
    Join,
    Alias,
}
#[derive(Clone, Copy, Default)]
struct End {
    dst: usize,
    finish: u64,
    source: usize,
    past: u64,
    class: usize,
    next: usize,
}

fn enabled() -> bool {
    static FLAG: OnceLock<bool> = OnceLock::new();
    *FLAG.get_or_init(|| std::env::var("AKITO_BM4_COPY_ORDER").as_deref() == Ok("interleaved"))
}

#[inline]
pub(super) fn accepted(n: usize, info: &impl Fn(usize) -> Info) -> bool {
    if n < MIN_BATCH || !enabled() {
        return false;
    }
    let kind = inspect(n, info);
    COUNT[kind as usize].fetch_add(1, Relaxed);
    if kind == Decision::Direct {
        COUNT[6].fetch_add(n as u64, Relaxed);
        return true;
    }
    false
}

// A negative filter only. A collision is checked against all actual
// destinations before allowing emission in input order.
#[inline]
fn mark(id: usize) -> u64 {
    1u64 << (((id ^ (id >> 17)).wrapping_mul(0x9e3779b1) >> 26) as u32 & 63)
}

fn inspect(n: usize, info: &impl Fn(usize) -> Info) -> Decision {
    if n < MIN_BATCH {
        return Decision::Invalid;
    }
    let mut ends = [End::default(); DESTINATIONS];
    let mut used = 0;
    let (mut reads, mut writes) = (0, 0);
    for index in 0..n {
        let (dst, src, at, offset, len, class) = info(index);
        let (Some(finish), Some(past)) = (at.checked_add(len), offset.checked_add(len)) else {
            return Decision::Invalid;
        };
        if len == 0 || src == 0 || dst == 0 || finish == u64::MAX || past == u64::MAX {
            return Decision::Invalid;
        }
        reads |= mark(src);
        writes |= mark(dst);
        let pos = if let Some(i) = ends[..used].iter().position(|e| e.dst == dst) {
            let last = ends[i];
            if last.finish > at {
                return Decision::Order;
            }
            // The existing planner may bring these neighbors together.
            // Do not save a sort at the cost of another GPU copy command.
            if last.finish == at
                && last.source == src
                && last.past == offset
                && last.class == class
                && last.next != index
            {
                return Decision::Join;
            }
            i
        } else {
            if used == DESTINATIONS {
                return Decision::Many;
            }
            used += 1;
            used - 1
        };
        ends[pos] = End {
            dst,
            finish,
            source: src,
            past,
            class,
            next: index + 1,
        };
    }
    if reads & writes != 0
        && (0..n).any(|i| {
            let src = info(i).1;
            ends[..used].iter().any(|e| e.dst == src)
        })
    {
        return Decision::Alias;
    }
    Decision::Direct
}

pub(crate) fn report(frames: f64) {
    if !enabled() || frames <= 0.0 {
        return;
    }
    let c = COUNT.each_ref().map(|v| v.swap(0, Relaxed) as f64 / frames);
    tracing::info!(
        "BM4 copy_order frames={frames:.0} direct={:.5} invalid={:.5} order={:.5} many={:.5} join={:.5} alias={:.5} entries={:.5}",
        c[0],
        c[1],
        c[2],
        c[3],
        c[4],
        c[5],
        c[6]
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    fn decision(list: &[Info]) -> Decision {
        inspect(list.len(), &|i| list[i])
    }
    fn interleaved(n: usize, k: usize) -> Vec<Info> {
        (0..n)
            .map(|i| {
                (
                    1 + (i % k),
                    100 + (i % 5),
                    64 * (i / k) as u64,
                    8 * i as u64,
                    8,
                    i % 2,
                )
            })
            .collect()
    }

    #[test]
    fn bm4_copy_order_falls_back_on_alias_overlap_gaps_and_bad_ranges() {
        let ok = interleaved(64, 8);
        assert_eq!(decision(&ok), Decision::Direct);
        assert_eq!(decision(&ok[..15]), Decision::Invalid);
        assert_eq!(decision(&interleaved(72, 9)), Decision::Many);
        for (which, value, expect) in [
            (0, (1, 8, 0, 0, 8, 0), Decision::Alias),
            (8, (1, 123, 7, 2, 8, 1), Decision::Order),
            (9, (2, 122, 8, 3, 0, 1), Decision::Invalid),
            (0, (1, 100, 0, u64::MAX, 2, 0), Decision::Invalid),
            (0, (1, 100, u64::MAX - 3, 0, 4, 0), Decision::Invalid),
            (8, (1, 100, 8, 8, 8, 0), Decision::Join),
            (8, (1, 100, 8, 8, 8, 1), Decision::Direct),
            (8, (1, 100, 8, 15, 8, 0), Decision::Direct),
        ] {
            let mut items = ok.clone();
            items[which] = value;
            assert_eq!(decision(&items), expect);
        }
    }

    #[test]
    fn bm4_copy_order_matches_planner_bytes_and_keeps_merges() {
        use super::super::Runs;
        // Disjoint spans, including adjacent pairs that must still fold.
        for width in 1..=8 {
            for shift in 0..32 {
                let mut v = interleaved(256, width);
                for (i, step) in v.iter_mut().enumerate() {
                    step.1 = 100 + ((i + shift) * 31 % 7);
                    step.3 = (shift + i * 16) as u64;
                }
                let head = v[0];
                v.insert(1, (head.0, head.1, head.2 + 8, head.3 + 8, 8, head.5));
                assert_eq!(decision(&v), Decision::Direct);
                let mut direct = Runs::Direct(v.len());
                let mut indexed = baseline(&v);
                assert_eq!(indexed.len(), 1);
                let render = |runs: &mut Runs| {
                    let mut commands = Vec::new();
                    runs.emit(
                        0,
                        |i| v[i],
                        true,
                        |i, len| {
                            let (dst, src, at, offset, _, class) = v[i];
                            commands.push((dst, at, src, offset, len, class));
                        },
                    );
                    commands.sort_unstable();
                    commands
                };
                let original = render(&mut indexed);
                assert_eq!(original.len(), v.len() - 1);
                assert_eq!(render(&mut direct), original);
            }
        }
    }
}

#[cfg(test)]
fn baseline(data: &[Info]) -> super::Runs {
    super::Runs::Indexed(super::super::copy_runs_core(data.len(), |i| {
        let c = data[i];
        (c.0, c.2, c.4)
    }))
}

#[test]
#[ignore = "manual Release comparison of copy planning and emission"]
fn bm4_copy_plan_bench() {
    use std::hint::black_box;
    use std::time::Instant;
    // Two alternating recording orders per round. Compare plans including
    // coalescing in the BM2 emit routine. Synthetic input, never gameplay.
    for width in [1usize, 4, 8] {
        let data = (0..4096)
            .map(|i| {
                (
                    0x2344320 + (i % width) * 0x1000,
                    0x53843200 + ((i * 5) % 11) * 0x1000,
                    256 * (i / width) as u64,
                    256 * i as u64,
                    128,
                    i % 3,
                )
            })
            .collect::<Vec<Info>>();
        let work = |fast| {
            let v = black_box(&data);
            let info = |i: usize| v[i];
            let mut plan = if super::linear(v.len(), &info)
                || (fast && inspect(v.len(), &info) == Decision::Direct)
            {
                super::Runs::Direct(v.len())
            } else {
                baseline(v)
            };
            assert_eq!(plan.len(), 1);
            let mut sum = (0_u64, 0_u64);
            plan.emit(0, info, true, |i, n| {
                sum.0 += n;
                sum.1 = sum
                    .1
                    .wrapping_add((v[i].2 ^ v[i].3).wrapping_mul(i as u64 + 9));
            });
            black_box(sum)
        };
        let want = work(false);
        assert_eq!(want, work(true));
        let mut hist = [Vec::new(), Vec::new()];
        for r in 0..12 {
            for h in 0..2 {
                let k = (r + h) % 2;
                let tick = Instant::now();
                for _ in 0..40 {
                    assert_eq!(work(k == 1), want);
                }
                hist[k].push(tick.elapsed().as_nanos() as u64 / 40);
            }
        }
        for t in &mut hist {
            t.sort_unstable();
        }
        println!(
            "BM4 order bench width={width} n=4096 base_ns={} trial_ns={} bytes={} checksum={}",
            hist[0][6], hist[1][6], want.0, want.1
        );
    }
}
