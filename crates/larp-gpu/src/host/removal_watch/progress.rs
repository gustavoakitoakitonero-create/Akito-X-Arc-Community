// SPDX-License-Identifier: GPL-3.0-or-later
//! Optional DX12 list-end evidence on Arc. Preserve the diagnostic page even
//! when GetCompletedValue returns UINT64_MAX. Never use it to retire work.
//! https://learn.microsoft.com/windows/win32/api/d3d12/nf-d3d12-id3d12device3-openexistingheapfromaddress
//! https://learn.microsoft.com/windows/win32/api/d3d12/ne-d3d12-d3d12_writebufferimmediate_mode
use super::*;
use std::num::NonZeroU16;
use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree,
};

const BYTES: usize = 64 * 1024;
const SLOTS: u16 = (BYTES / size_of::<u32>()) as u16;
static TRACKER: OnceLock<Tracker> = OnceLock::new();

// Own a whole VirtualAlloc region. The GPU alone writes the aligned words.
// Drop resource, then heap, then memory (including on initialization failure).
struct Page(usize);

impl Drop for Page {
    fn drop(&mut self) {
        // SAFETY: this was a successful, independent reservation.
        unsafe {
            VirtualFree(self.0 as *mut _, 0, MEM_RELEASE);
        }
    }
}

struct Tracker {
    _resource: ID3D12Resource,
    _heap: ID3D12Heap,
    page: Page,
    va: u64,
    free: Mutex<Vec<NonZeroU16>>,
}

fn requested(value: Option<&str>, vulkan: bool, dred: bool) -> bool {
    value == Some("list-end-v1") && !vulkan && !dred
}

pub(super) fn start(device: &ID3D12Device, dred: bool) {
    let value = std::env::var("LARP_ARC_LIST_PROGRESS").ok();
    if !requested(value.as_deref(), on_vkd3d(), dred) {
        return;
    }
    match Tracker::new(device) {
        Ok(t) => {
            if TRACKER.set(t).is_ok() {
                tracing::info!(slots = SLOTS, "Arc DX12 list-end v1 armed");
            }
        }
        Err(e) => {
            tracing::warn!(error=%e,"Arc DX12 list-end unavailable, continuing without markers")
        }
    }
}

impl Tracker {
    fn new(device: &ID3D12Device) -> anyhow::Result<Self> {
        let device: ID3D12Device3 = device.cast()?;
        let mut heaps = D3D12_FEATURE_DATA_EXISTING_HEAPS::default();
        let mut opts = D3D12_FEATURE_DATA_D3D12_OPTIONS3::default();
        // SAFETY: both queries match the structure and byte count.
        unsafe {
            device.CheckFeatureSupport(
                D3D12_FEATURE_EXISTING_HEAPS,
                std::ptr::from_mut(&mut heaps).cast(),
                size_of_val(&heaps) as u32,
            )?;
            device.CheckFeatureSupport(
                D3D12_FEATURE_D3D12_OPTIONS3,
                std::ptr::from_mut(&mut opts).cast(),
                size_of_val(&opts) as u32,
            )?;
        }
        anyhow::ensure!(heaps.Supported.as_bool(), "existing heaps not supported");
        anyhow::ensure!(
            opts.WriteBufferImmediateSupportFlags
                .contains(D3D12_COMMAND_LIST_SUPPORT_FLAG_DIRECT),
            "no direct immediate writes"
        );
        // SAFETY: private zero-initialized 64 KiB allocation with no title data.
        let ptr = unsafe {
            VirtualAlloc(
                std::ptr::null(),
                BYTES,
                MEM_RESERVE | MEM_COMMIT,
                PAGE_READWRITE,
            )
        };
        anyhow::ensure!(!ptr.is_null(), "diagnostic allocation failed");
        let page = Page(ptr as usize);
        // SAFETY: this allocation stays alive until the heap has gone away.
        let heap: ID3D12Heap = unsafe { device.OpenExistingHeapFromAddress(ptr)? };
        // The B580 returns SHARED_CROSS_ADAPTER for an imported CPU
        // allocation. D3D12 requires a matching resource flag in that case.
        // SAFETY: descriptor of the live imported heap.
        let flags = unsafe { heap.GetDesc() }.Flags;
        let desc = D3D12_RESOURCE_DESC {
            Flags: if flags.contains(D3D12_HEAP_FLAG_SHARED_CROSS_ADAPTER) {
                D3D12_RESOURCE_FLAG_ALLOW_CROSS_ADAPTER
            } else {
                D3D12_RESOURCE_FLAG_NONE
            },
            ..crate::poolheap::buffer_desc(BYTES as u64)
        };
        tracing::info!(
            barycentrics = opts.BarycentricsSupported.as_bool(),
            heap_flags = flags.0,
            "Arc DX12 list-end capabilities"
        );
        let mut resource: Option<ID3D12Resource> = None;
        // SAFETY: one buffer at aligned offset zero. Never changes state.
        unsafe {
            device.CreatePlacedResource(
                &heap,
                0,
                &desc,
                D3D12_RESOURCE_STATE_COPY_DEST,
                None,
                &mut resource,
            )?;
        }
        let resource = resource.ok_or_else(|| anyhow::anyhow!("missing diagnostic buffer"))?;
        // SAFETY: live buffer, retained with its heap.
        let va = unsafe { resource.GetGPUVirtualAddress() };
        anyhow::ensure!(va != 0 && va % 4 == 0, "invalid diagnostic address");
        Ok(Self {
            _resource: resource,
            _heap: heap,
            page,
            va,
            free: Mutex::new((1..=SLOTS).rev().filter_map(NonZeroU16::new).collect()),
        })
    }
}

