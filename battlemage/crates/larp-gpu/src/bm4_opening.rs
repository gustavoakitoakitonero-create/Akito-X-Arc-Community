// SPDX-License-Identifier: GPL-3.0-or-later
//! Bounded startup pool. Only fresh, empty DIRECT lists go in. Their first
//! Reset/Close happens off the first world frame, without a queue submission.
use super::Idle;
use std::sync::{
    Mutex, Once,
    atomic::{AtomicUsize, Ordering},
};
use std::time::{Duration, Instant};

static RESERVE: Mutex<Vec<Idle>> = Mutex::new(Vec::new());
static LEFT: AtomicUsize = AtomicUsize::new(0);
const MIB: u64 = 1024 * 1024;
const MAX: usize = 128;
const BUDGET: Duration = Duration::from_millis(180);

fn room(available: Option<u64>, start: u64, now: u64, elapsed: Duration) -> bool {
    available.is_some_and(|x| x >= 6144 * MIB)
        && start > 0
        && now > 0
        && now < 26 * 1024 * MIB
        && now.saturating_sub(start) < 256 * MIB
        && elapsed < BUDGET
}

pub(crate) fn prepare() {
    if std::env::var("AKITO_BM4_OPENING_LISTS").as_deref() != Ok("128")
        || std::env::var_os("LARP_PRELOAD").is_some()
        || std::env::var_os("LARP_ALLOCATOR_PER_LIST").is_some()
        || std::env::var_os("LARP_COMMAND_MEMORY").is_some()
        || !cfg!(windows)
        || !crate::host::is_intel()
        || crate::host::host_device_id() != 0xe20b
        || !super::keep_command_memory()
    {
        return;
    }
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let Some(host) = crate::host::host() else {
            return;
        };
        let clock = Instant::now();
        let before = crate::host::private_bytes();
        let mut leases = Vec::with_capacity(MAX);
        let mut pending = Vec::with_capacity(MAX);
        let mut reason = "ready";
        for _ in 0..MAX {
            if !room(
                crate::host::available_physical_ram(),
                before,
                crate::host::private_bytes(),
                clock.elapsed(),
            ) {
                reason = "budget";
                break;
            }
            match host.bm4_empty_list() {
                Ok((list, lease)) => {
                    // Hold one exclusive allocator per list, until every
                    // recording in this group is closed. No GPU work exists.
                    leases.push(lease);
                    pending.push(Idle::released(list));
                }
                Err(e) => {
                    tracing::warn!(error=%e,"BM4 opening empty DIRECT list creation failed");
                    reason = "device_error";
                    break;
                }
            }
        }
        drop(leases);
        let n = pending.len();
        *RESERVE.lock().unwrap_or_else(|e| e.into_inner()) = pending;
        LEFT.store(n, Ordering::Release);
        tracing::info!(
            "BM4 opening ready={n} reason={reason} private_delta={} us={} submitted=0",
            crate::host::private_bytes().saturating_sub(before),
            clock.elapsed().as_micros()
        );
    });
}

// Prefer the normal idle pool. A single, finite reserve is only consulted
// where the original path would otherwise allocate. Never wait for warm-up.
pub(super) fn take() -> Option<crate::host::HostList> {
    if LEFT.load(Ordering::Acquire) == 0 {
        return None;
    }
    let (item, left) = {
        let mut batch = RESERVE.lock().unwrap_or_else(|e| e.into_inner());
        let item = batch.pop()?;
        LEFT.store(batch.len(), Ordering::Release);
        (item, batch.len())
    };
    if left % 32 == 0 {
        tracing::info!("BM4 opening remaining={left}");
    }
    Some(item.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bm4_opening_requires_memory_and_time() {
        let ok = Some(6144 * MIB);
        assert!(room(ok, MIB, 2 * MIB, Duration::ZERO));
        assert!(!room(None, MIB, 2 * MIB, Duration::ZERO));
        assert!(!room(Some(6144 * MIB - 1), MIB, 2 * MIB, Duration::ZERO));
        assert!(!room(ok, 0, MIB, Duration::ZERO));
        assert!(!room(ok, MIB, 0, Duration::ZERO));
        assert!(!room(ok, MIB, 257 * MIB, Duration::ZERO));
        assert!(!room(ok, 26 * 1024 * MIB, 26 * 1024 * MIB, Duration::ZERO));
        assert!(!room(ok, MIB, MIB, BUDGET));
    }
    #[test]
    #[ignore = "isolated native B580 only"]
    fn bm4_opening_b580_round_trip_without_submission() {
        let host = crate::host::host().unwrap();
        assert!(crate::host::is_intel() && crate::host::host_device_id() == 0xe20b);
        assert!(take().is_none());
        prepare();
        let n = LEFT.load(Ordering::Acquire);
        assert!((1..=MAX).contains(&n));
        let start = Instant::now();
        let mut holding = Vec::with_capacity(n);
        while let Some(list) = take() {
            assert!(list.released() && list.is_title());
            list.open();
            list.close();
            holding.push(list);
        }
        let micros = start.elapsed().as_micros();
        assert_eq!(holding.len(), n);
        for list in holding {
            list.release();
            assert!(list.released());
        }
        prepare();
        assert!(take().is_none());
        let _ = host;
        eprintln!(
            "B580 opening roundtrip lists={n} reset_close_us={micros} remaining=0 submissions=0"
        );
    }
}
