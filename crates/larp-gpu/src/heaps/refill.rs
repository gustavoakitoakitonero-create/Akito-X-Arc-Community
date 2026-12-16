// SPDX-License-Identifier: GPL-3.0-or-later
//! B580: merge competing refills of the SAME upload arena, before heap placement.
//! Each arena keeps its own gate. Neither the table nor this mutex is held
//! across the driver call. A stalled owner cannot strand another producer.
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::Duration;

pub(crate) struct Gate(Mutex<bool>, Condvar);

pub(crate) struct Owner<'a>(&'a Gate);

impl Gate {
    pub(crate) const fn new() -> Self {
        Self(Mutex::new(false), Condvar::new())
    }

    pub(crate) fn enabled(&self) -> bool {
        static ENABLED: OnceLock<bool> = OnceLock::new();
        super::arc_pc::coalesce()
            && *ENABLED.get_or_init(|| std::env::var("LARP_ARC_UPLOAD_REFILL").as_deref() == Ok("1"))
    }

    pub(crate) fn enter(&self) -> Option<Owner<'_>> {
        if !self.enabled() { return None; }
        let ticket = self.acquire(super::arc_upload::refill_budget());
        if ticket.is_none() {
            super::arc_upload::STATS[3].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        ticket
    }

    fn acquire(&self, limit: Duration) -> Option<Owner<'_>> {
        let busy = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let (mut busy, _) = self.1.wait_timeout_while(busy, limit, |b| *b)
            .unwrap_or_else(|e| e.into_inner());
        if *busy {
            return None; // timeout: original allocation path, including recheck at installation
        }
        *busy = true;
        Some(Owner(self))
    }
}

impl Drop for Owner<'_> {
    fn drop(&mut self) {
        *self.0.0.lock().unwrap_or_else(|e| e.into_inner()) = false;
        self.0.1.notify_all();
    }
}

#[test]
fn timeout_does_not_steal_and_failed_producer_reopens() {
    let gate = Gate::new();
    let owner = gate.acquire(Duration::ZERO).unwrap();
    assert!(gate.acquire(Duration::from_millis(1)).is_none());
    assert!(gate.acquire(Duration::ZERO).is_none());
    drop(owner);
    assert!(gate.acquire(Duration::ZERO).is_some());
}
