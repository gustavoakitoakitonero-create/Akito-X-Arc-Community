// SPDX-License-Identifier: GPL-3.0-or-later
// Regression for LarpCity #6889, ExzoTikStyle, 82638cd. This test uses a
// real B580 texture. Never submit if the strong owner was lost.
#[test]
#[ignore = "isolated B580 device, copyback first queue must be empty"]
fn arc_b580_copyback_source() {
    use windows::Win32::Graphics::Dxgi::Common::*;
    let gpu = crate::host::host().unwrap();
    assert!(gpu.is_arc_b580());
    let old = crate::host::TEST_VALIDATION_MESSAGES.load(Relaxed);
    let list = gpu.new_list().unwrap();
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: 1,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        ..Default::default()
    };
    let mut raw = None;
    // SAFETY: isolated texture; no GPU operations until after lifetime checks.
    unsafe {
        gpu.device
            .CreateCommittedResource(
                &D3D12_HEAP_PROPERTIES {
                    Type: D3D12_HEAP_TYPE_DEFAULT,
                    CreationNodeMask: 1,
                    VisibleNodeMask: 1,
                    ..Default::default()
                },
                D3D12_HEAP_FLAG_NONE,
                &desc,
                D3D12_RESOURCE_STATE_COPY_DEST,
                None,
                &mut raw,
            )
            .unwrap();
    }
    let copy = Arc::new(HostTexture::copyback_test_texture(raw.unwrap()));
    let weak = Arc::downgrade(&copy);
    let key = Arc::as_ptr(&copy) as usize;
    let b = Block::make(512).unwrap();
    let k = Arc::new(Kept {
        case: Case::ReadMap,
        buffer: b.buffer,
        data: b.data,
        size: b.size,
        footprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
            Offset: 0,
            Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                Format: desc.Format,
                Width: 1,
                Height: 1,
                Depth: 1,
                RowPitch: 256,
            },
        },
        in_air: Mutex::default(),
        ran_sent: AtomicU64::new(0),
        #[cfg(feature = "diagnostics")]
        checked: AtomicU64::new(0),
    });
    {
        let mut live = kept_mut();
        assert!(live.first.is_empty());
        live.by_resource.insert(key, k.clone());
        live.first.push((k.clone(), copy));
    }
    let work = written(&[]);
    assert_eq!(work.len(), 1);
    super::defer_textures(&list, work, 7);
    forget(key);
    println!("source owners before submit={} sent=7", weak.strong_count());
    assert_eq!(
        weak.strong_count(),
        1,
        "recorded copy lost its source before submit"
    );
    let src = weak.upgrade().unwrap();
    let (up, ptr) = gpu
        .upload_buffer(crate::hostmem::Pool::Diagnostics, 512)
        .unwrap();
    let expected = 0xff336699u32;
    assert!(!ptr.is_null());
    list.note_gpu_work();
    // SAFETY: the submitted list retains both ends. The local upload lives
    // through the synchronous execute. Destination is read only after fence.
    unsafe {
        ptr.cast::<u32>().write_unaligned(expected);
        let upload = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(&up),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: k.footprint,
            },
        };
        let tex = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(&src.texture),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                SubresourceIndex: 0,
            },
        };
        list.list.CopyTextureRegion(&tex, 0, 0, 0, &upload, None);
        list.list.ResourceBarrier(&[crate::host::transition(
            &src.texture,
            D3D12_RESOURCE_STATE_COPY_DEST,
            D3D12_RESOURCE_STATE_COPY_SOURCE,
        )]);
    }
    record(&list.list, &[(k.clone(), src)]);
    assert_eq!(weak.strong_count(), 1);
    list.close();
    gpu.execute(&[&list]);
    // SAFETY: committed readback has a lifetime mapping and k is still live.
    let observed = unsafe { (k.data as *const u32).read_unaligned() };
    assert_eq!(observed, expected);
    assert_eq!(weak.strong_count(), 0);
    assert_eq!(k.ran_sent.load(Relaxed), 8);
    assert!(k.in_air.lock().unwrap().is_empty());
    list.release();
    assert!(gpu.log_messages().is_none());
    assert_eq!(crate::host::TEST_VALIDATION_MESSAGES.load(Relaxed), old);
    println!("copyback DIRECT texel={observed:08x} owners after fence=0 sent+1=8");
}
