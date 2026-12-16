// SPDX-License-Identifier: GPL-3.0-or-later
// Regression scenario from larpcity/larp#6697, independent DX12 readback.
use super::{HeapProperties, Held, RESOURCE_IIDS, ResourceDesc, S_OK, create_committed, host_copy};
use crate::host::{compile, host, root_param_descriptor, root_signature_from_params, transition};
use crate::hostmem::Pool;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::{Interface, s};

const W: usize = 37;
const H: usize = 19;
const PITCH: usize = 256;
const SLICE: usize = 5120;
fn make(format: DXGI_FORMAT) -> Held {
    let desc = ResourceDesc {
        dimension: 3,
        alignment: 0,
        width: W as u64,
        height: H as u32,
        depth_or_array_size: 1,
        mip_levels: 1,
        format: format.0 as u32,
        sample_count: 1,
        sample_quality: 0,
        layout: 0,
        flags: 0,
    };
    let heap = HeapProperties {
        kind: 1,
        cpu_pages: 0,
        pool: 0,
        creation_nodes: 1,
        visible_nodes: 1,
    };
    let mut ptr = std::ptr::null();
    let status = create_committed(
        std::ptr::null_mut(),
        &heap,
        0,
        &desc,
        0,
        std::ptr::null(),
        &RESOURCE_IIDS[0],
        &mut ptr,
    );
    assert_eq!(status, S_OK);
    assert!(!ptr.is_null());
    Held(ptr)
}

