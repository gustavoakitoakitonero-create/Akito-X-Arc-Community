// SPDX-License-Identifier: GPL-3.0-or-later
//! Opt-in staging for decoded video planes on Windows DX12, Intel B580.
//! Design references: PengVIn 0.3.0 host_textures/staging.rs and VODKA RC.3
//! direct slab packing. One lease per source buffer until the existing Akito
//! submission retires it. No skipping frames or changing copy/barrier order.
use super::{Footprints, ID3D12Resource, UploadSource};
use std::sync::{
    Mutex, OnceLock,
    atomic::{AtomicU64, Ordering::Relaxed},
};

const BLOCK: u64 = 16 << 20;
const MAX_PLANE: u64 = 8 << 20;
const PAGE: u64 = 64 << 10;
const MAX_SLOTS: usize = 32;
static LIVE: AtomicU64 = AtomicU64::new(0);
static STATS: [AtomicU64; 9] = [const { AtomicU64::new(0) }; 9];
static FREE: Mutex<Vec<Slot>> = Mutex::new(Vec::new());

fn enabled() -> bool {
    static OPT: OnceLock<bool> = OnceLock::new();
    *OPT.get_or_init(|| std::env::var("AKITO_BM4_VIDEO_UPLOAD").as_deref() == Ok("1"))
        && crate::host::is_intel()
        && crate::host::host_device_id() == 0xe20b
}

fn room(figures: Option<crate::cardmem::Figures>, size: u64) -> bool {
    let Some(f) = figures else { return false };
    let available = f.target().min(f.system).saturating_sub(f.used);
    // Leave both the texture reserve and room for growth between observations.
    available.saturating_sub(f.reserve()) >= size
        && f.used.saturating_add(size) <= f.budget / 10 * 8
}

fn count(i: usize, n: u64) {
    STATS[i].fetch_add(n, Relaxed);
}
pub(crate) fn report(frames: f64) {
    if frames <= 0.0 || !enabled() {
        return;
    }
    let a = STATS.each_ref().map(|c| c.swap(0, Relaxed) as f64 / frames);
    tracing::info!(
        "BM4 video frames={frames:.0} accepted={:.4} copy_MB={:.5} reused={:.4} growth={:.4} reserve={:.4} busy={:.4} creation={:.4} shape={:.4} write_us={:.4} live_KiB={}",
        a[0],
        a[1] / 1e6,
        a[2],
        a[3],
        a[4],
        a[5],
        a[6],
        a[7],
        a[8],
        LIVE.load(Relaxed) >> 10
    );
}

// Charge both idle and submitted slots. Never create or release COM objects
// under the pool lock. If the pool cannot immediately serve a request, use
// the existing upload arena without waiting for a resource.
struct Charge(u64);
impl Charge {
    fn take(n: u64) -> Option<Self> {
        if n == 0 || n > MAX_PLANE {
            return None;
        }
        LIVE.fetch_update(Relaxed, Relaxed, |x| {
            x.checked_add(n).filter(|&b| b <= BLOCK)
        })
        .ok()?;
        Some(Self(n))
    }
}
impl Drop for Charge {
    fn drop(&mut self) {
        LIVE.fetch_sub(self.0, Relaxed);
    }
}
struct Slot {
    gpu: ID3D12Resource,
    map: usize,
    // De-tile into write-back RAM. Only the final sequential write touches BAR.
    cpu: Vec<u8>,
    charge: Charge,
}
pub(crate) struct Lease(Option<Slot>);

fn needed(f: &Footprints) -> Option<u64> {
    if f.parts.is_empty()
        || f.parts.len() != f.subresources.len()
        || f.total == 0
        || f.total > MAX_PLANE
    {
        return None;
    }
    // GetCopyableFootprints can omit padding at the end of the last row.
    let mut span = f.total;
    for p in &f.parts {
        let view = p.footprint.Footprint;
        let bytes = u64::from(p.rows)
            .checked_mul(u64::from(view.Depth))?
            .checked_mul(u64::from(view.RowPitch))?;
        if bytes == 0 || p.footprint.Offset >= f.total {
            return None;
        }
        span = span.max(p.footprint.Offset.checked_add(bytes)?);
    }
    span.checked_next_multiple_of(PAGE)
        .filter(|&rounded| rounded <= MAX_PLANE)
}

