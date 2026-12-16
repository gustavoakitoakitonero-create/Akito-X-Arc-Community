// SPDX-License-Identifier: GPL-3.0-or-later
//! B580 QA. Limit optional PC backing under commit or RAM pressure.
//! Does not change admission, residency, or lifetimes of live pieces.
use super::{Kind, pools, release, spare_idle};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

const PC: [Kind; 3] = [Kind::Upload, Kind::ReadBack, Kind::Shared];
static TRACK: AtomicBool = AtomicBool::new(false);
static SMALL: AtomicBool = AtomicBool::new(false);
static LOW: AtomicBool = AtomicBool::new(false);

// QA only. Do not latch a policy during device creation.
pub(super) fn coalesce() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    if let Some(on) = ENABLED.get() {
        return *on;
    }
    let Some(arc) = crate::host::initialized_arc_b580() else { return false };
    *ENABLED.get_or_init(|| {
        let on = arc && std::env::var("LARP_ARC_PC_GROW").as_deref() == Ok("1");
        if on {
            tracing::info!("B580: coalescing concurrent PC heap growth");
        }
        on
    })
}

#[cfg(test)]
static DONE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[derive(Clone, Copy, Debug, PartialEq)]
enum Mode {
    Trim,
    Small,
    Both,
    Adaptive,
}

pub(super) fn track_idle() -> bool {
    TRACK.load(Relaxed)
}

pub(super) fn compact() -> bool {
    SMALL.load(Relaxed)
}

fn policy() -> Option<Mode> {
    static MODE: OnceLock<Option<Mode>> = OnceLock::new();
    if let Some(v) = MODE.get() {
        return *v;
    }
    let arc = crate::host::initialized_arc_b580()?;
    *MODE.get_or_init(|| {
        if !arc {
            return None;
        }
        match std::env::var("LARP_ARC_PC_SPARES").as_deref() {
            Ok("trim") => Some(Mode::Trim),
            Ok("small") => Some(Mode::Small),
            Ok("both") => Some(Mode::Both),
            Ok("adaptive") | Err(std::env::VarError::NotPresent) => Some(Mode::Adaptive),
            _ => None,
        }
    })
}

fn pressure(previous: bool, commit: u64, ram: u64) -> bool {
    commit.min(ram) < if previous { 10 << 30 } else { 8 << 30 }
}

// One sample per sweep. Never query the OS under a pager or texture lock.
// Lower only *optional* retention; required allocations follow the normal path.
static RETENTION: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Retention {
    pub(crate) copies: u64,
    pub(crate) mips: u64,
    pub(crate) idle_ms: u64,
    pub(crate) arena: u64,
}

fn limits(level: u8) -> Retention {
    match level {
        2 => Retention { copies: 0, mips: 32 << 20, idle_ms: 2_000, arena: 0 },
        1 => Retention { copies: 64 << 20, mips: 128 << 20, idle_ms: 5_000, arena: 32 << 20 },
        _ => Retention { copies: u64::MAX, mips: u64::MAX, idle_ms: 10_000, arena: u64::MAX },
    }
}

pub(crate) fn retention() -> Retention {
    limits(RETENTION.load(Relaxed))
}

fn retention_level(old: u8, surplus: u64) -> u8 {
    let mib = surplus >> 20;
    if mib < 1536 || (old == 2 && mib < 2560) {
        2
    } else if mib < 4096 || (old != 0 && mib < 5120) {
        1
    } else {
        0
    }
}

fn trim(now: u64) -> [u64; 3] {
    // The heap may be reused between samples. Both the emptiness check and
    // removal are serialized with take/put_back. Never call COM under POOLS.
    let retired = {
        let mut pools = pools();
        PC.map(|kind| {
            pools[kind as usize]
                .heaps
                .iter_mut()
                .find(|slot| {
                    slot.as_ref()
                        .is_some_and(|h| h.empty() && spare_idle(h.empty_since, now))
                })
                .and_then(Option::take)
        })
    };
    let bytes = retired
        .each_ref()
        .map(|slot| slot.as_ref().map_or(0, |h| h.size));
    for (kind, heap) in PC.into_iter().zip(retired) {
        release(kind, heap);
    }
    bytes
}

