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
        use std::os::windows::io::{FromRawHandle, OwnedHandle};
        use windows::Win32::Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT};
        use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
        assert_eq!(require_progress(&graphics, 5, "WARP normal completion"), 5);
        assert_eq!(checked_progress(compute.GetCompletedValue(), 3), FenceProgress::Pending(2));
        let event = CreateEventW(None, false, false, None).unwrap();
        let _owner = OwnedHandle::from_raw_handle(event.0);
        compute.SetEventOnCompletion(3, event).unwrap();
        assert_eq!(WaitForSingleObject(event, 0), WAIT_TIMEOUT);
        let loss = removal_watch::BufferLoss::default();
        // Before removal a resource error must not block subsequent allocations.
        loss.failed(&device, "test", SCRATCH_FIRST, 0x8007000e_u32 as i32);
        assert!(!loss.stopped());
        device.RemoveDevice();
        loss.failed(&device, "test", SCRATCH_FIRST, 0x887a0005_u32 as i32);
        assert!(loss.stopped());
        println!("isolated WARP confirmed device loss, upload fallback blocked");
        assert!(device.GetDeviceRemovedReason().is_err());
        assert_eq!(WaitForSingleObject(event, 2000), WAIT_OBJECT_0);
        assert_eq!(checked_progress(compute.GetCompletedValue(), 3), FenceProgress::Removed);
        let done = sample();
        assert_eq!(done, [u64::MAX; 2]);
        assert_eq!(landable(&pending, done), None);
        println!("isolated WARP removed, event woke without signal 3, fences={done:?}, no prefix retired");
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

#[test]
#[ignore = "isolated Arc B580, debug layer and async compute"]
fn arc_copy_sparse_roundtrip() {
    use crate::{queues::{GRAPHICS, COMPUTE}, sparse::{self, Class, Sparse}};
    let h = host().unwrap();
    assert!(h.is_arc_b580());
    h.device.cast::<ID3D12InfoQueue>().expect("debug layer");
    assert_eq!(h.log_messages(), None);
    let tile = 65536;
    let reserved = Sparse::new(2 * tile, tile, D3D12_RESOURCE_STATE_COMMON, Class::Geometry).unwrap();
    let timeout = Duration::from_secs(5);
    let a = reserved.span(0, tile).unwrap();
    sparse::send(h);
    h.copies_behind_tiles();
    let (upload, ptr) = h.upload_buffer(Pool::Geometry, tile).unwrap();
    let out = h.read_back_buffer(Pool::Geometry, tile).unwrap();
    let expected: Vec<u8> = (0..tile).map(|i| (i ^ (i >> 8)) as u8).collect();
    // SAFETY: mapped upload and readback have a full tile each. This is
    // the sole submitter in an isolated test process. Keep all owners alive.
    unsafe { std::ptr::copy_nonoverlapping(expected.as_ptr(), ptr, expected.len()) };
    h.copy_send(1, &[CopyUp { class: CopyClass::Pieces, from: &upload, to: reserved.resource(),
                              at: 0, offset: 0, len: tile }]);
    let upload_error = h.log_messages();
    let delayed = std::env::var_os("ARC_TEST_DELAY_COPY").is_some().then(|| {
        let fence: ID3D12Fence = unsafe { h.device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
        unsafe { h.copy_queue.Wait(&fence, 1) }.unwrap();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            unsafe { fence.Signal(1) }.unwrap();
        })
    });
    let b = reserved.span(tile, tile).unwrap();
    sparse::send(h);
    if let Some(worker) = delayed { worker.join().unwrap(); }
    let first = h.copy_sent.load(Ordering::Acquire);
    let remap_error = h.log_messages();
    assert_ne!(first, 0);
    assert_eq!(h.copy_waited.lock().unwrap()[GRAPHICS], first);
    h.behind_copies(COMPUTE);
    assert_eq!(*h.copy_waited.lock().unwrap(), [first, first]);
    h.copies_behind_tiles();
    assert_eq!(h.tiles_waited.load(Ordering::Relaxed), 2);
    h.copy_send(1, &[CopyUp { class: CopyClass::Pieces, from: reserved.resource(), to: &out,
                              at: 0, offset: 0, len: tile }]);
    h.signal_copies();
    let last = h.copy_sent.load(Ordering::Acquire);
    assert_eq!(last, first + 1);
    // SAFETY: all fences are live on this test device.
    unsafe {
        let start = std::time::Instant::now();
        while h.copy_fence.GetCompletedValue() < last {
            assert!(start.elapsed() < timeout, "COPY completion timeout");
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(h.copy_fence.GetCompletedValue(), last);
        h.device.GetDeviceRemovedReason().unwrap();
        let mut read = std::ptr::null_mut();
        out.Map(0, None, Some(&mut read)).unwrap();
        let matches = std::slice::from_raw_parts(read.cast::<u8>(), expected.len()) == expected;
        out.Unmap(0, Some(&D3D12_RANGE::default()));
        assert!(matches);
    }
    let transfer_error = h.log_messages();
    drop((a, b, reserved));
    // Use a real submission to retire unmapped heaps after the DIRECT fence.
    // A bare sparse::send here would release them before the unmap runs.
    let close = h.new_list().unwrap();
    close.note_gpu_work();
    close.close();
    h.execute(&[&close]);
    assert!(finished() >= 1);
    assert_eq!(upload_error, None, "upload");
    assert_eq!(remap_error, None, "remap");
    assert_eq!(transfer_error, None, "readback");
    assert_eq!(h.copy_waited.lock().unwrap()[GRAPHICS], last);
    assert_eq!(h.log_messages(), None);
    println!("B580 COPY {first} -> DIRECT tiles -> COPY {last}, COMPUTE waited {first}, {tile} bytes match");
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
