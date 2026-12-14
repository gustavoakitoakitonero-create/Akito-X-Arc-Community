// SPDX-License-Identifier: GPL-3.0-or-later
//! Recover marker candidates even while the submission line is locked.
//! No extra D3D calls, no retained COM objects or title resources. A list
//! identity and marker ordinal are evidence of context, never fault attribution.
use super::super::{HostList, Note, in_flight};
use std::collections::HashMap;
use std::sync::{
    Arc, Mutex, OnceLock, Weak,
    atomic::{AtomicU64, AtomicUsize, Ordering},
};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_AUTO_BREADCRUMB_OP as Op, D3D12_AUTO_BREADCRUMB_OP_SETMARKER as MARK,
};

const LIMIT: usize = 8192;
type Index = Mutex<HashMap<usize, Weak<Entry>>>;
static INDEX: OnceLock<Index> = OnceLock::new();

pub(super) fn enable() {
    INDEX.get_or_init(Index::default);
}

#[derive(Default)]
struct Entry {
    labels: Mutex<Vec<Note>>,
    recording: AtomicU64,
    submission: AtomicU64,
    queue: AtomicUsize,
}

enum Storage {
    Local(Mutex<Vec<Note>>),
    Watched(Arc<Entry>),
}

pub(in crate::host) struct Notes(Storage);

impl std::ops::Deref for Notes {
    type Target = Mutex<Vec<Note>>;
    fn deref(&self) -> &Self::Target {
        match &self.0 {
            Storage::Local(labels) => labels,
            Storage::Watched(entry) => &entry.labels,
        }
    }
}

impl Notes {
    pub(in crate::host) fn new(key: usize) -> Self {
        if let Some(index) = INDEX.get() {
            Self::register(index, key)
        } else {
            Self(Storage::Local(Mutex::default()))
        }
    }

    fn register(index: &Index, key: usize) -> Self {
        // Only at list creation. A stale key is overwritten on address reuse.
        let mut map = index.lock().unwrap_or_else(|e| e.into_inner());
        if map.len() >= LIMIT {
            map.retain(|_, v| v.strong_count() > 0);
        }
        if map.len() >= LIMIT && !map.contains_key(&key) {
            return Self(Storage::Local(Mutex::default()));
        }
        let entry = Arc::new(Entry::default());
        map.insert(key, Arc::downgrade(&entry));
        Self(Storage::Watched(entry))
    }

    fn preparing(&self, id: u64, number: u64, queue: usize) {
        if let Storage::Watched(entry) = &self.0 {
            // Serialized submitter. Publish metadata only with a nonzero recording.
            entry.recording.store(0, Ordering::Release);
            entry.submission.store(number, Ordering::Relaxed);
            entry.queue.store(queue, Ordering::Relaxed);
            entry.recording.store(id, Ordering::Release);
        }
    }

    pub(in crate::host) fn invalidate(&self) {
        if let Storage::Watched(entry) = &self.0 {
            entry.recording.store(0, Ordering::Release);
        }
    }
}

pub(in crate::host) fn preparing(runs: &[&HostList], number: u64, queue: usize) {
    if INDEX.get().is_some() {
        for r in runs {
            r.notes.preparing(r.id(), number, queue);
        }
    }
}

pub(super) fn describe(key: Option<usize>, ops: &[Op], done: usize) -> String {
    context(INDEX.get(), key, ops, done)
}

