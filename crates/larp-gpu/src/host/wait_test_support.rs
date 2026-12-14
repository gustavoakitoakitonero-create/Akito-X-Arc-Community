use std::sync::mpsc::{Sender, channel};
use std::time::Duration;

use super::*;

#[test]
#[ignore = "run only in an isolated process, private Microsoft WARP device"]
fn arc_warp_removed_fence_sentinel() {
    // SAFETY: software adapter only, no physical GPU, queues, guest, or
    // shared objects. End the test device explicitly, without generating a TDR.
    unsafe {
        let factory: IDXGIFactory4 = CreateDXGIFactory1().unwrap();
        let warp: IDXGIAdapter = factory.EnumWarpAdapter().unwrap();
        let mut device: Option<ID3D12Device5> = None;
        D3D12CreateDevice(&warp, D3D_FEATURE_LEVEL_12_0, &mut device).unwrap();
        let device = device.unwrap();
        let graphics: ID3D12Fence = device.CreateFence(4, D3D12_FENCE_FLAG_NONE).unwrap();
        let compute: ID3D12Fence = device.CreateFence(2, D3D12_FENCE_FLAG_NONE).unwrap();
        let pending = [Some((0, 5)), None, Some((1, 3))];
        let sample = || [graphics.GetCompletedValue(), compute.GetCompletedValue()];
        assert_eq!(landable(&pending, sample()), Some(0));
        graphics.Signal(5).unwrap();
        assert_eq!(landable(&pending, sample()), Some(2));
        device.RemoveDevice();
        assert!(device.GetDeviceRemovedReason().is_err());
        let done = sample();
        assert_eq!(done, [u64::MAX; 2]);
        assert_eq!(landable(&pending, done), None);
        println!("isolated WARP removed, fences={done:?}, no prefix retired");
    }
}

#[test]
#[ignore = "requires a B580 and LARP_D3D12_DRED=compute, no title"]
fn arc_b580_indirect_recording_lifetime() {
    let gpu = host().unwrap();
    // SAFETY: the host owns the adapter and live D3D12 buffers queried below.
    let desc = unsafe { gpu.adapter.as_ref().unwrap().GetDesc1() }.unwrap();
    assert_eq!((desc.VendorId, desc.DeviceId), (0x8086, 0xe20b));
    assert!(compute_trace());
    let list = gpu.new_list().unwrap();
    let (original, offset) = list.indirect_slot(12).unwrap();
    let (same, next) = list.indirect_slot(12).unwrap();
    let (grown, after) = list.indirect_slot(65536).unwrap();
    assert_eq!((offset, next, after), (0, 12, 24));
    assert_eq!(original.as_raw(), same.as_raw());
    assert_ne!(original.as_raw(), grown.as_raw());
    assert!(list.kept_for_test(&original));
    for (buffer, at) in [(&original, offset), (&same, next), (&grown, after)] {
        // SAFETY: all three buffers remain referenced until the list is released.
        let va = unsafe { buffer.GetGPUVirtualAddress() };
        let (start, bytes) = mesh_argument_window(va, at, 1, 12).unwrap();
        let label = format!("mesh_args={start:#x}+{bytes:#x} counted=false");
        list.compute_marker(|| label.clone());
        assert_eq!(list.notes.lock().unwrap().last().unwrap().0, label);
        eprintln!("recorded {label}");
    }
    let mut map = String::new();
    dred_buffers::describe(&list, Some(1), &mut map);
    // SAFETY: the recorded buffers are still live.
    let (first_va, last_va) = unsafe { (original.GetGPUVirtualAddress(), grown.GetGPUVirtualAddress()) };
    assert!(map.contains(&format!("kept@{first_va:#x}+0x10000")), "{map}");
    assert!(map.contains(&format!("scratch@{last_va:#x}+0x20000")), "{map}");
    eprintln!("{map}");
    let mut busy = String::new();
    let guard = list.deferred.lock().unwrap();
    dred_buffers::describe(&list, Some(1), &mut busy);
    drop(guard);
    assert_eq!(busy, " va_map=busy");
    list.close();
    assert!(list.kept_for_test(&original));
    list.release();
    assert!(!list.kept_for_test(&original));
    let mut released = String::new();
    dred_buffers::describe(&list, Some(1), &mut released);
    assert!(!released.contains(&format!("kept@{first_va:#x}")));
    assert!(!released.contains("va_map=busy"));
    assert!(list.notes.lock().unwrap().is_empty());
    // Compare address families within this device only. Never infer the owner
    // of a fault from a sample allocated by a different process.
    let size = 65536;
    let mut buffers = vec![
        ("default", gpu.uav_buffer(Pool::Bind, size).unwrap()),
        ("upload", gpu.upload_buffer(Pool::Bind, size).unwrap().0),
        ("readback", gpu.read_back_buffer(Pool::Bind, size).unwrap()),
        ("shared", gpu.shared_buffer(Pool::Bind, size).unwrap().0),
    ];
    if gpu.card_mapped_supported() {
        buffers.push(("card-mapped", gpu.card_mapped_buffer(Pool::Bind, size).unwrap().0));
    }
    for (kind, buffer) in &buffers {
        // SAFETY: resources are live, and none of these addresses are dereferenced.
        let va = unsafe { buffer.GetGPUVirtualAddress() };
        assert_ne!(va, 0);
        eprintln!("sample {kind} {va:#x}+{size:#x}");
    }
}

pub(crate) struct QueueGate(ID3D12Fence, Sender<()>);

impl QueueGate {
    pub(crate) fn new(host: &Host, queue: usize, timeout: Duration) -> Self {
        let fence: ID3D12Fence =
            unsafe { host.device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
        unsafe { host.queues[queue].Wait(&fence, 1) }.unwrap();
        let (cancel, stopped) = channel();
        let watchdog_fence = fence.clone();
        // Keep a synchronous submission from hanging the suite if it
        // incorrectly waits for this queue before the test can resume it.
        std::thread::spawn(move || {
            if stopped.recv_timeout(timeout).is_err() {
                let _ = unsafe { watchdog_fence.Signal(1) };
            }
        });
        Self(fence, cancel)
    }

    pub(crate) fn is_closed(&self) -> bool {
        unsafe { self.0.GetCompletedValue() == 0 }
    }
}

impl Drop for QueueGate {
    fn drop(&mut self) {
        let result = unsafe { self.0.Signal(1) };
        let _ = self.1.send(());
        if !std::thread::panicking() {
            result.expect("release the host queue gate");
        }
    }
}

#[derive(Debug)]
pub(crate) struct QueueState {
    pub signalled: u64,
    pub completed: u64,
    pub waited_for_other: u64,
}

pub(crate) fn queue_state(host: &Host, queue: usize) -> QueueState {
    QueueState {
        signalled: host.signalled[queue].load(Ordering::Acquire),
        completed: unsafe { host.fences[queue].GetCompletedValue() },
        waited_for_other: host.waited.lock().unwrap_or_else(|e| e.into_inner())[queue],
    }
}

pub(crate) fn adapter_name(host: &Host) -> String {
    let adapter = host
        .adapter
        .as_ref()
        .expect("identify the test's D3D12 adapter");
    let description = unsafe { adapter.GetDesc1() }.expect("describe the test's D3D12 adapter");
    String::from_utf16_lossy(&description.Description)
        .trim_end_matches('\0')
        .to_owned()
}
