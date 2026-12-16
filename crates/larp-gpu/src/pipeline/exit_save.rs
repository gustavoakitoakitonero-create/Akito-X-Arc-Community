// SPDX-License-Identifier: GPL-3.0-or-later
// Akito X Arc adaptation of vanya890's LarpCity #6527 (b0a29b75).
// Serialize exit paths without waiting indefinitely on the periodic list writer.
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::Duration;

#[derive(Default)]
struct ExitSave {
    state: Mutex<State>,
    wake: Condvar,
}

#[derive(Default, Copy, Clone, Debug, Eq, PartialEq)]
enum State {
    #[default]
    Idle,
    Writing,
    Saved,
    Failed,
}

impl ExitSave {
    fn run(self: &Arc<Self>, budget: Duration, job: impl FnOnce() -> bool + Send + 'static) -> State {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if matches!(*guard, State::Idle | State::Failed) {
            *guard = State::Writing;
            let gate = Arc::clone(self);
            let spawn = std::thread::Builder::new().name("arc-exit-cache".into()).spawn(move || {
                let saved = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job)).unwrap_or(false);
                let mut state = gate.state.lock().unwrap_or_else(|e| e.into_inner());
                *state = if saved { State::Saved } else { State::Failed };
                gate.wake.notify_all();
            });
            if spawn.is_err() {
                *guard = State::Failed;
                self.wake.notify_all();
            }
        }
        let (state, _) = self.wake.wait_timeout_while(guard, budget, |s| *s == State::Writing)
            .unwrap_or_else(|e| e.into_inner());
        *state
    }
}

pub(super) fn finish() {
    static SAVE: OnceLock<Arc<ExitSave>> = OnceLock::new();
    let status = SAVE.get_or_init(Arc::default).run(Duration::from_secs(4), || {
        let drained = super::blobs::end();
        super::blobs::save_created() && drained
    });
    if status != State::Saved {
        tracing::warn!(?status, "pipeline exit save incomplete");
    }
}

#[test]
fn arc_exit_persistence() {
    use super::{blobs, created};
    use std::{env, fs, process::Command};
    const OLD: &str = "123456789abcdef0123456789abcdef0";
    const NEW: &str = "631f639ab34e5cafc776d00657c634bc";
    const DIR: &str = "ARC_TEST_EXIT_PSO_DIR";
    if let Some(dir) = env::var_os(DIR) {
        blobs::use_pipeline_cache(dir.into());
        if env::var("ARC_TEST_EXIT_PHASE").as_deref() == Ok("save") {
            created::note_quad(NEW);
            created::note_drawn(NEW);
            finish();
            assert!(!created::waiting());
        } else {
            for keys in [created::drawn(), created::quads()] {
                assert_eq!(keys.len(), 2);
                assert!(keys.contains(NEW) && keys.contains(OLD));
            }
        }
        return;
    }

    // Separate processes avoid reusing a OnceLock or the writer's in-memory map.
    let dir = env::temp_dir().join(format!("arc-pso-{}-{:x}", std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("quad-pipelines.txt"), OLD).unwrap();
    fs::write(dir.join("drawn-pipelines.txt"), format!("{OLD}\r\npartial").into_bytes()
        .into_iter().chain([0xff]).collect::<Vec<_>>()).unwrap();
    for phase in ["save", "reload"] {
        let out = Command::new(env::current_exe().unwrap())
            .args(["--exact", "pipeline::exit_save::arc_exit_persistence", "--test-threads=1"])
            .env(DIR, &dir).env("ARC_TEST_EXIT_PHASE", phase).output().unwrap();
        let log = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success() && log.contains("1 passed"), "{log} {}", String::from_utf8_lossy(&out.stderr));
    }
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn one_writer_bounded_wait_and_retry() {
    let gate = Arc::new(ExitSave::default());
    let (tx, rx) = std::sync::mpsc::channel();
    let timeout = Duration::from_secs(3);
    assert_eq!(gate.run(Duration::ZERO, move || rx.recv_timeout(timeout).is_ok()), State::Writing);
    assert_eq!(gate.run(Duration::from_millis(2), || false), State::Writing);
    tx.send(()).unwrap();
    assert_eq!(gate.run(timeout, || false), State::Saved);
    assert_eq!(gate.run(timeout, || false), State::Saved);
    let retry = Arc::new(ExitSave::default());
    assert_eq!(retry.run(timeout, || false), State::Failed);
    assert_eq!(retry.run(timeout, || true), State::Saved);
}
