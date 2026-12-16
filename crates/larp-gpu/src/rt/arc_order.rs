// Uses the production builder on an owned triangle. Run in a separate
// process because the layer's acceleration map and pool are process-wide.
use super::*;

#[test]
#[ignore = "isolated B580 test with scripts/arc-hung02.hlsl compiled as mixed8"]
fn arc_b580_rebuild_scratch_and_traverse() {
    use crate::host::{root_param_descriptor, root_signature_from_params};
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32G32B32_FLOAT;
    const N: usize = 16;
    let host = host().expect("host");
    let (_, adapter) = crate::arc_adapter::hardware().into_iter().next().unwrap();
    assert_eq!((adapter.VendorId, adapter.DeviceId), (0x8086, 0xe20b));
    assert!(!off());
    assert!(pool_bytes() <= 16 << 20);
    let ready = make_ready().expect("DXR 1.1");
    assert_eq!(host.log_messages(), None);
    let code = std::fs::read(std::env::var_os("ARC_MIXED8").unwrap()).unwrap();
    let root = root_signature_from_params(
        &host.device,
        &[
            root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_UAV, 0),
            root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_SRV, 1),
        ],
    )
    .unwrap();
    let list = host.new_list().unwrap();
    let (output, mapped) = host
        .shared_buffer(crate::hostmem::Pool::RayTracing, (256 * N) as u64)
        .unwrap();
    let (vertices, data) = list.scratch(36).unwrap();
    let xyz = [-1f32, -1., 0., 1., -1., 0., 0., 1., 0.];
    // SAFETY: each GPU address is from a live, sized resource. The host waits
    // for list completion before the mapped output or resources are released.
    unsafe {
        let luid = host.device.GetAdapterLuid();
        assert_eq!(
            (luid.HighPart, luid.LowPart),
            (adapter.AdapterLuid.HighPart, adapter.AdapterLuid.LowPart)
        );
        let debug = std::env::var_os("LARP_D3D12_DEBUG").is_some();
        let info = debug.then(|| host.device.cast::<ID3D12InfoQueue>().unwrap());
        let pso = host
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
        let trace = Pass { root, pso };
        std::ptr::copy_nonoverlapping(xyz.as_ptr(), data.cast(), xyz.len());
        std::ptr::write_bytes(mapped, 0xcd, 256 * N);
        let mut geometry = D3D12_RAYTRACING_GEOMETRY_DESC {
            Type: D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES,
            Flags: D3D12_RAYTRACING_GEOMETRY_FLAG_OPAQUE,
            ..Default::default()
        };
        geometry.Anonymous.Triangles.VertexFormat = DXGI_FORMAT_R32G32B32_FLOAT;
        geometry.Anonymous.Triangles.VertexCount = 3;
        geometry.Anonymous.Triangles.VertexBuffer = D3D12_GPU_VIRTUAL_ADDRESS_AND_STRIDE {
            StartAddress: vertices,
            StrideInBytes: 12,
        };
        let make = |top| {
            let mut j = Job {
                top,
                count: 1,
                ..Default::default()
            };
            if !top {
                j.geometries.push(geometry);
            }
            size_job(&ready, &mut j);
            assert!(j.info.ResultDataMaxSizeInBytes > 0);
            j
        };
        let lo = make(false).info;
        let hi = make(true).info;
        let as_buffer = |len| {
            buffer(
                len,
                D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE,
                "test structure",
            )
            .unwrap()
        };
        let bottom = as_buffer(lo.ResultDataMaxSizeInBytes);
        let top = as_buffer(hi.ResultDataMaxSizeInBytes);
        let size = lo
            .ScratchDataSizeInBytes
            .max(hi.ScratchDataSizeInBytes)
            .max(256);
        let work = buffer(size, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, "test scratch").unwrap();
        list.keep(&work);
        let mut targets = vec![work.clone()];
        collect_build_resource(&mut targets, &bottom);
        collect_build_resource(&mut targets, &work);
        let scope = build_barriers(&targets, Some(&work));
        assert_eq!(scope.len(), 2);
        for (b, r) in scope.iter().zip([&work, &bottom]) {
            assert_eq!(
                b.Anonymous.UAV.pResource.as_ref().unwrap().as_raw(),
                r.as_raw()
            );
        }
        // Deliberately declare a shorter suballocation in a full-size owned
        // buffer. No sparse span, no prior build. An update becomes a full
        // build and must be refused before the first real build below.
        let mut small = make(false);
        small.dest = bottom.GetGPUVirtualAddress();
        small.flags |= 0x20;
        small.block = Some((bottom.clone(), lo.ResultDataMaxSizeInBytes - 1));
        small.scratch = Some((work.GetGPUVirtualAddress(), size, work.clone()));
        let previous = C[C_LARGER].load(Ordering::Relaxed);
        let _ = record_jobs(&ready, &list, vec![small], false);
        assert_eq!(C[C_LARGER].load(Ordering::Relaxed), previous + 1);
        assert!(!map_read().as_ref().is_some_and(|m| m.contains_key(&bottom.GetGPUVirtualAddress())));
        println!("B580 DXR fallback refused before recording at {} bytes, required {}",
            lo.ResultDataMaxSizeInBytes - 1, lo.ResultDataMaxSizeInBytes);
        for i in 0..N {
            let mut inst = [0u32; 16];
            inst[0] = 1f32.to_bits();
            inst[5] = inst[0];
            inst[10] = inst[0];
            inst[12] = if i % 2 == 0 { 0xff00_0000 } else { 0 };
            let gpu = bottom.GetGPUVirtualAddress();
            inst[14] = gpu as u32;
            inst[15] = (gpu >> 32) as u32;
            let (src, p) = list.scratch(64).unwrap();
            std::ptr::copy_nonoverlapping(inst.as_ptr(), p.cast(), inst.len());
            for (level, dest) in [(false, &bottom), (true, &top)] {
                let mut j = make(level);
                if level {
                    j.instances = Some((src, 0));
                }
                j.dest = dest.GetGPUVirtualAddress();
                j.block = Some((dest.clone(), j.info.ResultDataMaxSizeInBytes));
                j.scratch = Some((work.GetGPUVirtualAddress(), size, work.clone()));
                assert!(record_jobs(&ready, &list, vec![j], false));
                assert!(
                    map_read()
                        .as_ref()
                        .unwrap()
                        .contains_key(&dest.GetGPUVirtualAddress())
                );
            }
            list.note_rt_read();
            trace.bind(&list);
            list.list.SetComputeRootUnorderedAccessView(
                0,
                output.GetGPUVirtualAddress() + (256 * i) as u64,
            );
            list.list
                .SetComputeRootShaderResourceView(1, top.GetGPUVirtualAddress());
            list.list.Dispatch(1, 1, 1);
        }
        list.note_gpu_work();
        list.close();
        let recorded = info.as_ref().map(|q| q.GetNumStoredMessages());
        assert_eq!(host.log_messages(), None);
        host.execute(&[&list]);
        host.device.GetDeviceRemovedReason().unwrap();
        let messages = info.as_ref().map(|q| q.GetNumStoredMessages());
        assert_eq!(host.log_messages(), None);
        for i in 0..N {
            for lane in 0..32 {
                let mask = if i % 2 == 1 {
                    0
                } else if lane & 1 == 0 {
                    0x55
                } else {
                    0xaa
                };
                let got = mapped.add(i * 256 + lane * 4).cast::<u32>().read_volatile();
                assert_eq!(
                    got,
                    ((lane as u32) << 16) | mask,
                    "iteration {i} lane {lane}"
                );
            }
        }
        println!(
            "B580 debug={debug} repeated BLAS/TLAS={N} words={} messages_recorded={recorded:?} messages_after_submit={messages:?}",
            N * 32
        );
        assert_eq!(recorded.unwrap_or_default(), 0);
        assert_eq!(messages.unwrap_or_default(), 0);
    }
}

