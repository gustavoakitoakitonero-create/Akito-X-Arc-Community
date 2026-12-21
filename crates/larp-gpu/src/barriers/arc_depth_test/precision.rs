// SPDX-License-Identifier: GPL-3.0-or-later
//! Same guest D16 depth target in two independent processes. No title PSO,
//! video game, game cache, or change to the player's profile.
use super::*;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::s;

const CLEAR: f32 = 0.25;
const NEAR: f32 = CLEAR + 1.0 / 1_048_576.0;
const FAR_CONTROL: f32 = 0.75;

fn expected(x: usize, promoted: bool) -> u32 {
    let z = match x {
        0..16 => CLEAR,
        16..48 => NEAR,
        _ => FAR_CONTROL,
    };
    if promoted {
        z.to_bits()
    } else {
        (z * 65535.0).round() as u32
    }
}

#[test]
fn vk04_depth_precision_has_positive_and_negative_controls() {
    for x in 0..64 {
        assert_eq!(expected(x, false), if x < 48 { 16384 } else { 49151 });
        assert_eq!(
            expected(x, true),
            match x {
                0..16 => 0x3e80_0000,
                16..48 => 0x3e80_0020,
                _ => 0x3f40_0000,
            }
        );
    }
}

fn pipeline(host: &Host, dsv: DXGI_FORMAT) -> (ID3D12RootSignature, ID3D12PipelineState) {
    let vs = crate::host::compile(
        "float4 main(uint i:SV_VertexID):SV_Position {return float4(i==1?3:-1,i==2?3:-1,1,1);}",
        s!("main"),
        s!("vs_5_0"),
    )
    .unwrap();
    let root = crate::host::root_signature_from_params(&host.device, &[]).unwrap();
    let mut desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
        pRootSignature: std::mem::ManuallyDrop::new(Some(root.clone())),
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
        DepthStencilState: D3D12_DEPTH_STENCIL_DESC {
            DepthEnable: true.into(),
            DepthWriteMask: D3D12_DEPTH_WRITE_MASK_ALL,
            DepthFunc: D3D12_COMPARISON_FUNC_GREATER,
            ..Default::default()
        },
        PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
        DSVFormat: dsv,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        ..Default::default()
    };
    // SAFETY: bytecode and signature live through the call. Drop the
    // descriptor's reference even if device creation fails.
    let made = unsafe {
        host.device
            .CreateGraphicsPipelineState::<ID3D12PipelineState>(&desc)
    };
    unsafe { std::mem::ManuallyDrop::drop(&mut desc.pRootSignature) };
    (root, made.unwrap())
}

fn verify(host: &Host, depth: &TitleTexture, promoted: bool) {
    let texture = resource::twin_resource(depth.guest()).expect("depth twin");
    let row = if promoted { 256 } else { 128 };
    let mut texels = vec![0xcd; row * 4];
    let probe = host.new_list().unwrap();
    let rest = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
    let source = D3D12_RESOURCE_STATE_COPY_SOURCE;
    // SAFETY: the guest owner retains the twin through both submissions.
    unsafe {
        probe
            .list
            .ResourceBarrier(&[transition(texture, rest, source)])
    };
    let (buffer, layout) = crate::capture::read_back(&host.device, &probe.list, texture).unwrap();
    assert_eq!(layout.Offset, 0);
    assert_eq!(layout.Footprint.RowPitch, 256);
    assert_eq!((layout.Footprint.Width, layout.Footprint.Height), (64, 4));
    unsafe {
        probe
            .list
            .ResourceBarrier(&[transition(texture, source, rest)])
    };
    probe.note_gpu_work();
    probe.defer_read_back(buffer, texels.as_mut_ptr(), [row, 4, row]);
    probe.close();
    host.execute(&[&probe]);
    for (i, c) in texels.chunks_exact(row / 64).enumerate() {
        let value = if promoted {
            u32::from_le_bytes(c.try_into().unwrap())
        } else {
            u32::from(u16::from_le_bytes(c.try_into().unwrap()))
        };
        assert_eq!(value, expected(i % 64, promoted), "texel {i}");
    }
}

