// SPDX-License-Identifier: GPL-3.0-or-later
//! Arc host-memory admission. These are estimates, never reservations or GPU fences.
use std::sync::{
    Mutex,
    atomic::{AtomicU64, Ordering::Relaxed},
};
use std::time::Instant;

const M: u64 = 1 << 20;
const G: u64 = 1024 * M;
static BACKGROUND: AtomicU64 = AtomicU64::new(32);
pub(crate) fn background() -> usize {
    BACKGROUND.load(Relaxed) as usize
}

static PENDING: AtomicU64 = AtomicU64::new(0);
static BURN: AtomicU64 = AtomicU64::new(0);
static LAST: Mutex<Option<(Instant, u64)>> = Mutex::new(None);

pub(crate) fn pending_bytes() -> u64 {
    PENDING.load(Relaxed)
}
pub(crate) struct Ticket(u64);
impl Ticket {
    pub(crate) fn new(bytes: u64) -> Self {
        PENDING.fetch_add(bytes, Relaxed);
        Self(bytes)
    }
}
impl Drop for Ticket {
    fn drop(&mut self) {
        PENDING.fetch_sub(self.0, Relaxed);
    }
}

fn forecast(old: u64, decrease: u64, ms: u64) -> u64 {
    // Look one second ahead, decay short bursts instead of latching pressure.
    (decrease.saturating_mul(1000) / ms.max(1))
        .min(2 * G)
        .max(old / 2)
}

fn available(commit: u64, ram: u64, pending: u64, rate: u64) -> u64 {
    let free = commit.saturating_sub(512 * M).saturating_sub(rate);
    free.min(ram.saturating_sub(G)).saturating_sub(pending)
}

pub(crate) fn spare((commit, ram): (u64, u64)) -> u64 {
    available(commit, ram, PENDING.load(Relaxed), BURN.load(Relaxed))
}

pub(crate) fn sweep(commit: u64, ram: u64) -> u64 {
    let last = LAST
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .replace((Instant::now(), commit));
    if let Some((at, prev)) = last {
        BURN.store(
            forecast(
                BURN.load(Relaxed),
                prev.saturating_sub(commit),
                at.elapsed().as_millis() as u64,
            ),
            Relaxed,
        );
    }
    let pending = PENDING.load(Relaxed);
    let rate = BURN.load(Relaxed);
    let surplus = available(commit, ram, pending, rate);
    // Add lanes only after an additional 512 MiB of recovery.
    let before = background();
    let limit = slots(surplus).min(before.max(slots(surplus.saturating_sub(512 * M))));
    BACKGROUND.store(limit as u64, Relaxed);
    let (created, recovered) = crate::pipeline::cache_counts();
    let card = crate::cardmem::recent_figures();
    tracing::info!(commit,ram,pending,rate,surplus,limit,created,recovered,dxgi=?card,"Arc host pressure");
    surplus
}

pub(crate) fn slots(surplus: u64) -> usize {
    // One demand worker always makes progress, including during a failed sample.
    1 + (surplus / (768 * M)).min(31) as usize
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn independent_limits_and_recovery() {
        assert_eq!(available(20 * G, G, 0, 0), 0);
        assert_eq!(available(512 * M, 20 * G, 0, 0), 0);
        assert_eq!(available(3 * G, 10 * G, G, 512 * M), G);
        assert_eq!(available(3 * G, 10 * G, u64::MAX, 0), 0);
        assert_eq!(forecast(0, G, 500), 2 * G);
        assert_eq!(forecast(2 * G, 0, 1000), G);
        assert_eq!(slots(0), 1);
        assert!(slots(8 * G) > slots(2 * G));
    }
}
