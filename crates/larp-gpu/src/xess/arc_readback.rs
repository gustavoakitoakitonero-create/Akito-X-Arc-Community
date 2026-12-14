//! Standalone GPU contract test. No title, swap chain, input or interpolation.
use super::*;
use crate::host::transition;
use crate::hostmem::Pool;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::{Direct3D12::*, Dxgi::Common::*};

const W: u32 = 1920;
const H: u32 = 1080;
const RGBA: DXGI_FORMAT = DXGI_FORMAT_R16G16B16A16_FLOAT;
const PITCH: u32 = W * 8;
const BYTES: u64 = PITCH as u64 * H as u64;

fn inspect(bytes: &[u16]) -> (usize, usize) {
    // Half-precision positive values are monotonic in their bit representation.
    // Exclude the split and the border from color dominance, never from coverage.
    let mut correct = 0;
    let mut tested = 0;
    for (i, rgb) in bytes.chunks_exact(4).enumerate() {
        assert!(
            rgb[..3].iter().all(|v| v & 0x7c00 != 0x7c00),
            "non-finite RGB at {i}"
        );
        assert_ne!(
            &rgb[..3],
            &[0, 0x3c00, 0],
            "green clear still visible at {i}"
        );
        let x = i % W as usize;
        let y = i / W as usize;
        if x < 16 || x >= W as usize - 16 || y < 16 || y >= H as usize - 16 || x.abs_diff(960) < 24
        {
            continue;
        }
        tested += 1;
        let channel = if x < 960 { 0 } else { 2 };
        let positive = |v: u16| if v & 0x8000 == 0 { v } else { 0 };
        let other = positive(rgb[2 - channel]).max(positive(rgb[1]));
        if positive(rgb[channel]) > other && positive(rgb[channel]) >= 0x2800 {
            correct += 1;
        }
    }
    (correct, tested)
}

