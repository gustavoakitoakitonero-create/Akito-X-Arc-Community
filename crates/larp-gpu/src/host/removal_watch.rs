// SPDX-License-Identifier: GPL-3.0-or-later
//! Independent first record on removal. No per-frame polling, no waiting
//! on a submitter or the regular log sink, no attempt to resume the device.
use super::*;
use std::fs::File;
use std::io::{self, Write};
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use std::time::{SystemTime, UNIX_EPOCH};
use windows::Win32::Foundation::WAIT_OBJECT_0;
mod markers;
pub(super) mod progress;
pub(super) use markers::{Notes, preparing};

const MAX_HISTORY: u32 = 65536;

// On process exit the fence worker may still be waiting for the driver.
// Preserve each observation separately and never wait for it or for LINE.
static RECORD_BASE: OnceLock<std::path::PathBuf> = OnceLock::new();

fn write_fault(
    base: &std::path::Path,
    kind: &str,
    reason: i32,
    details: std::fmt::Arguments<'_>,
) -> io::Result<()> {
    let path = base.with_extension(format!("{kind}.log"));
    let row = format!(
        "unix_ms={} frame={} site={kind} device=0x{:08X} {details}\n",
        millis(),
        crate::frame::current(),
        reason as u32
    );
    // The first observation must survive other threads encountering the
    // same failure during teardown. No raw guest memory or file names.
    match File::create_new(path) {
        Ok(mut file) => file.write_all(row.as_bytes()),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(e) => Err(e),
    }
}

fn fault(kind: &str, reason: i32, details: std::fmt::Arguments<'_>) {
    if let Some(base) = RECORD_BASE.get()
        && let Err(e) = write_fault(base, kind, reason, details)
    {
        tracing::warn!(site = kind, error = %e, "Arc failure record unavailable");
    }
}

pub(super) fn removed(device: &ID3D12Device, reason: i32, captured: bool) {
    fault("fatal", reason, format_args!("captured={captured}"));
    if dred_hw_on() && let Some(base) = RECORD_BASE.get() {
        // A submitter can terminate the process before the fence worker
        // wakes. Keep an independent snapshot even when LINE is held.
        if let Err(e) = fatal_snapshot(device, base, reason) {
            tracing::warn!(error = %e, "Arc fatal DRED snapshot unavailable");
        }
    }
}

fn fatal_snapshot(device: &ID3D12Device, base: &std::path::Path, reason: i32) -> io::Result<()> {
    // Do not publish a claimed slot before the diagnostic calls. Another
    // reporting thread can finish first. No queue wait or submission lock.
    let mut bytes = Vec::new();
    writeln!(
        bytes, "snapshot pid={} unix_ms={} frame={} reason=0x{:08X}",
        std::process::id(), millis(), crate::frame::current(), reason as u32
    )?;
    first_record(device, &mut bytes)?;
    writeln!(bytes, "end unix_ms={}", millis())?;
    match File::create_new(base.with_extension("dred.log")) {
        Ok(mut file) => file.write_all(&bytes),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(e) => Err(e),
    }
}

// LINE is held. Record the exact observation before DRED, without touching
// the logger, resource maps, or any other submission lock. Never interpret
// UINT64_MAX as the last successful fence. Signals are sampled separately.
pub(super) fn sentinel(host: &Host, completed: [u64; 2], flights: &[&Flight], lists: usize) {
    let Some(base) = RECORD_BASE.get() else { return };
    let reason = query_reason(&host.device);
    let sent = host.signalled.each_ref().map(|v| v.load(Ordering::Acquire));
    let copy_sent = host.copy_sent.load(Ordering::Acquire);
    let first = flights.first().map(|f| (f.queue, f.fence));
    let _ = write_fault(
        base,
        "sentinel",
        reason,
        format_args!(
            "completed={completed:?} signalled={sent:?} copy_signalled={copy_sent} first={first:?} submissions={} lists={lists}",
            flights.len()
        ),
    );
    progress::snapshot(flights);
}