#[test]
#[ignore = "Requires B580 and LARP_D3D12_DEBUG=1"]
fn arc_alias_read_after_srv_b580() {
    // Debug interfaces are set only in this standalone test, before device creation.
    // Use normal GBV with state tracking for this fixture.
    let gbv = std::env::var("ARC_TEST_ALIAS_GBV").as_deref() == Ok("1");
    if gbv {
        assert!(std::env::var_os("LARP_D3D12_GBV").is_none());
        let mut interface: Option<ID3D12Debug1> = None;
        // SAFETY: no device exists in this process yet.
        unsafe {
            D3D12GetDebugInterface(&mut interface).unwrap();
            let debug = interface.unwrap();
            debug.EnableDebugLayer();
            debug.SetEnableGPUBasedValidation(true);
        }
    }
    let gpu = host().unwrap();
    assert!(gpu.is_arc_b580());
    let info: ID3D12InfoQueue = gpu.device.cast().expect("debug layer");
    let range = D3D12_DESCRIPTOR_RANGE {
        RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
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
    let root = root_signature_from_params(
        &gpu.device,
        &[
            table,
            root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_UAV, 0),
        ],
    )
    .unwrap();
    let code = compile(
        r"
    Texture2D<float4> src : register(t0);
    RWByteAddressBuffer outputBytes : register(u0);
    [numthreads(8,8,1)]
    void main(uint3 p:SV_DispatchThreadID){
        if(p.x>=37 || p.y>=19) return;
        uint4 v=(uint4)round(src.Load(int3(p.xy,0))*255.0);
        outputBytes.Store(4*(37*p.y+p.x),v.x|(v.y<<8)|(v.z<<16)|(v.w<<24));
    }",
        s!("main"),
        s!("cs_5_0"),
    )
    .unwrap();
    let (upload, data) = gpu.upload_buffer(Pool::Bind, (SLICE * 2) as u64).unwrap();
    let (sampled, seen) = gpu.shared_buffer(Pool::Bind, (W * H * 4) as u64).unwrap();
    let (out, dst) = gpu.shared_buffer(Pool::Bind, (SLICE * 3) as u64).unwrap();
    let expected =
        |pass: usize, x: usize, y: usize| (x + y * W) as u32 ^ [0xbe781234, 0x66889900][pass];
    // SAFETY: textures are live through synchronous execution. Each 256-byte row and
    // 512-aligned footprint fits its allocation. No descriptor is mutated in flight.
    unsafe {
        let pso: ID3D12PipelineState = gpu
            .device
            .CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&root),
                CS: D3D12_SHADER_BYTECODE {
                    pShaderBytecode: code.as_ptr().cast(),
                    BytecodeLength: code.len(),
                },
                ..Default::default()
            })
            .unwrap();
        let views: ID3D12DescriptorHeap = gpu
            .device
            .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                NumDescriptors: 1,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                ..Default::default()
            })
            .unwrap();
        let part = |tex: &ID3D12Resource| D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(tex),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                SubresourceIndex: 0,
            },
        };
        let rows =
            |buf: &ID3D12Resource, format: DXGI_FORMAT, pass: usize| D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(buf),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                        Offset: (SLICE * pass) as u64,
                        Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                            Format: format,
                            Width: W as u32,
                            Height: H as u32,
                            Depth: 1,
                            RowPitch: PITCH as u32,
                        },
                    },
                },
            };
        let common = D3D12_RESOURCE_STATE_COMMON;
        let write = D3D12_RESOURCE_STATE_COPY_DEST;
        let read = D3D12_RESOURCE_STATE_COPY_SOURCE;
        let srv = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
        let rgba = DXGI_FORMAT_R8G8B8A8_UNORM;
        let mut bad = 0;
        for mode in ["one", "batch", "flush"] {
            for srv_first in [true, false] {
                for fmt in [DXGI_FORMAT_R32_UINT, rgba] {
                    eprintln!("alias order_srv_first={srv_first} mode={mode} gbv={gbv}");
                    let before = crate::texture::alias_copy_counts();
                    let src = make(rgba);
                    let alias = make(fmt);
                    let a = host_copy(src.get()).unwrap();
                    let b = host_copy(alias.get()).unwrap();
                    let from = &a.texture;
                    let to = &b.texture;
                    gpu.device.CreateShaderResourceView(
                        from,
                        None,
                        views.GetCPUDescriptorHandleForHeapStart(),
                    );
                    seen.write_bytes(0xcc, W * H * 4);
                    dst.write_bytes(0xcd, SLICE * 3);
                    let mut cmd = gpu.new_list().unwrap();
                    let mut prefix = None;
                    for pass in 0..3 {
                        if pass == 1 && mode != "one" {
                            cmd.note_gpu_work();
                            cmd.close();
                            if mode == "flush" {
                                gpu.execute(&[&cmd]);
                            } else {
                                prefix = Some(cmd);
                            }
                            cmd = gpu.new_list().unwrap();
                        }
                        let cl = &cmd.list;
                        let sample = |state| {
                            cl.ResourceBarrier(&[transition(from, state, srv)]);
                            cmd.uses(src.get(), &a, srv.0 as u32);
                            cl.SetPipelineState(&pso);
                            cl.SetDescriptorHeaps(&[Some(views.clone())]);
                            cl.SetComputeRootSignature(&root);
                            cl.SetComputeRootDescriptorTable(
                                0,
                                views.GetGPUDescriptorHandleForHeapStart(),
                            );
                            cl.SetComputeRootUnorderedAccessView(1, sampled.GetGPUVirtualAddress());
                            cl.Dispatch(5, 3, 1);
                            cl.ResourceBarrier(&[transition(from, srv, read)]);
                        };
                        if pass < 2 {
                            for y in 0..H {
                                for x in 0..W {
                                    data.add(pass * SLICE + y * PITCH + 4 * x)
                                        .cast::<u32>()
                                        .write(expected(pass, x, y));
                                }
                            }
                            cmd.uses(src.get(), &a, write.0 as u32);
                            cl.ResourceBarrier(&[transition(
                                from,
                                if pass == 0 { common } else { read },
                                write,
                            )]);
                            cl.CopyTextureRegion(
                                &part(from),
                                0,
                                0,
                                0,
                                &rows(&upload, rgba, pass),
                                None,
                            );
                            if pass == 1 && srv_first {
                                sample(write);
                            } else {
                                cl.ResourceBarrier(&[transition(from, write, read)]);
                            }
                        }
                        cl.ResourceBarrier(&[transition(to, common, write)]);
                        if pass == 1 && mode == "one" {
                            let (_, Some((_, copied, current))) = cmd.observed_alias(&b).unwrap() else {panic!("missing alias before refresh")};
                            assert_ne!(copied, current, "the previous copy must be distinguishable before refresh");
                        }
                        assert!(crate::texture::alias(&cmd, alias.get(), src.get()));
                        let held = std::sync::Arc::strong_count(&a);
                        let (_, Some((owner, copied, current))) = cmd.observed_alias(&b).unwrap() else {panic!("missing alias after refresh")};
                        assert!(owner.ptr_eq(&std::sync::Arc::downgrade(&a)));
                        assert_eq!(copied, current);
                        assert_eq!(held, std::sync::Arc::strong_count(&a), "observation may not retain the origin");
                        cl.ResourceBarrier(&[transition(to, write, read)]);
                        cmd.uses(alias.get(), &b, read.0 as u32);
                        cl.CopyTextureRegion(&rows(&out, fmt, pass), 0, 0, 0, &part(to), None);
                        cl.ResourceBarrier(&[transition(to, read, common)]);
                        if pass == 1 && !srv_first {
                            sample(read);
                        }
                    }
                    cmd.list.ResourceBarrier(&[transition(from, read, common)]);
                    cmd.note_gpu_work();
                    cmd.close();
                    if let Some(first) = &prefix {
                        gpu.execute(&[first, &cmd]);
                    } else {
                        gpu.execute(&[&cmd]);
                    }
                    gpu.device.GetDeviceRemovedReason().unwrap();
                    assert_eq!(info.GetNumStoredMessages(), 0, "{:?}", gpu.log_messages());
                    let mut hits = [0usize; 3];
                    let mut stale = [0usize; 3];
                    for y in 0..H {
                        for x in 0..W {
                            assert_eq!(seen.cast::<u32>().add(y * W + x).read(), expected(1, x, y));
                            for pass in 0..3 {
                                let pixel = dst
                                    .add(pass * SLICE + y * PITCH + 4 * x)
                                    .cast::<u32>()
                                    .read();
                                hits[pass] += usize::from(pixel == expected(pass.min(1), x, y));
                                stale[pass] += usize::from(pass > 0 && pixel == expected(0, x, y));
                            }
                        }
                    }
                    eprintln!(
                        "B580 37x19 dst={} source_srv=703 hits={hits:?} stale={stale:?} debug=0",
                        fmt.0
                    );
                    let after = crate::texture::alias_copy_counts();
                    let counts = [after[0] - before[0], after[1] - before[1]];
                    eprintln!("direct,staged={counts:?}");
                    assert_eq!(counts[0] + counts[1], 2, "third read must reuse B");
                    if fmt == DXGI_FORMAT_R32_UINT {
                        assert_eq!(counts[0], 0);
                    }
                    bad += 3 * W * H - hits.iter().sum::<usize>();
                }
            }
        }
        assert_eq!(bad, 0);
    }
}

