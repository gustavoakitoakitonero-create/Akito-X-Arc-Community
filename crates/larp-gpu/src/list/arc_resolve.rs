// SPDX-License-Identifier: GPL-3.0-or-later
//! Resolve geometry, adapted from ExzoTikStyle, larpcity/larp#6862.
//! A flattened array/plane index always restarts the mip chain.
use windows::Win32::{Foundation::RECT, Graphics::Direct3D12::*};

type Surface<'a> = (&'a D3D12_RESOURCE_DESC, [u32; 3], u32);

fn extent((desc, shape, sub): Surface<'_>) -> Result<(i32, i32), &'static str> {
    if desc.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D
        || desc.Width == 0
        || desc.Height == 0
        || shape[0] != u32::from(desc.MipLevels)
        || shape[1] != u32::from(desc.DepthOrArraySize)
        || !crate::barriers::subresource_in_range(shape, crate::barriers::WHOLE, sub)
    {
        return Err("invalid resolve texture or subresource");
    }
    let mip = sub % shape[0];
    let axis = |n: u64| {
        n.checked_shr(mip)
            .and_then(|v| i32::try_from(v.max(1)).ok())
            .ok_or("resolve extent outside RECT")
    };
    Ok((axis(desc.Width)?, axis(u64::from(desc.Height))?))
}

/// None means the complete subresource is legal. On mismatch the title
/// resolves the intersection at the origin without scaling either side.
pub(super) fn plan(to: Surface<'_>, from: Surface<'_>) -> Result<Option<RECT>, &'static str> {
    let (a, b) = (to.0, from.0);
    if a.SampleDesc.Count != 1 || b.SampleDesc.Count <= 1 {
        return Err("expected multisample source and single-sample destination");
    }
    let (x, y) = extent(to)?;
    let (u, v) = extent(from)?;
    let whole = a.Width == b.Width
        && a.Height == b.Height
        && a.DepthOrArraySize == b.DepthOrArraySize
        && (x, y) == (u, v);
    Ok((!whole).then_some(RECT {
        left: 0,
        top: 0,
        right: x.min(u),
        bottom: y.min(v),
    }))
}

#[cfg(test)]
fn desc(w: u64, h: u32, m: u16, slices: u16, samples: u32) -> D3D12_RESOURCE_DESC {
    use windows::Win32::Graphics::Dxgi::Common::*;
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: w,
        Height: h,
        DepthOrArraySize: slices,
        MipLevels: m,
        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: samples,
            Quality: 0,
        },
        Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
        ..Default::default()
    }
}

#[test]
fn arc_resolve_selected_extents() {
    let a = desc(128, 64, 3, 2, 1);
    let b = desc(128, 64, 1, 2, 4);
    let source = (&b, [1, 2, 1], 1);
    assert_eq!(plan((&a, [3, 2, 1], 3), source), Ok(None));
    let region = |d: &D3D12_RESOURCE_DESC, shape, n| {
        let r = plan((d, shape, n), source).unwrap().unwrap();
        (r.right, r.bottom)
    };
    assert_eq!(region(&a, [3, 2, 1], 4), (64, 32));
    assert_eq!(region(&a, [3, 2, 2], 11), (32, 16));
    assert_eq!(region(&desc(32, 256, 1, 2, 1), [1, 2, 1], 0), (32, 64));
    assert_eq!(region(&desc(128, 64, 1, 1, 1), [1; 3], 0), (128, 64));
    assert_eq!(region(&desc(256, 128, 2, 2, 1), [2, 2, 1], 1), (128, 64));
    assert!(plan((&a, [3, 2, 1], 6), source).is_err());
    assert!(plan((&a, [3, 2, 0], 0), source).is_err());
    assert!(plan((&a, [3, 2, u32::MAX], 1), source).is_err());
    assert!(plan((&desc(1 << 32, 8, 1, 1, 1), [1; 3], 0), source).is_err());
    assert!(plan(source, source).is_err());
    assert!(plan((&a, [3, 2, 1], 0), (&a, [3, 2, 1], 2)).is_err());
}

