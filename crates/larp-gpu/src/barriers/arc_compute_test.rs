// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use windows::Win32::Graphics::{Direct3D12::*, Dxgi::Common::*};
#[test]
#[ignore = "standalone B580 with D3D12 debug layer"]
fn arc_b580_queue_barriers() {
    assert!(std::env::var_os("LARP_D3D12_DEBUG").is_some());
    assert!(crate::queues::async_compute());
    let h = crate::host::host().unwrap();
    assert!(h.is_arc_b580());
    let dev = &h.device;
    let messages = dev.cast::<ID3D12InfoQueue>().unwrap();
    assert_eq!(h.log_messages(), None);
    // SAFETY: own queue and texture. Hold all resources until completion.
    // On signal failure/timeout exit this isolated test process without unwinding.
    unsafe {
        let ty = D3D12_COMMAND_LIST_TYPE_COMPUTE;
        let q: ID3D12CommandQueue = dev
            .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                Type: ty,
                ..Default::default()
            })
            .unwrap();
        let alloc: ID3D12CommandAllocator = dev.CreateCommandAllocator(ty).unwrap();
        let cl: ID3D12GraphicsCommandList7 = dev.CreateCommandList(0, ty, &alloc, None).unwrap();
        for hash in ["214cae4f6e1ef745", "e622b718b6d9b057"] {
            for wait in exposure_barriers(hash) {
                record(&cl, std::slice::from_ref(wait), &[]);
            }
        }
        let mut tex: Option<ID3D12Resource> = None;
        dev.CreateCommittedResource(
            &D3D12_HEAP_PROPERTIES {
                Type: D3D12_HEAP_TYPE_DEFAULT,
                ..Default::default()
            },
            D3D12_HEAP_FLAG_NONE,
            &D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Format: DXGI_FORMAT_R32_UINT,
                Width: 64,
                Height: 64,
                MipLevels: 1,
                DepthOrArraySize: 1,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                ..Default::default()
            },
            D3D12_RESOURCE_STATE_COMMON,
            None,
            &mut tex,
        )
        .unwrap();
        let tex = tex.unwrap();
        let pool = crate::hostmem::Pool::Diagnostics;
        let (upload, ptr) = h.upload_buffer(pool, 16384).unwrap();
        let read = h.read_back_buffer(pool, 16384).unwrap();
        // Include high-bit words and NaN payloads that must stay bit-exact.
        let pattern = |i: usize| 0xff800000u32 ^ (i as u32).wrapping_mul(0x10001);
        for i in 0..4096 {
            ptr.cast::<u32>().add(i).write(pattern(i));
        }
        // Borrow the live resources for the two copies, as in the scene probe.
        let image = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(&tex),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                SubresourceIndex: 0,
            },
        };
        let linear = |r: &ID3D12Resource| D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(r),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                    Offset: 0,
                    Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                        Format: DXGI_FORMAT_R32_UINT,
                        Width: 64,
                        Height: 64,
                        Depth: 1,
                        RowPitch: 256,
                    },
                },
            },
        };
        let mut from = (LAYOUT_COMMON, ACCESS_COMMON);
        for to in [
            (18, ACCESS_COMMON),
            (23, ACCESS_COPY_DEST),
            (19, ACCESS_SHADER_RESOURCE),
            (20, ACCESS_UNORDERED_ACCESS),
            (21, ACCESS_SHADER_RESOURCE),
            (22, ACCESS_COPY_SOURCE),
            (LAYOUT_COMMON, ACCESS_COMMON),
        ] {
            record(
                &cl,
                &[],
                &[Texture {
                    sync: [SYNC_ALL; 2],
                    layout: [from.0, to.0],
                    access: [from.1, to.1],
                    resource: tex.as_raw(),
                    sub: WHOLE,
                    flags: 0,
                }],
            );
            if to.0 == 23 {
                cl.CopyTextureRegion(&image, 0, 0, 0, &linear(&upload), None);
            }
            if to.0 == 22 {
                cl.CopyTextureRegion(&linear(&read), 0, 0, 0, &image, None);
            }
            from = to;
        }
        record(
            &cl,
            &[Global {
                sync: [SYNC_ALL; 2],
                access: [0x8000, 0x4000],
            }],
            &[],
        );
        let closed = cl.Close();
        let before = messages.GetNumStoredMessages();
        assert_eq!(h.log_messages(), None);
        assert_eq!(before, 0);
        closed.unwrap();
        let fence: ID3D12Fence = dev.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
        q.ExecuteCommandLists(&[Some(cl.cast().unwrap())]);
        if q.Signal(&fence, 1).is_err() {
            std::process::exit(72)
        }
        let start = std::time::Instant::now();
        while fence.GetCompletedValue() < 1 {
            if start.elapsed().as_secs() >= 10 {
                std::process::exit(73)
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        dev.GetDeviceRemovedReason().unwrap();
        let mut mapped = std::ptr::null_mut();
        read.Map(0, None, Some(&mut mapped)).unwrap();
        assert!(!mapped.is_null());
        for i in 0..4096 {
            assert_eq!(mapped.cast::<u32>().add(i).read(), pattern(i));
        }
        read.Unmap(0, Some(&D3D12_RANGE::default()));
        eprintln!("R32_UINT readback verified: 4096/4096");
        let after = messages.GetNumStoredMessages();
        for i in 0..after {
            let mut len = 0;
            messages.GetMessage(i, None, &mut len).unwrap();
            let mut data = vec![0u64; len.div_ceil(8)];
            let msg = data.as_mut_ptr().cast::<D3D12_MESSAGE>();
            messages.GetMessage(i, Some(msg), &mut len).unwrap();
            let desc =
                std::slice::from_raw_parts((*msg).pDescription, (*msg).DescriptionByteLength);
            eprintln!(
                "D3D12 {} {}",
                (*msg).ID.0,
                String::from_utf8_lossy(desc).trim_end_matches('\0')
            );
        }
        assert_eq!(h.log_messages(), None);
        assert_eq!(after, 0);
        println!(
            "B580 COMPUTE seven texture transitions + RTAS ordering, debug messages={before}/{after}"
        );
    }
}
