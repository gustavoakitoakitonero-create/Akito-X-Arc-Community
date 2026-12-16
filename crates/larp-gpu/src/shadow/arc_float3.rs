// SPDX-License-Identifier: GPL-3.0-or-later
use super::Shadow;

// Only the standalone test program linked by scripts/test-arc-float3.ps1
// exports these data symbols. Production uses the same Agility declarations.
#[allow(dead_code, non_upper_case_globals)]
#[path = "../../../../apps/larp/src/agility.rs"]
mod agility;

#[test]
#[ignore = "B580 physical float3 SRV test, set LARP_ARC_FLOAT3_BYTES=1 and LARP_D3D12_DEBUG=1"]
fn arc_b580_float3_byte_readback() {
    use crate::host::{compile, host, root_param_descriptor, root_signature_from_params};
    use crate::hostmem::Pool;
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32G32B32_FLOAT;
    use windows::core::{Interface, s};

    assert_eq!(agility::D3D12SDKVersion, crate::feature_query::SDK);
    let gpu = host().unwrap();
    assert!(gpu.is_arc_b580());
    let info: ID3D12InfoQueue = gpu.device.cast().expect("debug layer required");
    assert!(crate::byteviews::supports_float3_test(&gpu.device), "need Device15 and OPTIONS22");
    const N: usize = 4 * 65536;
    const COUNT: usize = 18;
    const BYTES: usize = COUNT * 12;
    let copy = Shadow::fed_copy(0x10000000, N as u64).unwrap();
    let (upload, src) = gpu.upload_buffer(Pool::FedHeap, N as u64).unwrap();
    let (out, dst) = gpu.shared_buffer(Pool::FedHeap, 256).unwrap();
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
        Buffer<float3> source : register(t0);
        RWByteAddressBuffer outputBytes : register(u0);
        [numthreads(18,1,1)]
        void main(uint3 i : SV_DispatchThreadID) {
            outputBytes.Store3(12*i.x, asuint(source[i.x]));
        }",
        s!("main"),
        s!("cs_5_0"),
    )
    .unwrap();
    // SAFETY: uploads and shader dispatches are separate completed submissions.
    // Each descriptor and mapped range is bounded and retained through the wait.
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
        let mut checks = 0;
        for pass in 0..2 {
            let expected: Vec<u32> = (0..N / 4)
                .map(|w| (1.0 + (w + pass * N) as f32).to_bits())
                .collect();
            std::ptr::copy_nonoverlapping(expected.as_ptr().cast::<u8>(), src, N);
            let feed = gpu.new_list().unwrap();
            feed.list
                .CopyBufferRegion(&copy.buffer, 0, &upload, 0, N as u64);
            feed.note_gpu_work();
            feed.close();
            gpu.execute(&[&feed]);
            for off in [4, 8, 47440, 65532, 65536, 92960, 131072, 196612, N - BYTES] {
                let first = if off == 92960 && pass == 1 { 3 } else { 0 };
                let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
                    Format: DXGI_FORMAT_R32G32B32_FLOAT,
                    ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
                    Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                    Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                        Buffer: D3D12_BUFFER_SRV {
                            FirstElement: first,
                            NumElements: COUNT as u32,
                            ..Default::default()
                        },
                    },
                };
                std::ptr::write_bytes(dst, 0xcd, 256);
                let (alias, shift) = crate::descriptor::host::buffer_srv_on(
                    &copy,
                    copy.start + off as u64 - first * 12,
                    BYTES as u64,
                    desc,
                    views.GetCPUDescriptorHandleForHeapStart(),
                )
                .unwrap_or_else(|| panic!("SRV refused off={off}"));
                assert_eq!(shift, 0);
                if off < 65536 || off == 92960 {
                    assert!(alias.is_none());
                }
                let cmd = gpu.new_list().unwrap();
                cmd.list.SetPipelineState(&pso);
                cmd.list.SetDescriptorHeaps(&[Some(views.clone())]);
                cmd.list.SetComputeRootSignature(&root);
                cmd.list
                    .SetComputeRootDescriptorTable(0, views.GetGPUDescriptorHandleForHeapStart());
                cmd.list
                    .SetComputeRootUnorderedAccessView(1, out.GetGPUVirtualAddress());
                cmd.list.Dispatch(1, 1, 1);
                cmd.note_gpu_work();
                cmd.close();
                gpu.execute(&[&cmd]);
                gpu.device.GetDeviceRemovedReason().unwrap();
                assert_eq!(
                    info.GetNumStoredMessages(),
                    0,
                    "debug {:?}",
                    gpu.log_messages()
                );
                let got = std::slice::from_raw_parts(dst.cast::<u32>(), 64);
                assert_eq!(
                    &got[..BYTES / 4],
                    &expected[off / 4..(off + BYTES) / 4],
                    "off={off} pass={pass}"
                );
                assert!(got[BYTES / 4..].iter().all(|&x| x == 0xcdcdcdcd));
                checks += 1;
            }
        }
        println!(
            "B580 float3 reads={checks} words={} messages=0",
            checks * BYTES / 4
        );
    }
}