#[test]
#[ignore = "physical MSAA resolve on the B580, Debug Layer, isolated process"]
fn arc_b580_resolve_mip() {
    use crate::host::{host, transition};
    use windows::core::Interface;
    let gpu = host().unwrap();
    assert!(gpu.is_arc_b580());
    let messages = crate::host::TEST_VALIDATION_MESSAGES.load(std::sync::atomic::Ordering::Relaxed);
    let info: ID3D12InfoQueue = gpu.device.cast().unwrap();
    let a = desc(64, 32, 2, 1, 1);
    let b = desc(64, 32, 1, 1, 4);
    let heap = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_DEFAULT,
        ..Default::default()
    };
    // SAFETY: the private textures, RTV and readback outlive synchronous
    // execution. Each copy footprint fits the specified mip and row pitch.
    unsafe {
        let make = |d: &D3D12_RESOURCE_DESC, state| -> ID3D12Resource {
            let mut result = None;
            let clear = D3D12_CLEAR_VALUE {
                Format: d.Format,
                Anonymous: D3D12_CLEAR_VALUE_0 {
                    Color: [1., 0., 1., 1.],
                },
            };
            gpu.device
                .CreateCommittedResource(
                    &heap,
                    D3D12_HEAP_FLAG_NONE,
                    d,
                    state,
                    (state == D3D12_RESOURCE_STATE_RENDER_TARGET).then_some(&clear as *const _),
                    &mut result,
                )
                .unwrap();
            result.unwrap()
        };
        let from = make(&b, D3D12_RESOURCE_STATE_RENDER_TARGET);
        let to = make(&a, D3D12_RESOURCE_STATE_RESOLVE_DEST);
        let rtv: ID3D12DescriptorHeap = gpu
            .device
            .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
                NumDescriptors: 1,
                ..Default::default()
            })
            .unwrap();
        let h = rtv.GetCPUDescriptorHandleForHeapStart();
        gpu.device.CreateRenderTargetView(&from, None, h);
        let back = gpu
            .read_back_buffer(crate::hostmem::Pool::Diagnostics, 256 * 48)
            .unwrap();
        let list = gpu.new_list().unwrap();
        list.note_gpu_work();
        let cmd = &list.list;
        cmd.ClearRenderTargetView(h, &[1., 0., 1., 1.], None);
        cmd.ResourceBarrier(&[transition(
            &from,
            D3D12_RESOURCE_STATE_RENDER_TARGET,
            D3D12_RESOURCE_STATE_RESOLVE_SOURCE,
        )]);
        let region: ID3D12GraphicsCommandList1 = cmd.cast().unwrap();
        for mip in 0..=1 {
            let how = plan((&a, [2, 1, 1], mip), (&b, [1, 1, 1], 0)).unwrap();
            assert_eq!(how.is_some(), mip == 1);
            if let Some(r) = how {
                region.ResolveSubresourceRegion(
                    &to,
                    mip,
                    0,
                    0,
                    &from,
                    0,
                    Some(&r),
                    a.Format,
                    D3D12_RESOLVE_MODE_AVERAGE,
                );
            } else {
                cmd.ResolveSubresource(&to, mip, &from, 0, a.Format);
            }
        }
        cmd.ResourceBarrier(&[transition(
            &to,
            D3D12_RESOURCE_STATE_RESOLVE_DEST,
            D3D12_RESOURCE_STATE_COPY_SOURCE,
        )]);
        for mip in 0..=1 {
            let dst = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&back),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                        Offset: u64::from(mip) * 8192,
                        Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                            Format: a.Format,
                            Width: 64 >> mip,
                            Height: 32 >> mip,
                            Depth: 1,
                            RowPitch: 256,
                        },
                    },
                },
            };
            let src = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&to),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    SubresourceIndex: mip,
                },
            };
            cmd.CopyTextureRegion(&dst, 0, 0, 0, &src, None);
        }
        list.close();
        gpu.execute(&[&list]);
        let mut ptr = std::ptr::null_mut();
        back.Map(
            0,
            Some(&D3D12_RANGE {
                Begin: 0,
                End: 256 * 48,
            }),
            Some(&mut ptr),
        )
        .unwrap();
        assert!(!ptr.is_null());
        let mut count = 0;
        for row in 0..48 {
            let pixels = std::slice::from_raw_parts(
                ptr.cast::<u32>().add(64 * row),
                if row < 32 { 64 } else { 32 },
            );
            count += pixels.iter().filter(|&&v| v == 0xffff00ff).count();
        }
        back.Unmap(0, Some(&D3D12_RANGE::default()));
        list.release();
        println!("MSAA4 full and mip verified pixels {count}/2560");
        assert_eq!(count, 2560);
        assert_eq!(info.GetNumStoredMessages(), 0, "{:?}", gpu.log_messages());
        assert_eq!(
            messages,
            crate::host::TEST_VALIDATION_MESSAGES.load(std::sync::atomic::Ordering::Relaxed)
        );
    }
}
