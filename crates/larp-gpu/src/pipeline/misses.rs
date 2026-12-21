//! Bounded attribution of the existing PSO miss counters. Never wait for
//! diagnostics on a recording thread and never ask the compiler a second time.
use super::{Mutex, OnceLock};
use crate::draw::RequestKind;
use crate::list::IndirectDrop;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

const MAX_KEYS: usize = 128;
type Key = ([u8; 32], RequestKind, IndirectDrop);

#[derive(Default)]
struct Misses {
    counts: Mutex<std::collections::HashMap<Key, u64>>,
    omitted: AtomicU64,
}

impl Misses {
    fn record(&self, key: Option<&str>, kind: RequestKind, reason: IndirectDrop) {
        let Some(key) = key.and_then(|s| <[u8; 32]>::try_from(s.as_bytes()).ok()) else {
            self.omitted.fetch_add(1, Relaxed);
            return;
        };
        if let Ok(mut counts) = self.counts.try_lock() {
            let id = (key, kind, reason);
            if let Some(count) = counts.get_mut(&id) {
                *count += 1;
                return;
            }
            if counts.len() < MAX_KEYS {
                counts.insert(id, 1);
                return;
            }
        }
        self.omitted.fetch_add(1, Relaxed);
    }

    fn take(&self) -> (std::collections::HashMap<Key, u64>, u64) {
        let mut counts = self.counts.lock().unwrap_or_else(|e| e.into_inner());
        (std::mem::take(&mut *counts), self.omitted.swap(0, Relaxed))
    }
}

static MISSES: OnceLock<Misses> = OnceLock::new();

pub(super) fn record(key: Option<&str>, kind: RequestKind, reason: IndirectDrop) {
    MISSES
        .get_or_init(Misses::default)
        .record(key, kind, reason);
}

pub(crate) fn report() {
    let Some(misses) = MISSES.get() else { return };
    let (counts, omitted) = misses.take();
    for ((key, kind, reason), count) in counts {
        // Pipeline keys are ASCII hex produced by key_of().
        if let Ok(guest_key) = std::str::from_utf8(&key) {
            tracing::info!(guest_key, ?kind, ?reason, count, "Arc PSO misses by key");
        }
    }
    if omitted != 0 {
        tracing::info!(omitted, "Arc PSO misses without attribution");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use IndirectDrop::*;
    use RequestKind::*;
    const ID: &str = "7dac7235b8cfd2ad179bb6df0ed74fab";

    #[test]
    fn vk04_miss_classes_and_intervals_are_independent() {
        let misses = Misses::default();
        for _ in 0..682 {
            misses.record(Some(ID), Mesh, PipelinePending);
        }
        misses.record(Some(ID), Graphics, PipelinePending);
        misses.record(Some(ID), Indirect, PipelinePending);
        misses.record(Some(ID), Mesh, PipelineBecameReady);
        misses.record(Some(ID), Compute, PipelineRefused);
        let (out, omitted) = misses.take();
        assert_eq!(omitted, 0);
        assert_eq!(out.len(), 5);
        assert_eq!(
            out[&(ID.as_bytes().try_into().unwrap(), Mesh, PipelinePending)],
            682
        );
        assert_eq!(out.values().sum::<u64>(), 686);
        assert!(misses.take().0.is_empty());
    }

    #[test]
    fn vk04_miss_contention_and_overflow_are_visible() {
        let misses = Misses::default();
        {
            let _guard = misses.counts.lock().unwrap();
            misses.record(Some(ID), Mesh, PipelinePending);
        }
        misses.record(None, Mesh, NoPipeline);
        for i in 0..=MAX_KEYS {
            misses.record(Some(&format!("{i:032x}")), Graphics, PipelinePending);
        }
        misses.record(Some(&format!("{:032x}", 0)), Graphics, PipelinePending);
        let (out, omitted) = misses.take();
        assert_eq!(out.len(), MAX_KEYS);
        assert_eq!(out.values().sum::<u64>(), MAX_KEYS as u64 + 1);
        assert_eq!(omitted, 3);
        assert_eq!(misses.take().1, 0);
    }
}
