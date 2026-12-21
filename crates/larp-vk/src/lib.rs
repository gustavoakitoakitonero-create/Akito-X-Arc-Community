// SPDX-License-Identifier: GPL-3.0-or-later
//! Native Vulkan 1.3/1.4 graphics backend for Akito X ARC (Windows 11 x64 + Intel Arc B580).
//!
//! Coexists independently beside the DirectX 12 backend (`larp-gpu`).
//! Strictly base frames only (`BASE_FRAMES_ONLY = true`): Frame Generation and
//! Multi Frame Generation are permanently prohibited.

mod cache;
pub mod device;
pub mod ffi;
pub mod render;
pub mod render_ffi;
pub mod swapchain;
pub mod xess_vk;

use std::fmt;

pub use device::{
    DeviceIdentity, MemoryTopology, OPERATIONAL_RAM_CAP_BYTES, OPERATIONAL_VRAM_CAP_BYTES,
    QueueSelection, VkCapabilities, VkContext, VkVersion,
};
pub use ffi::VkResult;
pub use render::{Vk02RenderReport, run_vk02_functional_render};
pub use swapchain::{SwapchainPresentReport, VkSwapchainPresenter, Win32ValidationWindow};
pub use xess_vk::{XessVulkanProbe, probe_xess_vulkan};

/// Hardcoded invariant matching `larp-gpu`: Akito X ARC Vulkan presents ONLY real base frames.
pub const BASE_FRAMES_ONLY: bool = true;

/// Selectable graphics API backend (shared between CLI core and official launcher).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GraphicsBackend {
    #[default]
    Dx12,
    Vulkan,
}

