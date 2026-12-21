// SPDX-License-Identifier: GPL-3.0-or-later
//! Requested bursts, independent of the current save and wall clock.
//! Use only a numbered, empty request in this QA session's capture folder.
//! No keyboard hooks, no polling from draw calls, no changes to renderer settings.
use crate::{capture, host, pipeline};
use std::sync::{
    OnceLock,
    atomic::{AtomicU64, AtomicUsize, Ordering},
};

pub(super) const MAX: usize = 8;
const FIRST: u64 = 3;
const LAST: u64 = 10;
const CENTER: u64 = 6;
static CENTERS: [AtomicU64; MAX] = [const { AtomicU64::new(0) }; MAX];
static NEXT: AtomicUsize = AtomicUsize::new(0);
static POLLED: AtomicU64 = AtomicU64::new(0);
static DECISION: AtomicU64 = AtomicU64::new(0);
static EARLIEST: AtomicU64 = AtomicU64::new(0);

pub(super) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var("LARP_ARC_SURFACE").as_deref() == Ok("burst-v1")
            && super::field::on()
            && capture::folder().is_some()
    })
}

fn around(frame: u64, center: u64) -> bool {
    center != 0
        && center != u64::MAX
        && frame >= center.saturating_sub(CENTER - FIRST)
        && frame <= center.saturating_add(LAST - CENTER)
}

fn admit() -> bool {
    host::optional_copy_budget(pipeline::avail_memory_headroom()) >= 32 << 20
}

// Invoked from wanted() before and after preparing the back buffer. Keep
// the decision stable for the second call. An unarmed marker never triggers
// target dumps or retries unexpectedly after recovery from memory pressure.
pub(crate) fn picture(n: u64) -> bool {
    if !on() || n == 0 || n > u64::MAX / 2 {
        return false;
    }
    let slot = NEXT.load(Ordering::Acquire);
    if slot > 0 {
        let center = CENTERS[slot - 1].load(Ordering::Acquire);
        if around(n, center) {
            let decision = DECISION.load(Ordering::Acquire);
            if decision >> 1 == n {
                return decision & 1 == 1;
            }
            let ok = admit();
            DECISION.store((n << 1) | u64::from(ok), Ordering::Release);
            return ok;
        }
        if n < EARLIEST.load(Ordering::Acquire) {
            return false;
        }
    }
    if slot == MAX || !n.is_multiple_of(8) || POLLED.fetch_max(n, Ordering::Relaxed) >= n {
        return false;
    }
    let Some(center) = n.checked_add(CENTER) else {
        return false;
    };
    let Some(dir) = capture::folder() else {
        return false;
    };
    let request = slot + 1;
    let path = dir.join(format!("arc-surface-{request}.request"));
    if !std::fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && m.len() == 0) {
        return false;
    }
    if crate::host::arc_args::point_windows()
        .iter()
        .any(|w| center.abs_diff(*w) < 12)
    {
        return false;
    }
    let pass = admit();
    // Keep the PNG gate unchanged. A precharged Stripe9332 bank may
    // observe just the sparse events when full captures are declined.
    let sparse = !pass && super::spare::ready();
    let clock = if pass || sparse { center } else { u64::MAX };
    if CENTERS[slot]
        .compare_exchange(0, clock, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return false;
    }
    super::boundary::arm(slot, &dir);
    if sparse {
        tracing::info!(request, n, center, "Arc stripe sparse window, PNG budget unchanged");
    } else if !pass {
        // Keep the slot consumed but never enable its field or pictures.

        tracing::warn!(request, n, "Arc surface declined for headroom");
    } else {
        tracing::info!(
            request,
            n,
            center,
            first = n + FIRST,
            last = n + LAST,
            "Arc surface armed, exclude capture from benchmarking"
        );
    }
    EARLIEST.store(center + 160, Ordering::Release);
    NEXT.store(request, Ordering::Release);
    false
}

pub(super) fn slot(frame: u64, radius: u64) -> Option<usize> {
    if on() {
        for (i, c) in CENTERS[..NEXT.load(Ordering::Acquire)].iter().enumerate() {
            let v = c.load(Ordering::Acquire);
            if v != 0 && v != u64::MAX && v.abs_diff(frame) <= radius {
                return Some(i);
            }
        }
    }
    None
}

// A burst covers three recording clocks, irrespective of submission lag.
fn phase_of(center: u64, clock: u64) -> Option<usize> {
    if center == 0 || center == u64::MAX || center.abs_diff(clock) > 1 {
        return None;
    }
    Some((clock - (center - 1)) as usize)
}

pub(super) fn phase(slot: usize, clock: u64) -> Option<usize> {
    phase_of(CENTERS.get(slot)?.load(Ordering::Acquire), clock)
}

pub(crate) fn recording() -> Option<u64> {
    if !on() {
        return None;
    }
    let n = crate::queue::presented().checked_add(1)?;
    slot(n, 1).map(|_| n)
}

pub(crate) fn includes(clock: u64) -> bool {
    slot(clock, 1).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn surface_mesh_phases() {
        assert_eq!(phase_of(0, 1), None);
        assert_eq!(phase_of(u64::MAX, u64::MAX - 1), None);
        let phases = (7956..=7960).map(|n| phase_of(7958, n)).collect::<Vec<_>>();
        assert_eq!(phases, [None, Some(0), Some(1), Some(2), None]);
    }

    #[test]
    fn surface_bounds_are_consecutive() {
        assert!(!around(2, 0));
        assert!(!around(u64::MAX, u64::MAX));
        assert_eq!(
            (0..128)
                .filter(|&n| around(n, 80 + CENTER))
                .collect::<Vec<_>>(),
            (83..=90).collect::<Vec<_>>()
        );
    }

    #[test]
    #[ignore = "requires isolated QA profile and an empty capture directory"]
    fn surface_request_is_one_shot() {
        assert!(on() && admit());
        let dir = capture::folder().unwrap();
        assert!(!picture(8000));
        let request = dir.join("arc-surface-1.request");
        std::fs::File::create_new(&request).unwrap();
        for n in 8001..=8192 {
            for _ in 0..2 {
                assert_eq!(picture(n), (8011..=8018).contains(&n));
            }
            assert_eq!(slot(n, 1), (8013..=8015).contains(&n).then_some(0));
        }
        assert_eq!(NEXT.load(Ordering::Acquire), 1);
        assert!(request.is_file());
        let path = dir.join("arc-surface-2.request");
        let mut file = std::fs::File::create_new(path).unwrap();
        use std::io::Write;
        file.write_all(b"wrong marker").unwrap();
        assert!(!picture(8200));
        assert_eq!(NEXT.load(Ordering::Acquire), 1);
    }
}
