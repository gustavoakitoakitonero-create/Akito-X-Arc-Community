//! One tracing setup for every binary.
//!
//! Filter with `LARP_LOG` (falls back to `RUST_LOG`), e.g.
//! `LARP_LOG=larp_loader=trace,info`. A plain release build logs info
//! and above whatever the filter asks for; a build with the `diagnostics`
//! feature can log every level and by default logs the layer's own debug
//! lines too.
//!
//! # Levels
//!
//! - `error`: something failed and has consequences the layer cannot
//!   cover (the device is removed, a call with no fallback fails).
//! - `warn`: something went wrong or is not supported and the layer fell
//!   back in a way that may show (a feature refused, a file missing, a view
//!   left null). Once per kind, with a count if it repeats; never for an
//!   expected event.
//! - `info`, what a release build shows: what is running (build, console,
//!   title, device, the settings and switches in effect, the upscaler),
//!   milestones (the world is running, the title exited), and the periodic
//!   frame line with the presents' timing. A few dozen lines at the start,
//!   then a few lines each report.
//! - `debug`, what a diagnostics build shows: the periodic reports of
//!   counters, once-per-kind notes, the debugging switches' states, and
//!   events that come at most a few hundred times a run.
//! - `trace`: one line per object, call or frame beyond that; shown only
//!   when `LARP_LOG` asks for it.
//!
//! # Form
//!
//! - A message starts with its subject and a colon (`copy queue: ...`,
//!   `pipelines: ...`): the thing it is about, in plain words, not the
//!   module, which the target already names.
//! - Then what happened, in plain words. A report says what it counts and
//!   over what (`per frame`, `since the last line`).
//! - Every number has a label and a unit (`sent 12.3 MB/frame`,
//!   `waited 0.4 ms`); identifiers are fields (`hash=...`).
//! - No history and no commentary: no "as before", run names, or why the
//!   code is as it is. That is for comments.
//! - A count that shows a wrong premise when it is not 0 says `expected 0`.
//! - A long report continues on lines indented two spaces; no line much
//!   past 200 characters.

use std::cell::RefCell;
use std::io::Write;
use std::sync::{OnceLock, mpsc};

use tracing_subscriber::EnvFilter;
use tracing_subscriber::filter::LevelFilter;
use tracing_subscriber::fmt::writer::MakeWriterExt;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

thread_local! {
    static REPORT: RefCell<Option<Vec<u8>>> = const { RefCell::new(None) };
}

struct InfoWriter;

impl Write for InfoWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        REPORT.with_borrow_mut(|slot| {
            if let Some(batch) = slot.as_mut() {
                batch.extend_from_slice(buf);
                Ok(buf.len())
            } else {
                std::io::stderr().write(buf)
            }
        })
    }

    fn flush(&mut self) -> std::io::Result<()> {
        REPORT.with_borrow(|slot| {
            if slot.is_some() {
                Ok(())
            } else {
                std::io::stderr().flush()
            }
        })
    }
}

/// Enter an off-thread frame-report batch on the current thread. Pair with
/// [`exit_frame_report`]. Returns `true` if this call owns the outermost batch.
pub fn enter_frame_report() -> bool {
    REPORT.with_borrow_mut(|slot| {
        if slot.is_some() {
            return false;
        }
        *slot = Some(Vec::new());
        true
    })
}

/// Finish an off-thread frame-report batch entered with [`enter_frame_report`].
pub fn exit_frame_report(active: bool) {
    if active
        && let Some(batch) = REPORT.take().filter(|b| !b.is_empty())
    {
        submit(batch);
    }
}

/// Collects informational lines until the guard drops on this thread.
/// A slow log file or launcher pipe must not hold up the next present.
/// Warnings, errors and crash output still go directly to stderr.
/// Adapted from LarpCity #229 (`65de50656`, GPL-3.0-or-later).
#[must_use]
pub fn frame_report() -> impl Drop {
    struct Guard(bool, std::marker::PhantomData<std::rc::Rc<()>>);
    impl Drop for Guard {
        fn drop(&mut self) {
            exit_frame_report(self.0);
        }
    }
    Guard(enter_frame_report(), std::marker::PhantomData)
}

fn submit(batch: Vec<u8>) {
    // Keep at most eight reports queued even if the reader stops entirely.
    const BACKLOG: usize = 8;
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    static OMITTED: AtomicU64 = AtomicU64::new(0);
    static QUEUE: OnceLock<Option<mpsc::SyncSender<Vec<u8>>>> = OnceLock::new();
    let queue = QUEUE.get_or_init(|| {
        let (tx, rx) = mpsc::sync_channel::<Vec<u8>>(BACKLOG);
        std::thread::Builder::new()
            .name("frame reports".into())
            .spawn(move || {
                for report in rx {
                    let _ = std::io::stderr().write_all(&report);
                    let missed = OMITTED.swap(0, Relaxed);
                    if missed != 0 {
                        let _ = writeln!(
                            std::io::stderr(),
                            "frame reports: skipped {missed} reports while stderr was busy"
                        );
                    }
                }
            })
            .ok()
            .map(|_| tx)
    });
    if let Some(queue) = queue {
        if queue.try_send(batch).is_err() {
            OMITTED.fetch_add(1, Relaxed);
        }
    } else {
        let _ = std::io::stderr().write_all(&batch);
    }
}

/// The most verbose level this build can log.
const CAP: LevelFilter = if cfg!(feature = "diagnostics") {
    LevelFilter::TRACE
} else {
    LevelFilter::INFO
};

/// The filter without `LARP_LOG`: info, and in a diagnostics build the
/// debug lines of the layer's own crates (every target starting `larp`).
const DEFAULT: &str = if cfg!(feature = "diagnostics") {
    "info,larp=debug"
} else {
    "info"
};

pub fn init() {
    let filter = std::env::var("LARP_LOG")
        .or_else(|_| std::env::var("RUST_LOG"))
        .ok()
        .and_then(|v| EnvFilter::try_new(v).ok())
        .unwrap_or_else(|| EnvFilter::new(DEFAULT));
    let _ = tracing_subscriber::registry()
        .with(CAP)
        .with(filter)
        .with(
            tracing_subscriber::fmt::layer()
                .with_target(true)
                .with_writer(
                    std::io::stderr
                        .with_filter(|metadata| *metadata.level() != tracing::Level::INFO)
                        .or_else(|| InfoWriter),
                ),
        )
        .try_init();
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    #[test]
    fn nested_frame_reports_keep_one_batch_until_the_outer_scope_ends() {
        let report = super::frame_report();
        let mut writer = super::InfoWriter;
        writer.write_all(b"first").unwrap();
        {
            let _nested = super::frame_report();
            writer.write_all(b"second").unwrap();
        }
        let batch = super::REPORT.take();
        drop(report);
        assert_eq!(batch.as_deref(), Some(b"firstsecond".as_slice()));
        assert!(super::REPORT.take().is_none());
    }
}