#[test]
#[ignore = "requires the packaged Intel XeSS SR runtime and physical B580"]
fn arc_b580_xess_pixels() {
    let (_, desc) = crate::arc_adapter::hardware().into_iter().next().unwrap();
    assert_eq!((desc.VendorId, desc.DeviceId), (0x8086, 0xe20b));
    let host = crate::host::host().expect("D3D12");
    let dev = &host.device;
    // SAFETY: all commands use owned COM objects on this device. All referenced
    // objects stay in scope until the fence completes. A submission timeout
    // terminates just this isolated test process without unwinding live resources.
    unsafe {
        let luid = dev.GetAdapterLuid();
        assert_eq!(
            (luid.HighPart, luid.LowPart),
            (desc.AdapterLuid.HighPart, desc.AdapterLuid.LowPart)
        );
        println!(
            "B580 {:08x}:{:08x} {}",
            luid.HighPart,
            luid.LowPart,
            prepare().unwrap()
        );
        let api = API.get().unwrap();
        let queue: ID3D12CommandQueue = dev
            .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default())
            .unwrap();
        let freq = queue.GetTimestampFrequency().unwrap();
        assert!(freq > 0);
        // Same input, camera, context and resources in both arms. The control
        // copies the exact full-size geometric reference instead of running SR.
        for (width, height, sr) in [(1120, 624, false), (1120, 624, true),
            (1280, 720, true), (1114, 626, true), (960, 540, true), (960, 544, false), (960, 544, true)] {
            let start = Instant::now();
            let raw = [0u32, 0, 0, 0, 0x29, width, height, W, H];
            let (ctx, status) = create(raw.as_ptr().cast());
            assert_eq!(status, FFX_OK);
            let runtime = ctx.runtime.as_ref().unwrap();
            let init = (api.init)(runtime.handle, &ctx.params(init_flags(ctx.flags, false)));
            assert!(init >= SUCCESS, "{}", result_name(init));
            let setup_ms = start.elapsed().as_secs_f64() * 1000.;
            let list = host.new_list().unwrap();
            let cmd = &list.list;
            let rtvs: ID3D12DescriptorHeap = dev
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
                    NumDescriptors: 5,
                    ..Default::default()
                })
                .unwrap();
            let alloc = |slot: usize, format, clear: [f32; 4]| {
                let output = slot == 3;
                let full = output || slot == 4;
                let mut resource: Option<ID3D12Resource> = None;
                dev.CreateCommittedResource(
                    &D3D12_HEAP_PROPERTIES {
                        Type: D3D12_HEAP_TYPE_DEFAULT,
                        ..Default::default()
                    },
                    D3D12_HEAP_FLAG_NONE,
                    &D3D12_RESOURCE_DESC {
                        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                        Format: format,
                        Width: u64::from(if full { W } else { width }),
                        Height: if full { H } else { height },
                        DepthOrArraySize: 1,
                        MipLevels: 1,
                        SampleDesc: DXGI_SAMPLE_DESC {
                            Count: 1,
                            Quality: 0,
                        },
                        Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET
                            | if output {
                                D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS
                            } else {
                                D3D12_RESOURCE_FLAG_NONE
                            },
                        ..Default::default()
                    },
                    D3D12_RESOURCE_STATE_RENDER_TARGET,
                    None,
                    &mut resource,
                )
                .unwrap();
                let r = resource.unwrap();
                let mut dst = rtvs.GetCPUDescriptorHandleForHeapStart();
                dst.ptr += slot
                    * dev.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_RTV) as usize;
                dev.CreateRenderTargetView(&r, None, dst);
                cmd.ClearRenderTargetView(dst, &clear, None);
                if slot == 0 || slot == 4 {
                    let (width, height) = if full { (W, H) } else { (width, height) };
                    let rect = RECT {
                        left: (width / 2) as i32,
                        top: 0,
                        right: width as i32,
                        bottom: height as i32,
                    };
                    cmd.ClearRenderTargetView(dst, &[0.02, 0.02, 0.8, 1.0], Some(&[rect]));
                }
                cmd.ResourceBarrier(&[transition(
                    &r,
                    D3D12_RESOURCE_STATE_RENDER_TARGET,
                    if output {
                        D3D12_RESOURCE_STATE_UNORDERED_ACCESS
                    } else {
                        D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE
                    },
                )]);
                r
            };
            let color = alloc(0, RGBA, [0.8, 0.02, 0.02, 1.]);
            let velocity = alloc(1, DXGI_FORMAT_R16G16_FLOAT, [0.; 4]);
            let depth = alloc(2, DXGI_FORMAT_R32_FLOAT, [0.5; 4]);
            let output = alloc(3, RGBA, [0., 1., 0., 1.]);
            let reference = alloc(4, RGBA, [0.8, 0.02, 0.02, 1.]);
            let params = ExecuteParams {
                color: color.as_raw(),
                velocity: velocity.as_raw(),
                depth: depth.as_raw(),
                output: output.as_raw(),
                exposure_scale: std::ptr::null_mut(),
                responsive_mask: std::ptr::null_mut(),
                jitter: [0., 0.],
                exposure: 1.,
                reset_history: 1,
                input: [width, height],
                color_base: [0; 2],
                velocity_base: [0; 2],
                depth_base: [0; 2],
                responsive_mask_base: [0; 2],
                reserved0: [0; 2],
                output_base: [0; 2],
                descriptor_heap: std::ptr::null_mut(),
                descriptor_heap_offset: 0,
            };
            let mut queries: Option<ID3D12QueryHeap> = None;
            dev.CreateQueryHeap(
                &D3D12_QUERY_HEAP_DESC {
                    Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP,
                    Count: 2,
                    NodeMask: 0,
                },
                &mut queries,
            )
            .unwrap();
            let queries = queries.unwrap();
            let back = host.read_back_buffer(Pool::ReadBack, BYTES + 16).unwrap();
            cmd.EndQuery(&queries, D3D12_QUERY_TYPE_TIMESTAMP, 0);
            let result = if sr {
                let rc = (api.execute)(runtime.handle, cmd.as_raw(), &params);
                assert!(rc >= SUCCESS, "{}x{} {}", width, height, result_name(rc));
                Some(rc)
            } else {
                cmd.ResourceBarrier(&[
                    transition(&reference, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE, D3D12_RESOURCE_STATE_COPY_SOURCE),
                    transition(&output, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_DEST),
                ]);
                cmd.CopyResource(&output, &reference);
                None
            };
            cmd.EndQuery(&queries, D3D12_QUERY_TYPE_TIMESTAMP, 1);
            cmd.ResolveQueryData(&queries, D3D12_QUERY_TYPE_TIMESTAMP, 0, 2, &back, BYTES);
            cmd.ResourceBarrier(&[transition(
                &output,
                if sr { D3D12_RESOURCE_STATE_UNORDERED_ACCESS } else { D3D12_RESOURCE_STATE_COPY_DEST },
                D3D12_RESOURCE_STATE_COPY_SOURCE,
            )]);
            let to = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&back),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                        Offset: 0,
                        Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                            Format: RGBA,
                            Width: W,
                            Height: H,
                            Depth: 1,
                            RowPitch: PITCH,
                        },
                    },
                },
            };
            let from = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&output),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    SubresourceIndex: 0,
                },
            };
            cmd.CopyTextureRegion(&to, 0, 0, 0, &from, None);
            list.close();
            let fence: ID3D12Fence = dev.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
            let submitted = Instant::now();
            queue.ExecuteCommandLists(&[Some(cmd.cast().unwrap())]);
            if queue.Signal(&fence, 1).is_err() {
                eprintln!("Direct queue signal failed");
                std::process::exit(70);
            }
            while fence.GetCompletedValue() < 1 {
                if submitted.elapsed() > Duration::from_secs(15) {
                    eprintln!("B580 readback timeout");
                    std::process::exit(71);
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            dev.GetDeviceRemovedReason().unwrap();
            let mut data = std::ptr::null_mut();
            back.Map(0, None, Some(&mut data)).unwrap();
            let pixels =
                std::slice::from_raw_parts(data.cast::<u16>(), BYTES as usize / 2).to_vec();
            let ticks = data
                .cast::<u8>()
                .add(BYTES as usize)
                .cast::<[u64; 2]>()
                .read_unaligned();
            back.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
            assert!(ticks[1] > ticks[0]);
            let gpu_ms = 1000. * (ticks[1] - ticks[0]) as f64 / freq as f64;
            let (correct, tested) = inspect(&pixels);
            println!(
                "{width}x{height} -> {W}x{H} preset={} sr={sr} rc={result:?} setup_ms={setup_ms:.3} operation_gpu_ms={gpu_ms:.3} finite_rgb={} correct={correct}/{tested}",
                ctx.quality,
                pixels.len() / 4
            );
            assert!(tested > 1_900_000 && correct * 100 >= tested * 99);
            // Observe the test process while the context is still live. Never load a
            // provider to check for it. This says nothing about another process.
            if width == 960 && height == 544 && sr {
                let present = |name: &str| {
                    let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
                    !windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(wide.as_ptr()).is_null()
                };
                let checked = ["_nvngx.dll", "nvngx.dll", "nvngx_dlss.dll", "nvngx_dlssd.dll",
                    "nvngx_dlssg.dll", "dlssg_sm86.dll", "sl.interposer.dll", "sl.reflex.dll",
                    "sl.dlss.dll", "sl.dlss_g.dll", "libxess_fg.dll"];
                let loaded: Vec<_> = checked.iter().filter(|name| present(name)).collect();
                println!("XeSS module={} other providers={loaded:?} checked={}", present("libxess.dll"), checked.len());
                assert!(present("libxess.dll") && loaded.is_empty());
            }
        }
    }
}