impl GraphicsBackend {
    pub fn from_env() -> Self {
        match std::env::var("LARP_GRAPHICS_API")
            .ok()
            .as_deref()
            .map(|s| s.trim().to_ascii_lowercase())
            .as_deref()
        {
            Some("vulkan" | "vk") => Self::Vulkan,
            _ => Self::Dx12,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Dx12 => "dx12",
            Self::Vulkan => "vulkan",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VkError {
    Loader(String),
    Vulkan(&'static str, VkResult),
    Unsupported(String),
}

impl VkError {
    #[inline]
    pub fn check(op: &'static str, code: VkResult) -> Result<(), Self> {
        if code == ffi::VK_SUCCESS {
            Ok(())
        } else {
            Err(Self::Vulkan(op, code))
        }
    }
}

impl fmt::Display for VkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Loader(msg) => write!(f, "Vulkan loader error: {msg}"),
            Self::Vulkan(op, code) => write!(f, "{op} failed with VkResult({code})"),
            Self::Unsupported(msg) => write!(f, "Vulkan unsupported: {msg}"),
        }
    }
}

impl std::error::Error for VkError {}

/// Complete VK01 bootstrap validation report (physical GPU, extensions, queues,
/// memory topology, Win32 swapchain presentation, and optional XeSS Vulkan probe).
#[derive(Debug, Clone)]
pub struct VkBootstrapReport {
    pub identity: DeviceIdentity,
    pub capabilities: VkCapabilities,
    pub queues: QueueSelection,
    pub memory: MemoryTopology,
    pub swapchain: SwapchainPresentReport,
    pub render_vk02: Vk02RenderReport,
    pub xess_vk: Option<XessVulkanProbe>,
}

/// Runs the full VK01 hardware validation sequence on the live system:
/// 1. Loads `vulkan-1.dll`, creates Vulkan 1.4/1.3 instance, detects Intel Arc B580.
/// 2. Enumerates extensions & features, creates logical device + queues + pipeline cache.
/// 3. Creates a Win32 surface + `VkSwapchainKHR`, presents `frame_count` real base frames
///    with Vulkan 1.3 `synchronization2` + `dynamicRendering` + Timeline Semaphore wait.
/// 4. Validates swapchain resize (`recreate`) and presents one additional frame.
/// 5. Probes `libxess.dll` for official Intel XeSS Vulkan SR support.
pub fn run_vk01_validation(frame_count: u32) -> Result<VkBootstrapReport, VkError> {
    assert!(BASE_FRAMES_ONLY);
    let ctx = VkContext::new(true)?;
    let win = Win32ValidationWindow::new(1280, 720)?;
    win.check_size(1280, 720)?;
    let mut presenter = VkSwapchainPresenter::new(&ctx, win.hinstance, win.hwnd, 1280, 720, false)?;

    // Present Akito X ARC blue/green clear frames (real base frames only).
    let frames = frame_count.max(3);
    for i in 0..frames {
        let t = (i as f32) / (frames as f32);
        let clear = [0.02, 0.25 + 0.35 * t, 0.65 - 0.25 * t, 1.0];
        let _ = presenter.present_clear_frame(clear)?;
    }

    // Win32 fixes currentExtent to the client area. Passing new desired
    // dimensions without changing the HWND only rebuilt the old size.
    let before = presenter.report()?;
    if (before.width, before.height) != (1280, 720)
        || before.frames_presented != u64::from(frames)
        || before.timeline_value_reached != before.frames_presented
    {
        return Err(VkError::Unsupported(format!("unexpected initial presentation: {before:?}")));
    }
    win.resize(1920, 1080)?;
    presenter.recreate(1920, 1080, false)?;
    let _ = presenter.present_clear_frame([0.0, 0.55, 0.45, 1.0])?;

    let swapchain = presenter.report()?;
    if (swapchain.width, swapchain.height) != (1920, 1080)
        || swapchain.frames_presented != before.frames_presented + 1
        || swapchain.timeline_value_reached != swapchain.frames_presented
    {
        return Err(VkError::Unsupported(format!("unexpected resized presentation: {swapchain:?}")));
    }
    tracing::info!(first = before.frames_presented, last = swapchain.frames_presented,
        "Native Vulkan resize verified 1280x720 -> 1920x1080");
    let render_vk02 = run_vk02_functional_render(&ctx)?;
    let xess_vk = probe_xess_vulkan(ctx.instance, ctx.physical_device);

    Ok(VkBootstrapReport {
        identity: ctx.identity.clone(),
        capabilities: ctx.capabilities.clone(),
        queues: ctx.queues,
        memory: ctx.memory,
        swapchain,
        render_vk02,
        xess_vk,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vk01_base_frames_only_invariant() {
        assert!(BASE_FRAMES_ONLY);
        assert_eq!(GraphicsBackend::default(), GraphicsBackend::Dx12);
        assert_eq!(GraphicsBackend::Dx12.as_str(), "dx12");
        assert_eq!(GraphicsBackend::Vulkan.as_str(), "vulkan");
    }

    #[test]
    fn vk01_physical_intel_arc_b580_init_and_swapchain_present() {
        let report = run_vk01_validation(6).expect("VK01 physical Vulkan bootstrap must pass");

        println!("=== VK01 PHYSICAL HARDWARE REPORT ===");
        println!(
            "GPU: {} (vendor=0x{:04X}, device=0x{:04X}, type={})",
            report.identity.name,
            report.identity.vendor_id,
            report.identity.device_id,
            report.identity.device_type_label()
        );
        println!(
            "Vulkan API: {} | Driver: {} ({}) | Conformance: {}.{}.{}.{}",
            report.identity.api_version,
            report.identity.driver_name,
            report.identity.driver_info,
            report.identity.conformance[0],
            report.identity.conformance[1],
            report.identity.conformance[2],
            report.identity.conformance[3]
        );
        println!(
            "Queues: gfx={}, compute={:?} (dedicated={}), transfer={:?} (dedicated={})",
            report.queues.graphics_family,
            report.queues.compute_family,
            report.queues.has_dedicated_compute,
            report.queues.transfer_family,
            report.queues.has_dedicated_transfer
        );
        println!(
            "Memory: VRAM={} MiB (budget={} MiB, op_cap={} MiB), Sys={} MiB | Types: dev={:?}, ReBAR={:?}, upload={:?}, readback={:?}",
            report.memory.device_local_heap_bytes / (1024 * 1024),
            report.memory.device_local_budget_bytes / (1024 * 1024),
            report.memory.operational_vram_cap_bytes / (1024 * 1024),
            report.memory.system_heap_bytes / (1024 * 1024),
            report.memory.device_local_type,
            report.memory.rebar_device_host_type,
            report.memory.host_upload_type,
            report.memory.host_readback_type
        );
        println!(
            "Capabilities: vk1.4={}, dynRender={}, sync2={}, timeline={}, BDA={}, descIdx={}, descBuf={}, GPL={}, pipeBin={}, shaderObj={}, EDS3={}, mesh={}/{}, RT(AS/RQ/Pipe)={}/{}/{}, subgroup={}[{}..{}], memBudget={}",
            report.capabilities.vulkan_1_4,
            report.capabilities.dynamic_rendering,
            report.capabilities.synchronization2,
            report.capabilities.timeline_semaphore,
            report.capabilities.buffer_device_address,
            report.capabilities.descriptor_indexing,
            report.capabilities.descriptor_buffer,
            report.capabilities.graphics_pipeline_library,
            report.capabilities.pipeline_binary,
            report.capabilities.shader_object,
            report.capabilities.extended_dynamic_state3,
            report.capabilities.task_shader,
            report.capabilities.mesh_shader,
            report.capabilities.acceleration_structure,
            report.capabilities.ray_query,
            report.capabilities.ray_tracing_pipeline,
            report.capabilities.subgroup_size,
            report.capabilities.min_subgroup_size,
            report.capabilities.max_subgroup_size,
            report.capabilities.memory_budget
        );
        println!(
            "Swapchain: {}x{}, images={}, format={}, presentMode={}, presented={}, timeline={}",
            report.swapchain.width,
            report.swapchain.height,
            report.swapchain.image_count,
            report.swapchain.format,
            report.swapchain.present_mode,
            report.swapchain.frames_presented,
            report.swapchain.timeline_value_reached
        );
        if let Some(x) = &report.xess_vk {
            println!(
                "XeSS Vulkan SR: {}.{}.{} (exports={}, min_api={:?}, inst_exts={:?}, dev_exts={:?})",
                x.version.major,
                x.version.minor,
                x.version.patch,
                x.vk_exports_present,
                x.min_vk_api_version,
                x.required_instance_extensions,
                x.required_device_extensions
            );
        }

        // Strict VK01 assertions on physical Intel Arc B580
        assert!(report.identity.is_discrete_intel_arc(), "Expected discrete Intel Arc GPU");
        assert!(report.capabilities.vulkan_1_3);
        assert!(report.capabilities.dynamic_rendering);
        assert!(report.capabilities.synchronization2);
        assert!(report.capabilities.timeline_semaphore);
        assert!(report.capabilities.buffer_device_address);
        assert!(report.capabilities.descriptor_indexing);
        assert!(report.memory.operational_vram_cap_bytes <= OPERATIONAL_VRAM_CAP_BYTES);
        assert_eq!((report.swapchain.width, report.swapchain.height), (1920, 1080));
        assert_eq!(report.swapchain.frames_presented, 7);
        assert_eq!(
            report.swapchain.timeline_value_reached,
            report.swapchain.frames_presented
        );

        // Strict VK02 assertions on physical Intel Arc B580 readback pixels!
        let r = &report.render_vk02;
        println!(
            "VK02 Render: {}x{}, gpu_mem={} KiB, ReBAR={}, cache={} B, clear={:?}, tex={:?}, depth_red={:?}, blend={:?}, timeline={}",
            r.width,
            r.height,
            r.allocated_gpu_bytes / 1024,
            r.rebar_used_for_geometry,
            r.pipeline_cache_bytes,
            r.clear_corner_pixel,
            r.textured_bg_pixel,
            r.depth_occluded_opaque_pixel,
            r.alpha_blended_pixel,
            r.timeline_value_reached
        );
        assert!(r.rebar_used_for_geometry, "Expected Intel Arc ReBAR for vertex/index upload");
        assert!(r.pipeline_cache_bytes > 0, "Expected non-empty VkPipelineCache binary");
        assert_eq!(r.timeline_value_reached, 1);
        // Clear corner: [10, 20, 40, 255]
        assert_eq!(r.clear_corner_pixel, [10, 20, 40, 255]);
        // Textured Quad 0 (Akito Teal): [0, 200, 180, 255]
        assert_eq!(r.textured_bg_pixel, [0, 200, 180, 255]);
        // Closer opaque RED Quad 1 (occludes both Teal bg and farther Yellow Quad 2!): [255, 0, 0, 255]
        assert_eq!(r.depth_occluded_opaque_pixel, [255, 0, 0, 255]);
        // Alpha-blended GREEN (a=0.5) over RED -> R~128, G~128, B=0, A=255
        assert!((r.alpha_blended_pixel[0] as i32 - 128).abs() <= 2);
        assert!((r.alpha_blended_pixel[1] as i32 - 128).abs() <= 2);
        assert_eq!(r.alpha_blended_pixel[2], 0);
        assert_eq!(r.alpha_blended_pixel[3], 255);
    }
}
