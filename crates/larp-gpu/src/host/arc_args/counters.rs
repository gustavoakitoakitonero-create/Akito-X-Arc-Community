// SPDX-License-Identifier: GPL-3.0-or-later
//! Optional counts for a single indirect draw. Counts describe pipeline
//! work, not depth-test winners, distinct pixels or visible light.
use super::{HostList, Pool};
use windows::Win32::Graphics::Direct3D12::*;

const KIND: D3D12_QUERY_TYPE = D3D12_QUERY_TYPE_PIPELINE_STATISTICS;
type Counts = D3D12_QUERY_DATA_PIPELINE_STATISTICS;
const BYTES: usize = size_of::<Counts>();

#[derive(Clone)]
pub(crate) struct Counters {
    heap: ID3D12QueryHeap,
    dest: ID3D12Resource,
}

impl Counters {
    pub(super) fn new() -> Option<Self> {
        let gpu = super::super::host()?;
        let mut heap = None;
        // SAFETY: one statistics slot, never reused by another draw.
        unsafe {
            gpu.device
                .CreateQueryHeap(
                    &D3D12_QUERY_HEAP_DESC {
                        Type: D3D12_QUERY_HEAP_TYPE_PIPELINE_STATISTICS,
                        Count: 1,
                        NodeMask: 0,
                    },
                    &mut heap,
                )
                .ok()?;
        }
        Some(Self {
            heap: heap?,
            dest: gpu.read_back_buffer(Pool::Diagnostics, BYTES as u64)?,
        })
    }

    pub(super) fn begin(&self, list: &HostList) {
        // SAFETY: open DIRECT list. The batch keeps both objects until retirement.
        unsafe {
            list.list.BeginQuery(&self.heap, KIND, 0);
        }
    }

    pub(crate) fn end(self, list: &HostList) {
        // SAFETY: same list and heap as begin. Resolve the completed slot
        // only, to its own aligned COPY_DEST readback. No CPU wait here.
        unsafe {
            list.list.EndQuery(&self.heap, KIND, 0);
            list.list
                .ResolveQueryData(&self.heap, KIND, 0, 1, &self.dest, 0);
        }
    }

    fn resolved(&self) -> Option<Counts> {
        let mut ptr = std::ptr::null_mut();
        // SAFETY: only called after fence completion. Copy before unmapping.
        unsafe {
            self.dest
                .Map(
                    0,
                    Some(&D3D12_RANGE {
                        Begin: 0,
                        End: BYTES,
                    }),
                    Some(&mut ptr),
                )
                .ok()?;
            let counts = (!ptr.is_null()).then(|| ptr.cast::<Counts>().read_unaligned());
            self.dest.Unmap(0, Some(&D3D12_RANGE::default()));
            counts
        }
    }

    pub(super) fn log(&self, window: u64, list: u64, slot: usize) {
        if let Some(c) = self.resolved() {
            tracing::info!(
                window,
                list,
                slot,
                ia = c.IAVertices,
                primitives = c.IAPrimitives,
                vs = c.VSInvocations,
                gs = c.GSInvocations,
                emitted = c.GSPrimitives,
                clip_in = c.CInvocations,
                clip_out = c.CPrimitives,
                ps = c.PSInvocations,
                "Arc rect counters"
            );
        } else {
            tracing::warn!(window, list, slot, "Arc rect counters unavailable");
        }
    }
}

#[test]
#[ignore = "isolated B580 with Debug Layer"]
fn arc_b580_stats_direct() {
    stats_direct(None);
}

#[test]
#[ignore = "isolated B580 with Debug Layer and enhanced barriers"]
fn arc_b580_common_indirect() {
    use std::sync::atomic::Ordering::Relaxed;
    let before = super::super::TEST_VALIDATION_MESSAGES.load(Relaxed);
    assert!(super::super::host().unwrap().messages.is_some());
    for reverse in [false, true] {
        stats_direct(Some(reverse));
    }
    assert_eq!(super::super::TEST_VALIDATION_MESSAGES.load(Relaxed), before);
}

#[cfg(test)]
fn stats_direct(producer: Option<bool>) {
    stats_ordered(producer, false)
}

#[test]
#[ignore = "isolated B580 with DX12 debug layer"]
fn arc_b580_ordered_culling() {
    use std::sync::atomic::Ordering::Relaxed;
    let before = super::super::TEST_VALIDATION_MESSAGES.load(Relaxed);
    assert!(super::super::host().unwrap().messages.is_some());
    for reverse in [false, true] {
        for order in [false, true] {
            println!("ordered={order}, reverse={reverse}");
            stats_ordered(Some(reverse), order);
        }
    }
    assert_eq!(super::super::TEST_VALIDATION_MESSAGES.load(Relaxed), before);
}

