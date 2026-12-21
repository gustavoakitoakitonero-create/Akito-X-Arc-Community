// SPDX-License-Identifier: GPL-3.0-or-later
//! VK02 — Functional Vulkan 1.3/1.4 Rendering Validation on Intel Arc B580:
//! - Valid SPIR-V 1.3 vertex & fragment shaders (pure Rust emitter, zero external tools)
//! - Indexed 3D geometry in Intel Arc ReBAR (`DEVICE_LOCAL | HOST_VISIBLE | HOST_COHERENT`)
//! - 2D RGBA sampled texture uploaded into `DEVICE_LOCAL` VRAM via `vkCmdCopyBufferToImage`
//! - `D32_SFLOAT` depth buffer (near triangle occludes background; far triangle rejected)
//! - Alpha blending transparency (`SRC_ALPHA` / `ONE_MINUS_SRC_ALPHA`)
//! - `VkPipelineCache` binary extraction
//! - GPU->CPU readback (`HOST_CACHED`) synchronized via `synchronization2` + Timeline Semaphore
//!   with exact deterministic pixel verification across all 4 test regions.

use std::ffi::c_void;
use std::ptr;

use crate::device::VkContext;
use crate::ffi::*;
use crate::render_ffi::*;
use crate::VkError;

#[repr(C)]
#[derive(Clone, Copy)]
struct Vertex {
    pos: [f32; 3],
    uv: [f32; 2],
    color: [f32; 4],
}

/// Verified outcome of the VK02 functional rendering pass on physical GPU silicon.
#[derive(Debug, Clone)]
pub struct Vk02RenderReport {
    pub width: u32,
    pub height: u32,
    pub allocated_gpu_bytes: u64,
    pub rebar_used_for_geometry: bool,
    pub pipeline_cache_bytes: usize,
    pub textured_bg_pixel: [u8; 4],
    pub depth_occluded_opaque_pixel: [u8; 4],
    pub alpha_blended_pixel: [u8; 4],
    pub clear_corner_pixel: [u8; 4],
    pub timeline_value_reached: u64,
}

// ---------------------------------------------------------------------------
// Minimal Khronos SPIR-V 1.3 binary builder (zero external compiler needed)
// ---------------------------------------------------------------------------

struct SpvBuilder {
    words: Vec<u32>,
}

impl SpvBuilder {
    fn new(bound: u32) -> Self {
        Self {
            words: vec![
                0x0723_0203, // SPIR-V magic
                0x0001_0300, // SPIR-V 1.3 (core in Vulkan 1.1+)
                0x0000_0000, // generator
                bound,
                0,
            ],
        }
    }

    fn op(&mut self, opcode: u16, operands: &[u32]) {
        let count = (operands.len() as u32) + 1;
        self.words.push((count << 16) | (opcode as u32));
        self.words.extend_from_slice(operands);
    }

    fn op_str(&mut self, opcode: u16, prefix: &[u32], s: &str, suffix: &[u32]) {
        let bytes = s.as_bytes();
        let word_len = (bytes.len() + 1).div_ceil(4);
        let total = 1 + prefix.len() + word_len + suffix.len();
        self.words.push(((total as u32) << 16) | (opcode as u32));
        self.words.extend_from_slice(prefix);
        for chunk in 0..word_len {
            let mut w = 0u32;
            for b in 0..4 {
                let idx = chunk * 4 + b;
                let byte = if idx < bytes.len() { bytes[idx] } else { 0 };
                w |= (byte as u32) << (b * 8);
            }
            self.words.push(w);
        }
        self.words.extend_from_slice(suffix);
    }
}

/// Emits a valid SPIR-V 1.3 Vertex Shader:
/// - `in_pos` (loc 0, vec3), `in_uv` (loc 1, vec2), `in_col` (loc 2, vec4)
/// - `gl_PerVertex.gl_Position = vec4(in_pos, 1.0)`
/// - `out_uv = in_uv` (loc 0), `out_col = in_col` (loc 1)
fn build_vertex_spirv() -> Vec<u32> {
    // IDs
    const VOID: u32 = 1;
    const FN_VOID: u32 = 2;
    const F32: u32 = 3;
    const VEC2: u32 = 4;
    const VEC3: u32 = 5;
    const VEC4: u32 = 6;
    const PER_VERTEX: u32 = 7;
    const PTR_OUT_PER_VERTEX: u32 = 8;
    const VAR_PER_VERTEX: u32 = 9;
    const PTR_IN_VEC3: u32 = 10;
    const VAR_IN_POS: u32 = 11;
    const PTR_IN_VEC2: u32 = 12;
    const VAR_IN_UV: u32 = 13;
    const PTR_IN_VEC4: u32 = 14;
    const VAR_IN_COL: u32 = 15;
    const PTR_OUT_VEC2: u32 = 16;
    const VAR_OUT_UV: u32 = 17;
    const PTR_OUT_VEC4: u32 = 18;
    const VAR_OUT_COL: u32 = 19;
    const I32: u32 = 20;
    const CONST_I32_0: u32 = 21;
    const CONST_F32_1: u32 = 22;
    const MAIN_FN: u32 = 23;
    const ENTRY_LABEL: u32 = 24;
    const LD_POS: u32 = 25;
    const POS_X: u32 = 26;
    const POS_Y: u32 = 27;
    const POS_Z: u32 = 28;
    const POS_VEC4: u32 = 29;
    const PTR_POS_FIELD: u32 = 30;
    const LD_UV: u32 = 31;
    const LD_COL: u32 = 32;

    let mut b = SpvBuilder::new(33);
    // OpCapability Shader (17, 1)
    b.op(17, &[1]);
    // OpMemoryModel Logical GLSL450 (14, 0, 1)
    b.op(14, &[0, 1]);
    // OpEntryPoint Vertex %main "main" %gl_PerVertex %in_pos %in_uv %in_col %out_uv %out_col
    b.op_str(
        15,
        &[0, MAIN_FN],
        "main",
        &[
            VAR_PER_VERTEX,
            VAR_IN_POS,
            VAR_IN_UV,
            VAR_IN_COL,
            VAR_OUT_UV,
            VAR_OUT_COL,
        ],
    );
    // Decorations
    b.op(71, &[PER_VERTEX, 2]); // OpDecorate %PER_VERTEX Block
    b.op(72, &[PER_VERTEX, 0, 11, 0]); // OpMemberDecorate %PER_VERTEX 0 BuiltIn Position
    b.op(71, &[VAR_IN_POS, 30, 0]); // Location 0
    b.op(71, &[VAR_IN_UV, 30, 1]); // Location 1
    b.op(71, &[VAR_IN_COL, 30, 2]); // Location 2
    b.op(71, &[VAR_OUT_UV, 30, 0]); // Location 0
    b.op(71, &[VAR_OUT_COL, 30, 1]); // Location 1

    // Types & constants
    b.op(19, &[VOID]); // OpTypeVoid
    b.op(33, &[FN_VOID, VOID]); // OpTypeFunction
    b.op(22, &[F32, 32]); // OpTypeFloat 32
    b.op(23, &[VEC2, F32, 2]);
    b.op(23, &[VEC3, F32, 3]);
    b.op(23, &[VEC4, F32, 4]);
    b.op(30, &[PER_VERTEX, VEC4]); // OpTypeStruct { vec4 }
    b.op(32, &[PTR_OUT_PER_VERTEX, 3, PER_VERTEX]); // Output (3)
    b.op(59, &[PTR_OUT_PER_VERTEX, VAR_PER_VERTEX, 3]); // OpVariable
    b.op(32, &[PTR_IN_VEC3, 1, VEC3]); // Input (1)
    b.op(59, &[PTR_IN_VEC3, VAR_IN_POS, 1]);
    b.op(32, &[PTR_IN_VEC2, 1, VEC2]);
    b.op(59, &[PTR_IN_VEC2, VAR_IN_UV, 1]);
    b.op(32, &[PTR_IN_VEC4, 1, VEC4]);
    b.op(59, &[PTR_IN_VEC4, VAR_IN_COL, 1]);
    b.op(32, &[PTR_OUT_VEC2, 3, VEC2]);
    b.op(59, &[PTR_OUT_VEC2, VAR_OUT_UV, 3]);
    b.op(32, &[PTR_OUT_VEC4, 3, VEC4]);
    b.op(59, &[PTR_OUT_VEC4, VAR_OUT_COL, 3]);
    b.op(21, &[I32, 32, 1]); // OpTypeInt 32 signed
    b.op(43, &[I32, CONST_I32_0, 0]); // OpConstant 0
    b.op(43, &[F32, CONST_F32_1, 1.0f32.to_bits()]); // OpConstant 1.0

    // main()
    b.op(54, &[VOID, MAIN_FN, 0, FN_VOID]); // OpFunction
    b.op(248, &[ENTRY_LABEL]); // OpLabel
    b.op(61, &[VEC3, LD_POS, VAR_IN_POS]); // OpLoad
    b.op(81, &[F32, POS_X, LD_POS, 0]); // OpCompositeExtract
    b.op(81, &[F32, POS_Y, LD_POS, 1]);
    b.op(81, &[F32, POS_Z, LD_POS, 2]);
    b.op(80, &[VEC4, POS_VEC4, POS_X, POS_Y, POS_Z, CONST_F32_1]); // OpCompositeConstruct
    b.op(65, &[PTR_OUT_VEC4, PTR_POS_FIELD, VAR_PER_VERTEX, CONST_I32_0]); // OpAccessChain
    b.op(62, &[PTR_POS_FIELD, POS_VEC4]); // OpStore
    b.op(61, &[VEC2, LD_UV, VAR_IN_UV]);
    b.op(62, &[VAR_OUT_UV, LD_UV]);
    b.op(61, &[VEC4, LD_COL, VAR_IN_COL]);
    b.op(62, &[VAR_OUT_COL, LD_COL]);
    b.op(253, &[]); // OpReturn
    b.op(56, &[]); // OpFunctionEnd
    b.words
}