// A descriptor may outlive the render target bound to the same title address.
#[test]
#[ignore = "B580, run in its own process with LARP_D3D12_DEBUG=1"]
fn arc_alias_rebound_descriptor_b580() {
    let gpu = host().unwrap();
    assert!(gpu.is_arc_b580());
    let info: ID3D12InfoQueue = gpu.device.cast().unwrap();
    let owner = make(DXGI_FORMAT_R32_UINT);
    let view = owner.get();
    let resource = super::resource(view);
    resource
        .host
        .placed
        .store(true, std::sync::atomic::Ordering::Relaxed);
    let address = resource.data() as u64;
    assert_ne!(address, 0);
    let colours = [[1.0f32, 0., 0., 1.], [0., 1., 0., 1.]];
    let bind = |index: usize| {
        let desc = ResourceDesc {
            format: DXGI_FORMAT_R8G8B8A8_UNORM.0 as u32,
            flags: 1,
            ..resource.desc
        };
        let mut obj = std::ptr::null();
        let [r, g, b, a] = colours[index].map(f32::to_bits);
        let clear = [desc.format, r, g, b, a];
        let status = super::create_at_address(
            std::ptr::null(),
            address,
            &desc,
            0,
            clear.as_ptr().cast(),
            &RESOURCE_IIDS[0],
            &mut obj,
        );
        assert_eq!(status, S_OK);
        assert!(!obj.is_null());
        Held(obj)
    };
    let early = crate::descriptor::host::TextureSide::of(
        &crate::descriptor::View::Shader(view as usize, None),
        true,
    );
    assert!(early.current_alias(view).is_none());
    let first = bind(0);
    let kept = crate::descriptor::host::TextureSide::of(
        &crate::descriptor::View::Shader(view as usize, None),
        true,
    );
    let lookup = || kept.current_alias(view).map(|p| p.get());
    assert_eq!(lookup(), Some(first.get()));
    // Reuse one descriptor through two distinct targets at exactly the
    // same title address. Only the writer and its known solid colour change.
    let rt = gpu.device.clone();
    let (out, dst) = gpu.shared_buffer(Pool::Bind, (SLICE * 2) as u64).unwrap();
    let cmd = gpu.new_list().unwrap();
    let target = host_copy(view).unwrap();
    let mut rtvs = Vec::<ID3D12DescriptorHeap>::new();
    // SAFETY: both writers and distinct RTVs survive the entire submission,
    // footprints are pitch/placement aligned and within the mapped readback.
    let mut record = |pass: usize| unsafe {
        let selected = kept.current_alias(view).unwrap();
        let from = host_copy(selected.get()).unwrap();
        let rtv: ID3D12DescriptorHeap = rt
            .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
                NumDescriptors: 1,
                ..Default::default()
            })
            .unwrap();
        let handle = rtv.GetCPUDescriptorHandleForHeapStart();
        rt.CreateRenderTargetView(&from.texture, None, handle);
        rtvs.push(rtv);
        let common = D3D12_RESOURCE_STATE_COMMON;
        let write = D3D12_RESOURCE_STATE_COPY_DEST;
        let read = D3D12_RESOURCE_STATE_COPY_SOURCE;
        let render = D3D12_RESOURCE_STATE_RENDER_TARGET;
        let cl = &cmd.list;
        cmd.uses(selected.get(), &from, render.0 as u32);
        cl.ResourceBarrier(&[transition(&from.texture, common, render)]);
        cl.ClearRenderTargetView(handle, &colours[pass], None);
        cl.ResourceBarrier(&[
            transition(&from.texture, render, read),
            transition(&target.texture, common, write),
        ]);
        assert!(crate::texture::alias(&cmd, view, selected.get()));
        cl.ResourceBarrier(&[transition(&target.texture, write, read)]);
        cmd.uses(view, &target, read.0 as u32);
        let part = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(&target.texture),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                SubresourceIndex: 0,
            },
        };
        let rows = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(&out),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                    Offset: (SLICE * pass) as u64,
                    Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                        Format: DXGI_FORMAT_R32_UINT,
                        Width: W as u32,
                        Height: H as u32,
                        Depth: 1,
                        RowPitch: PITCH as u32,
                    },
                },
            },
        };
        cl.CopyTextureRegion(&rows, 0, 0, 0, &part, None);
        cl.ResourceBarrier(&[
            transition(&from.texture, read, common),
            transition(&target.texture, read, common),
        ]);
    };
    record(0);
    let second = bind(1);
    assert_ne!(first.get(), second.get());
    assert_eq!(super::alias_of(view).map(|p| p.get()), Some(second.get()));
    assert_eq!(
        early.current_alias(view).map(|p| p.get()),
        Some(second.get())
    );
    eprintln!(
        "same view, replacement seen by current lookup, cached selection follows replacement={}",
        lookup() == Some(second.get())
    );
    assert_eq!(lookup(), Some(second.get()));
    record(1);
    cmd.note_gpu_work();
    cmd.close();
    gpu.execute(&[&cmd]);
    // SAFETY: execution completed and both 37x19 footprints are in bounds.
    unsafe {
        rt.GetDeviceRemovedReason().unwrap();
        for (i, colour) in [0xff0000ffu32, 0xff00ff00].into_iter().enumerate() {
            for y in 0..H {
                for x in 0..W {
                    assert_eq!(
                        dst.add(i * SLICE + y * PITCH + x * 4).cast::<u32>().read(),
                        colour
                    );
                }
            }
        }
    }
    eprintln!("descriptor rebind: first=703 second=703");
    drop(first);
    assert_eq!(lookup(), Some(second.get()));
    let writer = kept.current_alias(view).unwrap();
    let identity = second.get();
    drop(second);
    assert_eq!(lookup(), Some(identity));
    drop(writer);
    assert_eq!(lookup(), None);
    assert!(early.current_alias(view).is_none());
    // SAFETY: device still live after releasing both replacement title objects.
    unsafe {
        assert_eq!(info.GetNumStoredMessages(), 0, "{:?}", gpu.log_messages());
    }
}