// Only called after a failed XeSS execute, never on the successful path.
// S_OK here means no device removal reported at query time, not XeSS success.
pub(crate) fn xess_failed(result: i32, list: u64, render: [u32; 2], output: [u32; 2]) {
    if RECORD_BASE.get().is_none() {
        return;
    }
    let Some(Some(host)) = HOST.get() else { return };
    let reason = query_reason(&host.device);
    fault(
        "xess",
        reason,
        format_args!(
            "result={result} list={list} render={}x{} output={}x{}",
            render[0], render[1], output[0], output[1]
        ),
    );
}

fn query_reason(device: &ID3D12Device) -> i32 {
    // SAFETY: caller keeps the device alive. Read only, no queue wait.
    unsafe { device.GetDeviceRemovedReason() }
        .err()
        .map_or(0, |e| e.code().0)
}

pub(super) fn start(host: &Host) {
    if std::env::var("LARP_ARC_REMOVAL_WATCH").as_deref() != Ok("1") || !host.is_arc_b580() {
        return;
    }
    let Some(dir) = std::env::var_os("LARP_DATA_DIR")
        .map(std::path::PathBuf::from)
        .filter(|d| d.is_absolute() && d.is_dir())
    else {
        tracing::warn!("Arc removal watch needs an existing absolute LARP_DATA_DIR");
        return;
    };
    let path = dir.join(format!(
        "arc-removal-{}-{}.log",
        std::process::id(),
        millis()
    ));
    let _ = RECORD_BASE.set(path.with_file_name(format!(
        "arc-fault-{}-{}",
        std::process::id(),
        millis()
    )));
    let device = host.device.clone();
    let fence = host.fences[crate::queues::GRAPHICS].clone();
    let dred = dred_hw_on();
    progress::start(&host.device, dred);
    let watch_ranges = std::env::var_os("LARP_ARC_VA_WATCH").map_or_else(
        || cfg!(feature = "arc-dred-compute") && compute_trace(),
        |v| v == "1",
    );
    if dred && watch_ranges {
        crate::hostmem::arc_ranges::enable();
    }
    if dred && (compute_trace() || dred_on()) {
        markers::enable();
    }
    let task = std::thread::Builder::new()
        .name("arc-removal".into())
        .spawn(move || {
            let result = File::create_new(&path).and_then(|file| watch(device, fence, file, dred));
            if let Err(e) = result {
                tracing::warn!(error = %e, "Arc removal watch unavailable");
            }
        });
    if let Err(e) = task {
        tracing::warn!(error = %e, "Arc removal thread unavailable");
    }
}

fn millis() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
}

fn watch(device: ID3D12Device, fence: ID3D12Fence, mut file: File, dred: bool) -> io::Result<()> {
    // SAFETY: this process-lifetime worker owns a private event and holds
    // the registered fence alive. No queue ever signals this reserved value.
    let event = unsafe { CreateEventW(None, false, false, None) }.map_err(io::Error::other)?;
    // SAFETY: fresh event, exactly one owner. No other thread closes it.
    let _owner = unsafe { OwnedHandle::from_raw_handle(event.0) };
    unsafe { fence.SetEventOnCompletion(u64::MAX, event) }.map_err(io::Error::other)?;
    // No early return on a disk error while registration is outstanding.
    let _ = writeln!(
        file,
        "armed pid={} unix_ms={} dred={dred}",
        std::process::id(),
        millis()
    );
    // SAFETY: private worker only. Process exit needs no join.
    if unsafe { WaitForSingleObject(event, INFINITE) } != WAIT_OBJECT_0 {
        return Err(io::Error::last_os_error());
    }
    let now = millis();
    // SAFETY: read-only queries on live COM references.
    let value = unsafe { fence.GetCompletedValue() };
    let reason = unsafe { device.GetDeviceRemovedReason() };
    let Err(e) = reason else {
        return writeln!(file, "unconfirmed unix_ms={now} fence={value} reason=S_OK");
    };
    writeln!(
        file,
        "removed unix_ms={now} frame={} fence={value} reason=0x{:08X}",
        crate::frame::current(),
        e.code().0 as u32
    )?;
    // Each write goes directly to a separate File, even under pressure.
    // Never defer the reason until after potentially slow driver calls.
    if dred {
        first_record(&device, &mut file)?;
    }
    if let Some(Some(host)) = HOST.get()
        && host.device.as_raw() == device.as_raw()
    {
        writeln!(file, "queues {:?} {}", host.arc_pending(), submitting_now())?;
        if dred {
            // Don't compete for the line during another reporter's diagnosis.
            // The first record above never needs this lock.
            let report = match LINE.try_lock() {
                Ok(line) => host.flight_dred(&flights_of(&line), false),
                Err(_) => String::from("flight line unavailable"),
            };
            writeln!(file, "detail {report}")?;
        }
    }
    writeln!(file, "end unix_ms={}", millis())
}

