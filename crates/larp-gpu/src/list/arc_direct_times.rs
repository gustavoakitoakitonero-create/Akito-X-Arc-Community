// SPDX-License-Identifier: GPL-3.0-or-later
//! VK04 diagnostic only. Count a continuation on the worker that finishes it.
//! Times are cumulative CPU wall times across workers, not frame durations.
use std::sync::Mutex;
use std::time::Instant;

#[derive(Clone, Copy)]
pub enum Cause {
    Ordinary,
    Tail,
    Selective,
}

#[derive(Default)]
pub struct Totals {
    pub cuts: u64,
    pub tail: u64,
    pub selective: u64,
    pub untouched: u64,
    pub no_spare: u64,
    pub over_ops: u64,
    pub pressure_ops: u64,
    pub ns: [u64; 5],
    pub max_ns: u64,
}

impl Totals {
    fn add(&mut self, cause: Cause, ns: [u64; 5]) {
        self.cuts += 1;
        self.tail += u64::from(matches!(cause, Cause::Tail));
        self.selective += u64::from(matches!(cause, Cause::Selective));
        for (sum, elapsed) in self.ns.iter_mut().zip(ns) {
            *sum += elapsed;
        }
        self.max_ns = self.max_ns.max(ns.iter().sum());
    }
}

static TOTAL: Mutex<Totals> = Mutex::new(Totals {
    cuts: 0,
    tail: 0,
    selective: 0,
    untouched: 0,
    no_spare: 0,
    over_ops: 0,
    pressure_ops: 0,
    ns: [0; 5],
    max_ns: 0,
});

fn totals() -> std::sync::MutexGuard<'static, Totals> {
    TOTAL.lock().unwrap_or_else(|e| e.into_inner())
}

// Counts operations beyond budget, not unique lists or discarded work.
pub fn over_budget(pressure: bool) {
    let mut t = totals();
    t.over_ops += 1;
    t.pressure_ops += u64::from(pressure);
}

pub fn take() -> Totals {
    std::mem::take(&mut *totals())
}

pub struct Timer {
    last: Instant,
    ns: [u64; 5],
}

impl Timer {
    pub fn start() -> Self {
        Self {
            last: Instant::now(),
            ns: [0; 5],
        }
    }

    fn sample(&mut self, phase: usize, now: Instant) {
        self.ns[phase] = now.duration_since(self.last).as_nanos() as u64;
        self.last = now;
    }

    pub fn mark(timer: &mut Option<Self>, phase: usize) {
        if let Some(t) = timer {
            t.sample(phase, Instant::now());
        }
    }

    pub fn finish(mut self, cause: Cause) {
        self.sample(4, Instant::now());
        totals().add(cause, self.ns);
    }

    pub fn skip(self, untouched: bool) {
        let mut t = totals();
        if untouched {
            t.untouched += 1;
        } else {
            t.no_spare += 1;
        }
    }
}

#[test]
fn vk04_direct_phases_measure_deltas() {
    let mut t = Timer::start();
    let start = t.last;
    for (i, n) in [2, 7, 10, 13, 18].into_iter().enumerate() {
        t.sample(i, start + std::time::Duration::from_nanos(n));
    }
    assert_eq!(t.ns, [2, 5, 3, 3, 5]);
    let mut off = None;
    Timer::mark(&mut off, 1);
    assert!(off.is_none());
}

#[test]
fn vk04_direct_intervals_keep_all_phases_together() {
    let mut all = Totals::default();
    all.add(Cause::Tail, [1; 5]);
    all.add(Cause::Selective, [3; 5]);
    all.add(Cause::Ordinary, [2; 5]);
    assert_eq!((all.cuts, all.tail, all.selective), (3, 1, 1));
    assert_eq!(all.ns, [6; 5]);
    assert_eq!(all.max_ns, 15);
}

#[test]
fn vk04_direct_workers_and_failures() {
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                for _ in 0..100 {
                    Timer::start().finish(Cause::Ordinary);
                }
                Timer::start().skip(true);
                Timer::start().skip(false);
                over_budget(true);
                over_budget(false);
            });
        }
    });
    let all = take();
    assert_eq!((all.cuts, all.untouched, all.no_spare), (400, 4, 4));
    assert_eq!((all.over_ops, all.pressure_ops), (8, 4));
    assert_eq!(take().cuts, 0);
}