fn context(index: Option<&Index>, key: Option<usize>, ops: &[Op], done: usize) -> String {
    if done == 0 || done >= ops.len() || ops.len() > super::MAX_HISTORY as usize {
        return "unmatched progress".into();
    }
    let plain = ops[..done].iter().filter(|&&x| x != MARK).count();
    let unknown = |why: &str| {
        format!(
            "without_markers={plain} label_unavailable={why}{}",
            in_flight(ops, &[], done)
        )
    };
    let Some((idx, key)) = index.zip(key) else {
        return unknown("no_index_or_key");
    };
    let Ok(map) = idx.try_lock() else {
        return unknown("index_busy");
    };
    let entry = map.get(&key).and_then(Weak::upgrade);
    drop(map);
    let Some(entry) = entry else {
        return unknown("expired_or_foreign");
    };
    let Ok(labels) = entry.labels.try_lock() else {
        return unknown("labels_busy");
    };
    let id = entry.recording.load(Ordering::Acquire);
    if id == 0 {
        return unknown("not_prepared");
    }
    let n = entry.submission.load(Ordering::Relaxed);
    let queue = entry.queue.load(Ordering::Relaxed);
    if ops.iter().filter(|&&op| op == MARK).count() != labels.len() {
        return unknown("marker_count");
    }
    // Keep only the window in_flight can display, and bound each text.
    let mut near = Vec::new();
    let mut shown = 0;
    for ((i, _), (label, _)) in ops
        .iter()
        .enumerate()
        .filter(|(_, op)| **op == MARK)
        .zip(labels.iter())
    {
        if i + 5 < done {
            continue;
        }
        if i >= done {
            shown += 1;
        }
        if shown > 12 {
            break;
        }
        let clean = label
            .chars()
            .take(512)
            .map(|c| if c.is_control() { ' ' } else { c });
        near.push((i as u32, clean.collect()));
    }
    if entry.recording.load(Ordering::Acquire) != id
        || entry.submission.load(Ordering::Acquire) != n
    {
        return unknown("changed");
    }
    format!(
        "without_markers={plain} candidate_list={id} last_prepared={n} queue={}{}",
        crate::queues::name(queue),
        in_flight(ops, &near, done)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Direct3D12::D3D12_AUTO_BREADCRUMB_OP_EXECUTEINDIRECT as INDIRECT;
    #[test]
    #[ignore = "isolated B580 with DRED compute and debug layer; marker recording only"]
    fn arc_b580_marker_lifetime() {
        use crate::host::{LINE, host};
        use windows::core::Interface;
        let gpu = host().unwrap();
        assert!(gpu.is_arc_b580() && gpu.messages.is_some());
        assert!(INDEX.get().is_some());
        let list = gpu.new_list().unwrap();
        let key = Some(list.list.as_raw() as usize);
        list.compute_marker(|| "own marker A".into());
        list.close();
        preparing(&[&list], 1, crate::queues::GRAPHICS);
        // The breadcrumb history is synthetic. No invalid work, queue wait,
        // device removal or deliberate fault on the physical device.
        let simulated = [MARK, INDIRECT];
        let lock = LINE.lock().unwrap();
        let text = describe(key, &simulated, 1);
        drop(lock);
        assert!(text.contains("[own marker A]"), "{text}");
        let first = list.id();
        list.reset();
        assert_ne!(first, list.id());
        assert!(!describe(key, &simulated, 1).contains("marker A"));
        list.compute_marker(|| "own marker B".into());
        list.close();
        preparing(&[&list], 2, crate::queues::GRAPHICS);
        let second = describe(key, &simulated, 1);
        assert!(second.contains("[own marker B]") && !second.contains("marker A"));
        list.release();
        assert!(!describe(key, &simulated, 1).contains("marker B"));
        drop(list);
        assert!(describe(key, &simulated, 1).contains("expired_or_foreign"));
        assert_eq!(gpu.log_messages(), None);
        eprintln!("B580 physical list, simulated history while LINE held: {text} / {second}");
    }

    #[test]
    fn partial_indirect_preserves_marker_without_flight_line() {
        let idx = Index::default();
        let notes = Notes::register(&idx, 7);
        let mut ops = [INDIRECT; 75];
        ops[67] = MARK;
        notes
            .lock()
            .unwrap()
            .push(("indirect [own-test]".into(), None));
        let report = || context(Some(&idx), Some(7), &ops, 68);
        assert!(report().contains("not_prepared"));
        notes.preparing(18, 99, crate::queues::GRAPHICS);
        let text = report();
        assert!(
            text.contains("without_markers=67 candidate_list=18 last_prepared=99 queue=graphics")
        );
        assert!(text.contains("next unconfirmed op 5 [indirect [own-test]]"));
        let held = notes.lock().unwrap();
        assert!(report().contains("labels_busy"));
        drop(held);
        let held = idx.lock().unwrap();
        assert!(report().contains("index_busy"));
        drop(held);
        notes.invalidate();
        assert!(!report().contains("own-test"));
        drop(notes);
        assert!(report().contains("expired_or_foreign"));
        let replacement = Notes::register(&idx, 7);
        replacement.preparing(19, 100, crate::queues::GRAPHICS);
        assert!(report().contains("marker_count"));
    }
    #[test]
    fn no_label_for_invalid_progress_missing_key_or_wrapped_history() {
        let history = [MARK, INDIRECT];
        assert!(context(None, None, &history, 1).contains("no_index_or_key"));
        for done in [0, 2, usize::MAX] {
            assert_eq!(context(None, None, &history, done), "unmatched progress");
        }
        let wrapped = vec![INDIRECT; 65537];
        assert_eq!(context(None, None, &wrapped, 1), "unmatched progress");
    }
}