fn select(sizes: impl Iterator<Item = u64>, request: u64) -> Option<usize> {
    sizes
        .enumerate()
        .filter(|(_, n)| *n >= request)
        .min_by_key(|(_, n)| *n)
        .map(|(i, _)| i)
}
impl Lease {
    pub(super) fn begin(source: UploadSource, f: &Footprints) -> Option<Self> {
        if source != UploadSource::Video || !enabled() {
            return None;
        }
        let Some(size) = needed(f) else {
            count(7, 1);
            return None;
        };
        // This callback already owns a title read. Never wait on LOOK to
        // reuse a slot. On a busy or missing sample let the original path
        // handle the plane. A new allocation is checked again by may_place.
        let Some(figures) = crate::cardmem::last_figures() else {
            count(4, 1);
            return None;
        };
        if !room(Some(figures), size) {
            count(4, 1);
            if let Ok(mut slots) = FREE.try_lock() {
                let idle = std::mem::take(&mut *slots);
                drop(slots);
                drop(idle);
            }
            return None;
        }
        let Ok(mut slots) = FREE.try_lock() else {
            count(5, 1);
            return None;
        };
        let pick = select(slots.iter().map(|x| x.charge.0), size);
        if let Some(i) = pick {
            let slot = slots.swap_remove(i);
            drop(slots);
            count(2, 1);
            return Some(Self(Some(slot)));
        }
        drop(slots);
        let Some(charge) = Charge::take(size) else {
            count(5, 1);
            return None;
        };
        if !crate::cardmem::may_place(size) {
            count(4, 1);
            return None;
        }
        let mut cpu = Vec::new();
        if cpu.try_reserve_exact(size as usize).is_err() {
            count(6, 1);
            return None;
        }
        cpu.resize(size as usize, 0);
        let Some((gpu, map)) =
            crate::host::host()?.card_mapped_buffer(crate::hostmem::Pool::Upload, size)
        else {
            count(6, 1);
            return None;
        };
        if map.is_null() {
            count(6, 1);
            return None;
        }
        count(3, 1);
        Some(Self(Some(Slot {
            gpu,
            map: map as usize,
            cpu,
            charge,
        })))
    }

    pub(super) fn cut(&mut self) -> super::Cut {
        let s = self.0.as_mut().expect("live video lease");
        (s.gpu.clone(), 0, s.cpu.as_mut_ptr())
    }
    pub(super) fn publish(&mut self, size: u64) {
        let s = self.0.as_mut().expect("live video lease");
        let data = &s.cpu[..size as usize];
        let started = std::time::Instant::now();
        // SAFETY: memory is mapped over the charged allocation, the lease
        // is still private and its CPU array is separate from the mapping.
        unsafe {
            copy_plane(data, s.map as *mut u8);
        }
        count(8, started.elapsed().as_micros() as u64);
        count(0, 1);
        count(1, size);
    }
}

// SAFETY: the caller owns dst for at least src.len() bytes. Never read it.
unsafe fn copy_plane(src: &[u8], dst: *mut u8) {
    unsafe { std::ptr::copy_nonoverlapping(src.as_ptr(), dst, src.len()) };
    #[cfg(target_arch = "x86_64")]
    unsafe {
        std::arch::x86_64::_mm_sfence()
    };
    #[cfg(not(target_arch = "x86_64"))]
    std::sync::atomic::fence(std::sync::atomic::Ordering::SeqCst);
}