pub(in crate::host) struct Slot(NonZeroU16);

impl Drop for Slot {
    fn drop(&mut self) {
        if let Some(t) = TRACKER.get() {
            t.free
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(self.0);
        }
    }
}

// One private word per live direct list. Neither reset nor the failure path
// takes a pool lock. A full pool simply leaves that new list unobserved.
pub(in crate::host) fn acquire(compute: bool) -> Option<Slot> {
    if compute {
        return None;
    }
    TRACKER
        .get()?
        .free
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .pop()
        .map(Slot)
}

// Recycled slots keep their old value. The recording ID is unique across
// resets and across lists. Never truncate or wrap it to match a stale ID.
fn token(id: u64, work: u8) -> Option<u32> {
    u32::try_from(id)
        .ok()
        .filter(|&v| v != 0 && work >= GPU_COMMANDS)
}

impl Slot {
    fn offset(&self) -> usize {
        (usize::from(self.0.get()) - 1) * size_of::<u32>()
    }

    pub(in crate::host) fn record(&self, list: &HostList) {
        let Some(value) = token(list.id(), list.gpu_work.load(Ordering::Relaxed)) else {
            return;
        };
        let Some(t) = TRACKER.get() else { return };
        let p = D3D12_WRITEBUFFERIMMEDIATE_PARAMETER {
            Dest: t.va + self.offset() as u64,
            Value: value,
        };
        // SAFETY: open direct list, after native maintenance and before Close.
        // The process-lifetime diagnostic buffer is always COPY_DEST.
        unsafe {
            list.list7.WriteBufferImmediate(
                1,
                &p,
                Some(&D3D12_WRITEBUFFERIMMEDIATE_MODE_MARKER_OUT),
            );
        }
    }

    fn read(&self, t: &Tracker) -> u32 {
        // SAFETY: one naturally aligned word in the owned system allocation.
        // Only queried after device loss or after a private test fence.
        unsafe { std::ptr::read_volatile((t.page.0 + self.offset()) as *const u32) }
    }
}

fn status(list: &HostList, t: &Tracker) -> &'static str {
    let Some(id) = token(list.id(), list.gpu_work.load(Ordering::Relaxed)) else {
        return "unmarked";
    };
    let Some(slot) = &list.progress else {
        return "untracked";
    };
    if slot.read(t) == id {
        "observed"
    } else {
        "unconfirmed"
    }
}

