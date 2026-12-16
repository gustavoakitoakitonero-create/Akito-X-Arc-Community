// SPDX-License-Identifier: GPL-3.0-or-later
//! Opt-in wall times in Host::submit. Attribute only the same net duration
//! as HITCH_PREP, using the same start/end and cumulative settled duration.
//! No waits, resources or GPU timestamps are added to command lists.
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

#[derive(Clone, Copy)]
#[repr(usize)]
pub(super) enum Phase {
    Early,
    Spans,
    Watch,
    Plan,
    Steps,
    Prelude,
    Copyback,
    Flush,
    Snapshot,
    Pieces,
    Textures,
    Objects,
    Upload,
    Heap,
    Mappings,
    Card,
}

const COUNT: usize = Phase::Card as usize + 1;
#[derive(Default)]
pub(super) struct Sample {
    us: [u64; COUNT],
    submits: usize,
    lists: usize,
}
static TOTAL: Mutex<Sample> = Mutex::new(Sample {
    us: [0; COUNT],
    submits: 0,
    lists: 0,
});

pub(super) fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var("LARP_ARC_PREP_TIMES").as_deref() == Ok("1")
            && super::hitch_threshold_us() != 0
    })
}

pub(super) struct Clock {
    start: Instant,
    last_us: u64,
    us: [u64; COUNT],
    active: bool,
    late: bool,
}

impl Clock {
    pub(super) fn new(start: Instant, late: bool) -> Self {
        Self {
            start,
            last_us: 0,
            us: [0; COUNT],
            active: enabled(),
            late,
        }
    }

    #[inline]
    pub(super) fn mark(&mut self, phase: Phase, settled: Duration) {
        if self.active {
            self.attribute(phase, self.start.elapsed(), settled);
        }
    }

    fn attribute(&mut self, phase: Phase, elapsed: Duration, settled: Duration) {
        let net = if self.late {
            elapsed.saturating_sub(settled)
        } else {
            elapsed
        };
        let end = net.as_micros() as u64;
        self.us[phase as usize] += end.saturating_sub(self.last_us);
        self.last_us = end;
    }

    pub(super) fn finish(mut self, prep_us: u64, lists: usize) {
        if self.active {
            self.us[Phase::Card as usize] += prep_us.saturating_sub(self.last_us);
            let mut total = TOTAL.lock().unwrap_or_else(|e| e.into_inner());
            for (dst, src) in total.us.iter_mut().zip(self.us) {
                *dst += src;
            }
            total.submits += 1;
            total.lists += lists;
            super::note_hitch_us(super::HITCH_PREP, prep_us);
        } else {
            super::note_hitch_us(super::HITCH_PREP, prep_us);
        }
    }
}

// A submission cannot be split between the two sets of counters. Release
// the mutex before formatting or logging, and never hold it for GPU work.
pub(super) fn take<T>(read: impl FnOnce() -> T) -> (T, Option<Sample>) {
    if !enabled() {
        return (read(), None);
    }
    let mut total = TOTAL.lock().unwrap_or_else(|e| e.into_inner());
    (read(), Some(std::mem::take(&mut *total)))
}

impl Sample {
    pub(super) fn report(&self, dt: u32, h: &[u64], draws: u64) {
        tracing::info!(dt_us = dt, prep_us = h[super::HITCH_PREP],
            gpu_us = h[super::HITCH_GPU_WAIT], thin_us = h[super::HITCH_THIN_WAIT],
            draws, submits = self.submits, lists = self.lists, stages = ?self.us,
            "Arc prep v1");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn prep_net_waits_revisits_and_fractional_boundaries() {
        let mut c = Clock::new(Instant::now(), true);
        c.attribute(
            Phase::Watch,
            Duration::from_nanos(7600),
            Duration::from_micros(5),
        );
        c.attribute(
            Phase::Steps,
            Duration::from_nanos(15100),
            Duration::from_micros(10),
        );
        c.attribute(
            Phase::Prelude,
            Duration::from_nanos(17400),
            Duration::from_micros(10),
        );
        c.attribute(
            Phase::Steps,
            Duration::from_nanos(18800),
            Duration::from_micros(10),
        );
        assert_eq!(c.us[Phase::Watch as usize], 2);
        assert_eq!(c.us[Phase::Steps as usize], 4);
        assert_eq!(c.us[Phase::Prelude as usize], 2);
        assert_eq!(c.us.iter().sum::<u64>(), 8);
    }
    #[test]
    fn prep_sync_keeps_wall_duration() {
        let mut c = Clock::new(Instant::now(), false);
        c.attribute(
            Phase::Watch,
            Duration::from_micros(17),
            Duration::from_micros(9),
        );
        assert_eq!(c.us[Phase::Watch as usize], 17);
    }
}