fn first_record(device: &ID3D12Device, file: &mut impl Write) -> io::Result<()> {
    let Ok(info) = device.cast::<ID3D12DeviceRemovedExtendedData1>() else {
        return writeln!(file, "dred unavailable");
    };
    // SAFETY: runtime-owned linked lists remain valid on this retained device.
    // Do not touch command list COM objects, resource names or guest memory.
    unsafe {
        let page = info.GetPageFaultAllocationOutput1();
        let address = page.as_ref().ok().map_or(0, |f| f.PageFaultVA);
        match page {
            Ok(f) => writeln!(
                file,
                "page_va={:#x} existing={} freed={}",
                f.PageFaultVA,
                !f.pHeadExistingAllocationNode.is_null(),
                !f.pHeadRecentFreedAllocationNode.is_null()
            )?,
            Err(e) => writeln!(file, "page_error=0x{:08X}", e.code().0 as u32)?,
        }
        let crumbs = match info.GetAutoBreadcrumbsOutput() {
            Ok(c) => c,
            Err(e) => {
                writeln!(file, "breadcrumbs_error=0x{:08X}", e.code().0 as u32)?;
                return crate::hostmem::arc_ranges::report(file, address);
            }
        };
        let mut node = crumbs.pHeadAutoBreadcrumbNode;
        let mut seen = 0;
        let mut shown = 0;
        while let Some(p) = node.as_ref() {
            if seen >= 4096 || shown >= 32 {
                break;
            }
            seen += 1;
            node = p.pNext;
            let Some(&done) = p.pLastBreadcrumbValue.as_ref() else {
                continue;
            };
            if done == 0 || done >= p.BreadcrumbCount {
                continue;
            }
            let op = history(p).and_then(|h| h.get(done as usize)).map(|v| v.0);
            writeln!(
                file,
                "partial node={} done={done} count={} next_unconfirmed={op:?}",
                seen - 1,
                p.BreadcrumbCount
            )?;
            if let Some(ops) = history(p) {
                let key = p.pCommandList.as_ref().map(|l| l.as_raw() as usize);
                let detail = markers::describe(key, ops, done as usize);
                writeln!(file, "independent {detail}")?;
                if shown < 2 {
                    crate::hostmem::arc_ranges::report_related(file, &detail, done as usize)?;
                }
            }
            shown += 1;
        }
        writeln!(
            file,
            "nodes={seen} partial={shown} clipped={}",
            !node.is_null()
        )?;
        crate::hostmem::arc_ranges::report(file, address)
    }
}

