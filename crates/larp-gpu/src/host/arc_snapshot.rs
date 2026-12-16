// SPDX-License-Identifier: GPL-3.0-or-later
//! Exercise real GPU writes and reads through HostList::card_constants_at.
use super::*;
use windows::core::s;

#[test]
#[ignore = "isolated B580 with D3D12 debug layer"]
fn arc_b580_snapshot_cbv_and_srv() {
    if std::env::var_os("ARC_SNAPSHOT_GBV").is_some() {
        // SAFETY: only this process, before host initialization.
        unsafe {
            let mut dbg: Option<ID3D12Debug1> = None;
            D3D12GetDebugInterface(&mut dbg).unwrap();
            let dbg = dbg.unwrap();
            dbg.EnableDebugLayer();
            dbg.SetEnableGPUBasedValidation(true);
        }
    }
    let gpu = host().unwrap();
    assert!(gpu.is_arc_b580());
    let messages = TEST_VALIDATION_MESSAGES.load(Ordering::Relaxed);
    // GBV announces its startup in an informational message (1016).
    // Log startup messages separately and reject any warning or error.
    assert!(gpu.log_messages().is_none());
    assert_eq!(TEST_VALIDATION_MESSAGES.load(Ordering::Relaxed), 0);
    let info: ID3D12InfoQueue = gpu.device.cast().unwrap();
    let root = root_signature_from_params(
        &gpu.device,
        &[
            root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_UAV, 0),
            root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_CBV, 0),
            root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_SRV, 0),
        ],
    )
    .unwrap();
    // SAFETY: synchronous, private resources and command lists. All offsets
    // fit the owned buffers. Nothing is returned to the pool before completion.
    unsafe {
        let pso = |source: &str| -> ID3D12PipelineState {
            let bytes = compile(source, s!("main"), s!("cs_5_0")).unwrap();
            gpu.device
                .CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                    pRootSignature: std::mem::transmute_copy(&root),
                    CS: D3D12_SHADER_BYTECODE {
                        pShaderBytecode: bytes.as_ptr().cast(),
                        BytecodeLength: bytes.len(),
                    },
                    ..Default::default()
                })
                .unwrap()
        };
        let writer = |n| {
            pso(&format!(
                "RWByteAddressBuffer raw:register(u0); [numthreads(1,1,1)] void main(){{raw.Store4(4,uint4({n},23,42,59));}}"
            ))
        };
        let writes = [writer(0x1212), writer(0x3434)];
        let read = pso(
            "RWByteAddressBuffer outp:register(u0); cbuffer Values:register(b0) {uint4 values;} ByteAddressBuffer raw:register(t0); [numthreads(1,1,1)] void main(){ outp.Store4(0,uint4(values.x,raw.Load(0),values.z,raw.Load(12))); }",
        );
        for compute in [false, true] {
            let list = gpu.new_list_for(compute).unwrap();
            assert_eq!(list.compute, compute);
            let source = gpu.uav_buffer(Pool::Diagnostics, 65536).unwrap();
            let shadow = crate::shadow::Shadow::pieces(source.clone(), 65536, 65536);
            let (out, mapped) = gpu.shared_buffer(Pool::Diagnostics, 768).unwrap();
            mapped.write_bytes(0xcd, 768);
            let cmd = &list.list;
            list.note_gpu_work();
            cmd.SetComputeRootSignature(&root);
            let bind = |i: u64, addr: u64| {
                cmd.SetPipelineState(&read);
                cmd.SetComputeRootUnorderedAccessView(0, out.GetGPUVirtualAddress() + i * 256);
                cmd.SetComputeRootConstantBufferView(1, addr);
                cmd.SetComputeRootShaderResourceView(2, addr);
                cmd.Dispatch(1, 1, 1);
            };
            let mut first = 0;
            assert!(list.card_constants_at(&shadow, 65536 + 65532, 16).is_none());
            for (i, write) in writes.iter().enumerate() {
                cmd.SetPipelineState(write);
                cmd.SetComputeRootUnorderedAccessView(0, source.GetGPUVirtualAddress());
                cmd.Dispatch(1, 1, 1);
                let (b, offset) = list.card_constants_at(&shadow, 65540, 16).unwrap();
                assert_eq!(offset, i as u64 * 256);
                let addr = b.GetGPUVirtualAddress() + offset;
                if i == 0 {
                    first = addr;
                }
                bind(i as u64, addr);
            }
            bind(2, first);
            list.close();
            let queue = &gpu.queues[if compute {
                crate::queues::COMPUTE
            } else {
                crate::queues::GRAPHICS
            }];
            let fence: ID3D12Fence = gpu.device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
            queue.ExecuteCommandLists(&[Some(cmd.cast().unwrap())]);
            queue.Signal(&fence, 1).unwrap();
            let start = std::time::Instant::now();
            while fence.GetCompletedValue() == 0 {
                if start.elapsed().as_secs() > 10 {
                    eprintln!("B580 snapshot queue did not drain");
                    std::process::exit(124);
                }
                std::thread::yield_now();
            }
            assert_eq!(fence.GetCompletedValue(), 1);
            for (i, expected) in [0x1212, 0x3434, 0x1212].into_iter().enumerate() {
                let got = mapped.add(i * 256).cast::<[u32; 4]>().read();
                println!("compute={compute} view {i} {got:x?}");
                assert_eq!(got, [expected, expected, 42, 59]);
            }
            list.release();
            assert_eq!(info.GetNumStoredMessages(), 0, "{:?}", gpu.log_messages());
            assert_eq!(TEST_VALIDATION_MESSAGES.load(Ordering::Relaxed), messages);
        }
    }
}