pub(crate) fn trim_pc_worker() {
    if LOW.load(Relaxed) && track_idle() {
        let begin = std::time::Instant::now();
        let now = crate::host::now_ms();
        let limits = retention();
        if limits.copies == 0 {
            crate::ownedslab::trim_idle(now, limits.idle_ms);
        }
        let bytes = trim(now);
        if bytes != [0; 3] {
            tracing::info!(
                upload_bytes = bytes[0],
                readback_bytes = bytes[1],
                shared_bytes = bytes[2],
                release_us = begin.elapsed().as_micros() as u64,
                "Arc PC idle heaps retired"
            );
            #[cfg(test)]
            DONE.fetch_add(
                bytes.iter().sum::<u64>(),
                std::sync::atomic::Ordering::Release,
            );
        }
    }
}

// One process-lifetime watcher, like the singleton host. No device reference,
// frame/fence wait, DXGI call or GPU retirement on this thread.
static WATCHING: AtomicBool = AtomicBool::new(false);
const PERIOD: std::time::Duration = std::time::Duration::from_millis(500);

pub(crate) fn start_pc_pressure() {
    // Unit/physical tests manipulate process-global policy in isolation.
    if cfg!(test) {
        return;
    }
    spawn_pressure_watcher();
}

fn spawn_pressure_watcher() {
    if WATCHING.swap(true, std::sync::atomic::Ordering::AcqRel) {
        return;
    }
    let result = std::thread::Builder::new().name("arc-host-pressure".into()).spawn(|| {
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                WATCHING.store(false, std::sync::atomic::Ordering::Release);
            }
        }
        let _reset = Reset;
        // create() has not yet published HOST when it starts this thread.
        while crate::host::initialized_arc_b580().is_none() {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        if policy().is_none() {
            return;
        }
        crate::hostmem::arc_commit::start();
        tracing::info!(period_ms = PERIOD.as_millis() as u64, "Arc independent memory watcher");
        loop {
            sample_pc_pressure();
            std::thread::sleep(PERIOD);
        }
    });
    if let Err(error) = result {
        WATCHING.store(false, std::sync::atomic::Ordering::Release);
        tracing::warn!(%error, "Arc memory watcher unavailable, using submission fallback");
    }
}

pub(crate) fn fallback_pc_pressure() {
    if !WATCHING.load(std::sync::atomic::Ordering::Acquire) {
        sample_pc_pressure();
    }
}

fn sample_pc_pressure() {
    let Some(mode) = policy() else { return };
    TRACK.store(mode != Mode::Small, Relaxed);
    #[cfg(test)]
    if let Some((commit, ram)) = *REPLAY.lock().unwrap() {
        apply_pc_pressure(mode, commit, ram);
        return;
    }
    let Some((commit, ram)) = crate::pipeline::avail_memory_headroom() else {
        return;
    };
    apply_pc_pressure(mode, commit, ram);
}

fn apply_pc_pressure(mode: Mode, commit: u64, ram: u64) {
    let before = LOW.load(Relaxed);
    let low = if mode == Mode::Adaptive {
        let prior = RETENTION.load(Relaxed);
        let level = retention_level(prior, crate::pressure::sweep(commit, ram));
        RETENTION.store(level, Relaxed);
        if level != prior {
            let private = crate::host::private_bytes();
            tracing::info!(level, commit, ram, private, limits = ?limits(level), "Arc adaptive retention");
        }
        level != 0
    } else {
        pressure(before, commit, ram)
    };
    LOW.store(low, Relaxed);
    SMALL.store(low && mode != Mode::Trim, Relaxed);
    if low && mode != Mode::Small {
        crate::renderopt::request_pc_trim();
    }
    if before != low {
        tracing::info!(?mode, low, commit, ram, "Arc PC spare pressure");
    }
}

#[cfg(test)]
static REPLAY: std::sync::Mutex<Option<(u64, u64)>> = std::sync::Mutex::new(None);

