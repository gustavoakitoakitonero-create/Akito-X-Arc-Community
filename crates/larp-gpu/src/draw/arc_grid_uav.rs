// SPDX-License-Identifier: GPL-3.0-or-later
//! B580 light mask. The translated PS makes RWByteAddressBuffer handles
//! from table 9 words 4 and 6. Do not change the R32_UINT view through
//! which other programs address this storage by element.
use super::{HostList, Placed, Root, RootType, Source, State};
use crate::descriptor::{self, Heap, View, host::HostHeap, stage};
use std::sync::{
    OnceLock,
    atomic::{AtomicUsize, Ordering},
};

// This shader's table contains one word per cell in slot 6 and 32 mask
// words per cell in slot 4. Derive the grid from the live pair, not from
// display resolution, viewport or the previous frame's upscaler settings.
const SLICES: u32 = 13;
const MASK_WORDS: u32 = 32;

fn mask_words(cells: u32) -> Option<u32> {
    if cells == 0 || cells % SLICES != 0 {
        return None;
    }
    cells.checked_mul(MASK_WORDS)
}
pub(super) fn selected(hash: &str) -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    hash == "5ad3a82b1c3cc63a"
        // The launcher need not know the internal resolution. Preserve
        // the process-local opt-out for comparisons and rollback.
        && *ON.get_or_init(|| match std::env::var("LARP_ARC_GRID_RAW") {
            Err(std::env::VarError::NotPresent) => true,
            Ok(value) => value == "1",
            Err(_) => false,
        })
        && crate::host::initialized_arc_b580() == Some(true)
}

fn typed_range(d: &[u32], offset: u64, len: u64, width: u64) -> bool {
    // UAV union starts at word 2. Reject structured, raw, counters,
    // out-of-bounds and non-grid bindings. No halo or view slack.
    len != 0
        && d.len() >= 10
        && d[0] == 42
        && d[1] == 1
        && u64::from(d[4]) * 4 == len
        && d[5..=8] == [0, 0, 0, 0]
        && offset % 16 == 0
        && offset.checked_add(len).is_some_and(|end| end <= width)
}

