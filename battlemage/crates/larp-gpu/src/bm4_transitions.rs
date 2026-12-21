// SPDX-License-Identifier: GPL-3.0-or-later
//! Adapted from skuza-oss/vodka 2c103816, barriers.rs:1949-2002.
//! Only for one completed title group, after hazard recording and before
//! D3D12 submission. No cross-command folding, reordering, or memory aliasing.
use super::{ACCESS_NO_ACCESS, LAYOUT_UNDEFINED, Texture};
use std::{
    borrow::Cow,
    sync::{
        OnceLock,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
};
static TOTAL: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];
const SPLIT: u32 = 0x8000_0000;
fn active() -> bool {
    static ASK: OnceLock<bool> = OnceLock::new();
    *ASK.get_or_init(|| {
        std::env::var("AKITO_BM4_TRANSITIONS").as_deref() == Ok("adjacent")
            && crate::host::is_intel()
            && crate::host::host_device_id() == 0xe20b
    })
}
// SubresourceIndex and ALL_SUBRESOURCES both have NumMipLevels==0.
// Keep those, split/no-access, discard and multi-plane entries untouched.
fn join(a: &Texture, b: &Texture) -> Option<Texture> {
    if a.resource.is_null()
        || a.resource != b.resource
        || a.sync != b.sync
        || a.access != b.access
        || a.layout != b.layout
        || a.flags != 0
        || b.flags != 0
        || a.layout.contains(&LAYOUT_UNDEFINED)
        || a.access.contains(&ACCESS_NO_ACCESS)
        || a.sync.iter().any(|s| s & SPLIT != 0)
        || a.sub[4..] != b.sub[4..]
        || a.sub[5] != 1
        || a.sub[4].checked_add(1).is_none()
    {
        return None;
    }
    let mut out = *a;
    let mut combined = false;
    for j in [0, 2] {
        let (l, ln, r, rn) = (a.sub[j], a.sub[j + 1], b.sub[j], b.sub[j + 1]);
        if ln == 0 || rn == 0 {
            return None;
        }
        let end = l.checked_add(ln)?;
        r.checked_add(rn)?;
        if (l, ln) == (r, rn) {
            continue;
        }
        // Join forward only, varying one axis. Never include gaps or rectangles
        // spanning the missing corner of an L.
        if combined || end != r {
            return None;
        }
        out.sub[j + 1] = ln.checked_add(rn)?;
        combined = true;
    }
    combined.then_some(out)
}
fn compact(input: &[Texture]) -> Cow<'_, [Texture]> {
    let Some(first) = input.windows(2).position(|v| join(&v[0], &v[1]).is_some()) else {
        return Cow::Borrowed(input);
    };
    let mut stack: Vec<Texture> = Vec::with_capacity(input.len());
    stack.extend_from_slice(&input[..=first]);
    for item in &input[first + 1..] {
        let mut next = *item;
        while let Some(merged) = stack.last().and_then(|a| join(a, &next)) {
            stack.pop();
            next = merged;
        }
        stack.push(next);
    }
    Cow::Owned(stack)
}
pub(super) fn transitions(input: &[Texture]) -> Cow<'_, [Texture]> {
    if input.len() < 2 || !active() {
        return Cow::Borrowed(input);
    }
    let out = compact(input);
    let saved = input.len() - out.len();
    TOTAL[0].fetch_add(1, Relaxed);
    TOTAL[1].fetch_add(input.len() as u64, Relaxed);
    TOTAL[2].fetch_add((saved > 0) as u64, Relaxed);
    TOTAL[3].fetch_add(saved as u64, Relaxed);
    TOTAL[4].fetch_max(saved as u64, Relaxed);
    out
}
pub(crate) fn report() {
    if !active() {
        return;
    }
    let [batches, before, changed, saved, largest] = TOTAL.each_ref().map(|v| v.swap(0, Relaxed));
    tracing::info!(
        "BM4 adjacent transitions batches={batches} before={before} changed={changed} saved={saved} largest={largest}"
    );
}
#[cfg(test)]
mod tests {
    use super::*;
    fn item(mip: u32, slice: u32) -> Texture {
        Texture {
            sync: [1, 1],
            access: [0x400, 0x80],
            layout: [8, 7],
            resource: core::ptr::dangling_mut::<u8>().cast(),
            sub: [mip, 1, slice, 1, 0, 1],
            flags: 0,
        }
    }
    fn covered(v: &[Texture]) -> Vec<(u32, u32, u32)> {
        let mut cells = Vec::new();
        for x in v {
            let [m, mn, a, an, p, _] = x.sub;
            for i in a..a + an {
                for j in m..m + mn {
                    cells.push((p, i, j));
                }
            }
        }
        cells.sort_unstable();
        cells
    }
    #[test]
    fn bm4_transitions_cartesian_equivalence_and_order() {
        for m in 1..=12 {
            for slices in 1..=8 {
                let input = (0..slices)
                    .flat_map(|i| (0..m).map(move |j| item(j, i)))
                    .collect::<Vec<_>>();
                let joined = compact(&input);
                assert_eq!(joined.len(), 1);
                assert_eq!(joined[0].sub, [0, m, 0, slices, 0, 1]);
                assert_eq!(covered(&input), covered(&joined));
            }
        }
        let mut seed = 17u32;
        for _ in 0..1024 {
            let mut input = Vec::new();
            for i in 0..64 {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                if seed >> 30 != 0 {
                    input.push(item(i % 8, i / 8));
                }
            }
            assert_eq!(covered(&input), covered(&compact(&input)));
        }
    }
    #[test]
    fn bm4_transitions_reject_ambiguous_order_discard_or_malformed_ranges() {
        let a = item(0, 0);
        let b = item(1, 0);
        let r = core::ptr::dangling_mut::<u64>().cast();
        for x in [
            a,
            item(1, 1),
            item(2, 0),
            Texture { resource: r, ..b },
            Texture { flags: 1, ..b },
            Texture {
                access: [0x400, ACCESS_NO_ACCESS],
                ..b
            },
            Texture {
                sync: [SPLIT, 1],
                ..b
            },
            Texture {
                layout: [LAYOUT_UNDEFINED, 7],
                ..b
            },
            Texture {
                layout: [7, 8],
                ..b
            },
            Texture { sync: [2, 1], ..b },
            Texture {
                access: [128, 128],
                ..b
            },
            Texture {
                sub: [1, 0, 0, 1, 0, 1],
                ..b
            },
            Texture {
                sub: [1, 1, 0, 1, 0, 2],
                ..b
            },
            Texture {
                sub: [1, u32::MAX, 0, 1, 0, 1],
                ..b
            },
            Texture {
                sub: [1, 1, 0, 1, 1, 1],
                ..b
            },
            Texture {
                sub: super::super::WHOLE,
                ..b
            },
        ] {
            assert!(join(&a, &x).is_none());
            assert!(matches!(compact(&[a, x]), Cow::Borrowed(_)));
        }
        assert!(join(&b, &a).is_none());
        for x in [
            Texture { flags: 1, ..a },
            Texture {
                sync: [SPLIT, 1],
                ..a
            },
            Texture {
                access: [0x400, ACCESS_NO_ACCESS],
                ..a
            },
            Texture {
                layout: [LAYOUT_UNDEFINED, 7],
                ..a
            },
            Texture {
                sub: [0, 1, u32::MAX, 1, 0, 1],
                ..a
            },
            Texture {
                sub: [0, 1, 0, 1, u32::MAX, 1],
                ..a
            },
        ] {
            let mut y = x;
            y.sub[0] = 1;
            assert!(join(&x, &y).is_none());
        }
    }
}
