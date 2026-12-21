// SPDX-License-Identifier: GPL-3.0-or-later
//! Stripe9332 only. Charge all pages once, while the usual optional budget
//! is available. Lease distinct destinations until normal list retirement.
//! No waits, allocations, new descriptors or full image exports on fallback.
use super::{ID3D12Resource, LANE, OnceLock, Pool, Reservation, host};
use std::sync::atomic::{
    AtomicU32,
    Ordering::{Acquire, Relaxed, Release},
};

const DEPTH: usize = 2;
const INPUT: usize = 4;
const SLOTS: usize = DEPTH + INPUT + 12;
const Z_BYTES: usize = 1280 * 720 * 4;
const SMALL: usize = 2 * LANE;
const PAGE: usize = 65536;
const fn aligned(n: usize) -> usize {
    n.div_ceil(65536) * 65536
}
const TOTAL: usize = DEPTH * aligned(Z_BYTES) + (SLOTS - DEPTH) * aligned(SMALL);
const _: () = assert!(TOTAL <= 9 << 20 && SLOTS < 32 && SMALL <= 65536);

struct Bank {
    _charge: Reservation,
    buffers: Vec<ID3D12Resource>,
    busy: AtomicU32,
}
static BANK: OnceLock<Option<Bank>> = OnceLock::new();

pub(super) fn ready() -> bool {
    matches!(BANK.get(), Some(Some(_)))
}

pub(crate) fn prepare(gpu: &host::Host) {
    static READY: std::sync::Once = std::sync::Once::new();
    READY.call_once(|| {
        if std::env::var("LARP_ARC_STRIPE_POOL").as_deref() != Ok("bounded-v1")
            || !crate::host::arc_args::mesh_input::stripe_9332()
            || !super::enabled()
            || !gpu.is_arc_b580()
        {
            return;
        }
        let bank = BANK.get_or_init(|| {
            // Leave the ordinary optional path its own headroom. A failed
            // partial setup drops both the buffers and their entire charge.
            let room = crate::pipeline::avail_memory_headroom();
            if host::optional_copy_budget(room) < super::CAP as u64 {
                return None;
            }
            let charge = Reservation::take(TOTAL)?;
            let mut buffers = Vec::with_capacity(SLOTS);
            for i in 0..SLOTS {
                let bytes = if i < DEPTH { Z_BYTES } else if super::bridge::v3() { PAGE } else { SMALL };
                buffers.push(gpu.read_back_buffer(Pool::Diagnostics, bytes as u64)?);
            }
            Some(Bank {
                _charge: charge,
                buffers,
                busy: AtomicU32::new(0),
            })
        });
        tracing::info!(
            ready = bank.is_some(),
            bytes = TOTAL,
            slots = SLOTS,
            "Arc stripe reserved slots"
        );
    });
}
fn mask(bytes: usize, depth: bool, draw: bool) -> u32 {
    let (a, b) = match (bytes, depth, draw) {
        (Z_BYTES, true, false) => (0, DEPTH),
        // Only the two possible final-row sizes of the 1120x624 depth plane.
        (2_875_264 | 2_875_392, true, false) if super::bridge::v3() => (0, DEPTH),
        (PAGE, false, false) if super::bridge::v3() => (DEPTH, DEPTH + INPUT),
        (PAGE, false, true) if super::bridge::v3() => (DEPTH + INPUT, SLOTS),
        (SMALL, false, false) => (DEPTH, DEPTH + INPUT),
        (SMALL, false, true) => (DEPTH + INPUT, SLOTS),
        _ => return 0,
    };
    (1 << b) - (1 << a)
}
fn claim(busy: &AtomicU32, allowed: u32) -> Option<u32> {
    let prev = busy
        .fetch_update(Acquire, Relaxed, |used| {
            let free = allowed & !used;
            (free != 0).then_some(used | (free & free.wrapping_neg()))
        })
        .ok()?;
    Some((allowed & !prev).trailing_zeros())
}
pub(super) fn take(bytes: usize, depth: bool, draw: bool) -> Option<(Reservation, ID3D12Resource)> {
    let bank = BANK.get()?.as_ref()?;
    let slot = claim(&bank.busy, mask(bytes, depth, draw))?;
    Some((Reservation::Slot(slot), bank.buffers[slot as usize].clone()))
}
pub(super) fn retire(slot: u32) {
    if let Some(Some(bank)) = BANK.get() {
        let prior = bank.busy.fetch_and(!(1 << slot), Release);
        debug_assert_ne!(prior & (1 << slot), 0);
    }
}
#[test]
fn arc_stripe_lease_exclusion() {
    let used = AtomicU32::new(0);
    for (bytes, depth, draw, n) in [
        (SMALL, false, true, 12),
        (Z_BYTES, true, false, 2),
        (SMALL, false, false, 4),
    ] {
        let m = mask(bytes, depth, draw);
        for _ in 0..n {
            assert!(claim(&used, m).is_some());
        }
        assert_eq!(claim(&used, m), None);
    }
    assert_eq!(used.load(Relaxed).count_ones() as usize, SLOTS);
    assert_eq!(
        mask(Z_BYTES, true, true) | mask(Z_BYTES * 2, true, false) | mask(SMALL, true, false),
        0
    );
    used.fetch_and(!2, Release);
    assert_eq!(claim(&used, mask(SMALL, false, true)), None);
    assert_eq!(claim(&used, mask(Z_BYTES, true, false)), Some(1));
    assert_eq!(
        host::optional_copy_budget(Some((3695 << 20, 11243 << 20))),
        0
    );
    assert_eq!(host::optional_copy_budget(None), 0);
}

#[test]
#[ignore = "requires B580 and the bounded Stripe9332 profile"]
fn arc_stripe_b580_lease_lifetime() {
    use windows::core::Interface;
    let gpu = host::host().unwrap();
    prepare(gpu);
    let bank = BANK.get().unwrap().as_ref().unwrap();
    let held: Vec<_> = (0..DEPTH)
        .map(|_| take(Z_BYTES, true, false).unwrap())
        .collect();
    assert_ne!(held[0].1.as_raw(), held[1].1.as_raw());
    assert!(take(Z_BYTES, true, false).is_none());
    let inputs: Vec<_> = (0..INPUT)
        .map(|_| take(SMALL, false, false).unwrap())
        .collect();
    let draws: Vec<_> = (0..12).map(|_| take(SMALL, false, true).unwrap()).collect();
    assert!(take(SMALL, false, false).is_none() && take(SMALL, false, true).is_none());
    let mut ids = std::collections::HashSet::new();
    for (_, r) in held.iter().chain(&inputs).chain(&draws) {
        assert!(ids.insert(r.as_raw() as usize));
    }
    drop((held, inputs, draws));
    assert_eq!(bank.busy.load(Relaxed), 0);
    for _ in 0..256 {
        assert!(take(Z_BYTES, true, false).is_some());
    }
    assert_eq!(bank.busy.load(Relaxed), 0);
    assert_eq!(super::USED.load(Relaxed), TOTAL);
    println!("B580 slots={SLOTS} distinct, aligned charge={TOTAL}, cycles=256");
}

#[cfg(test)]
pub(super) fn assert_idle() {
    let expected = if let Some(Some(bank)) = BANK.get() {
        assert_eq!(bank.busy.load(Relaxed), 0);
        TOTAL
    } else {
        0
    };
    assert_eq!(super::USED.load(Relaxed), expected);
}
