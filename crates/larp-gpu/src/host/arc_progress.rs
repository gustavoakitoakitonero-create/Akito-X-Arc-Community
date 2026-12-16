// SPDX-License-Identifier: GPL-3.0-or-later
//! Passive observations on the existing stall thread, never the submission
//! thread. A pending fence that has not advanced is a diagnostic lead only.

use super::{HOST, submitting_now};
use std::sync::atomic::Ordering;

#[derive(Default)]
pub(crate) struct Monitor {
    arc: Option<bool>,
    queues: [Progress; 2],
    pressure: Option<u8>,
}

#[derive(Default)]
struct Progress {
    last: Option<(u64, u64)>, // completed value, first observation in ms
    level: u8,
}

#[derive(Debug, PartialEq)]
enum Change {
    Pending(u64),
    Advanced(u64),
}

impl Progress {
    fn observe(&mut self, ms: u64, sent: u64, done: u64) -> Option<Change> {
        if done == u64::MAX {
            *self = Self::default();
            return None;
        }
        if let Some((last, start)) = self.last {
            let age = ms.saturating_sub(start);
            if done == last && sent > done {
                let level = match age {
                    0..300 => 0,
                    300..1000 => 1,
                    _ => 2,
                };
                if level > self.level {
                    self.level = level;
                    return Some(Change::Pending(age));
                }
                return None;
            }
            let reported = self.level > 0 && done > last;
            self.last = (sent > done).then_some((done, ms));
            self.level = 0;
            return reported.then_some(Change::Advanced(age));
        }
        self.last = (sent > done).then_some((done, ms));
        None
    }
}

fn band(previous: Option<u8>, bytes: u64) -> u8 {
    let margin = super::MEMORY_MARGIN;
    let hysteresis = 256 << 20;
    if bytes <= margin || (previous == Some(2) && bytes < margin + hysteresis) {
        2
    } else if bytes < margin + (2 << 30)
        || (previous.is_some_and(|p| p > 0) && bytes < margin + (2 << 30) + hysteresis)
    {
        1
    } else {
        0
    }
}

impl Monitor {
    pub(crate) fn sample(&mut self, frame: u64, ms: u64) {
        let Some(Some(host)) = HOST.get() else { return };
        if !*self.arc.get_or_insert_with(|| host.is_arc_b580()) {
            return;
        }
        let memory = crate::pipeline::avail_memory_headroom();
        if let Some((commit, physical)) = memory {
            let next = band(self.pressure, commit.min(physical));
            if self.pressure.replace(next) != Some(next) {
                tracing::info!(
                    frame,
                    level = next,
                    commit_mib = commit >> 20,
                    ram_mib = physical >> 20,
                    optional_mib = super::optional_copy_budget(memory) >> 20,
                    "Arc: headroom band"
                );
            }
        }
        for (i, state) in self.queues.iter_mut().enumerate() {
            let sent = host.signalled[i].load(Ordering::Acquire);
            // SAFETY: the initialized host owns both queue fences.
            let done = unsafe { host.fences[i].GetCompletedValue() };
            let queue = if i == crate::queues::GRAPHICS {
                "direct"
            } else {
                "compute"
            };
            match state.observe(ms, sent, done) {
                Some(Change::Pending(observed_ms)) => {
                    tracing::warn!(
                        frame, queue, observed_ms, sent, done, memory = ?memory,
                        stage = %submitting_now(), "Arc: outstanding fence unchanged"
                    );
                    // At most two observations per plateau. Do not acquire
                    // the queue lock on normal samples, even with try_lock.
                    let pending = host.arc_pending();
                    if !pending.completed.contains(&u64::MAX) && pending.completed[i] == done {
                        tracing::warn!(
                            frame, queue, observed_ms, oldest = ?pending.oldest[i],
                            lists = ?pending.line_lists, "Arc: pending batch sample"
                        );
                    }
                }
                Some(Change::Advanced(observed_ms)) => {
                    tracing::info!(
                        frame,
                        queue,
                        observed_ms,
                        sent,
                        done,
                        "Arc: fence advanced again"
                    );
                }
                None => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_work_or_normal_progress_never_triggers_a_warning() {
        let mut p = Progress::default();
        assert_eq!(p.observe(0, 9, 9), None);
        assert_eq!(p.observe(5000, 9, 9), None);
        assert_eq!(p.observe(5100, 11, 9), None);
        assert_eq!(p.observe(5500, 15, 10), None);
        assert_eq!(p.observe(6000, 15, 15), None);
    }

    #[test]
    fn a_stalled_queue_warns_twice_then_recovers_or_is_removed() {
        let mut p = Progress::default();
        assert_eq!(p.observe(100, 4, 2), None);
        assert_eq!(p.observe(399, 5, 2), None);
        assert_eq!(p.observe(400, 6, 2), Some(Change::Pending(300)));
        assert_eq!(p.observe(700, 7, 2), None);
        assert_eq!(p.observe(1100, 7, 2), Some(Change::Pending(1000)));
        assert_eq!(p.observe(1500, 7, 2), None);
        assert_eq!(p.observe(1600, 7, 3), Some(Change::Advanced(1500)));
        assert_eq!(p.observe(1900, 7, 3), Some(Change::Pending(300)));
        assert_eq!(p.observe(2100, 7, u64::MAX), None);
        assert_eq!(p.observe(2300, 7, 7), None);
    }

    #[test]
    fn hysteresis_only_affects_diagnostics() {
        let m = 1 << 20;
        assert_eq!(band(None, 6144 * m), 0);
        assert_eq!(band(Some(0), 6143 * m), 1);
        assert_eq!(band(Some(1), 4096 * m), 2);
        assert_eq!(band(Some(2), 4200 * m), 2);
        assert_eq!(band(Some(2), 4400 * m), 1);
        assert_eq!(band(Some(1), 6145 * m), 1);
        assert_eq!(band(Some(1), 6400 * m), 0);
    }
}