#[test]
#[ignore = "isolated B580 debug device with LARP_RT=off"]
fn arc_empty_tlas_published_after_fence() {
    use crate::host::wait_test_support::queue_state;
    use crate::queues::GRAPHICS;
    let host = host().unwrap();
    assert!(off() && host.is_arc_b580());
    assert!(std::env::var_os("LARP_D3D12_DEBUG").is_some());
    let info = host.device.cast::<ID3D12InfoQueue>().expect("debug layer");
    let device = host.device.cast::<ID3D12Device5>().unwrap();
    let before = queue_state(host, GRAPHICS);
    assert_eq!(host.log_messages(), None);
    let tlas = make_empty(host, &device).expect("empty TLAS build");
    let after = queue_state(host, GRAPHICS);
    assert!(after.signalled > before.signalled);
    assert_ne!(after.completed, u64::MAX);
    assert!(after.completed >= after.signalled, "{after:?}");
    // SAFETY: both COM references are live until after execution.
    unsafe {
        host.device.GetDeviceRemovedReason().unwrap();
        assert_ne!(tlas.GetGPUVirtualAddress(), 0);
        assert_eq!(tlas.GetGPUVirtualAddress() % 256, 0);
        assert_eq!(tlas.GetDesc().Flags, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
        println!("B580 empty TLAS: {before:?} -> {after:?}, bytes={}, debug messages={}",
            tlas.GetDesc().Width, info.GetNumStoredMessages());
    }
    assert_eq!(host.log_messages(), None);
}
