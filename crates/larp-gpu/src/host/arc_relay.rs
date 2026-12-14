// SPDX-License-Identifier: GPL-3.0-or-later
//! Attribute the blocking part of the list watermark wait without adding
//! queries, changing fences or moving a release. All clock transitions use
//! LINE's existing critical sections. These are CPU observations only.
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

pub(super) fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("LARP_ARC_SUBMIT_TIMES").as_deref() == Ok("1"))
}

#[derive(Clone, Copy)]
pub(super) enum Phase {
    Other,
    Pending,
    Landing,
}

#[derive(Clone, Copy)]
pub(super) struct Point {
    at: Instant,
    pending: Duration,
    landing: Duration,
    releases: u64,
}

pub(super) struct Clock {
    last: Option<Point>,
    phase: Phase,
    release: Option<Point>,
}

impl Clock {
    pub(super) const fn new() -> Self {
        Self {
            last: None,
            phase: Phase::Other,
            release: None,
        }
    }

    pub(super) fn sample(&self, at: Instant) -> Point {
        let mut p = self.last.unwrap_or(Point {
            at,
            pending: Duration::ZERO,
            landing: Duration::ZERO,
            releases: 0,
        });
        let elapsed = at.saturating_duration_since(p.at);
        match self.phase {
            Phase::Pending => p.pending += elapsed,
            Phase::Landing => p.landing += elapsed,
            Phase::Other => {}
        }
        p.at = at;
        p
    }

    pub(super) fn enter(&mut self, phase: Phase, at: Instant) {
        self.last = Some(self.sample(at));
        self.phase = phase;
    }

    pub(super) fn published(
        &mut self,
        previous: usize,
        remaining: usize,
        limit: usize,
        at: Instant,
    ) {
        self.enter(Phase::Other, at);
        if previous >= limit && remaining < limit {
            if let Some(p) = &mut self.last {
                p.releases += 1;
                self.release = Some(*p);
            }
        }
    }

    // Count only a unique transition through the threshold. If a second
    // submitter has refilled the line in the meantime, preserve the whole
    // interval as unattributed instead of guessing which wake mattered.
    pub(super) fn split(&self, start: Point, end: Instant) -> [u64; 5] {
        let elapsed = end.saturating_duration_since(start.at);
        let Some(p) = self
            .release
            .filter(|p| p.releases == start.releases + 1 && p.at >= start.at && p.at <= end)
        else {
            return [0, 0, 0, 0, elapsed.as_nanos() as u64];
        };
        let pending = p.pending.saturating_sub(start.pending);
        let landing = p.landing.saturating_sub(start.landing);
        let wake = end.duration_since(p.at);
        let other = elapsed.saturating_sub(pending + landing + wake);
        [pending, landing, wake, other, Duration::ZERO].map(|d| d.as_nanos() as u64)
    }
}

// Never lock this while holding LINE. A single swap keeps the five
// durations from one wait together across a reporting boundary.
static TOTAL: Mutex<([u64; 5], u64)> = Mutex::new(([0; 5], 0));

pub(super) fn record(sample: [u64; 5]) {
    let mut t = TOTAL.lock().unwrap_or_else(|e| e.into_inner());
    for (total, n) in t.0.iter_mut().zip(sample) {
        *total += n;
    }
    t.1 += 1;
}

pub(super) fn report(frames: f64) {
    let (ns, waits) = std::mem::take(&mut *TOTAL.lock().unwrap_or_else(|e| e.into_inner()));
    let [pending, landing, wake, other, unknown] = ns.map(|v| v as f64 / 1e6 / frames);
    tracing::info!(
        "Arc list phases frames={frames:.0} waits={waits} pending_ms={pending:.5} landing_ms={landing:.5} wake_ms={wake:.5} other_ms={other:.5} unknown_ms={unknown:.5}"
    );
}

#[test]
fn wait_can_begin_inside_a_fence_and_cross_multiple_landings() {
    let mut c = Clock::new();
    let base = Instant::now();
    let t = |n| base + Duration::from_nanos(n);
    c.enter(Phase::Pending, t(1));
    let a = c.sample(t(4));
    c.enter(Phase::Landing, t(10));
    c.published(311, 256, 256, t(14));
    c.enter(Phase::Pending, t(15));
    c.enter(Phase::Landing, t(19));
    let b = c.sample(t(20));
    c.published(256, 200, 256, t(23));
    c.enter(Phase::Pending, t(24));
    assert_eq!(c.split(a, t(25)), [10, 8, 2, 1, 0]);
    assert_eq!(c.split(b, t(26)), [0, 3, 3, 0, 0]);
    let d = c.sample(t(27));
    assert_eq!(c.split(d, t(29)), [0, 0, 0, 0, 2]);
    c.published(300, 0, 256, t(32));
    assert_eq!(c.split(a, t(35)), [0, 0, 0, 0, 31]);
}