// Never infer that a missing write caused a fault. Include native recording
// and title-list index separately so the evidence joins with say_flights.
pub(in crate::host) fn snapshot(flights: &[&Flight]) {
    let (Some(t), Some(base)) = (TRACKER.get(), RECORD_BASE.get()) else {
        return;
    };
    let mut out = Vec::new();
    let _ = writeln!(
        out,
        "list-end-v1 pid={} unix_ms={} frame={} submissions={}",
        std::process::id(),
        millis(),
        crate::frame::current(),
        flights.len()
    );
    let mut count = 0;
    for f in flights {
        for (k, &i) in f.order.iter().enumerate() {
            let Some(list) = f.lists.get(i).map(crate::list::Detached::host) else {
                continue;
            };
            let _ = writeln!(
                out,
                "submission={} queue={} fence={} order={} list={} recording={} end={}",
                f.number,
                f.queue,
                f.fence,
                k + 1,
                i,
                list.id(),
                status(list, t)
            );
            count += 1;
        }
    }
    if count != 0 {
        let _ = writeln!(out, "end lists={count}");
        if let Ok(mut file) = File::create_new(base.with_extension("progress.log")) {
            let _ = file.write_all(&out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vk04_progress_opt_in_and_no_stale_aliases() {
        assert!(requested(Some("list-end-v1"), false, false));
        assert!(!requested(Some("list-end-v1"), true, false));
        assert!(!requested(Some("list-end-v1"), false, true));
        for v in [None, Some("1"), Some(""), Some("LIST-END-V1")] {
            assert!(!requested(v, false, false));
        }
        assert_eq!(token(1, GPU_COMMANDS), Some(1));
        assert_eq!(token(0, GPU_COMMANDS), None);
        assert_eq!(token(1 << 32 | 1, GPU_COMMANDS), None);
        assert_eq!(token(7, GPU_BARRIERS), None);
        assert_eq!(token(7, GPU_EMPTY), None);
    }

    #[test]
    #[ignore = "isolated DX12 B580 only, no title"]
    fn arc_b580_list_end_v1() {
        let h = host().unwrap();
        assert!(h.is_arc_b580() && !on_vkd3d() && !dred_hw_on());
        let t = TRACKER.get().expect("diagnostic page not active");
        assert!(acquire(true).is_none());
        let list = h.new_list().unwrap();
        let other = h.new_list().unwrap();
        let slot = list.progress.as_ref().unwrap();
        assert_ne!(slot.0, other.progress.as_ref().unwrap().0);
        other.close();
        assert_eq!(status(&other, t), "unmarked");
        // SAFETY: local queue and fence. Block only this isolated test until
        // the submitted command list is finished. No game or device removal.
        unsafe {
            let q: ID3D12CommandQueue = h
                .device
                .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default())
                .unwrap();
            let fence: ID3D12Fence = h.device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
            let event =
                OwnedHandle::from_raw_handle(CreateEventW(None, false, false, None).unwrap().0);
            use std::os::windows::io::AsRawHandle;
            let handle = HANDLE(event.as_raw_handle());
            for n in 1..=3 {
                if n > 1 {
                    list.reset();
                }
                // A distinct preceding write must be visible alongside
                // the end marker after the fence. Keep one guard word clear.
                let p = D3D12_WRITEBUFFERIMMEDIATE_PARAMETER {
                    Dest: t.va + (BYTES - 4) as u64,
                    Value: 100 + n as u32,
                };
                list.list7.WriteBufferImmediate(1, &p, None);
                list.note_gpu_work();
                list.close();
                assert_eq!(status(&list, t), "unconfirmed");
                q.ExecuteCommandLists(&[Some(list.list.cast().unwrap())]);
                q.Signal(&fence, n).unwrap();
                fence.SetEventOnCompletion(n, handle).unwrap();
                assert_eq!(WaitForSingleObject(handle, 10000), WAIT_OBJECT_0);
                assert_eq!(fence.GetCompletedValue(), n);
                assert_eq!(status(&list, t), "observed");
                assert_eq!(other.progress.as_ref().unwrap().read(t), 0);
                assert_eq!(
                    std::ptr::read_volatile((t.page.0 + BYTES - 4) as *const u32),
                    100 + n as u32
                );
                eprintln!(
                    "B580 list-end v1 recording={} fence={n} verified, empty neighbour clean",
                    list.id()
                );
            }
        }
    }
}