#[test]
#[ignore = "B580, isolated adaptive watcher with no submissions"]
fn arc_b580_watch_without_present() {
    use super::{STEP, SPARE_IDLE_MS, buffer};
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::core::Interface;
    let host = crate::host::host().unwrap();
    assert!(host.is_arc_b580() && policy() == Some(Mode::Adaptive));
    let queue: ID3D12InfoQueue = host.device.cast().unwrap();
    let epoch = crate::host::started();
    let healthy = (10 << 30, 10 << 30);
    *REPLAY.lock().unwrap() = Some(healthy);
    spawn_pressure_watcher();
    let wait = |done: &dyn Fn() -> bool| {
        let start = std::time::Instant::now();
        while !done() {
            assert!(start.elapsed().as_secs() < 4);
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        start.elapsed().as_millis()
    };
    wait(&|| track_idle());
    let alloc = |kind, state| buffer(&host.device, kind, crate::hostmem::Pool::Diagnostics,
        STEP, state, D3D12_RESOURCE_FLAG_NONE).unwrap();
    let held = alloc(Kind::ReadBack, D3D12_RESOURCE_STATE_COPY_DEST);
    drop(alloc(Kind::Upload, D3D12_RESOURCE_STATE_GENERIC_READ));
    std::thread::sleep(std::time::Duration::from_millis(SPARE_IDLE_MS + 50));
    let private = crate::host::private_bytes();
    // External commit pressure sampled at the end of QA 30068.
    *REPLAY.lock().unwrap() = Some((1_141_133_312, 8_122_675_200));
    let react_ms = wait(&|| RETENTION.load(Relaxed) == 2);
    let retire_ms = wait(&|| DONE.load(std::sync::atomic::Ordering::Acquire) > 0);
    let retired = DONE.load(Relaxed);
    assert_eq!(retired, super::HEAP);
    assert_eq!(trim(u64::MAX), [0; 3]);
    let after = crate::host::private_bytes();
    *REPLAY.lock().unwrap() = Some(healthy);
    let restore_ms = wait(&|| RETENTION.load(Relaxed) == 0);
    assert_eq!(crate::host::started(), epoch);
    drop(held);
    assert_eq!(unsafe { queue.GetNumStoredMessages() }, 0);
    println!("react_ms={react_ms} retire_extra_ms={retire_ms} retired={retired} private_before={private} private_after={after} restore_ms={restore_ms}");
}

#[test]
fn pressure_uses_the_tighter_budget_and_hysteresis() {
    const G: u64 = 1 << 30;
    for was in [false, true] {
        for (a, b) in [(7 * G, 15 * G), (20 * G, 8 * G - 1)] {
            assert!(pressure(was, a, b));
            assert!(pressure(was, b, a));
        }
        assert_eq!(pressure(was, 8 * G, 13 * G), was);
        assert_eq!(pressure(was, 12 * G, 10 * G - 1), was);
        assert!(!pressure(was, 10 * G, 10 * G));
    }
}

#[test]
#[ignore = "B580 isolated concurrent PC heap requests, one process per policy"]
fn arc_b580_concurrent_upload() {
    use super::{STEP, buffer};
    use crate::hostmem::Pool;
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::core::Interface;
    let gpu = crate::host::host().unwrap();
    assert!(gpu.is_arc_b580());
    let queue: ID3D12InfoQueue = gpu.device.cast().unwrap();
    let kind = match std::env::var("ARC_TEST_PC_KIND").as_deref() {
        Ok("readback") => Kind::ReadBack,
        Ok("shared") => Kind::Shared,
        _ => Kind::Upload,
    };
    let state = match kind {
        Kind::ReadBack => D3D12_RESOURCE_STATE_COPY_DEST,
        Kind::Upload => D3D12_RESOURCE_STATE_GENERIC_READ,
        _ => D3D12_RESOURCE_STATE_COMMON,
    };
    let flags = if kind == Kind::Shared {
        D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS
    } else {
        D3D12_RESOURCE_FLAG_NONE
    };
    let (commit, ram) = crate::pipeline::avail_memory_headroom().unwrap();
    assert!(commit > 8 << 30 && ram > 8 << 30);
    const N: usize = 12;
    let snapshot = || {
        let all = pools();
        let mut heaps = 0;
        let mut bytes = 0;
        let mut used = 0;
        for h in all[kind as usize].heaps.iter().flatten() {
            heaps += 1;
            bytes += h.size;
            used += h.size - h.free_bytes;
        }
        (heaps, bytes, used)
    };
    let start = snapshot();
    assert_eq!(start, (0, 0, 0));
    let initial = crate::host::private_bytes();
    let gate = std::sync::Barrier::new(N);
    let slots = std::thread::scope(|s| {
        let jobs: Vec<_> = (0..N).map(|_| s.spawn(|| {
            gate.wait();
            let begin = std::time::Instant::now();
            let b = buffer(&gpu.device, kind, Pool::Diagnostics, STEP, state, flags).unwrap();
            (b, begin.elapsed().as_micros())
        })).collect();
        jobs.into_iter().map(|j| j.join().unwrap()).collect::<Vec<_>>()
    });
    let live = snapshot();
    assert_eq!(live.2, N as u64 * STEP);
    if coalesce() {
        assert_eq!(live.0, 1);
    }
    // SAFETY: these buffers are owned, alive, and never submitted.
    let mut addresses: Vec<_> = slots.iter().map(|(b,_)| unsafe { b.GetGPUVirtualAddress() }).collect();
    addresses.sort_unstable();
    assert!(addresses[0] != 0 && addresses.windows(2).all(|w| w[1] - w[0] >= STEP));
    let delta = crate::host::private_bytes() as i64 - initial as i64;
    let max_us = slots.iter().map(|(_,t)| *t).max().unwrap();
    let kept = slots[0].0.clone();
    drop(slots);
    assert_eq!(snapshot().2, STEP);
    drop(kept);
    let idle = snapshot();
    assert_eq!(idle.2, 0);
    assert!(idle.0 <= 1);
    assert!(pools()[kind as usize].growth.is_none());
    // SAFETY: the device and queue remain alive until the assertion.
    let messages = unsafe { queue.GetNumStoredMessages() };
    assert!(gpu.log_messages().is_none());
    assert_eq!(messages, 0);
    println!("arc_burst kind={kind:?} count={N} heaps={} bytes={} used={} private_delta={delta} max_us={max_us} idle={} messages={messages}",
        live.0,live.1,live.2,idle.0);
}

#[test]
#[ignore = "B580 isolated PC growth timeout, no device stall"]
fn arc_b580_pending_growth_falls_back() {
    use super::{Growth, STEP, take};
    use crate::hostmem::Pool;
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::core::Interface;
    let gpu = crate::host::host().unwrap();
    assert!(gpu.is_arc_b580() && coalesce());
    let queue: ID3D12InfoQueue = gpu.device.cast().unwrap();
    let kind = Kind::ReadBack;
    // Reserve the leadership slot without making a driver call. A reentrant
    // request on this very thread must be able to allocate independently.
    let start = std::time::Instant::now();
    pools()[kind as usize].growth = Some((start, 0));
    let leader = Growth(kind);
    let independent = gpu.read_back_buffer(Pool::Diagnostics, STEP).unwrap();
    let elapsed = start.elapsed();
    assert!(elapsed.as_millis() >= 32 && elapsed.as_secs() < 2);
    assert!(pools()[kind as usize].heaps.is_empty());
    assert!(!pools()[kind as usize].refused);
    drop(independent);
    drop(leader);
    assert!(pools()[kind as usize].growth.is_none());
    // A new take may grow a placed heap again. Give its own piece back.
    let (heap, number, at) = take(&gpu.device, kind, STEP).unwrap();
    super::put_back(kind, number, at, STEP);
    drop(heap);
    // SAFETY: no outstanding GPU work in this test.
    assert_eq!(unsafe { queue.GetNumStoredMessages() }, 0);
    println!("arc_fallback elapsed_us={} messages=0", elapsed.as_micros());
}

#[test]
#[ignore = "B580 isolated D3D12 buffers, process-local policy"]
fn arc_b580_pc_spares() {
    use super::{HEAP, SMALL_CARD_HEAP, SPARE_IDLE_MS, STEP, buffer};
    use crate::hostmem::Pool;
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::core::Interface;

    let gpu = crate::host::host().unwrap();
    assert!(gpu.is_arc_b580());
    let _queue: ID3D12InfoQueue = gpu.device.cast().unwrap();
    TRACK.store(true, Relaxed);
    // Allow an independent process to start with either allocation size.
    // A prior large allocation can change driver retention for the next one.
    let first_small = std::env::var("ARC_TEST_SMALL_FIRST").as_deref() == Ok("1");
    for small in [first_small, !first_small] {
        SMALL.store(small, Relaxed);
        let target = if small { SMALL_CARD_HEAP } else { HEAP };
        let alloc = |kind| {
            let state = match kind {
                Kind::Upload => D3D12_RESOURCE_STATE_GENERIC_READ,
                Kind::ReadBack => D3D12_RESOURCE_STATE_COPY_DEST,
                _ => D3D12_RESOURCE_STATE_COMMON,
            };
            buffer(
                &gpu.device,
                kind,
                Pool::Diagnostics,
                STEP,
                state,
                D3D12_RESOURCE_FLAG_NONE,
            )
            .unwrap()
        };
        let sample = || {
            let private = crate::host::private_bytes();
            assert_ne!(private, 0);
            (private, crate::pipeline::avail_memory_headroom().unwrap().0)
        };
        let baseline = sample();
        let held = PC.map(alloc);
        let keep = held.clone();
        drop(held);
        assert_eq!(trim(u64::MAX), [0; 3]);
        drop(keep);
        assert_eq!(trim(0), [0; 3]);
        let again = PC.map(alloc);
        assert_eq!(trim(u64::MAX), [0; 3]);
        drop(again);
        assert_eq!(trim(crate::host::now_ms()), [0; 3]);
        std::thread::sleep(std::time::Duration::from_millis(SPARE_IDLE_MS + 20));
        let idle = sample();
        let begin = std::time::Instant::now();
        LOW.store(true, Relaxed);
        DONE.store(0, Relaxed);
        assert!(crate::renderopt::request_pc_trim());
        let request_us = begin.elapsed().as_micros();
        while DONE.load(std::sync::atomic::Ordering::Acquire) == 0 {
            assert!(begin.elapsed().as_secs() < 5);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert_eq!(DONE.load(Relaxed), target * 3);
        let observed_us = begin.elapsed().as_micros();
        let after = sample();
        std::thread::sleep(std::time::Duration::from_millis(100));
        let settled = sample();
        println!(
            "private and system headroom in bytes: baseline={baseline:?} idle={idle:?} after={after:?} settled={settled:?} request_us={request_us} observed_us={observed_us}"
        );
        assert_eq!(trim(u64::MAX), [0; 3]);
        println!("PC heaps {target} bytes each, held, reused and retired once");
    }
    assert!(gpu.log_messages().is_none());
}

#[test]
fn adaptive_retention_recovers_without_exceeding_configured_caps() {
    const G: u64 = 1 << 30;
    let mut level = 0;
    for (free, expected) in [
        (22, 0), (3, 1), (1, 2), (2, 2), (3, 1), (4, 1), (5, 0),
    ] {
        level = retention_level(level, free * G);
        assert_eq!(level, expected);
        assert_eq!(limits(level).mips.min(16 << 20), 16 << 20);
    }
    assert_eq!(limits(2).copies, 0);
    assert_eq!(limits(1).mips, 128 << 20);
    assert_eq!(limits(2).idle_ms, 2000);
    assert_eq!(limits(level).arena.min(256 << 20), 256 << 20);
}

#[cfg(test)]
pub(super) fn replay_fragment_pressure() {
    apply_pc_pressure(Mode::Adaptive, 444 << 20, 8 << 30);
}
