// SPDX-License-Identifier: GPL-3.0-or-later
//! CPU time on the submitting thread only. Child intervals are included
//! in their parent, worker time and actual GPU execution are separate.
use std::{cell::Cell, time::Instant};
thread_local! {static CHILD:Cell<[u64;5]>=const {Cell::new([0;5])};}
pub(crate) struct Detail(Option<Instant>);
impl Detail {
    pub(crate) fn new(drain: bool) -> Self {
        Self((drain && super::arc_prep::enabled()).then(Instant::now))
    }
    pub(crate) fn lap(&mut self, i: usize) {
        if let Some(t) = &mut self.0 {
            let now = Instant::now();
            let ns = now.duration_since(*t).as_nanos() as u64;
            *t = now;
            CHILD.with(|c| {
                let mut a = c.get();
                a[i] += ns;
                c.set(a)
            })
        }
    }
}
pub(super) struct Trace {
    last: Option<Instant>,
    times: [u64; 14],
    calls: usize,
    repeat: usize,
}
impl Trace {
    pub(super) fn new() -> Self {
        let last = super::arc_prep::enabled().then(Instant::now);
        if last.is_some() {
            CHILD.set([0; 5]);
        }
        Self {
            last,
            times: [0; 14],
            calls: 0,
            repeat: 0,
        }
    }
    pub(super) fn lap(&mut self, i: usize) {
        if let Some(t) = &mut self.last {
            let now = Instant::now();
            self.times[i] += now.duration_since(*t).as_nanos() as u64;
            *t = now;
        }
    }
    pub(super) fn counts(&mut self, n: usize, repeat: usize) {
        self.calls = n;
        self.repeat = repeat
    }
    pub(super) fn finish(&mut self, submit: u64) {
        if self.last.is_none() {
            return;
        }
        self.lap(13);
        let us = self.times.iter().sum::<u64>() / 1000;
        if us < 3000 {
            return;
        }
        let stages = self.times.map(|n| n / 1000);
        let drain_child = CHILD.get().map(|n| n / 1000);
        tracing::info!(
            frame = crate::frame::current(),
            submit,
            us,
            uploads = self.calls,
            same_host = self.repeat,
            ?stages,
            ?drain_child,
            "Arc texture CPU us"
        );
    }
}