#[cfg(test)]
fn stats_ordered(producer: Option<bool>, order: bool) {
    use super::super::{PLANE_CORNERS, compile, host, root_signature_from_params};
    use windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST;
    use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
    use windows::core::s;
    let gpu = host().unwrap();
    assert!(gpu.is_arc_b580());
    let root = root_signature_from_params(&gpu.device, &[]).unwrap();
    let vs = compile(PLANE_CORNERS, s!("corner"), s!("vs_5_1")).unwrap();
    let list = gpu.new_list().unwrap();
    let a = Counters::new().unwrap();
    let b = Counters::new().unwrap();
    // SAFETY: root is borrowed inside ManuallyDrop. Shader, root, PSO,
    // argument buffer, queries and list outlive synchronous execution.
    unsafe {
        let desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
            pRootSignature: std::mem::transmute_copy(&root),
            VS: D3D12_SHADER_BYTECODE {
                pShaderBytecode: vs.as_ptr().cast(),
                BytecodeLength: vs.len(),
            },
            SampleMask: u32::MAX,
            RasterizerState: D3D12_RASTERIZER_DESC {
                FillMode: D3D12_FILL_MODE_SOLID,
                CullMode: D3D12_CULL_MODE_NONE,
                DepthClipEnable: true.into(),
                ..Default::default()
            },
            PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            ..Default::default()
        };
        let pso: ID3D12PipelineState = gpu.device.CreateGraphicsPipelineState(&desc).unwrap();
        let cmd = &list.list;
        cmd.SetGraphicsRootSignature(&root);
        cmd.SetPipelineState(&pso);
        cmd.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
        cmd.RSSetViewports(&[D3D12_VIEWPORT {
            Width: 32.,
            Height: 32.,
            MaxDepth: 1.,
            ..Default::default()
        }]);
        cmd.RSSetScissorRects(&[windows::Win32::Foundation::RECT {
            left: 0,
            top: 0,
            right: 32,
            bottom: 32,
        }]);
        let arg = D3D12_INDIRECT_ARGUMENT_DESC {
            Type: D3D12_INDIRECT_ARGUMENT_TYPE_DRAW,
            ..Default::default()
        };
        let mut sig: Option<ID3D12CommandSignature> = None;
        gpu.device
            .CreateCommandSignature(
                &D3D12_COMMAND_SIGNATURE_DESC {
                    ByteStride: 16,
                    NumArgumentDescs: 1,
                    pArgumentDescs: &arg,
                    NodeMask: 0,
                },
                None,
                &mut sig,
            )
            .unwrap();
        // Match draw.rs. A list with no recorded work may be folded away.
        list.note_gpu_work();
        let mut producer_objects = None;
        let args = if let Some(reverse) = producer {
            let args = gpu.uav_buffer(Pool::Diagnostics, 16).unwrap();
            let param = super::super::root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_UAV, 0);
            let cs_root = root_signature_from_params(&gpu.device, &[param]).unwrap();
            let code = compile(
                "RWByteAddressBuffer args : register(u0); [numthreads(1,1,1)] void write_args(){ args.Store4(0,uint4(3,14,0,0)); }",
                s!("write_args"), s!("cs_5_1"),
            ).unwrap();
            let cs: ID3D12PipelineState = gpu.device.CreateComputePipelineState(
                &D3D12_COMPUTE_PIPELINE_STATE_DESC {
                    pRootSignature: std::mem::transmute_copy(&cs_root),
                    CS: D3D12_SHADER_BYTECODE {
                        pShaderBytecode: code.as_ptr().cast(),
                        BytecodeLength: code.len(),
                    },
                    ..Default::default()
                }
            ).unwrap();
            cmd.SetComputeRootSignature(&cs_root);
            cmd.SetPipelineState(&cs);
            cmd.SetComputeRootUnorderedAccessView(0, args.GetGPUVirtualAddress());
            crate::cullfirst::ordered(&list, order, false, false);
            cmd.Dispatch(1, 1, 1);
            crate::cullfirst::ordered(&list, order, false, true);
            crate::barriers::Batch::test_common_pair(&list.list7, reverse);
            cmd.SetPipelineState(&pso);
            producer_objects = Some((cs, cs_root));
            println!("compute -> COMMON -> indirect, retained pair, reverse={reverse}");
            args
        } else {
            let (args, ptr) = gpu.upload_buffer(Pool::Diagnostics, 16).unwrap();
            std::ptr::copy_nonoverlapping([3u32, 14, 0, 0].as_ptr(), ptr.cast::<u32>(), 4);
            args
        };
        a.begin(&list);
        cmd.ExecuteIndirect(sig.as_ref().unwrap(), 1, &args, 0, None, 0);
        a.clone().end(&list);
        b.begin(&list);
        cmd.DrawInstanced(3, 2, 0, 0);
        b.clone().end(&list);
        list.close();
        gpu.execute(&[&list]);
        for (q, n) in [(&a, 14), (&b, 2)] {
            let c = q.resolved().unwrap();
            println!(
                "IA {} triangles {} VS {}",
                c.IAVertices, c.IAPrimitives, c.VSInvocations
            );
            assert_eq!((c.IAVertices, c.IAPrimitives), (3 * n, n));
        }
        list.release();
        drop(producer_objects);
    }
    assert!(gpu.log_messages().is_none());
}