impl Drop for Lease {
    fn drop(&mut self) {
        // Triggered by host::retire for submitted work or locally for an
        // unsubmitted event. Never wait for the GPU or take an engine lock.
        if let Some(slot) = self.0.take() {
            if let Ok(mut idle) = FREE.try_lock() {
                if idle.len() < MAX_SLOTS {
                    idle.push(slot);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cardmem::Figures;
    #[test]
    fn bm4_video_budget_is_fail_closed_and_bounded() {
        assert!(!room(None, PAGE));
        let mut f = Figures {
            budget: 11 << 30,
            system: 11 << 30,
            used: 8 << 30,
        };
        assert!(room(Some(f), BLOCK));
        f.used = 9 << 30;
        assert!(!room(Some(f), PAGE));
        f.used = u64::MAX;
        assert!(!room(Some(f), PAGE));
        f.used = 7 << 30;
        f.system = f.used;
        assert!(!room(Some(f), PAGE));
        assert!(Charge::take(0).is_none());
        assert!(Charge::take(MAX_PLANE + 1).is_none());
        let first = Charge::take(MAX_PLANE).unwrap();
        let second = Charge::take(MAX_PLANE).unwrap();
        assert!(Charge::take(1).is_none());
        drop(first);
        assert_eq!(LIVE.load(Relaxed), MAX_PLANE);
        drop(second);
        assert_eq!(LIVE.load(Relaxed), 0);
    }
    #[test]
    fn bm4_video_pool_chooses_smallest_adequate_buffer() {
        let list = [8, 1, 5, 2, 2];
        for (n, want) in [
            (1, Some(1)),
            (2, Some(3)),
            (3, Some(2)),
            (8, Some(0)),
            (9, None),
        ] {
            assert_eq!(select(list.into_iter(), n), want);
        }
    }
    #[test]
    fn bm4_video_includes_final_row_padding_and_rejects_bad_layouts() {
        let mut part = crate::texture::Part {
            mip: 0,
            slice: 0,
            footprint: Default::default(),
            rows: 4,
        };
        part.footprint.Footprint.Depth = 1;
        part.footprint.Footprint.RowPitch = 16_640;
        let mut f = Footprints {
            parts: vec![part],
            subresources: vec![0],
            total: 65_530,
        };
        assert_eq!(needed(&f), Some(2 * PAGE));
        f.parts[0].footprint.Offset = u64::MAX;
        assert_eq!(needed(&f), None);
        f.parts[0].footprint.Offset = 0;
        f.parts[0].footprint.Footprint.Depth = u32::MAX;
        assert_eq!(needed(&f), None);
        f.subresources.clear();
        assert_eq!(needed(&f), None);
    }
    #[test]
    fn bm4_video_sequential_writes_match_with_guards() {
        for len in [1usize, 255, 256, 257, 65_535, 65_536, 123_457, 2_073_600] {
            let src: Vec<_> = (0..len).map(|i| (i.wrapping_mul(71) >> 1) as u8).collect();
            let mut dst = vec![0x77; len + 128];
            // SAFETY: guarded destination is a different allocation with len bytes.
            unsafe { copy_plane(&src, dst.as_mut_ptr().add(64)) };
            assert!(dst[..64].iter().all(|&b| b == 0x77));
            assert!(dst[len + 64..].iter().all(|&b| b == 0x77));
            assert_eq!(&dst[64..len + 64], &src);
        }
    }
}

// Uses the same mapped-buffer allocator and final BAR write as the opt-in
// path. A real GPU texture readback checks both the partial row and the
// 256-byte pitch. Read back from an ordinary readback resource only.
#[test]
#[ignore = "requires a native B580 and GPU_UPLOAD"]
fn bm4_video_plane_b580_roundtrip() {
    use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8_UNORM, DXGI_SAMPLE_DESC};
    use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
    use windows::core::Interface;
    const W: usize = 1920;
    const H: usize = 1080;
    const P: usize = 2048;
    const N: usize = P * H;
    let host = crate::host::host().expect("D3D12");
    assert!(crate::host::is_intel() && crate::host::host_device_id() == 0xe20b);
    let device = &host.device;
    let (upload, dst) = host
        .card_mapped_buffer(crate::hostmem::Pool::Upload, N as u64)
        .expect("GPU_UPLOAD");
    assert!(!dst.is_null());
    let texture_desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: W as u64,
        Height: H as u32,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_R8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        ..Default::default()
    };
    let read_desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: N as u64,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        ..Default::default()
    };
    let footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
        Offset: 0,
        Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
            Format: DXGI_FORMAT_R8_UNORM,
            Width: W as u32,
            Height: H as u32,
            Depth: 1,
            RowPitch: P as u32,
        },
    };
    let mut cpu = vec![0xAC; N];
    // SAFETY: all resources stay alive across the fence. GPU_UPLOAD is only
    // written before submission or after the prior iteration's fence.
    unsafe {
        let ty = D3D12_COMMAND_LIST_TYPE_DIRECT;
        let queue: ID3D12CommandQueue = device
            .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                Type: ty,
                ..Default::default()
            })
            .unwrap();
        let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
        for seq in 1..=3u64 {
            for y in 0..H {
                for x in 0..W {
                    cpu[y * P + x] = ((x * 31 + y * 53 + seq as usize * 97) % 251) as u8;
                }
            }
            copy_plane(&cpu, dst);
            let mut t: Option<ID3D12Resource> = None;
            let mut r: Option<ID3D12Resource> = None;
            device
                .CreateCommittedResource(
                    &D3D12_HEAP_PROPERTIES {
                        Type: D3D12_HEAP_TYPE_DEFAULT,
                        ..Default::default()
                    },
                    D3D12_HEAP_FLAG_NONE,
                    &texture_desc,
                    D3D12_RESOURCE_STATE_COPY_DEST,
                    None,
                    &mut t,
                )
                .unwrap();
            device
                .CreateCommittedResource(
                    &D3D12_HEAP_PROPERTIES {
                        Type: D3D12_HEAP_TYPE_READBACK,
                        ..Default::default()
                    },
                    D3D12_HEAP_FLAG_NONE,
                    &read_desc,
                    D3D12_RESOURCE_STATE_COPY_DEST,
                    None,
                    &mut r,
                )
                .unwrap();
            let tex = t.unwrap();
            let rb = r.unwrap();
            let alloc: ID3D12CommandAllocator = device.CreateCommandAllocator(ty).unwrap();
            let list: ID3D12GraphicsCommandList = device
                .CreateCommandList(0, ty, &alloc, None::<&ID3D12PipelineState>)
                .unwrap();
            let buffer_at = |b: &ID3D12Resource| D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(b),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: footprint,
                },
            };
            let tex_at = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&tex),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    SubresourceIndex: 0,
                },
            };
            list.CopyTextureRegion(&tex_at, 0, 0, 0, &buffer_at(&upload), None);
            list.ResourceBarrier(&[crate::host::transition(
                &tex,
                D3D12_RESOURCE_STATE_COPY_DEST,
                D3D12_RESOURCE_STATE_COPY_SOURCE,
            )]);
            list.CopyTextureRegion(&buffer_at(&rb), 0, 0, 0, &tex_at, None);
            list.Close().unwrap();
            queue.ExecuteCommandLists(&[Some(list.cast().unwrap())]);
            queue.Signal(&fence, seq).unwrap();
            let event = CreateEventW(None, false, false, None).unwrap();
            let result = fence
                .SetEventOnCompletion(seq, event)
                .map(|_| WaitForSingleObject(event, 10_000));
            CloseHandle(event).unwrap();
            assert_eq!(result.unwrap(), WAIT_OBJECT_0);
            device.GetDeviceRemovedReason().unwrap();
            assert_eq!(fence.GetCompletedValue(), seq);
            let mut mapped = std::ptr::null_mut();
            rb.Map(
                0,
                Some(&D3D12_RANGE { Begin: 0, End: N }),
                Some(&mut mapped),
            )
            .unwrap();
            assert!(!mapped.is_null());
            let mut bad = 0;
            for y in 0..H {
                let bytes = std::slice::from_raw_parts(mapped.cast::<u8>().add(y * P), W);
                bad += bytes
                    .iter()
                    .zip(&cpu[(y * P)..])
                    .filter(|(x, y)| x != y)
                    .count();
            }
            rb.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
            println!(
                "B580 R8 plane seq={seq} width={W} height={H} pitch={P} pixels={} differences={bad}",
                W * H
            );
            assert_eq!(bad, 0);
        }
    }
}
