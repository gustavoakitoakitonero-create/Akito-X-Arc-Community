// SPDX-License-Identifier: GPL-3.0-or-later
// CPU only. Compare the actual reference packer against bm4_span::plan.
use std::hint::black_box;
use std::time::Instant;

fn step(seed: &mut u64) -> usize {
    *seed = seed
        .wrapping_mul(6364136223846793005)
        .wrapping_add(1442695040888963407);
    (*seed >> 24) as usize
}

fn check(data: &[Span], protect: &[Span], free: usize, limit: usize) {
    let mut a = data.to_vec();
    let mut b = a.clone();
    let addr = b.as_ptr();
    let lhs = adapt(&mut a, protect, free, limit);
    let rhs = bm4_span::plan(&mut b, protect, free, limit);
    assert_eq!(a, b);
    assert_eq!(lhs, rhs);
    assert_eq!(addr, b.as_ptr());
    assert!(b.windows(2).all(|w| w[0].1 < w[1].0));
    assert_eq!(b.iter().map(|t| t.1 - t.0).sum::<usize>(), rhs.0 + rhs.1);
}

#[test]
fn domain_and_padding() {
    let mut seed = 0xf48d098cdf;
    let gaps = [
        0, 1, 63, 64, 65, 127, 255, 256, 257, 1023, 1024, 1025, 2047, 2048, 2049, 8192,
    ];
    for i in 0..12000 {
        let mut intervals = Vec::new();
        let mut protected = Vec::new();
        let mut offset = if i % 3 == 0 {
            usize::MAX - (1 << 28)
        } else {
            0x100000000
        };
        for _ in 0..step(&mut seed) % 240 {
            let hole = gaps[step(&mut seed) % gaps.len()];
            if step(&mut seed) % 5 == 1 {
                protected.push((offset, offset + hole.max(1)));
            }
            offset += hole;
            let n = 1 + step(&mut seed) % 512;
            let bytes = if i % 7 == 0 { n + (1 << 17) } else { n };
            intervals.push((offset, offset + bytes));
            if step(&mut seed) % 3 == 0 {
                intervals.push((offset, offset + 1 + step(&mut seed) % (2 * n)));
            }
            offset += bytes;
        }
        if i % 3 != 0 {
            for n in 1..intervals.len() {
                intervals.swap(n, step(&mut seed) % (n + 1));
            }
        }
        compact(&mut protected, &[], 0);
        let free = [
            0,
            1,
            64,
            255,
            1025,
            16384,
            step(&mut seed) % 65536,
            usize::MAX,
        ][i % 8];
        check(
            &intervals,
            &protected,
            free,
            [0, 64, 256, 1024, 2048, 4096][(i / 8) % 6],
        );
    }
}

#[test]
fn protected_bridges_and_boundaries() {
    for gap in [
        1, 63, 64, 65, 255, 256, 257, 1023, 1024, 1025, 2047, 2048, 2049,
    ] {
        for n in [1, 2, 255, 256, 4096, 262140, 262144] {
            let p = n + gap;
            for spans in [
                vec![],
                vec![(0, n)],
                vec![(n, p)],
                vec![(n, n + 1)],
                vec![(p - 1, p)],
                vec![(p, p + 1)],
            ] {
                check(
                    &[(p, p + n), (0, n), (p, p + 1), (p + n + 1, p + 2 * n + 1)],
                    &spans,
                    usize::MAX,
                    2048,
                );
            }
        }
    }
}

#[test]
fn paired_cost() {
    let mut seed = 0x4a1b693;
    for n in [128, 2048, 8192, 11742] {
        for class in [
            "ordered", "reversed", "chunks", "random", "overlap", "sparse",
        ] {
            let mut spans = Vec::with_capacity(n);
            let mut protected = vec![(0, 32)];
            let mut pos = 64;
            for i in 0..n {
                let gap = if class == "sparse" {
                    3072
                } else {
                    [0, 16, 32, 48, 64, 128, 256, 1024, 2112][step(&mut seed) % 9]
                };
                if i % 8 != 0 && gap != 0 {
                    protected.push((pos, pos + gap));
                }
                pos += gap;
                let len = if class == "overlap" { 512 } else { 160 };
                spans.push((pos, pos + len));
                pos += 160;
            }
            let before = spans.clone();
            match class {
                "random" => {
                    for i in 1..n {
                        spans.swap(i, step(&mut seed) % (i + 1));
                    }
                }
                "chunks" => {
                    for row in spans.chunks_mut(37) {
                        row.reverse();
                    }
                }
                "reversed" => spans.reverse(),
                _ => {}
            }
            check(&spans, &protected, 1 << 20, 2048);
            assert_eq!(spans.len(), before.len());
            let mut values = [vec![], vec![]];
            let reps = (20000 / n).clamp(1, 60);
            let mut data = spans.clone();
            for trial in 0..27 {
                for side in [trial & 1, 1 - (trial & 1)] {
                    let mut total = 0u128;
                    for _ in 0..reps {
                        data.clone_from(&spans);
                        let start = Instant::now();
                        let result = if side == 1 {
                            bm4_span::plan(
                                black_box(&mut data),
                                black_box(&protected),
                                1 << 20,
                                2048,
                            )
                        } else {
                            adapt(black_box(&mut data), black_box(&protected), 1 << 20, 2048)
                        };
                        black_box((result, &data));
                        total += start.elapsed().as_nanos();
                    }
                    if trial >= 3 {
                        values[side].push(total as f64 / reps as f64);
                    }
                }
            }
            for v in &mut values {
                v.sort_by(f64::total_cmp);
            }
            let [a, b] = values.map(|v| (v[11] + v[12]) * 0.5);
            println!(
                "spans n={n} order={class} before_ns={a:.1} after_ns={b:.1} change_pct={:.2}",
                100. * (b - a) / a
            );
        }
    }
}
