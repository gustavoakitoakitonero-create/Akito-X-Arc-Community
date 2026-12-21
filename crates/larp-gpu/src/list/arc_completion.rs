// SPDX-License-Identifier: GPL-3.0-or-later
//! Called only after the Release store of done and after unlocking inner.
//! Reclamation owns the detached buffers and retained COM references.
#[inline]
pub fn finish(
    wake: bool,
    early: impl FnOnce() -> bool,
    notify: impl FnOnce(),
    recycle: impl FnOnce(),
) {
    if !wake {
        recycle();
    } else if early() {
        notify();
        recycle();
    } else {
        recycle();
        notify();
    }
}

#[test]
fn vk04_closed_list_preserves_one_release_and_one_signal() {
    for (wake, early, expected) in [
        (true, false, "rn"),
        (true, true, "nr"),
        (false, false, "r"),
        (false, true, "r"),
    ] {
        let trace = std::cell::RefCell::new(String::new());
        finish(
            wake,
            || {
                assert!(wake);
                early
            },
            || trace.borrow_mut().push('n'),
            || trace.borrow_mut().push('r'),
        );
        assert_eq!(trace.into_inner(), expected);
    }
}

#[test]
fn vk04_wake_after_publish_can_overlap_reclamation() {
    use std::sync::{
        Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    };
    use std::time::Duration;
    let done = AtomicBool::new(false);
    let moved = Condvar::new();
    let inner = Mutex::new(0);
    let (ready, registered) = mpsc::channel();
    let (tx, rx) = mpsc::channel();
    std::thread::scope(|s| {
        s.spawn(|| {
            let g = inner.lock().unwrap();
            ready.send(()).unwrap();
            let (g, _) = moved
                .wait_timeout_while(g, Duration::from_secs(5), |_| !done.load(Ordering::Acquire))
                .unwrap();
            tx.send(*g).unwrap();
        });
        registered.recv_timeout(Duration::from_secs(3)).unwrap();
        let mut g = inner.lock().unwrap();
        *g = 42;
        done.store(true, Ordering::Release);
        drop(g);
        finish(
            true,
            || true,
            || moved.notify_all(),
            || {
                assert_eq!(rx.recv_timeout(Duration::from_secs(3)).unwrap(), 42);
            },
        );
    });
}