// SAFETY: the caller must borrow a DRED node while its owning device lives.
// A wrapped history cannot be matched ordinally with all host markers.
pub(super) unsafe fn history(
    p: &D3D12_AUTO_BREADCRUMB_NODE,
) -> Option<&[D3D12_AUTO_BREADCRUMB_OP]> {
    if p.BreadcrumbCount > MAX_HISTORY || p.pCommandHistory.is_null() {
        return None;
    }
    // SAFETY: unwrapped DRED history, bounded by the documented ring capacity.
    Some(unsafe { std::slice::from_raw_parts(p.pCommandHistory, p.BreadcrumbCount as usize) })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn arc_unavailable_and_wrapped_history() {
        let mut node = D3D12_AUTO_BREADCRUMB_NODE::default();
        let data = vec![D3D12_AUTO_BREADCRUMB_OP_DISPATCH; MAX_HISTORY as usize];
        // SAFETY: backing array stays live and oversized counts must be rejected.
        unsafe {
            assert!(history(&node).is_none());
            node.pCommandHistory = data.as_ptr();
            node.BreadcrumbCount = MAX_HISTORY;
            assert_eq!(history(&node).unwrap().len(), data.len());
            node.BreadcrumbCount += 1;
            assert!(history(&node).is_none());
        }
    }

    #[test]
    fn arc_fault_keeps_xess_result_separate_from_later_removal() {
        let path = std::env::temp_dir().join(format!(
            "arc-observations-{}-{}",
            std::process::id(),
            millis()
        ));
        write_fault(&path, "xess", 0, format_args!("result=-1000")).unwrap();
        write_fault(
            &path,
            "fatal",
            0x887A0006u32 as i32,
            format_args!("captured=true"),
        )
        .unwrap();
        for (kind, expected) in [
            ("xess", "device=0x00000000 result=-1000"),
            ("fatal", "device=0x887A0006 captured=true"),
        ] {
            let file = path.with_extension(format!("{kind}.log"));
            assert!(std::fs::read_to_string(&file).unwrap().contains(expected));
            std::fs::remove_file(file).unwrap();
        }
    }

    #[test]
    #[ignore = "isolated WARP device only, ends this device explicitly"]
    fn arc_removal_event_warp() {
        use std::time::Duration;
        let path =
            std::env::temp_dir().join(format!("arc-warp-{}-{}.log", std::process::id(), millis()));
        let log = File::create_new(&path).unwrap();
        // SAFETY: use only a private software adapter. No hardware reset or TDR.
        let (device, fence) = unsafe {
            if dred_hw_on() {
                let mut settings: Option<ID3D12DeviceRemovedExtendedDataSettings> = None;
                D3D12GetDebugInterface(&mut settings).unwrap();
                let settings = settings.unwrap();
                settings.SetAutoBreadcrumbsEnablement(D3D12_DRED_ENABLEMENT_FORCED_ON);
                settings.SetPageFaultEnablement(D3D12_DRED_ENABLEMENT_FORCED_ON);
            }
            let factory: IDXGIFactory4 = CreateDXGIFactory1().unwrap();
            let warp: IDXGIAdapter = factory.EnumWarpAdapter().unwrap();
            let mut gpu: Option<ID3D12Device5> = None;
            D3D12CreateDevice(&warp, D3D_FEATURE_LEVEL_12_0, &mut gpu).unwrap();
            let gpu = gpu.unwrap();
            let fence: ID3D12Fence = gpu.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
            (gpu, fence)
        };
        let observer: ID3D12Device = device.cast().unwrap();
        assert_eq!(query_reason(&observer), 0);
        let worker_device = device.cast().unwrap();
        let worker_fence = fence.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            tx.send(watch(worker_device, worker_fence, log, dred_hw_on()))
                .unwrap();
        });
        let limit = std::time::Instant::now() + Duration::from_secs(5);
        while !std::fs::read_to_string(&path)
            .unwrap()
            .contains("armed pid=")
        {
            assert!(std::time::Instant::now() < limit);
            std::thread::sleep(Duration::from_millis(5));
        }
        let line = LINE.lock().unwrap();
        // SAFETY: only the software device and its own fence.
        unsafe { fence.Signal(42).unwrap() };
        assert!(matches!(
            rx.recv_timeout(Duration::from_millis(50)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        ));
        unsafe { device.RemoveDevice() };
        let expected = unsafe { device.GetDeviceRemovedReason() }
            .unwrap_err()
            .code()
            .0 as u32;
        let reason = query_reason(&observer);
        assert_eq!(reason as u32, expected);
        // The main flight lock is still held. No cooperation with the
        // observer is required and a second fatal path cannot replace it.
        if dred_hw_on() {
            fatal_snapshot(&observer, &path, reason).unwrap();
            let specific = path.with_extension("dred.log");
            let first = std::fs::read_to_string(&specific).unwrap();
            assert!(first.contains(&format!("reason=0x{expected:08X}")));
            assert!(first.contains("nodes=") || first.contains("breadcrumbs_error="));
            assert!(first.lines().last().unwrap().starts_with("end unix_ms="));
            fatal_snapshot(&observer, &path, 0).unwrap();
            assert_eq!(std::fs::read_to_string(&specific).unwrap(), first);
            println!("DRED recorded with LINE held, first report kept: {first}");
            std::fs::remove_file(specific).unwrap();
        }
        write_fault(&path, "fatal", reason, format_args!("captured=true")).unwrap();
        write_fault(&path, "fatal", 0, format_args!("overwrite")).unwrap();
        let emergency = path.with_extension("fatal.log");
        let row = std::fs::read_to_string(&emergency).unwrap();
        assert!(row.contains(&format!("site=fatal device=0x{expected:08X} captured=true")));
        assert_eq!(row.lines().count(), 1);
        std::fs::remove_file(emergency).unwrap();
        rx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
        drop(line);
        worker.join().unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        eprintln!("{text}");
        assert_eq!(text.matches("removed unix_ms=").count(), 1);
        assert!(text.contains(&format!("fence={} reason=0x{expected:08X}", u64::MAX)));
        assert!(text.contains("end unix_ms="));
        assert_eq!(
            text.contains("page_") || text.contains("dred unavailable"),
            dred_hw_on()
        );
        std::fs::remove_file(path).unwrap();
    }
}