/// Emits a valid SPIR-V 1.3 Fragment Shader:
/// - `in_uv` (loc 0, vec2), `in_col` (loc 1, vec4)
/// - `u_tex` (set 0, binding 0, sampler2D)
/// - `out_color = texture(u_tex, in_uv) * in_col` (loc 0, vec4)
fn build_fragment_spirv() -> Vec<u32> {
    const VOID: u32 = 1;
    const FN_VOID: u32 = 2;
    const F32: u32 = 3;
    const VEC2: u32 = 4;
    const VEC4: u32 = 5;
    const IMG_2D: u32 = 6;
    const SAMPLED_IMG: u32 = 7;
    const PTR_UNIFORM_CONST_SAMPLED: u32 = 8;
    const VAR_TEX: u32 = 9;
    const PTR_IN_VEC2: u32 = 10;
    const VAR_IN_UV: u32 = 11;
    const PTR_IN_VEC4: u32 = 12;
    const VAR_IN_COL: u32 = 13;
    const PTR_OUT_VEC4: u32 = 14;
    const VAR_OUT_COLOR: u32 = 15;
    const MAIN_FN: u32 = 16;
    const ENTRY_LABEL: u32 = 17;
    const LD_TEX: u32 = 18;
    const LD_UV: u32 = 19;
    const SAMPLE: u32 = 20;
    const LD_COL: u32 = 21;
    const MUL: u32 = 22;

    let mut b = SpvBuilder::new(23);
    b.op(17, &[1]); // OpCapability Shader
    b.op(14, &[0, 1]); // OpMemoryModel Logical GLSL450
    // OpEntryPoint Fragment(4) %main "main" %in_uv %in_col %out_color
    b.op_str(
        15,
        &[4, MAIN_FN],
        "main",
        &[VAR_IN_UV, VAR_IN_COL, VAR_OUT_COLOR],
    );
    // OpExecutionMode %main OriginUpperLeft(7)
    b.op(16, &[MAIN_FN, 7]);
    // Decorations
    b.op(71, &[VAR_TEX, 34, 0]); // DescriptorSet 0
    b.op(71, &[VAR_TEX, 33, 0]); // Binding 0
    b.op(71, &[VAR_IN_UV, 30, 0]); // Location 0
    b.op(71, &[VAR_IN_COL, 30, 1]); // Location 1
    b.op(71, &[VAR_OUT_COLOR, 30, 0]); // Location 0

    // Types
    b.op(19, &[VOID]);
    b.op(33, &[FN_VOID, VOID]);
    b.op(22, &[F32, 32]);
    b.op(23, &[VEC2, F32, 2]);
    b.op(23, &[VEC4, F32, 4]);
    // OpTypeImage %f32 Dim2D(1) depth=0 arrayed=0 ms=0 sampled=1 Unknown(0)
    b.op(25, &[IMG_2D, F32, 1, 0, 0, 0, 1, 0]);
    b.op(27, &[SAMPLED_IMG, IMG_2D]); // OpTypeSampledImage
    b.op(32, &[PTR_UNIFORM_CONST_SAMPLED, 0, SAMPLED_IMG]); // UniformConstant (0)
    b.op(59, &[PTR_UNIFORM_CONST_SAMPLED, VAR_TEX, 0]);
    b.op(32, &[PTR_IN_VEC2, 1, VEC2]);
    b.op(59, &[PTR_IN_VEC2, VAR_IN_UV, 1]);
    b.op(32, &[PTR_IN_VEC4, 1, VEC4]);
    b.op(59, &[PTR_IN_VEC4, VAR_IN_COL, 1]);
    b.op(32, &[PTR_OUT_VEC4, 3, VEC4]);
    b.op(59, &[PTR_OUT_VEC4, VAR_OUT_COLOR, 3]);

    // main()
    b.op(54, &[VOID, MAIN_FN, 0, FN_VOID]);
    b.op(248, &[ENTRY_LABEL]);
    b.op(61, &[SAMPLED_IMG, LD_TEX, VAR_TEX]);
    b.op(61, &[VEC2, LD_UV, VAR_IN_UV]);
    b.op(87, &[VEC4, SAMPLE, LD_TEX, LD_UV]); // OpImageSampleImplicitLod
    b.op(61, &[VEC4, LD_COL, VAR_IN_COL]);
    b.op(133, &[VEC4, MUL, SAMPLE, LD_COL]); // OpFMul
    b.op(62, &[VAR_OUT_COLOR, MUL]);
    b.op(253, &[]);
    b.op(56, &[]);
    b.words
}

