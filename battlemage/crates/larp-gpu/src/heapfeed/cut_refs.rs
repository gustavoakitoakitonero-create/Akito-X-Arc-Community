// SPDX-License-Identifier: GPL-3.0-or-later
//! W. Keep a single COM owner per staging cut for the packed tail.
//! No resource pointer escapes the borrow. Fences, Staging::taken and the
//! queued prefix (including dedicated uploads) still use the M0 code.
use std::sync::{
    OnceLock,
    atomic::{AtomicU64, Ordering::Relaxed},
};

static TOTAL: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

pub(crate) fn enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| {
        cfg!(windows)
            && !cfg!(feature = "diagnostics")
            && crate::host::is_intel()
            && crate::host::host_device_id() == 0xe20b
            && std::env::var("AKITO_BM4_PACK").as_deref() == Ok("hybrid")
            && std::env::var("AKITO_BM4_CUT_REFS").as_deref() == Ok("shared")
    })
}

struct Held<T> {
    slot: usize,
    end: usize,
    resource: T,
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub(crate) struct Region {
    pub(crate) offset: u64,
    pub(crate) at: u64,
    pub(crate) len: u64,
}

pub(crate) struct Batch<T> {
    owners: Vec<Held<T>>,
    rows: Vec<Region>,
    bytes: u64,
}

impl<T> Batch<T> {
    pub(crate) fn new() -> Self {
        Self {
            owners: Vec::new(),
            rows: Vec::new(),
            bytes: 0,
        }
    }
    pub(crate) fn len(&self) -> usize {
        self.rows.len()
    }
    pub(crate) fn bytes(&self) -> u64 {
        self.bytes
    }
    // One continuous span can be split only at the end of a slot. Reserve
    // capacity ahead of copying any bytes. On failure use M's original path.
    pub(crate) fn reserve(&mut self, spans: usize, slots: usize) -> bool {
        if !self.rows.is_empty() || slots == 0 || !(128..=16384).contains(&spans) {
            return false;
        }
        let Some(bound) = spans.checked_add(slots) else {
            return false;
        };
        if self.owners.try_reserve_exact(slots).is_err()
            || self.rows.try_reserve_exact(bound).is_err()
        {
            TOTAL[3].fetch_add(1, Relaxed);
            return false;
        }
        true
    }
    #[inline]
    pub(crate) fn each<'a>(&'a self, mut f: impl FnMut(&'a T, Region)) {
        let mut start = 0;
        for owner in &self.owners {
            for &region in &self.rows[start..owner.end] {
                f(&owner.resource, region);
            }
            start = owner.end;
        }
        debug_assert_eq!(start, self.rows.len());
    }
    pub(crate) fn account(&self) {
        if !self.rows.is_empty() {
            TOTAL[0].fetch_add(1, Relaxed);
            TOTAL[1].fetch_add(self.rows.len() as u64, Relaxed);
            TOTAL[2].fetch_add(self.owners.len() as u64, Relaxed);
        }
    }
}
impl<T: Clone> Batch<T> {
    #[inline]
    pub(crate) fn push(&mut self, slot: usize, resource: &T, offset: u64, at: u64, len: u64) {
        // The caller sets slot from the reservation index, not the arena id.
        // Adjacent cuts in the same arena stay separate.
        match self.owners.last_mut() {
            Some(last) if last.slot == slot => last.end += 1,
            _ => self.owners.push(Held {
                slot,
                end: self.rows.len() + 1,
                resource: resource.clone(),
            }),
        }
        self.bytes += len;
        self.rows.push(Region { offset, at, len });
    }
}
pub(crate) fn report(frames: f64) {
    if !enabled() || frames <= 0.0 {
        return;
    }
    let [batches, rows, owners, failed] = TOTAL.each_ref().map(|c| c.swap(0, Relaxed));
    tracing::info!(
        "BM4 shared cuts frames={frames:.0} batches={batches} rows={rows} owners={owners} reserve_errors={failed}"
    );
}
