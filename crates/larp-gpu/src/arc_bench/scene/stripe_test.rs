// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use crate::host::transition;
use windows::Win32::Graphics::Dxgi::Common::*;

#[test]
#[ignore = "physical B580 with the selected stripe, RGB and visibility flags"]
fn arc_stripe_b580_reuse() {
    let host = crate::host::host().unwrap();
    assert!(host.is_arc_b580());
    assert!(rgb::stripe_window(5135));
    assert!(!rgb::stripe_window(5137));
    assert_eq!(capacity(), 4 * 32768);
    let warnings = crate::host::TEST_VALIDATION_MESSAGES.load(std::sync::atomic::Ordering::Relaxed);
    let device = &host.device;
    let mut free = Vec::new();
    // SAFETY: synthetic textures. Commit, record, execute and read on the
    // host's direct list. Do not map until execute has completed the list.
    unsafe {
        for (w, h, y, cx, tx, half, format) in [
            (
                1280,
                720,
                319,
                1070,
                1254,
                8,
                DXGI_FORMAT_R16G16B16A16_FLOAT,
            ),
            (
                1920,
                1080,
                479,
                1605,
                1881,
                12,
                DXGI_FORMAT_R16G16B16A16_FLOAT,
            ),
            (1920, 1080, 479, 1605, 1881, 12, DXGI_FORMAT_R8G8B8A8_UNORM),
        ] {
            let mut src: Option<ID3D12Resource> = None;
            device
                .CreateCommittedResource(
                    &D3D12_HEAP_PROPERTIES {
                        Type: D3D12_HEAP_TYPE_DEFAULT,
                        CreationNodeMask: 1,
                        VisibleNodeMask: 1,
                        ..Default::default()
                    },
                    D3D12_HEAP_FLAG_NONE,
                    &D3D12_RESOURCE_DESC {
                        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                        Width: w as u64,
                        Height: h,
                        MipLevels: 1,
                        DepthOrArraySize: 1,
                        Format: format,
                        SampleDesc: DXGI_SAMPLE_DESC {
                            Count: 1,
                            Quality: 0,
                        },
                        Flags: D3D12_RESOURCE_FLAG_NONE,
                        ..Default::default()
                    },
                    D3D12_RESOURCE_STATE_COPY_DEST,
                    None,
                    &mut src,
                )
                .unwrap();
            let src = src.unwrap();
            let list = host.new_list().unwrap();
            list.note_gpu_work();
            let cmd = &list.list;
            // One upload instead of three differently colored fast clears.
            // A clear-value mismatch would trigger debug-layer warning 820.
            let bytes = if format == DXGI_FORMAT_R8G8B8A8_UNORM {
                4usize
            } else {
                8
            };
            let pitch = w as usize * bytes;
            let n = pitch * h as usize;
            assert_eq!(pitch % 256, 0);
            let (upload, ptr) = host.upload_buffer(Pool::Diagnostics, n as u64).unwrap();
            assert!(!ptr.is_null());
            let pixels = std::slice::from_raw_parts_mut(ptr.cast::<u8>(), n);
            pixels.fill(0);
            for (x, channel) in [(cx, 1), (tx, 0)] {
                for col in x - half..x + half {
                    let i = y as usize * pitch + col as usize * bytes;
                    if bytes == 4 {
                        pixels[i + channel] = 255;
                    } else {
                        pixels[i + channel * 2 + 1] = 0x3c;
                    }
                }
            }
            let from = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&upload),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                        Offset: 0,
                        Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                            Format: format,
                            Width: w,
                            Height: h,
                            Depth: 1,
                            RowPitch: pitch as u32,
                        },
                    },
                },
            };
            let to = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&src),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    SubresourceIndex: 0,
                },
            };
            cmd.CopyTextureRegion(&to, 0, 0, 0, &from, None);
            cmd.ResourceBarrier(&[transition(
                &src,
                D3D12_RESOURCE_STATE_COPY_DEST,
                D3D12_RESOURCE_STATE_COPY_SOURCE,
            )]);
            let before = free.len();
            let probe = Probe::issue(host, &list, &src, &mut free, Some(([w, h], 5135))).unwrap();
            assert_eq!(probe.stripe, Some(y as u32));
            assert!(probe.upper && free.is_empty());
            let plain = Probe::issue(host, &list, &src, &mut free, Some(([w, h], 5137))).unwrap();
            assert!(plain.upper && plain.stripe.is_none());
            list.close();
            host.execute(&[&list]);
            let step = probe.layout.pixel_bytes().unwrap();
            for (p, wanted) in [
                (&probe, [[0, 4096, 0], [4096, 0, 0]]),
                (&plain, [[0; 3]; 2]),
            ] {
                assert_eq!(p.buffer.GetDesc().Width, 131072);
                let mut ptr = std::ptr::null_mut();
                p.buffer
                    .Map(
                        0,
                        Some(&D3D12_RANGE {
                            Begin: 0,
                            End: capacity(),
                        }),
                        Some(&mut ptr),
                    )
                    .unwrap();
                assert!(!ptr.is_null());
                for i in 0..4 {
                    let row = std::slice::from_raw_parts(
                        ptr.cast::<u8>().add(i * 32768),
                        w as usize * step,
                    );
                    let expected = if i == 3 { wanted } else { [[0; 3]; 2] };
                    assert_eq!(rgb::stripe_means(p.layout, row), Some(expected));
                }
                p.buffer.Unmap(0, Some(&D3D12_RANGE::default()));
                assert!(p.read("before", 5135, 1).is_some());
            }
            println!(
                "B580 {w}x{h} format={} y={y} control=green target=red original rows unchanged spare={before}",
                format.0
            );
            free.push(probe.buffer);
            list.release();
            device.GetDeviceRemovedReason().unwrap();
            assert!(host.log_messages().is_none());
        }
    }
    assert_eq!(
        crate::host::TEST_VALIDATION_MESSAGES.load(std::sync::atomic::Ordering::Relaxed),
        warnings
    );
}