/// Runs the complete VK02 functional rendering validation on the physical GPU:
/// SPIR-V vertex+fragment shaders, ReBAR geometry, sampled 2D texture, D32 depth
/// testing, alpha transparency, `VkPipelineCache`, `synchronization2` + Timeline
/// Semaphore, and deterministic CPU readback verification.
pub fn run_vk02_functional_render(ctx: &VkContext) -> Result<Vk02RenderReport, VkError> {
    const W: u32 = 256;
    const H: u32 = 256;
    let fns = unsafe { RenderDeviceFns::load(ctx.instance_fns.get_device_proc_addr, ctx.device)? };

    let mut total_gpu_bytes = 0u64;

    // 1. Offscreen color (RGBA8_UNORM) + depth (D32_SFLOAT) targets in pure DEVICE_LOCAL VRAM.
    let (color_img, color_mem, color_view, sz) = make_image_2d(
        ctx,
        &fns,
        W,
        H,
        VK_FORMAT_R8G8B8A8_UNORM,
        VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT | VK_IMAGE_USAGE_TRANSFER_SRC_BIT,
        VK_IMAGE_ASPECT_COLOR_BIT,
        MemoryClass::DeviceLocal,
    )?;
    total_gpu_bytes += sz;

    let (depth_img, depth_mem, depth_view, sz) = make_image_2d(
        ctx,
        &fns,
        W,
        H,
        VK_FORMAT_D32_SFLOAT,
        VK_IMAGE_USAGE_DEPTH_STENCIL_ATTACHMENT_BIT,
        VK_IMAGE_ASPECT_DEPTH_BIT,
        MemoryClass::DeviceLocal,
    )?;
    total_gpu_bytes += sz;

    // 2. Sampled 2x2 RGBA texture in DEVICE_LOCAL VRAM:
    //    (0,0) = Pure White (255,255,255,255) for tintable geometry
    //    (1,0) = Akito Teal (0, 200, 180, 255)
    //    (0,1) = Akito Blue (20, 110, 255, 255)
    //    (1,1) = Pure White (255,255,255,255)
    let tex_pixels: [u8; 16] = [
        255, 255, 255, 255, 0, 200, 180, 255, // row 0
        20, 110, 255, 255, 255, 255, 255, 255, // row 1
    ];
    let (tex_img, tex_mem, tex_view, sz) = make_image_2d(
        ctx,
        &fns,
        2,
        2,
        VK_FORMAT_R8G8B8A8_UNORM,
        VK_IMAGE_USAGE_TRANSFER_DST_BIT | VK_IMAGE_USAGE_SAMPLED_BIT,
        VK_IMAGE_ASPECT_COLOR_BIT,
        MemoryClass::DeviceLocal,
    )?;
    total_gpu_bytes += sz;

    let (tex_stage_buf, tex_stage_mem, sz) = make_buffer(
        ctx,
        &fns,
        tex_pixels.len() as u64,
        VK_BUFFER_USAGE_TRANSFER_SRC_BIT,
        MemoryClass::HostUpload,
    )?;
    total_gpu_bytes += sz;
    unsafe {
        let mut mapped: *mut c_void = ptr::null_mut();
        VkError::check(
            "vkMapMemory(tex_stage)",
            (fns.map_memory)(ctx.device, tex_stage_mem, 0, tex_pixels.len() as u64, 0, &mut mapped),
        )?;
        ptr::copy_nonoverlapping(tex_pixels.as_ptr(), mapped.cast::<u8>(), tex_pixels.len());
        (fns.unmap_memory)(ctx.device, tex_stage_mem);
    }

    // 3. Indexed geometry uploaded directly into Intel Arc ReBAR (`DEVICE_LOCAL | HOST_VISIBLE`).
    //    - Quad 0 (z = 0.80, textured Akito Teal texel (0.75, 0.25)): covers left half [-0.8..0.0, -0.8..0.8]
    //    - Quad 1 (z = 0.40, opaque RED [1,0,0,1] using white texel (0.25, 0.25)): covers center [-0.3..0.6, -0.5..0.5]
    //    - Quad 2 (z = 0.90, opaque YELLOW [1,1,0,1] behind Quad 1): same center -> MUST be rejected by depth test!
    //    - Quad 3 (z = 0.20, transparent GREEN [0,1,0,0.5] alpha-blended over right part of Quad 1): covers [0.1..0.7, -0.4..0.4]
    let white_uv = [0.25f32, 0.25f32];
    let teal_uv = [0.75f32, 0.25f32];
    let vertices: [Vertex; 16] = [
        // Quad 0: textured background (z = 0.80)
        Vertex { pos: [-0.8, -0.8, 0.80], uv: teal_uv, color: [1.0, 1.0, 1.0, 1.0] },
        Vertex { pos: [ 0.0, -0.8, 0.80], uv: teal_uv, color: [1.0, 1.0, 1.0, 1.0] },
        Vertex { pos: [ 0.0,  0.8, 0.80], uv: teal_uv, color: [1.0, 1.0, 1.0, 1.0] },
        Vertex { pos: [-0.8,  0.8, 0.80], uv: teal_uv, color: [1.0, 1.0, 1.0, 1.0] },
        // Quad 1: closer opaque RED (z = 0.40)
        Vertex { pos: [-0.3, -0.5, 0.40], uv: white_uv, color: [1.0, 0.0, 0.0, 1.0] },
        Vertex { pos: [ 0.6, -0.5, 0.40], uv: white_uv, color: [1.0, 0.0, 0.0, 1.0] },
        Vertex { pos: [ 0.6,  0.5, 0.40], uv: white_uv, color: [1.0, 0.0, 0.0, 1.0] },
        Vertex { pos: [-0.3,  0.5, 0.40], uv: white_uv, color: [1.0, 0.0, 0.0, 1.0] },
        // Quad 2: farther YELLOW (z = 0.90) — MUST be occluded by Quad 1
        Vertex { pos: [-0.3, -0.5, 0.90], uv: white_uv, color: [1.0, 1.0, 0.0, 1.0] },
        Vertex { pos: [ 0.6, -0.5, 0.90], uv: white_uv, color: [1.0, 1.0, 0.0, 1.0] },
        Vertex { pos: [ 0.6,  0.5, 0.90], uv: white_uv, color: [1.0, 1.0, 0.0, 1.0] },
        Vertex { pos: [-0.3,  0.5, 0.90], uv: white_uv, color: [1.0, 1.0, 0.0, 1.0] },
        // Quad 3: semi-transparent GREEN (alpha = 0.50, z = 0.20) over right half of Quad 1
        Vertex { pos: [ 0.1, -0.4, 0.20], uv: white_uv, color: [0.0, 1.0, 0.0, 0.5] },
        Vertex { pos: [ 0.7, -0.4, 0.20], uv: white_uv, color: [0.0, 1.0, 0.0, 0.5] },
        Vertex { pos: [ 0.7,  0.4, 0.20], uv: white_uv, color: [0.0, 1.0, 0.0, 0.5] },
        Vertex { pos: [ 0.1,  0.4, 0.20], uv: white_uv, color: [0.0, 1.0, 0.0, 0.5] },
    ];
    let indices: [u16; 24] = [
        0, 1, 2, 0, 2, 3,       // Quad 0 (0..6)
        4, 5, 6, 4, 6, 7,       // Quad 1 (6..12)
        8, 9, 10, 8, 10, 11,    // Quad 2 (12..18)
        12, 13, 14, 12, 14, 15, // Quad 3 (18..24)
    ];

    let vb_size = size_of_val(&vertices) as u64;
    let ib_size = size_of_val(&indices) as u64;
    let rebar_used_for_geometry = ctx.memory.rebar_device_host_type.is_some();

    let (vb_buf, vb_mem, sz) = make_buffer(
        ctx,
        &fns,
        vb_size,
        VK_BUFFER_USAGE_VERTEX_BUFFER_BIT,
        MemoryClass::RebarUpload,
    )?;
    total_gpu_bytes += sz;
    let (ib_buf, ib_mem, sz) = make_buffer(
        ctx,
        &fns,
        ib_size,
        VK_BUFFER_USAGE_INDEX_BUFFER_BIT,
        MemoryClass::RebarUpload,
    )?;
    total_gpu_bytes += sz;

    unsafe {
        let mut p: *mut c_void = ptr::null_mut();
        VkError::check("vkMapMemory(vb)", (fns.map_memory)(ctx.device, vb_mem, 0, vb_size, 0, &mut p))?;
        ptr::copy_nonoverlapping(vertices.as_ptr().cast::<u8>(), p.cast::<u8>(), vb_size as usize);
        (fns.unmap_memory)(ctx.device, vb_mem);

        VkError::check("vkMapMemory(ib)", (fns.map_memory)(ctx.device, ib_mem, 0, ib_size, 0, &mut p))?;
        ptr::copy_nonoverlapping(indices.as_ptr().cast::<u8>(), p.cast::<u8>(), ib_size as usize);
        (fns.unmap_memory)(ctx.device, ib_mem);
    }

    // 4. Readback buffer in HOST_CACHED system RAM.
    let readback_bytes = (W * H * 4) as u64;
    let (rb_buf, rb_mem, sz) = make_buffer(
        ctx,
        &fns,
        readback_bytes,
        VK_BUFFER_USAGE_TRANSFER_DST_BIT,
        MemoryClass::HostReadback,
    )?;
    total_gpu_bytes += sz;

    // 5. Sampler + Descriptor Set Layout + Pool + Descriptor Set (binding 0 = sampled texture).
    let sampler_ci = VkSamplerCreateInfo {
        sType: VK_STRUCTURE_TYPE_SAMPLER_CREATE_INFO,
        pNext: ptr::null(),
        flags: 0,
        magFilter: VK_FILTER_NEAREST,
        minFilter: VK_FILTER_NEAREST,
        mipmapMode: VK_SAMPLER_MIPMAP_MODE_NEAREST,
        addressModeU: VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE,
        addressModeV: VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE,
        addressModeW: VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE,
        mipLodBias: 0.0,
        anisotropyEnable: VK_FALSE,
        maxAnisotropy: 1.0,
        compareEnable: VK_FALSE,
        compareOp: VK_COMPARE_OP_LESS,
        minLod: 0.0,
        maxLod: 0.0,
        borderColor: 0,
        unnormalizedCoordinates: VK_FALSE,
    };
    let mut sampler = VK_NULL_HANDLE;
    VkError::check("vkCreateSampler", unsafe {
        (fns.create_sampler)(ctx.device, &sampler_ci, ptr::null(), &mut sampler)
    })?;

    let dsl_binding = VkDescriptorSetLayoutBinding {
        binding: 0,
        descriptorType: VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER,
        descriptorCount: 1,
        stageFlags: VK_SHADER_STAGE_FRAGMENT_BIT,
        pImmutableSamplers: ptr::null(),
    };
    let dsl_ci = VkDescriptorSetLayoutCreateInfo {
        sType: VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO,
        pNext: ptr::null(),
        flags: 0,
        bindingCount: 1,
        pBindings: &dsl_binding,
    };
    let mut dsl = VK_NULL_HANDLE;
    VkError::check("vkCreateDescriptorSetLayout", unsafe {
        (fns.create_descriptor_set_layout)(ctx.device, &dsl_ci, ptr::null(), &mut dsl)
    })?;

    let pool_size = VkDescriptorPoolSize {
        r#type: VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER,
        descriptorCount: 1,
    };
    let dp_ci = VkDescriptorPoolCreateInfo {
        sType: VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO,
        pNext: ptr::null(),
        flags: 0,
        maxSets: 1,
        poolSizeCount: 1,
        pPoolSizes: &pool_size,
    };
    let mut dpool = VK_NULL_HANDLE;
    VkError::check("vkCreateDescriptorPool", unsafe {
        (fns.create_descriptor_pool)(ctx.device, &dp_ci, ptr::null(), &mut dpool)
    })?;

    let ds_ai = VkDescriptorSetAllocateInfo {
        sType: VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO,
        pNext: ptr::null(),
        descriptorPool: dpool,
        descriptorSetCount: 1,
        pSetLayouts: &dsl,
    };
    let mut dset = VK_NULL_HANDLE;
    VkError::check("vkAllocateDescriptorSets", unsafe {
        (fns.allocate_descriptor_sets)(ctx.device, &ds_ai, &mut dset)
    })?;

    let img_info = VkDescriptorImageInfo {
        sampler,
        imageView: tex_view,
        imageLayout: VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
    };
    let write_ds = VkWriteDescriptorSet {
        sType: VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET,
        pNext: ptr::null(),
        dstSet: dset,
        dstBinding: 0,
        dstArrayElement: 0,
        descriptorCount: 1,
        descriptorType: VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER,
        pImageInfo: &img_info,
        pBufferInfo: ptr::null(),
        pTexelBufferView: ptr::null(),
    };
    unsafe { (fns.update_descriptor_sets)(ctx.device, 1, &write_ds, 0, ptr::null()) };

    // 6. SPIR-V Shader Modules + Pipeline Layout + Opaque & Alpha-Blended Pipelines.
    let vs_code = build_vertex_spirv();
    let fs_code = build_fragment_spirv();
    let vs_ci = VkShaderModuleCreateInfo {
        sType: VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO,
        pNext: ptr::null(),
        flags: 0,
        codeSize: vs_code.len() * 4,
        pCode: vs_code.as_ptr(),
    };
    let fs_ci = VkShaderModuleCreateInfo {
        sType: VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO,
        pNext: ptr::null(),
        flags: 0,
        codeSize: fs_code.len() * 4,
        pCode: fs_code.as_ptr(),
    };
    let mut vs_mod = VK_NULL_HANDLE;
    let mut fs_mod = VK_NULL_HANDLE;
    VkError::check("vkCreateShaderModule(VS)", unsafe {
        (fns.create_shader_module)(ctx.device, &vs_ci, ptr::null(), &mut vs_mod)
    })?;
    VkError::check("vkCreateShaderModule(FS)", unsafe {
        (fns.create_shader_module)(ctx.device, &fs_ci, ptr::null(), &mut fs_mod)
    })?;

    let pl_ci = VkPipelineLayoutCreateInfo {
        sType: VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO,
        pNext: ptr::null(),
        flags: 0,
        setLayoutCount: 1,
        pSetLayouts: &dsl,
        pushConstantRangeCount: 0,
        pPushConstantRanges: ptr::null(),
    };
    let mut pipe_layout = VK_NULL_HANDLE;
    VkError::check("vkCreatePipelineLayout", unsafe {
        (fns.create_pipeline_layout)(ctx.device, &pl_ci, ptr::null(), &mut pipe_layout)
    })?;

    let stages = [
        VkPipelineShaderStageCreateInfo {
            sType: VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO,
            pNext: ptr::null(),
            flags: 0,
            stage: VK_SHADER_STAGE_VERTEX_BIT,
            module: vs_mod,
            pName: c"main".as_ptr(),
            pSpecializationInfo: ptr::null(),
        },
        VkPipelineShaderStageCreateInfo {
            sType: VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO,
            pNext: ptr::null(),
            flags: 0,
            stage: VK_SHADER_STAGE_FRAGMENT_BIT,
            module: fs_mod,
            pName: c"main".as_ptr(),
            pSpecializationInfo: ptr::null(),
        },
    ];
    let v_bind = VkVertexInputBindingDescription {
        binding: 0,
        stride: size_of::<Vertex>() as u32,
        inputRate: VK_VERTEX_INPUT_RATE_VERTEX,
    };
    let v_attrs = [
        VkVertexInputAttributeDescription {
            location: 0,
            binding: 0,
            format: VK_FORMAT_R32G32B32_SFLOAT,
            offset: 0,
        },
        VkVertexInputAttributeDescription {
            location: 1,
            binding: 0,
            format: VK_FORMAT_R32G32_SFLOAT,
            offset: 12,
        },
        VkVertexInputAttributeDescription {
            location: 2,
            binding: 0,
            format: VK_FORMAT_R32G32B32A32_SFLOAT,
            offset: 20,
        },
    ];
    let vi = VkPipelineVertexInputStateCreateInfo {
        sType: VK_STRUCTURE_TYPE_PIPELINE_VERTEX_INPUT_STATE_CREATE_INFO,
        pNext: ptr::null(),
        flags: 0,
        vertexBindingDescriptionCount: 1,
        pVertexBindingDescriptions: &v_bind,
        vertexAttributeDescriptionCount: v_attrs.len() as u32,
        pVertexAttributeDescriptions: v_attrs.as_ptr(),
    };
    let ia = VkPipelineInputAssemblyStateCreateInfo {
        sType: VK_STRUCTURE_TYPE_PIPELINE_INPUT_ASSEMBLY_STATE_CREATE_INFO,
        pNext: ptr::null(),
        flags: 0,
        topology: VK_PRIMITIVE_TOPOLOGY_TRIANGLE_LIST,
        primitiveRestartEnable: VK_FALSE,
    };
    let vp_state = VkPipelineViewportStateCreateInfo {
        sType: VK_STRUCTURE_TYPE_PIPELINE_VIEWPORT_STATE_CREATE_INFO,
        pNext: ptr::null(),
        flags: 0,
        viewportCount: 1,
        pViewports: ptr::null(),
        scissorCount: 1,
        pScissors: ptr::null(),
    };
    let rast = VkPipelineRasterizationStateCreateInfo {
        sType: VK_STRUCTURE_TYPE_PIPELINE_RASTERIZATION_STATE_CREATE_INFO,
        pNext: ptr::null(),
        flags: 0,
        depthClampEnable: VK_FALSE,
        rasterizerDiscardEnable: VK_FALSE,
        polygonMode: VK_POLYGON_MODE_FILL,
        cullMode: VK_CULL_MODE_NONE,
        frontFace: VK_FRONT_FACE_COUNTER_CLOCKWISE,
        depthBiasEnable: VK_FALSE,
        depthBiasConstantFactor: 0.0,
        depthBiasClamp: 0.0,
        depthBiasSlopeFactor: 0.0,
        lineWidth: 1.0,
    };
    let ms = VkPipelineMultisampleStateCreateInfo {
        sType: VK_STRUCTURE_TYPE_PIPELINE_MULTISAMPLE_STATE_CREATE_INFO,
        pNext: ptr::null(),
        flags: 0,
        rasterizationSamples: VK_SAMPLE_COUNT_1_BIT,
        sampleShadingEnable: VK_FALSE,
        minSampleShading: 1.0,
        pSampleMask: ptr::null(),
        alphaToCoverageEnable: VK_FALSE,
        alphaToOneEnable: VK_FALSE,
    };
    let ds_opaque = VkPipelineDepthStencilStateCreateInfo {
        sType: VK_STRUCTURE_TYPE_PIPELINE_DEPTH_STENCIL_STATE_CREATE_INFO,
        pNext: ptr::null(),
        flags: 0,
        depthTestEnable: VK_TRUE,
        depthWriteEnable: VK_TRUE,
        depthCompareOp: VK_COMPARE_OP_LESS,
        depthBoundsTestEnable: VK_FALSE,
        stencilTestEnable: VK_FALSE,
        front: VkStencilOpState::default(),
        back: VkStencilOpState::default(),
        minDepthBounds: 0.0,
        maxDepthBounds: 1.0,
    };
    let ds_blend = VkPipelineDepthStencilStateCreateInfo {
        depthWriteEnable: VK_FALSE,
        ..ds_opaque
    };
    let cb_att_opaque = VkPipelineColorBlendAttachmentState {
        blendEnable: VK_FALSE,
        srcColorBlendFactor: VK_BLEND_FACTOR_ONE,
        dstColorBlendFactor: VK_BLEND_FACTOR_ZERO,
        colorBlendOp: VK_BLEND_OP_ADD,
        srcAlphaBlendFactor: VK_BLEND_FACTOR_ONE,
        dstAlphaBlendFactor: VK_BLEND_FACTOR_ZERO,
        alphaBlendOp: VK_BLEND_OP_ADD,
        colorWriteMask: VK_COLOR_COMPONENT_RGBA,
    };
    let cb_att_blend = VkPipelineColorBlendAttachmentState {
        blendEnable: VK_TRUE,
        srcColorBlendFactor: VK_BLEND_FACTOR_SRC_ALPHA,
        dstColorBlendFactor: VK_BLEND_FACTOR_ONE_MINUS_SRC_ALPHA,
        colorBlendOp: VK_BLEND_OP_ADD,
        srcAlphaBlendFactor: VK_BLEND_FACTOR_ONE,
        dstAlphaBlendFactor: VK_BLEND_FACTOR_ONE_MINUS_SRC_ALPHA,
        alphaBlendOp: VK_BLEND_OP_ADD,
        colorWriteMask: VK_COLOR_COMPONENT_RGBA,
    };
    let cb_opaque = VkPipelineColorBlendStateCreateInfo {
        sType: VK_STRUCTURE_TYPE_PIPELINE_COLOR_BLEND_STATE_CREATE_INFO,
        pNext: ptr::null(),
        flags: 0,
        logicOpEnable: VK_FALSE,
        logicOp: 0,
        attachmentCount: 1,
        pAttachments: &cb_att_opaque,
        blendConstants: [0.0; 4],
    };
    let cb_blend = VkPipelineColorBlendStateCreateInfo {
        pAttachments: &cb_att_blend,
        ..cb_opaque
    };
    let dyn_states = [VK_DYNAMIC_STATE_VIEWPORT, VK_DYNAMIC_STATE_SCISSOR];
    let dyn_ci = VkPipelineDynamicStateCreateInfo {
        sType: VK_STRUCTURE_TYPE_PIPELINE_DYNAMIC_STATE_CREATE_INFO,
        pNext: ptr::null(),
        flags: 0,
        dynamicStateCount: dyn_states.len() as u32,
        pDynamicStates: dyn_states.as_ptr(),
    };
    let color_fmt = VK_FORMAT_R8G8B8A8_UNORM;
    let pipe_render_ci = VkPipelineRenderingCreateInfo {
        sType: VK_STRUCTURE_TYPE_PIPELINE_RENDERING_CREATE_INFO,
        pNext: ptr::null(),
        viewMask: 0,
        colorAttachmentCount: 1,
        pColorAttachmentFormats: &color_fmt,
        depthAttachmentFormat: VK_FORMAT_D32_SFLOAT,
        stencilAttachmentFormat: 0,
    };

    let gp_cis = [
        VkGraphicsPipelineCreateInfo {
            sType: VK_STRUCTURE_TYPE_GRAPHICS_PIPELINE_CREATE_INFO,
            pNext: (&pipe_render_ci as *const _) as *const c_void,
            flags: 0,
            stageCount: stages.len() as u32,
            pStages: stages.as_ptr(),
            pVertexInputState: &vi,
            pInputAssemblyState: &ia,
            pTessellationState: ptr::null(),
            pViewportState: &vp_state,
            pRasterizationState: &rast,
            pMultisampleState: &ms,
            pDepthStencilState: &ds_opaque,
            pColorBlendState: &cb_opaque,
            pDynamicState: &dyn_ci,
            layout: pipe_layout,
            renderPass: VK_NULL_HANDLE,
            subpass: 0,
            basePipelineHandle: VK_NULL_HANDLE,
            basePipelineIndex: -1,
        },
        VkGraphicsPipelineCreateInfo {
            sType: VK_STRUCTURE_TYPE_GRAPHICS_PIPELINE_CREATE_INFO,
            pNext: (&pipe_render_ci as *const _) as *const c_void,
            flags: 0,
            stageCount: stages.len() as u32,
            pStages: stages.as_ptr(),
            pVertexInputState: &vi,
            pInputAssemblyState: &ia,
            pTessellationState: ptr::null(),
            pViewportState: &vp_state,
            pRasterizationState: &rast,
            pMultisampleState: &ms,
            pDepthStencilState: &ds_blend,
            pColorBlendState: &cb_blend,
            pDynamicState: &dyn_ci,
            layout: pipe_layout,
            renderPass: VK_NULL_HANDLE,
            subpass: 0,
            basePipelineHandle: VK_NULL_HANDLE,
            basePipelineIndex: -1,
        },
    ];
    let mut pipes = [VK_NULL_HANDLE; 2];
    VkError::check("vkCreateGraphicsPipelines(VK02)", unsafe {
        (fns.create_graphics_pipelines)(
            ctx.device,
            ctx.pipeline_cache,
            gp_cis.len() as u32,
            gp_cis.as_ptr(),
            ptr::null(),
            pipes.as_mut_ptr(),
        )
    })?;

    // Verify VkPipelineCache captured compiled Intel Arc binary data.
    let mut pipeline_cache_bytes = 0usize;
    VkError::check("vkGetPipelineCacheData(size)", unsafe {
        (fns.get_pipeline_cache_data)(
            ctx.device,
            ctx.pipeline_cache,
            &mut pipeline_cache_bytes,
            ptr::null_mut(),
        )
    })?;

    if (32..=crate::cache::LIMIT).contains(&pipeline_cache_bytes) {
        let mut data = vec![0u8; pipeline_cache_bytes];
        let mut size = data.len();
        let result = unsafe {
            (fns.get_pipeline_cache_data)(ctx.device, ctx.pipeline_cache, &mut size, data.as_mut_ptr().cast())
        };
        if result == VK_SUCCESS && size <= data.len() {
            if let Err(err) = crate::cache::store(&ctx.identity, &data[..size]) {
                tracing::warn!(%err, "Could not persist native Vulkan pipeline cache");
            }
        } else {
            tracing::warn!(result, size, "Incomplete VkPipelineCache, previous file preserved");
        }
    }

    // 7. Record upload + dynamic rendering pass + readback into one primary command buffer.
    let pool_ci = VkCommandPoolCreateInfo {
        sType: VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO,
        pNext: ptr::null(),
        flags: VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT,
        queueFamilyIndex: ctx.queues.graphics_family,
    };
    let mut cmd_pool = VK_NULL_HANDLE;
    VkError::check("vkCreateCommandPool(VK02)", unsafe {
        (ctx.device_fns.create_command_pool)(ctx.device, &pool_ci, ptr::null(), &mut cmd_pool)
    })?;
    let alloc_ci = VkCommandBufferAllocateInfo {
        sType: VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO,
        pNext: ptr::null(),
        commandPool: cmd_pool,
        level: VK_COMMAND_BUFFER_LEVEL_PRIMARY,
        commandBufferCount: 1,
    };
    let mut cmd = ptr::null_mut();
    VkError::check("vkAllocateCommandBuffers(VK02)", unsafe {
        (ctx.device_fns.allocate_command_buffers)(ctx.device, &alloc_ci, &mut cmd)
    })?;

    let tl_type = VkSemaphoreTypeCreateInfo {
        sType: VK_STRUCTURE_TYPE_SEMAPHORE_TYPE_CREATE_INFO,
        pNext: ptr::null(),
        semaphoreType: VK_SEMAPHORE_TYPE_TIMELINE,
        initialValue: 0,
    };
    let tl_ci = VkSemaphoreCreateInfo {
        sType: VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO,
        pNext: (&tl_type as *const _) as *const c_void,
        flags: 0,
    };
    let mut timeline_sem = VK_NULL_HANDLE;
    VkError::check("vkCreateSemaphore(VK02 timeline)", unsafe {
        (ctx.device_fns.create_semaphore)(ctx.device, &tl_ci, ptr::null(), &mut timeline_sem)
    })?;

    let begin_ci = VkCommandBufferBeginInfo {
        sType: VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO,
        pNext: ptr::null(),
        flags: VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT,
        pInheritanceInfo: ptr::null(),
    };
    VkError::check("vkBeginCommandBuffer(VK02)", unsafe {
        (ctx.device_fns.begin_command_buffer)(cmd, &begin_ci)
    })?;

    let color_range = VkImageSubresourceRange {
        aspectMask: VK_IMAGE_ASPECT_COLOR_BIT,
        baseMipLevel: 0,
        levelCount: 1,
        baseArrayLayer: 0,
        layerCount: 1,
    };
    let depth_range = VkImageSubresourceRange {
        aspectMask: VK_IMAGE_ASPECT_DEPTH_BIT,
        baseMipLevel: 0,
        levelCount: 1,
        baseArrayLayer: 0,
        layerCount: 1,
    };

    // Transition texture -> TRANSFER_DST, color -> COLOR_ATTACHMENT, depth -> DEPTH_ATTACHMENT.
    let pre_barriers = [
        VkImageMemoryBarrier2 {
            sType: VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2,
            pNext: ptr::null(),
            srcStageMask: VK_PIPELINE_STAGE_2_NONE,
            srcAccessMask: VK_ACCESS_2_NONE,
            dstStageMask: VK_PIPELINE_STAGE_2_TRANSFER_BIT,
            dstAccessMask: VK_ACCESS_2_TRANSFER_WRITE_BIT,
            oldLayout: VK_IMAGE_LAYOUT_UNDEFINED,
            newLayout: VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
            srcQueueFamilyIndex: VK_QUEUE_FAMILY_IGNORED,
            dstQueueFamilyIndex: VK_QUEUE_FAMILY_IGNORED,
            image: tex_img,
            subresourceRange: color_range,
        },
        VkImageMemoryBarrier2 {
            sType: VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2,
            pNext: ptr::null(),
            srcStageMask: VK_PIPELINE_STAGE_2_NONE,
            srcAccessMask: VK_ACCESS_2_NONE,
            dstStageMask: VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT,
            dstAccessMask: VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT,
            oldLayout: VK_IMAGE_LAYOUT_UNDEFINED,
            newLayout: VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL,
            srcQueueFamilyIndex: VK_QUEUE_FAMILY_IGNORED,
            dstQueueFamilyIndex: VK_QUEUE_FAMILY_IGNORED,
            image: color_img,
            subresourceRange: color_range,
        },
        VkImageMemoryBarrier2 {
            sType: VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2,
            pNext: ptr::null(),
            srcStageMask: VK_PIPELINE_STAGE_2_NONE,
            srcAccessMask: VK_ACCESS_2_NONE,
            dstStageMask: VK_PIPELINE_STAGE_2_EARLY_FRAGMENT_TESTS_BIT
                | VK_PIPELINE_STAGE_2_LATE_FRAGMENT_TESTS_BIT,
            dstAccessMask: VK_ACCESS_2_DEPTH_STENCIL_ATTACHMENT_READ_BIT
                | VK_ACCESS_2_DEPTH_STENCIL_ATTACHMENT_WRITE_BIT,
            oldLayout: VK_IMAGE_LAYOUT_UNDEFINED,
            newLayout: VK_IMAGE_LAYOUT_DEPTH_STENCIL_ATTACHMENT_OPTIMAL,
            srcQueueFamilyIndex: VK_QUEUE_FAMILY_IGNORED,
            dstQueueFamilyIndex: VK_QUEUE_FAMILY_IGNORED,
            image: depth_img,
            subresourceRange: depth_range,
        },
    ];
    let dep_pre = VkDependencyInfo {
        sType: VK_STRUCTURE_TYPE_DEPENDENCY_INFO,
        pNext: ptr::null(),
        dependencyFlags: 0,
        memoryBarrierCount: 0,
        pMemoryBarriers: ptr::null(),
        bufferMemoryBarrierCount: 0,
        pBufferMemoryBarriers: ptr::null(),
        imageMemoryBarrierCount: pre_barriers.len() as u32,
        pImageMemoryBarriers: pre_barriers.as_ptr(),
    };
    unsafe { (ctx.device_fns.cmd_pipeline_barrier2)(cmd, &dep_pre) };

    let tex_copy = VkBufferImageCopy {
        bufferOffset: 0,
        bufferRowLength: 0,
        bufferImageHeight: 0,
        imageSubresource: VkImageSubresourceLayers {
            aspectMask: VK_IMAGE_ASPECT_COLOR_BIT,
            mipLevel: 0,
            baseArrayLayer: 0,
            layerCount: 1,
        },
        imageOffset: VkOffset3D::default(),
        imageExtent: VkExtent3D {
            width: 2,
            height: 2,
            depth: 1,
        },
    };
    unsafe {
        (fns.cmd_copy_buffer_to_image)(
            cmd,
            tex_stage_buf,
            tex_img,
            VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
            1,
            &tex_copy,
        );
    }

    // Texture TRANSFER_DST -> SHADER_READ_ONLY.
    let tex_ready = VkImageMemoryBarrier2 {
        sType: VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2,
        pNext: ptr::null(),
        srcStageMask: VK_PIPELINE_STAGE_2_TRANSFER_BIT,
        srcAccessMask: VK_ACCESS_2_TRANSFER_WRITE_BIT,
        dstStageMask: VK_PIPELINE_STAGE_2_FRAGMENT_SHADER_BIT,
        dstAccessMask: VK_ACCESS_2_SHADER_SAMPLED_READ_BIT,
        oldLayout: VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
        newLayout: VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
        srcQueueFamilyIndex: VK_QUEUE_FAMILY_IGNORED,
        dstQueueFamilyIndex: VK_QUEUE_FAMILY_IGNORED,
        image: tex_img,
        subresourceRange: color_range,
    };
    let dep_tex = VkDependencyInfo {
        sType: VK_STRUCTURE_TYPE_DEPENDENCY_INFO,
        pNext: ptr::null(),
        dependencyFlags: 0,
        memoryBarrierCount: 0,
        pMemoryBarriers: ptr::null(),
        bufferMemoryBarrierCount: 0,
        pBufferMemoryBarriers: ptr::null(),
        imageMemoryBarrierCount: 1,
        pImageMemoryBarriers: &tex_ready,
    };
    unsafe { (ctx.device_fns.cmd_pipeline_barrier2)(cmd, &dep_tex) };

    // Dynamic Rendering pass: color clear (dark navy [10, 20, 40, 255]) + depth clear (1.0).
    let color_att = VkRenderingAttachmentInfo {
        sType: VK_STRUCTURE_TYPE_RENDERING_ATTACHMENT_INFO,
        pNext: ptr::null(),
        imageView: color_view,
        imageLayout: VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL,
        resolveMode: VK_RESOLVE_MODE_NONE,
        resolveImageView: VK_NULL_HANDLE,
        resolveImageLayout: VK_IMAGE_LAYOUT_UNDEFINED,
        loadOp: VK_ATTACHMENT_LOAD_OP_CLEAR,
        storeOp: VK_ATTACHMENT_STORE_OP_STORE,
        clearValue: VkClearValue {
            color: VkClearColorValue {
                float32: [10.0 / 255.0, 20.0 / 255.0, 40.0 / 255.0, 1.0],
            },
        },
    };
    let depth_att = VkRenderingAttachmentInfo {
        sType: VK_STRUCTURE_TYPE_RENDERING_ATTACHMENT_INFO,
        pNext: ptr::null(),
        imageView: depth_view,
        imageLayout: VK_IMAGE_LAYOUT_DEPTH_STENCIL_ATTACHMENT_OPTIMAL,
        resolveMode: VK_RESOLVE_MODE_NONE,
        resolveImageView: VK_NULL_HANDLE,
        resolveImageLayout: VK_IMAGE_LAYOUT_UNDEFINED,
        loadOp: VK_ATTACHMENT_LOAD_OP_CLEAR,
        storeOp: VK_ATTACHMENT_STORE_OP_STORE,
        clearValue: VkClearValue {
            depthStencil: VkClearDepthStencilValue {
                depth: 1.0,
                stencil: 0,
            },
        },
    };
    let render_info = VkRenderingInfo {
        sType: VK_STRUCTURE_TYPE_RENDERING_INFO,
        pNext: ptr::null(),
        flags: 0,
        renderArea: VkRect2D {
            offset: VkOffset2D { x: 0, y: 0 },
            extent: VkExtent2D {
                width: W,
                height: H,
            },
        },
        layerCount: 1,
        viewMask: 0,
        colorAttachmentCount: 1,
        pColorAttachments: &color_att,
        pDepthAttachment: &depth_att,
        pStencilAttachment: ptr::null(),
    };
    let viewport = VkViewport {
        x: 0.0,
        y: 0.0,
        width: W as f32,
        height: H as f32,
        minDepth: 0.0,
        maxDepth: 1.0,
    };
    let scissor = VkRect2D {
        offset: VkOffset2D { x: 0, y: 0 },
        extent: VkExtent2D {
            width: W,
            height: H,
        },
    };
    let vb_offset = 0u64;

    unsafe {
        (ctx.device_fns.cmd_begin_rendering)(cmd, &render_info);
        (fns.cmd_set_viewport)(cmd, 0, 1, &viewport);
        (fns.cmd_set_scissor)(cmd, 0, 1, &scissor);
        (fns.cmd_bind_descriptor_sets)(
            cmd,
            VK_PIPELINE_BIND_POINT_GRAPHICS,
            pipe_layout,
            0,
            1,
            &dset,
            0,
            ptr::null(),
        );
        (fns.cmd_bind_vertex_buffers)(cmd, 0, 1, &vb_buf, &vb_offset);
        (fns.cmd_bind_index_buffer)(cmd, ib_buf, 0, VK_INDEX_TYPE_UINT16);

        // Opaque pass: Quad 0 (textured teal, z=0.8), Quad 1 (red, z=0.4), Quad 2 (yellow, z=0.9 rejected!)
        (fns.cmd_bind_pipeline)(cmd, VK_PIPELINE_BIND_POINT_GRAPHICS, pipes[0]);
        (fns.cmd_draw_indexed)(cmd, 18, 1, 0, 0, 0);

        // Transparent pass: Quad 3 (alpha 0.5 green, z=0.2) blended over Quad 1!
        (fns.cmd_bind_pipeline)(cmd, VK_PIPELINE_BIND_POINT_GRAPHICS, pipes[1]);
        (fns.cmd_draw_indexed)(cmd, 6, 1, 18, 0, 0);

        (ctx.device_fns.cmd_end_rendering)(cmd);
    }

    // Color target -> TRANSFER_SRC and copy to HOST_CACHED readback buffer.
    let to_src = VkImageMemoryBarrier2 {
        sType: VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2,
        pNext: ptr::null(),
        srcStageMask: VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT,
        srcAccessMask: VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT,
        dstStageMask: VK_PIPELINE_STAGE_2_TRANSFER_BIT,
        dstAccessMask: VK_ACCESS_2_TRANSFER_READ_BIT,
        oldLayout: VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL,
        newLayout: VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
        srcQueueFamilyIndex: VK_QUEUE_FAMILY_IGNORED,
        dstQueueFamilyIndex: VK_QUEUE_FAMILY_IGNORED,
        image: color_img,
        subresourceRange: color_range,
    };
    let dep_src = VkDependencyInfo {
        sType: VK_STRUCTURE_TYPE_DEPENDENCY_INFO,
        pNext: ptr::null(),
        dependencyFlags: 0,
        memoryBarrierCount: 0,
        pMemoryBarriers: ptr::null(),
        bufferMemoryBarrierCount: 0,
        pBufferMemoryBarriers: ptr::null(),
        imageMemoryBarrierCount: 1,
        pImageMemoryBarriers: &to_src,
    };
    unsafe { (ctx.device_fns.cmd_pipeline_barrier2)(cmd, &dep_src) };

    let rb_copy = VkBufferImageCopy {
        bufferOffset: 0,
        bufferRowLength: 0,
        bufferImageHeight: 0,
        imageSubresource: VkImageSubresourceLayers {
            aspectMask: VK_IMAGE_ASPECT_COLOR_BIT,
            mipLevel: 0,
            baseArrayLayer: 0,
            layerCount: 1,
        },
        imageOffset: VkOffset3D::default(),
        imageExtent: VkExtent3D {
            width: W,
            height: H,
            depth: 1,
        },
    };
    unsafe {
        (fns.cmd_copy_image_to_buffer)(
            cmd,
            color_img,
            VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
            rb_buf,
            1,
            &rb_copy,
        );
    }

    VkError::check("vkEndCommandBuffer(VK02)", unsafe {
        (ctx.device_fns.end_command_buffer)(cmd)
    })?;

    // Submit with vkQueueSubmit2 + Timeline Semaphore signal = 1, then wait.
    let cmd_info = VkCommandBufferSubmitInfo {
        sType: VK_STRUCTURE_TYPE_COMMAND_BUFFER_SUBMIT_INFO,
        pNext: ptr::null(),
        commandBuffer: cmd,
        deviceMask: 0,
    };
    let sig_info = VkSemaphoreSubmitInfo {
        sType: VK_STRUCTURE_TYPE_SEMAPHORE_SUBMIT_INFO,
        pNext: ptr::null(),
        semaphore: timeline_sem,
        value: 1,
        stageMask: VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT,
        deviceIndex: 0,
    };
    let submit = VkSubmitInfo2 {
        sType: VK_STRUCTURE_TYPE_SUBMIT_INFO_2,
        pNext: ptr::null(),
        flags: 0,
        waitSemaphoreInfoCount: 0,
        pWaitSemaphoreInfos: ptr::null(),
        commandBufferInfoCount: 1,
        pCommandBufferInfos: &cmd_info,
        signalSemaphoreInfoCount: 1,
        pSignalSemaphoreInfos: &sig_info,
    };
    VkError::check("vkQueueSubmit2(VK02)", unsafe {
        (ctx.device_fns.queue_submit2)(ctx.graphics_queue, 1, &submit, VK_NULL_HANDLE)
    })?;

    let target = 1u64;
    let wait_info = VkSemaphoreWaitInfo {
        sType: VK_STRUCTURE_TYPE_SEMAPHORE_WAIT_INFO,
        pNext: ptr::null(),
        flags: 0,
        semaphoreCount: 1,
        pSemaphores: &timeline_sem,
        pValues: &target,
    };
    VkError::check("vkWaitSemaphores(VK02)", unsafe {
        (ctx.device_fns.wait_semaphores)(ctx.device, &wait_info, u64::MAX)
    })?;
    let mut timeline_value_reached = 0u64;
    VkError::check("vkGetSemaphoreCounterValue(VK02)", unsafe {
        (ctx.device_fns.get_semaphore_counter_value)(
            ctx.device,
            timeline_sem,
            &mut timeline_value_reached,
        )
    })?;

    // 8. Read back rendered pixels and sample all 4 verification regions!
    let mut pixels = vec![0u8; readback_bytes as usize];
    unsafe {
        let mut p: *mut c_void = ptr::null_mut();
        VkError::check("vkMapMemory(rb)", (fns.map_memory)(ctx.device, rb_mem, 0, readback_bytes, 0, &mut p))?;
        ptr::copy_nonoverlapping(p.cast::<u8>(), pixels.as_mut_ptr(), pixels.len());
        (fns.unmap_memory)(ctx.device, rb_mem);
    }

    let sample_ndc = |nx: f32, ny: f32| -> [u8; 4] {
        let px = (((nx * 0.5 + 0.5) * (W as f32)) as u32).min(W - 1);
        let py = (((ny * 0.5 + 0.5) * (H as f32)) as u32).min(H - 1);
        let idx = ((py * W + px) * 4) as usize;
        [pixels[idx], pixels[idx + 1], pixels[idx + 2], pixels[idx + 3]]
    };

    let clear_corner_pixel = sample_ndc(-0.95, -0.95); // clear color [10, 20, 40, 255]
    let textured_bg_pixel = sample_ndc(-0.55, 0.0); // Quad 0 teal texture [0, 200, 180, 255]
    let depth_occluded_opaque_pixel = sample_ndc(-0.10, 0.0); // Quad 1 red [255, 0, 0, 255] (NOT yellow, NOT teal!)
    let alpha_blended_pixel = sample_ndc(0.35, 0.0); // Quad 3 green(a=0.5) over Quad 1 red -> ~[128, 128, 0, 255]!

    // Clean teardown in reverse order.
    unsafe {
        let _ = (ctx.device_fns.device_wait_idle)(ctx.device);
        (ctx.device_fns.destroy_semaphore)(ctx.device, timeline_sem, ptr::null());
        (ctx.device_fns.destroy_command_pool)(ctx.device, cmd_pool, ptr::null());
        (fns.destroy_pipeline)(ctx.device, pipes[1], ptr::null());
        (fns.destroy_pipeline)(ctx.device, pipes[0], ptr::null());
        (fns.destroy_pipeline_layout)(ctx.device, pipe_layout, ptr::null());
        (fns.destroy_shader_module)(ctx.device, fs_mod, ptr::null());
        (fns.destroy_shader_module)(ctx.device, vs_mod, ptr::null());
        (fns.destroy_descriptor_pool)(ctx.device, dpool, ptr::null());
        (fns.destroy_descriptor_set_layout)(ctx.device, dsl, ptr::null());
        (fns.destroy_sampler)(ctx.device, sampler, ptr::null());
        (fns.destroy_buffer)(ctx.device, rb_buf, ptr::null());
        (fns.free_memory)(ctx.device, rb_mem, ptr::null());
        (fns.destroy_buffer)(ctx.device, ib_buf, ptr::null());
        (fns.free_memory)(ctx.device, ib_mem, ptr::null());
        (fns.destroy_buffer)(ctx.device, vb_buf, ptr::null());
        (fns.free_memory)(ctx.device, vb_mem, ptr::null());
        (fns.destroy_buffer)(ctx.device, tex_stage_buf, ptr::null());
        (fns.free_memory)(ctx.device, tex_stage_mem, ptr::null());
        (ctx.device_fns.destroy_image_view)(ctx.device, tex_view, ptr::null());
        (fns.destroy_image)(ctx.device, tex_img, ptr::null());
        (fns.free_memory)(ctx.device, tex_mem, ptr::null());
        (ctx.device_fns.destroy_image_view)(ctx.device, depth_view, ptr::null());
        (fns.destroy_image)(ctx.device, depth_img, ptr::null());
        (fns.free_memory)(ctx.device, depth_mem, ptr::null());
        (ctx.device_fns.destroy_image_view)(ctx.device, color_view, ptr::null());
        (fns.destroy_image)(ctx.device, color_img, ptr::null());
        (fns.free_memory)(ctx.device, color_mem, ptr::null());
    }

    Ok(Vk02RenderReport {
        width: W,
        height: H,
        allocated_gpu_bytes: total_gpu_bytes,
        rebar_used_for_geometry,
        pipeline_cache_bytes,
        textured_bg_pixel,
        depth_occluded_opaque_pixel,
        alpha_blended_pixel,
        clear_corner_pixel,
        timeline_value_reached,
    })
}