// The B580 reports DEVICE_REMOVED at CreateCommittedResource/Map before
// the list reset that terminates the process. Keep the first error and
// prevent the mapped -> upload fallback from retrying a dead device for
// every draw. Do not infer device loss from allocation pressure or XeSS.
#[derive(Default)]
pub(super) struct BufferLoss(std::sync::atomic::AtomicBool);

impl BufferLoss {
    pub(super) fn stopped(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }

    fn confirm(&self, query: impl FnOnce() -> i32) -> Option<i32> {
        if self.stopped() {
            return None;
        }
        let reason = query();
        if reason < 0 && !self.0.swap(true, Ordering::Relaxed) {
            Some(reason)
        } else {
            None
        }
    }

    #[cold]
    pub(super) fn failed(&self, device: &ID3D12Device, path: &'static str, size: u64, error: i32) {
        if let Some(reason) = self.confirm(|| query_reason(device)) {
            fault("buffer", reason, format_args!("path={path} bytes={size} error=0x{:08X}", error as u32));
            tracing::error!(path, size, reason = reason as u32,
                "Arc stopped mapped and upload allocations after confirmed device removal");
        }
    }
}

#[test]
fn vk04_buffer_loss_is_per_device_and_preserves_live_fallbacks() {
    let lost = BufferLoss::default();
    let live = BufferLoss::default();
    for status in [0, 1, 0] {
        assert_eq!(lost.confirm(|| status), None);
        assert!(!lost.stopped());
    }
    let hung = 0x887a0006_u32 as i32;
    assert_eq!(lost.confirm(|| hung), Some(hung));
    for _ in 0..19210 {
        assert!(lost.stopped());
        assert_eq!(lost.confirm(|| panic!("repeated device query")), None);
    }
    assert!(!live.stopped());
    assert_eq!(live.confirm(|| 0), None);
}

#[test]
fn vk04_buffer_loss_reports_only_once_across_workers() {
    let lost = BufferLoss::default();
    let start = std::sync::Barrier::new(6);
    std::thread::scope(|scope| {
        let workers: Vec<_> = (0..6).map(|_| scope.spawn(|| {
            start.wait();
            lost.confirm(|| 0x887a0005_u32 as i32)
        })).collect();
        let records = workers.into_iter().filter_map(|worker| worker.join().unwrap()).count();
        assert_eq!(records, 1);
    });
    assert!(lost.stopped());
}
