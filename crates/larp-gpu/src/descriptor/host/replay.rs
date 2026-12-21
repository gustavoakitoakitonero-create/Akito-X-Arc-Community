// SPDX-License-Identifier: GPL-3.0-or-later
//! Indexed buffer history, adapted from LarpCity #6873 by ExzoTikStyle
//! (4317541bd9d907effb425cc25cd9991d25666deb). Only submission publishes
//! replacement generations. The oldest live list bounds the history.
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

// The drain may discover a transient placement failure. Clear the signal
// before waiting so a retry from either callback is never lost.
pub(crate) fn handoff(pending: &AtomicBool, settle: impl FnOnce(), drain: impl FnOnce()) {
    if pending.swap(false, Ordering::AcqRel) {
        settle();
        drain();
    }
}
use std::sync::{Arc, Mutex};

pub(crate) type Refresh<T> = (Arc<T>, u64, u64);
struct Change<T> {
    version: u64,
    read: Refresh<T>,
}

struct State<T> {
    lists: BTreeMap<u64, usize>,
    // At most one current replacement per slot, even across repeated changes.
    changes: BTreeMap<u32, Change<T>>,
}

pub(crate) struct Journal<T> {
    state: Mutex<State<T>>,
    version: AtomicU64,
    has_changes: AtomicBool,
}

impl<T> Default for Journal<T> {
    fn default() -> Self {
        Self {
            state: Mutex::new(State {
                lists: BTreeMap::new(),
                changes: BTreeMap::new(),
            }),
            version: AtomicU64::new(0),
            has_changes: AtomicBool::new(false),
        }
    }
}

pub(crate) struct Read<T> {
    log: Arc<Journal<T>>,
    version: u64,
}

impl<T> Journal<T> {
    pub(crate) fn begin(self: &Arc<Self>) -> Read<T> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let version = self.version.load(Ordering::Relaxed);
        *state.lists.entry(version).or_default() += 1;
        Read {
            log: self.clone(),
            version,
        }
    }

    // The calling slot stripe excludes a concurrent descriptor write.
    pub(crate) fn clear_slot(&self, slot: u32) {
        if !self.has_changes.load(Ordering::Acquire) {
            return;
        }
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let old = state.changes.remove(&slot);
        self.has_changes
            .store(!state.changes.is_empty(), Ordering::Release);
        drop(state);
        drop(old);
    }

    pub(crate) fn publish(&self, slot: u32, read: Refresh<T>) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let version = self.version.fetch_add(1, Ordering::Release) + 1;
        let old = if !state.lists.is_empty() {
            self.has_changes.store(true, Ordering::Release);
            state.changes.insert(slot, Change { version, read })
        } else {
            state.changes.remove(&slot)
        };
        drop(state);
        drop(old);
    }
}

impl<T> Read<T> {
    pub(crate) fn belongs_to(&self, log: &Arc<Journal<T>>) -> bool {
        Arc::ptr_eq(&self.log, log)
    }

    // Never advance the recording on submission: a second execution must
    // refresh the same replacement again, even if no new change occurred.
    pub(crate) fn collect(&self, out: &mut Vec<Refresh<T>>) {
        if self.version == self.log.version.load(Ordering::Acquire) {
            return;
        }
        let state = self.log.state.lock().unwrap_or_else(|e| e.into_inner());
        out.extend(
            state
                .changes
                .values()
                .filter(|c| c.version > self.version)
                .map(|c| c.read.clone()),
        );
    }
}

impl<T> Drop for Read<T> {
    fn drop(&mut self) {
        let mut state = self.log.state.lock().unwrap_or_else(|e| e.into_inner());
        let Some(n) = state.lists.get_mut(&self.version) else {
            return;
        };
        *n -= 1;
        if *n != 0 {
            return;
        }
        state.lists.remove(&self.version);
        if state.changes.is_empty() {
            return;
        }
        let oldest = state.lists.keys().next().copied().unwrap_or(u64::MAX);
        // A resource destructor may in turn release other resources.
        let expired: Vec<_> = state
            .changes
            .extract_if(.., |_, c| c.version <= oldest)
            .collect();
        self.log
            .has_changes
            .store(!state.changes.is_empty(), Ordering::Release);
        drop(state);
        drop(expired);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn vk04_handoff_waits_before_publishing_and_preserves_retry() {
        let log = Arc::new(Journal::<i32>::default());
        let list = log.begin();
        let pending = AtomicBool::new(false);
        handoff(&pending, || panic!("idle wait"), || panic!("idle swap"));
        pending.store(true, Ordering::Release);
        let settled = std::cell::Cell::new(false);
        handoff(
            &pending,
            || {
                assert!(log.state.try_lock().is_ok());
                settled.set(true);
            },
            || {
                assert!(settled.get());
                log.publish(7, (Arc::new(1), 16, 4));
                pending.store(true, Ordering::Release);
            },
        );
        assert!(log.has_changes.load(Ordering::Acquire));
        let mut out = Vec::new();
        handoff(&pending, || {}, || list.collect(&mut out));
        assert_eq!(out, [(Arc::new(1), 16, 4)]);
        assert!(!pending.load(Ordering::Acquire));
        drop(list);
        assert!(!log.has_changes.load(Ordering::Acquire));
    }

    #[test]
    fn vk04_replay_multiple_lists_keep_only_latest_per_index() {
        let log = Arc::new(Journal::default());
        let a = log.begin();
        let b = log.begin();
        let old = Arc::new(1);
        log.publish(7, (old.clone(), 32, 16));
        let between = log.begin();
        let mut reads = Vec::new();
        between.collect(&mut reads);
        assert!(reads.is_empty());
        log.publish(7, (Arc::new(2), 48, 16));
        assert_eq!(Arc::strong_count(&old), 1);
        for list in [&a, &a, &b, &between] {
            reads.clear();
            list.collect(&mut reads);
            assert_eq!(reads, [(Arc::new(2), 48, 16)]);
        }
        let new = log.begin();
        assert!(new.belongs_to(&log));
        assert!(!new.belongs_to(&Arc::new(Journal::default())));
        drop((a, b, between));
        assert!(log.state.lock().unwrap().changes.is_empty());
    }

    #[test]
    fn vk04_replay_write_or_null_cancels_only_that_slot() {
        let log = Arc::new(Journal::default());
        let a = log.begin();
        log.publish(3, (Arc::new(10), 0, 4));
        log.publish(9, (Arc::new(11), 4, 4));
        log.clear_slot(3);
        let mut v = Vec::new();
        a.collect(&mut v);
        assert_eq!(v, [(Arc::new(11), 4, 4)]);
        drop(a);
        assert!(log.state.lock().unwrap().changes.is_empty());
    }

    #[test]
    fn vk04_replay_pruning_respects_last_reader_at_each_generation() {
        let log = Arc::new(Journal::default());
        let first = [log.begin(), log.begin()];
        let resource = Arc::new(5);
        log.publish(2, (resource.clone(), 4, 8));
        let second = log.begin();
        log.publish(3, (resource.clone(), 12, 8));
        let [a, b] = first;
        drop(a);
        assert_eq!(Arc::strong_count(&resource), 3);
        drop(b);
        assert_eq!(Arc::strong_count(&resource), 2);
        drop(second);
        assert_eq!(Arc::strong_count(&resource), 1);
        log.publish(4, (resource.clone(), 0, 8));
        assert_eq!(Arc::strong_count(&resource), 1);
    }
}
