// SPDX-License-Identifier: GPL-3.0-or-later
//! Numeric snapshots for the Arc QA windows. Never look up guest objects here:
//! a set may have closed to new users while its first list is still valid.
use super::{Live, Resolved, heap};
use std::collections::HashMap;
use std::sync::Mutex;

#[derive(Copy, Clone, Default, Debug, PartialEq, Eq)]
pub(crate) struct Snapshot {
    // Odd when occupied, even after retirement. No two live incarnations
    // of a slot share a number in an observation.
    pub(crate) serial: u64,
    pub(crate) set: u64,
    pub(crate) stamp: u64,
    pub(crate) buffer: u64,
    pub(crate) offset: u64,
    pub(crate) extent: u64,
}

impl Snapshot {
    pub(crate) fn active(self) -> bool {
        self.serial % 2 == 1
    }
    pub(crate) fn comparable(self, other: Self) -> Option<bool> {
        (self.active() && other.active() && self.extent != 0 && other.extent != 0).then(|| {
            (self.buffer, self.offset, self.extent) == (other.buffer, other.offset, other.extent)
        })
    }
}

pub(super) struct Bank {
    base: u32,
    entries: Box<[Mutex<Snapshot>]>,
}

impl Bank {
    pub(super) fn new(base: u32, count: u32) -> Self {
        Self {
            base,
            entries: (0..count)
                .map(|_| Mutex::new(Snapshot::default()))
                .collect(),
        }
    }

    // At this point the assigned slot is private. The metadata is published
    // before the staged handle can be copied into a table.
    pub(super) fn install(&self, slot: u32, set: u64, stamp: u64, source: Option<&Resolved>) {
        let mut entry = self.entries[slot as usize]
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let serial = entry
            .serial
            .wrapping_add(if entry.active() { 2 } else { 1 });
        let mut next = Snapshot {
            serial,
            set,
            stamp,
            ..Default::default()
        };
        if let Some((shadow, at, len)) = source
            && let Some(off) = shadow.offset_in(*at)
        {
            next.buffer = shadow.id();
            next.offset = off;
            next.extent = *len;
        }
        *entry = next;
    }

    pub(super) fn retire(&self, slot: u32) {
        let mut entry = self.entries[slot as usize]
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if entry.active() {
            entry.serial = entry.serial.wrapping_add(1);
        }
    }

    fn read(&self, index: u32) -> Option<Snapshot> {
        let cell = self.entries.get(index.checked_sub(self.base)? as usize)?;
        Some(*cell.lock().unwrap_or_else(|e| e.into_inner()))
    }
}

#[derive(Default)]
pub(super) struct Samples {
    first: HashMap<u32, u64>,
    list: u64,
    repeated_changes: u32,
    inactive: u32,
}

impl Samples {
    fn sample(&mut self, list: u64, index: u32, snapshot: Snapshot) {
        if self.first.is_empty() {
            self.list = list;
        }
        if !snapshot.active() {
            self.inactive += 1;
        }
        let first = self.first.entry(index).or_insert(snapshot.serial);
        if *first != snapshot.serial {
            self.repeated_changes += 1;
        }
    }
    fn changed(&self, bank: &Bank) -> usize {
        self.first
            .iter()
            .filter(|(idx, serial)| bank.read(**idx).is_none_or(|s| s.serial != **serial))
            .count()
    }
}

pub(crate) fn current(index: u32) -> Option<Snapshot> {
    heap()?.bank.as_ref()?.read(index)
}

impl Live {
    pub(crate) fn observe(&self, list: u64, index: u32) -> Option<Snapshot> {
        if self.serial() == 0 {
            return None;
        }
        let snapshot = current(index)?;
        let mut watch = self.1.lock().unwrap_or_else(|e| e.into_inner());
        watch
            .get_or_insert_with(Default::default)
            .sample(list, index, snapshot);
        Some(snapshot)
    }

    // While the list still protects its slots, before ORDER can return them.
    // The first list ID is an anchor only: one Live may span continuation lists.
    pub(super) fn finish_observations(&mut self) {
        let Some(samples) = self.1.get_mut().unwrap_or_else(|e| e.into_inner()).take() else {
            return;
        };
        let Some(bank) = heap().and_then(|h| h.bank.as_ref()) else {
            return;
        };
        let changed = samples.changed(bank);
        tracing::info!(
            live = self.serial(),
            first_list = samples.list,
            distinct = samples.first.len(),
            inactive = samples.inactive,
            changed_during = samples.repeated_changes,
            changed_at_end = changed,
            "Arc staged list retirement"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arc_slot_audit_detects_recycling_and_excludes_unrelated_activity() {
        let bank = Bank::new(400, 2);
        assert_eq!(bank.read(399), None);
        assert_eq!(bank.read(402), None);
        assert_eq!(bank.read(0x8000_0001), None);
        let mut s = Samples::default();
        bank.install(0, 7, 33, None);
        s.sample(11, 400, bank.read(400).unwrap());
        bank.install(1, 7, 33, None);
        bank.retire(1);
        assert_eq!(s.changed(&bank), 0);
        bank.retire(0);
        s.sample(12, 400, bank.read(400).unwrap());
        assert_eq!(s.inactive, 1);
        bank.install(0, 7, 33, None);
        s.sample(13, 400, bank.read(400).unwrap());
        assert_eq!((s.changed(&bank), s.repeated_changes, s.list), (1, 2, 11));
    }

    #[test]
    fn arc_slot_range_is_distinct_from_contact_with_the_same_bytes() {
        let a = Snapshot {
            serial: 1,
            set: 5,
            stamp: 43,
            buffer: 1,
            offset: 167222736,
            extent: 294914,
        };
        let b = Snapshot {
            serial: 21,
            set: 9,
            stamp: 48,
            ..a
        };
        assert_eq!(a.comparable(b), Some(true));
        assert_eq!(
            a.comparable(Snapshot {
                offset: 167517650,
                ..b
            }),
            Some(false)
        );
        assert_eq!(a.comparable(Snapshot { buffer: 2, ..b }), Some(false));
        assert_eq!(a.comparable(Snapshot { extent: 0, ..b }), None);
        assert_eq!(a.comparable(Snapshot { serial: 22, ..b }), None);
    }
}