impl State {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn grid_views(
        &mut self,
        list: &HostList,
        t: &crate::pipeline::Translated,
        heap: &Heap,
        host: &HostHeap,
        key: usize,
        starts: &mut [Placed],
        words: &mut Vec<u32>,
    ) {
        let Some(u) = t
            .host
            .user_data
            .iter()
            .find(|u| u.root == RootType::Table && u.index == 9)
        else {
            return;
        };
        let Some(&Root::Table(table)) = self.graphics.get(usize::from(u.slot)) else {
            return;
        };
        let Some(q) = starts.iter_mut().find(|q| q.slot == u.slot && q.len > 6) else {
            return;
        };
        let mut source = q.source;
        let mut expected = None;
        for slot in [6usize, 4] {
            let current = match source {
                Source::Table(at) => self.built_ref(false, at).words.get(slot).copied(),
                Source::Own(start) => words.get(start + slot).copied(),
            };
            let Some(word) = current.filter(|&v| v != 0) else {
                continue;
            };
            let Some(handle) = table.checked_add(slot as u64 * 32) else {
                continue;
            };
            if heap.index(table).and_then(|n| n.checked_add(slot as _)) != heap.index(handle)
                || heap.index(handle).is_none()
            {
                continue;
            }
            let Some(r) = descriptor::staged_record(handle) else {
                continue;
            };
            let Some(taken) = stage::find(&r, &self.live) else {
                continue;
            };
            if taken.index() != word {
                continue;
            }
            let v = taken.view();
            let d: &[u32] = match v {
                View::Placed(true, resource, d) if resource[0] == 1 => d,
                View::Unordered(_, 0, Some(d)) => d,
                _ => continue,
            };
            let Some(((s, base, size), _, _)) = taken.answer() else {
                continue;
            };
            let Some((address, len)) = descriptor::host::buffer_range(v) else {
                continue;
            };
            let Some(offset) = s.offset_in(address) else {
                continue;
            };
            let (width, flags) = s.host_shape();
            let allow =
                windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
            let in_bounds = flags.0 & allow.0 != 0
                && s.left(address) >= len
                && address
                    .checked_sub(base)
                    .and_then(|n| n.checked_add(len))
                    .is_some_and(|end| end <= size)
                && typed_range(d, offset, len, width);
            if slot == 6 && in_bounds {
                expected = mask_words(d[4]);
            }
            let valid = slot == 4 && in_bounds && expected == Some(d[4]);
            static SEEN: AtomicUsize = AtomicUsize::new(0);
            if SEEN.fetch_add(1, Ordering::Relaxed) < 8
                || super::super::host::arc_args::window().is_some()
            {
                tracing::info!(
                    list = list.id(),
                    slot,
                    word,
                    id = s.id(),
                    format = d[0],
                    elements = d[4],
                    offset,
                    len,
                    valid,
                    expected_mask_words = ?expected,
                    "Arc grid PS binding"
                );
            }
            if !valid {
                continue;
            }
            // Make a private copy only for this stage. No mutation of
            // shared descriptors, standing tables or cached list words.
            let start = match source {
                Source::Table(at) => {
                    let start = words.len();
                    let Some(src) = self.built_ref(false, at).words.get(..q.len) else {
                        continue;
                    };
                    words.extend_from_slice(src);
                    source = Source::Own(start);
                    q.source = source;
                    start
                }
                Source::Own(start) => start,
            };
            let Some(index) = self.single(key, host) else {
                tracing::warn!(slot, "Arc grid raw slot unavailable");
                continue;
            };
            // The private RAW view aliases this exact range of the original buffer.
            list.hold_write(s, address, len);
            host.raw_uav_at(index, &s.buffer, offset, len);
            words[start + slot] = index;
            // Correlate the actual lighting PS, its active viewport, allocations
            // and its private mask. An output screenshot alone cannot show this.
            static OBSERVE: OnceLock<bool> = OnceLock::new();
            if *OBSERVE.get_or_init(|| std::env::var("LARP_ARC_NATIVE_PROBE").as_deref() == Ok("1")) {
                static COUNT: AtomicUsize = AtomicUsize::new(0);
                static CHANGES: AtomicUsize = AtomicUsize::new(0);
                static LAST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
                let n = COUNT.fetch_add(1, Ordering::Relaxed);
                let vp = self.viewports.first().map(|v| (v.Width, v.Height)).unwrap_or_default();
                let size = (u64::from(vp.0.to_bits()) << 32) | u64::from(vp.1.to_bits());
                let changed = LAST.swap(size, Ordering::Relaxed) != size;
                let changes = if changed { CHANGES.fetch_add(1, Ordering::Relaxed) + 1 } else { CHANGES.load(Ordering::Relaxed) };
                if n < 4 || n % 4096 == 0 || (changed && changes <= 32) {
                    let shape = |id| {
                        let Some(tex) = crate::resource::host_copy_made(id) else { return (0, 0) };
                        // SAFETY: the temporary strong reference covers only this query.
                        let desc = unsafe { tex.texture.GetDesc() };
                        (desc.Width, desc.Height)
                    };
                    let color = self.targets.first().copied().filter(|&x| x != 0)
                        .map(|id| shape(id as _)).unwrap_or_default();
                    let depth = if self.depth != 0 { shape(self.depth as _) } else { (0, 0) };
                    tracing::info!(list=list.id(), sample=n, changes, vw=vp.0, vh=vp.1,
                        rw=color.0, rh=color.1, dw=depth.0, dh=depth.1, mask=d[4], bytes=len,
                        "Arc scene grid");
                }
            }
            if crate::host::arc_args::window().is_some() {
                tracing::info!(
                    list = list.id(),
                    slot,
                    id = s.id(),
                    index,
                    "Arc grid PS raw view"
                );
            }
        }
    }
}

