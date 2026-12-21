// SPDX-License-Identifier: GPL-3.0-or-later
//! Akito X ARC 2026-12-21. WDDM pressure policy adapted from Finesse9x,
//! skuza-oss/vodka PR 4926 fe749194d803f45660dc26ef3e5ebd1a1196b01d.
//! No driver calls, logging, resource frees or other locks under LOOK.
use super::{Figures, LOOK};
use std::sync::OnceLock;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Mode {
    Off,
    Watch,
    Empty,
}
fn policy() -> Mode {
    static MODE: OnceLock<Mode> = OnceLock::new();
    *MODE.get_or_init(|| match std::env::var("AKITO_BM4_SPILL").as_deref() {
        Ok("watch") => Mode::Watch,
        Ok("empty") => Mode::Empty,
        _ => Mode::Off,
    })
}

pub(super) fn enabled(host: &crate::host::Host) -> bool {
    if policy() == Mode::Off {
        return false;
    }
    static ELIGIBLE: OnceLock<bool> = OnceLock::new();
    *ELIGIBLE.get_or_init(|| crate::host::is_intel_vendor() && eligible(host.adapter_memory()))
}

fn eligible(dedicated: u64) -> bool {
    (7 << 30..=17 << 30).contains(&dedicated)
}

pub(super) struct Guard {
    last: Option<u64>,
    streak: u32,
    cooldown: u32,
    pending: bool,
    looks: u64,
    triggers: u64,
}
impl Guard {
    pub(super) const fn new() -> Self {
        Self {
            last: None,
            streak: 0,
            cooldown: 0,
            pending: false,
            looks: 0,
            triggers: 0,
        }
    }
    pub(super) fn observe(&mut self, frame: u64, figures: Option<Figures>) {
        let over = figures.is_some_and(|f| f.system > 0 && f.used > f.system);
        // Resampling in one frame cannot accelerate promotion. A safe sample
        // or missing budget cancels a pending trim even in the same frame.
        if !over {
            self.streak = 0;
            self.pending = false;
        }
        if self.last == Some(frame) {
            return;
        }
        self.last = Some(frame);
        self.looks = self.looks.saturating_add(1);
        let ready = self.cooldown == 0;
        self.cooldown = self.cooldown.saturating_sub(1);
        if !over {
            return;
        }
        self.streak = self.streak.saturating_add(1);
        if self.streak >= 12 && ready && !self.pending {
            self.triggers = self.triggers.saturating_add(1);
            self.pending = true;
        }
    }
    fn take(&mut self, frame: u64) -> Option<u32> {
        if !self.pending || self.last != Some(frame) {
            return None;
        }
        self.pending = false;
        self.cooldown = 30;
        Some(self.streak)
    }
}

// After MIPS has done its regular once-per-frame trim. Release LOOK before
// touching heaps. No nested calls back into the budget sampler or store.
pub(crate) fn service(frame: u64) {
    let mode = policy();
    if mode == Mode::Off {
        return;
    }
    let Some(streak) = LOOK
        .try_lock()
        .ok()
        .and_then(|mut g| g.bm4_guard.take(frame))
    else {
        return;
    };
    let removed = if mode == Mode::Empty {
        crate::heaps::bm4_trim_empty()
    } else {
        None
    };
    tracing::info!(?mode, streak, ?removed, "BM4 WDDM sustained pressure");
}
pub(crate) fn line() {
    let mode = policy();
    if mode == Mode::Off {
        return;
    }
    let Some((looks, triggers, streak)) = LOOK.try_lock().ok().map(|l| {
        let g = &l.bm4_guard;
        (g.looks, g.triggers, g.streak)
    }) else {
        return;
    };
    tracing::info!("BM4 WDDM policy={mode:?} looks={looks} triggers={triggers} streak={streak}");
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample(used: u64) -> Option<Figures> {
        Some(Figures {
            system: 100,
            used,
            budget: 60,
        })
    }
    #[test]
    fn bm4_spill_confirm_on_distinct_frames_then_cool_down() {
        let mut g = Guard::new();
        let mut acted = Vec::new();
        for frame in 1..100 {
            for _ in 0..4 {
                g.observe(frame, sample(101));
            }
            if let Some(n) = g.take(frame) {
                acted.push(n);
            }
        }
        assert_eq!(acted, [12, 43, 74]);
        assert_eq!(g.looks, 99);
        assert_eq!(g.triggers, 3);
    }
    #[test]
    fn bm4_spill_recovers_and_respects_real_budget() {
        let mut g = Guard::new();
        for frame in 1..80 {
            g.observe(frame, sample(100));
        }
        assert_eq!(g.streak, 0);
        for frame in 80..92 {
            g.observe(frame, sample(102));
        }
        assert!(g.pending);
        assert!(g.take(92).is_none());
        g.observe(92, None);
        assert!(g.take(92).is_none());
        for frame in 93..105 {
            g.observe(frame, sample(107));
        }
        g.observe(104, sample(99));
        assert!(g.take(104).is_none());
        for frame in 105..180 {
            g.observe(
                frame,
                Some(Figures {
                    system: 0,
                    used: 2,
                    budget: 0,
                }),
            );
        }
        assert_eq!(g.streak, 0);
        for gib in 0u64..=32 {
            assert_eq!(eligible(gib << 30), (7..=17).contains(&gib));
        }
    }
}
