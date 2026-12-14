// SPDX-License-Identifier: GPL-3.0-or-later
//! Diagnostic for Intel Xe2. The Arc variants of LARP and the VIctory
//! #1079 discussion suggest leaving mesh state before unrelated commands.
//! This independent experiment switches immediately, without emitting any
//! additional draw, touching targets, or modifying translated shader code.
use super::{HostList, State};
use crate::host::{PLANE_CORNERS, compile, host, root_signature_from_params};
use std::sync::OnceLock;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::core::{Result, s};

pub(super) struct Exit {
    pso: ID3D12PipelineState,
    root: ID3D12RootSignature,
    change_root: bool,
    paired: bool,
}

pub(super) fn paired() -> bool {
    selected().is_some_and(|e| e.paired)
}

pub(super) fn selected() -> Option<&'static Exit> {
    static MODE: OnceLock<Option<Exit>> = OnceLock::new();
    MODE.get_or_init(|| {
        let mode = std::env::var("LARP_ARC_MESH_EXIT").ok()?;
        let change_root = match mode.as_str() {
            "vertex" => false,
            "root" | "paired" => true,
            _ => return None,
        };
        let host = host()?;
        if !host.is_arc_b580() || std::env::var("LARP_ARC_MESH_REBIND").as_deref() == Ok("1") {
            tracing::warn!(
                "Arc mesh exit: wrong adapter or conflicting rebind, experiment inactive"
            );
            return None;
        }
        let paired = mode == "paired";
        match Exit::new(&host.device, change_root, paired) {
            Ok(exit) => {
                tracing::info!(
                    change_root,
                    paired,
                    "B580: post-mesh vertex pipeline ready, no draw"
                );
                Some(exit)
            }
            Err(error) => {
                tracing::error!(%error, "Arc mesh exit: creation failed, experiment invalid");
                None
            }
        }
    })
    .as_ref()
}

impl Exit {
    fn new(device: &ID3D12Device, change_root: bool, paired: bool) -> Result<Self> {
        let root = root_signature_from_params(device, &[])?;
        let vs = compile(PLANE_CORNERS, s!("corner"), s!("vs_5_1"))?;
        let desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
            // SAFETY: borrowed pointer in ManuallyDrop, kept by Exit.
            pRootSignature: unsafe { std::mem::transmute_copy(&root) },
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
        // SAFETY: the root and vertex bytecode live through creation.
        let pso = unsafe { device.CreateGraphicsPipelineState(&desc)? };
        Ok(Self {
            pso,
            root,
            change_root,
            paired,
        })
    }

    pub(super) fn apply(&self, list: &HostList, state: &mut State) {
        // SAFETY: immediately follows a mesh command on an open DIRECT
        // list. Static selection owns both objects through retirement.
        unsafe {
            if self.paired {
                list.list.SetGraphicsRootSignature(&self.root);
            }
            list.list.SetPipelineState(&self.pso);
            state.host_pipeline = 0;
            if self.change_root {
                if !self.paired {
                    list.list.SetGraphicsRootSignature(&self.root);
                }
                // bind() restores graphics arguments via Sent::begin(false).
                state.host_roots[0] = 0;
            }
        }
    }
}

#[test]
#[ignore = "requires isolated physical Arc B580 device"]
fn arc_native_mesh_exit_state() {
    let gpu = host().unwrap();
    assert!(gpu.is_arc_b580());
    let exit = selected().expect("set LARP_ARC_MESH_EXIT=vertex, root or paired");
    assert_eq!(
        paired(),
        std::env::var("LARP_ARC_MESH_EXIT").as_deref() == Ok("paired")
    );
    let list = gpu.new_list().unwrap();
    let mut state = State::default();
    state.host_pipeline = 11;
    state.host_roots = [31, 42];
    state.host_heaps = [71, 72];
    state.heaps = [71, 72];
    state.dirty_targets = false;
    state.after_arc_mesh(&list);
    assert_eq!(state.host_pipeline, 0);
    assert_eq!(
        state.host_roots,
        [if exit.change_root { 0 } else { 31 }, 42]
    );
    assert_eq!(state.host_heaps, [71, 72]);
    assert_eq!(state.heaps, [71, 72]);
    assert!(!state.dirty_targets);
    list.close();
    list.release();
    assert!(gpu.log_messages().is_none());
    println!("B580 native transition change_root={}", exit.change_root);
}