#[test]
fn arc_grid_view_limits() {
    let mut d = [0u32; 10];
    d[0] = 42;
    d[1] = 1;
    for (count, bytes) in [(212160, 848640), (168480, 673920), (848640, 3394560)] {
        d[4] = count;
        assert!(typed_range(&d, 16, bytes, bytes + 16));
        assert!(!typed_range(&d, 0, bytes, bytes - 1));
        assert!(!typed_range(&d, 4, bytes, bytes + 4));
        assert!(!typed_range(&d, u64::MAX - 15, bytes, u64::MAX));
        assert!(!typed_range(&d[..9], 0, bytes, bytes));
        for i in [0, 1, 4, 5, 6, 7, 8] {
            let mut other = d;
            other[i] += 1;
            assert!(!typed_range(&other, 0, bytes, bytes));
        }
        d[4] = count / 32;
        assert!(typed_range(&d, 0, bytes / 32, bytes));
        assert_eq!(mask_words(d[4]), Some(count));
    }
    for n in [0, 5264, 5266, 6629, 6631, u32::MAX / 13 * 13] {
        assert_eq!(mask_words(n), None);
    }
}

#[test]
fn arc_grid_independent_of_output_and_aspect() {
    for (w, h, words) in [
        (1u32, 1u32, 416), (32, 32, 416), (33, 33, 1664),
        (768, 432, 139776), (864, 480, 168480), (960, 544, 212160),
        (1120, 624, 291200), (1280, 720, 382720), (1920, 1080, 848640),
        (2560, 1440, 1497600), (3440, 1440, 2021760), (3840, 2160, 3394560),
        (7680, 4320, 13478400), (16384, 16384, 109051904),
    ] {
        let cells = w.div_ceil(32) * h.div_ceil(32) * SLICES;
        assert_eq!(mask_words(cells), Some(words));
        assert_ne!(mask_words(cells), Some(words - 1));
    }
}

