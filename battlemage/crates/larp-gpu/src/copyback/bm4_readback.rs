// SPDX-License-Identifier: GPL-3.0-or-later
// Adapted from VODKA 0.9.0-rc.4 #1048 (CUWF).
// Query only on an otherwise valid cut. Never drain kept().first here.
use std::collections::HashMap;
use std::sync::{
    OnceLock,
    atomic::{AtomicU64, Ordering::Relaxed},
};
static TOTAL: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

pub(crate) fn mode() -> u8 {
    static MODE: OnceLock<u8> = OnceLock::new();
    *MODE.get_or_init(|| {
        if !crate::host::is_intel() || crate::host::host_device_id() != 0xe20b {
            return 0;
        }
        match std::env::var("AKITO_BM4_READBACK").as_deref() {
            Ok("probe") => 1,
            Ok("whole") => 2,
            _ => 0,
        }
    })
}
fn reason<T>(writes: &[usize], present: &HashMap<usize, T>, owed: bool) -> usize {
    if owed {
        1
    } else if !present.is_empty() && writes.iter().any(|r| present.contains_key(r)) {
        2
    } else {
        0
    }
}
fn gate(bounds: &mut Vec<usize>, policy: u8, check: impl FnOnce() -> usize) -> bool {
    if bounds.len() <= 2 || policy == 0 {
        return false;
    }
    let review = check();
    if policy != 2 || review == 0 {
        return false;
    }
    // Preserve the first and the last index. Retain the existing single
    // detach/submit path and never release the parent submission lock.
    let end = *bounds.last().unwrap();
    bounds.truncate(1);
    bounds.push(end);
    true
}
pub(crate) fn review(bounds: &mut Vec<usize>, writes: &[usize]) -> bool {
    let veto = gate(bounds, mode(), || {
        let held = super::kept();
        let why = reason(writes, &held.by_resource, !held.first.is_empty());
        drop(held);
        TOTAL[0].fetch_add(1, Relaxed);
        if why != 0 {
            TOTAL[why].fetch_add(1, Relaxed);
        }
        why
    });
    if veto {
        TOTAL[3].fetch_add(1, Relaxed);
    }
    veto
}
pub(crate) fn report() {
    let policy = mode();
    if policy == 0 {
        return;
    }
    let [candidates, first, written, whole] = TOTAL.each_ref().map(|x| x.swap(0, Relaxed));
    tracing::info!(
        "BM4 texture return mode={policy} candidates={candidates} first={first} written={written} whole={whole}"
    );
}
#[test]
fn bm4_readback_never_consumes_pending_or_unrelated_buffers() {
    let keys = HashMap::from([(1usize, "A"), (9, "B")]);
    assert_eq!(reason(&[], &keys, true), 1);
    assert_eq!(reason(&[5, 8], &keys, false), 0);
    assert_eq!(reason(&[5, 9, 9, 8], &keys, false), 2);
    assert_eq!(keys.len(), 2);
    assert_eq!(reason(&[1, 9], &HashMap::<usize, u8>::new(), false), 0);
}
#[test]
fn bm4_readback_probe_does_not_change_boundaries_and_whole_preserves_order() {
    for plan in [vec![0, 1, 19], vec![0, 2, 5, 19]] {
        let mut b = plan.clone();
        assert!(!gate(&mut b, 0, || unreachable!()));
        assert!(!gate(&mut b, 1, || 1));
        assert!(!gate(&mut b, 2, || 0));
        assert_eq!(b, plan);
        assert!(gate(&mut b, 2, || 2));
        assert_eq!(b, [0, 19]);
        assert!(!gate(&mut b, 2, || unreachable!()));
        assert_eq!(
            b.windows(2).flat_map(|s| s[0]..s[1]).collect::<Vec<_>>(),
            (0..19).collect::<Vec<_>>()
        );
    }
}
