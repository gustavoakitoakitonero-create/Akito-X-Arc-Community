//! A completed indexed-buffer sweep belongs to the host heap, not to the
//! device. Other heaps can use the same frame and even the same command list.
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};

#[derive(Default)]
pub(crate) struct BufferPass {
    completed: AtomicU64,
    recording: Mutex<()>,
}

pub(crate) struct Recording<'a> {
    completed: &'a AtomicU64,
    stamp: u64,
    _lock: MutexGuard<'a, ()>,
}

impl BufferPass {
    pub(crate) fn begin(&self, frame: u64) -> Option<Recording<'_>> {
        let stamp = frame.saturating_add(1);
        if self.completed.load(Ordering::Acquire) >= stamp {
            return None;
        }
        let guard = self.recording.lock().unwrap_or_else(|e| e.into_inner());
        (self.completed.load(Ordering::Relaxed) < stamp).then_some(Recording {
            completed: &self.completed,
            stamp,
            _lock: guard,
        })
    }
}

impl Recording<'_> {
    // Only publish after all descriptor writes and deferred refreshes. Dropping
    // an unfinished recording lets another list retry this frame.
    pub(crate) fn finish(self) {
        self.completed.store(self.stamp, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vk04_rebound_heaps_sweep_once_each() {
        let heaps = [BufferPass::default(), BufferPass::default()];
        let mut seen = Vec::new();
        for index in [0, 1, 0, 1] {
            if let Some(pass) = heaps[index].begin(9398) {
                seen.push(index);
                pass.finish();
            }
        }
        assert_eq!(seen, [0, 1]);
        assert!(heaps[0].begin(9397).is_none());
        heaps[1].begin(9399).unwrap().finish();
        heaps[0].begin(9399).unwrap().finish();
    }

    #[test]
    fn vk04_aborted_sweep_does_not_publish_or_outlive_heap() {
        let mut heap = BufferPass::default();
        drop(heap.begin(0).unwrap());
        heap.begin(0).unwrap().finish();
        assert!(heap.begin(0).is_none());
        heap = BufferPass::default();
        heap.begin(0).unwrap().finish();
    }

    #[test]
    fn vk04_concurrent_recorders_wait_for_publication() {
        let heap = BufferPass::default();
        let value = AtomicU64::new(0);
        std::thread::scope(|scope| {
            let first = heap.begin(11).unwrap();
            let other = scope.spawn(|| {
                assert!(heap.begin(11).is_none());
                assert_eq!(value.load(Ordering::Relaxed), 7);
            });
            assert_eq!(heap.completed.load(Ordering::Relaxed), 0);
            value.store(7, Ordering::Relaxed);
            first.finish();
            other.join().unwrap();
        });
    }
}