#[test]
#[ignore = "isolated B580 DX12, diagnostics and debug layer; run once with each depth policy"]
fn arc_d16_precision() {
    let promoted = match std::env::var("LARP_ARC_D16_TEST").as_deref() {
        Ok("0") => false,
        Ok("1") => true,
        _ => panic!("explicit D16 policy required"),
    };
    let host = host().expect("D3D12");
    assert!(wait_test_support::adapter_name(host).contains("B580"));
    assert!(!crate::host::on_vkd3d());
    assert_eq!(resource::arc_depth32(), promoted);
    static ERROR: AtomicI32 = AtomicI32::new(-1);
    let cb = Callback::listen(host, &ERROR).expect("debug layer");
    let (storage, dsv, read) = if promoted {
        (
            DXGI_FORMAT_R32_TYPELESS,
            DXGI_FORMAT_D32_FLOAT,
            DXGI_FORMAT_R32_FLOAT,
        )
    } else {
        (
            DXGI_FORMAT_R16_TYPELESS,
            DXGI_FORMAT_D16_UNORM,
            DXGI_FORMAT_R16_UNORM,
        )
    };
    let format = DXGI_FORMAT(resource::arc_dsv(DXGI_FORMAT_D16_UNORM.0 as u32) as i32);
    assert_eq!(format, dsv);
    let (root, pso) = pipeline(host, format);
    for title in [DXGI_FORMAT_D16_UNORM, DXGI_FORMAT_R16_TYPELESS] {
        let depth = TitleTexture::new(
            title,
            D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL | D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            1,
            D3D12_RESOURCE_STATE_DEPTH_WRITE,
        );
        assert_eq!(depth.1.format(), storage.0 as u32);
        let twin = resource::twin_resource(depth.guest()).unwrap();
        // SAFETY: depth is live, with a retained colour twin.
        assert_eq!(unsafe { twin.GetDesc() }.Format, storage);
        assert_eq!(
            crate::descriptor::host::test_depth_views(depth.guest()),
            (read, read)
        );
        let mut slot = [0u64; 16];
        let addr = slot.as_mut_ptr() as u64;
        let words = [55, D3D12_DSV_DIMENSION_TEXTURE2D.0 as u32, 0, 0, 0, 0];
        crate::descriptor::create_dsv(null(), depth.guest(), &words, addr);
        let view = crate::descriptor::dsv_record(addr)
            .unwrap()
            .depth_desc()
            .unwrap();
        assert_eq!(view.Format, dsv);
        if title == DXGI_FORMAT_D16_UNORM {
            crate::descriptor::create_dsv(null(), depth.guest(), null(), addr);
            assert_eq!(
                crate::descriptor::dsv_record(addr)
                    .unwrap()
                    .depth_desc()
                    .unwrap()
                    .Format,
                dsv
            );
        }
        let target = host.dsv(&depth.1.texture, Some(&view));
        let list = host.new_list().unwrap();
        list.uses(
            depth.guest(),
            &depth.1,
            D3D12_RESOURCE_STATE_DEPTH_WRITE.0 as u32,
        );
        // SAFETY: one live depth target, matching PSO and whole-screen triangle.
        // Two scissor bands and an untouched band distinguish a lost draw.
        unsafe {
            let cmd = &list.list;
            cmd.ClearDepthStencilView(target, D3D12_CLEAR_FLAG_DEPTH, CLEAR, 0, None);
            cmd.SetGraphicsRootSignature(&root);
            cmd.SetPipelineState(&pso);
            cmd.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            cmd.OMSetRenderTargets(0, None, false, Some(&target));
            for (left, right, z) in [(16, 48, NEAR), (48, 64, FAR_CONTROL)] {
                cmd.RSSetViewports(&[D3D12_VIEWPORT {
                    Width: 64.0,
                    Height: 4.0,
                    MaxDepth: z,
                    ..Default::default()
                }]);
                cmd.RSSetScissorRects(&[RECT {
                    left,
                    top: 0,
                    right,
                    bottom: 4,
                }]);
                cmd.DrawInstanced(3, 1, 0, 0);
            }
            cmd.OMSetRenderTargets(0, None, false, None);
        }
        list.note_gpu_work();
        let before = resource::TWINS[3].load(Relaxed);
        title_barrier(
            &list,
            TextureRecord {
                sync: [SYNC_DEPTH_STENCIL, SYNC_NONE],
                access: [ACCESS_DEPTH_STENCIL_WRITE, ACCESS_NO_ACCESS],
                layout: [LAYOUT_DEPTH_STENCIL_WRITE, LAYOUT_UNORDERED_ACCESS],
                resource: depth.guest() as usize,
                sub: WHOLE,
                flags: 0,
                _pad: 0,
            },
        );
        assert_eq!(resource::TWINS[3].load(Relaxed), before + 1);
        list.close();
        host.execute(&[&list]);
        cb.assert_clean();
        verify(host, &depth, promoted);
        cb.assert_clean();
        eprintln!(
            "B580 depth verified title={} storage={} dsv={} srv_uav={} texels=256",
            title.0, storage.0, dsv.0, read.0
        );
    }
}