// Private DX12 buffers. Confirm that the actual shader-visible raw UAV spans
// every slice and only those slices. This is not a gameplay/quality test.
#[test]
#[ignore = "physical B580 with D3D12 debug layer"]
fn arc_b580_grid_bounds() {
    use crate::host::{host, transition};
    use crate::hostmem::Pool;
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32_TYPELESS;
    use windows::core::Interface;
    let gpu = host().unwrap();
    assert!(gpu.is_arc_b580());
    let debug: ID3D12InfoQueue = gpu.device.cast().unwrap();
    let heap = HostHeap::new(false, 32).unwrap();
    // SAFETY: private, CPU-only descriptor. The list retains the visible heap
    // and all resources survive the synchronous execute below.
    let cpu: ID3D12DescriptorHeap = unsafe {
        gpu.device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
            Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
            NumDescriptors: 16,
            ..Default::default()
        }).unwrap()
    };
    // Exercise the same raw view creation as the PS, separately from
    // ClearUAV, which needs a CPU descriptor and its shader-visible copy.
    let range = D3D12_DESCRIPTOR_RANGE {
        RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_UAV,
        NumDescriptors: 1,
        ..Default::default()
    };
    let table = D3D12_ROOT_PARAMETER {
        ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
        Anonymous: D3D12_ROOT_PARAMETER_0 {
            DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE {
                NumDescriptorRanges: 1,
                pDescriptorRanges: &range,
            },
        },
        ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
    };
    let root = crate::host::root_signature_from_params(&gpu.device, &[table]).unwrap();
    let code = crate::host::compile(
        r"RWByteAddressBuffer masks : register(u0);
        [numthreads(256,1,1)]
        void main(uint3 i : SV_DispatchThreadID) {
            uint bytes; masks.GetDimensions(bytes);
            if (i.x < bytes / 4) { uint old; masks.InterlockedXor(i.x * 4, 0x10101010, old); }
        }", windows::core::s!("main"), windows::core::s!("cs_5_0"),
    ).unwrap();
    // SAFETY: root and code outlive pipeline creation. The API borrows both.
    let pipeline: ID3D12PipelineState = unsafe {
        gpu.device.CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: std::mem::transmute_copy(&root),
            CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() },
            ..Default::default()
        }).unwrap()
    };
    for (i, (w, h)) in [
        (1u32, 1u32), (33, 33), (768, 432), (864, 480), (960, 544),
        (1120, 624), (1280, 720), (1920, 1080), (2560, 1440),
        (3440, 1440), (3840, 2160), (7680, 4320),
    ].into_iter().enumerate() {
        let slot = 3 + i as u32;
        let n = mask_words(w.div_ceil(32) * h.div_ceil(32) * SLICES).unwrap();
        let len = u64::from(n) * 4;
        let size = len + 512;
        let buf = gpu.uav_buffer(Pool::Diagnostics, size).unwrap();
        let read = gpu.read_back_buffer(Pool::Diagnostics, size).unwrap();
        let (upload, p) = gpu.upload_buffer(Pool::Diagnostics, size).unwrap();
        let list = gpu.new_list().unwrap();
        list.note_gpu_work();
        heap.raw_uav_at(slot, &buf, 256, len);
        let desc = D3D12_UNORDERED_ACCESS_VIEW_DESC {
            Format: DXGI_FORMAT_R32_TYPELESS,
            ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
            Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                Buffer: D3D12_BUFFER_UAV {
                    FirstElement: 64,
                    NumElements: n,
                    Flags: D3D12_BUFFER_UAV_FLAG_RAW,
                    ..Default::default()
                },
            },
        };
        // SAFETY: matching descriptors, bounded allocations, no aliasing.
        // Poison both 256-byte guards and all mask words before the clear.
        unsafe {
            let mut handle = cpu.GetCPUDescriptorHandleForHeapStart();
            handle.ptr += i * gpu.device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) as usize;
            gpu.device.CreateUnorderedAccessView(&buf, None, Some(&desc), handle);
            let clear_slot = slot + 16;
            gpu.device.CopyDescriptorsSimple(1, heap.cpu(clear_slot), handle, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV);
            p.write_bytes(0x55, size as usize);
            upload.Unmap(0, None);
            let cmd = &list.list;
            cmd.SetDescriptorHeaps(&[Some(heap.heap.clone())]);
            cmd.CopyBufferRegion(&buf, 0, &upload, 0, size);
            cmd.ResourceBarrier(&[transition(&buf, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_UNORDERED_ACCESS)]);
            cmd.ClearUnorderedAccessViewUint(heap.gpu_handle(clear_slot), handle, &buf, &[0xA6A6A6A6; 4], &[]);
            cmd.ResourceBarrier(&[D3D12_RESOURCE_BARRIER {
                Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
                ..Default::default()
            }]);
            cmd.SetComputeRootSignature(&root);
            cmd.SetPipelineState(&pipeline);
            cmd.SetComputeRootDescriptorTable(0, heap.gpu_handle(slot));
            cmd.Dispatch(n.div_ceil(256), 1, 1);
            cmd.ResourceBarrier(&[transition(&buf, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
            cmd.CopyBufferRegion(&read, 0, &buf, 0, size);
            // Submission can drain the debug queue. Check recording first.
            assert!(gpu.log_messages().is_none(), "{w}x{h}: recording");
            list.close();
            assert_eq!(debug.GetNumStoredMessages(), 0, "{w}x{h}: close");
            gpu.execute(&[&list]);
            let mut data = std::ptr::null_mut();
            read.Map(0, None, Some(&mut data)).unwrap();
            let bytes = std::slice::from_raw_parts(data.cast::<u8>(), size as usize);
            let end = 256 + len as usize;
            assert!(bytes[..256].iter().all(|&b| b == 0x55));
            assert!(bytes[256..end].iter().all(|&b| b == 0xB6));
            assert!(bytes[end..].iter().all(|&b| b == 0x55));
            read.Unmap(0, Some(&D3D12_RANGE::default()));
            list.release();
        }
        assert!(gpu.log_messages().is_none());
        println!("{w}x{h} checked {n} words and both guards");
    }
}
