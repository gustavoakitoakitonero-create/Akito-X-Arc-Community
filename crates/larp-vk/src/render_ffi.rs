// SPDX-License-Identifier: GPL-3.0-or-later
//! VK02 Vulkan C ABI extensions: buffers, images, device memory, samplers,
//! descriptors, shaders, graphics pipelines, and dynamic rendering depth/blend.

#![allow(non_camel_case_types, non_snake_case, dead_code)]

use std::ffi::{c_char, c_void};
use std::ptr;

use crate::VkError;
use crate::ffi::*;

pub type VkShaderModule = u64;
pub type VkPipelineLayout = u64;
pub type VkPipeline = u64;
pub type VkDescriptorSetLayout = u64;
pub type VkDescriptorPool = u64;
pub type VkDescriptorSet = u64;
pub type VkSampler = u64;

pub const VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO: VkStructureType = 5;
pub const VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO: VkStructureType = 12;
pub const VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO: VkStructureType = 14;
pub const VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO: VkStructureType = 16;
pub const VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO: VkStructureType = 18;
pub const VK_STRUCTURE_TYPE_PIPELINE_VERTEX_INPUT_STATE_CREATE_INFO: VkStructureType = 19;
pub const VK_STRUCTURE_TYPE_PIPELINE_INPUT_ASSEMBLY_STATE_CREATE_INFO: VkStructureType = 20;
pub const VK_STRUCTURE_TYPE_PIPELINE_VIEWPORT_STATE_CREATE_INFO: VkStructureType = 22;
pub const VK_STRUCTURE_TYPE_PIPELINE_RASTERIZATION_STATE_CREATE_INFO: VkStructureType = 23;
pub const VK_STRUCTURE_TYPE_PIPELINE_MULTISAMPLE_STATE_CREATE_INFO: VkStructureType = 24;
pub const VK_STRUCTURE_TYPE_PIPELINE_DEPTH_STENCIL_STATE_CREATE_INFO: VkStructureType = 25;
pub const VK_STRUCTURE_TYPE_PIPELINE_COLOR_BLEND_STATE_CREATE_INFO: VkStructureType = 26;
pub const VK_STRUCTURE_TYPE_PIPELINE_DYNAMIC_STATE_CREATE_INFO: VkStructureType = 27;
pub const VK_STRUCTURE_TYPE_GRAPHICS_PIPELINE_CREATE_INFO: VkStructureType = 28;
pub const VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO: VkStructureType = 30;
pub const VK_STRUCTURE_TYPE_SAMPLER_CREATE_INFO: VkStructureType = 31;
pub const VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO: VkStructureType = 32;
pub const VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO: VkStructureType = 33;
pub const VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO: VkStructureType = 34;
pub const VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET: VkStructureType = 35;
pub const VK_STRUCTURE_TYPE_PIPELINE_RENDERING_CREATE_INFO: VkStructureType = 1000044002;

// Additional formats, layouts, aspects, usages, stages
pub const VK_FORMAT_R32G32_SFLOAT: VkFormat = 103;
pub const VK_FORMAT_R32G32B32_SFLOAT: VkFormat = 106;
pub const VK_FORMAT_R32G32B32A32_SFLOAT: VkFormat = 109;
pub const VK_FORMAT_D32_SFLOAT: VkFormat = 126;

pub const VK_IMAGE_TYPE_2D: u32 = 1;
pub const VK_IMAGE_TILING_OPTIMAL: u32 = 0;
pub const VK_SAMPLE_COUNT_1_BIT: u32 = 1;
pub const VK_IMAGE_ASPECT_DEPTH_BIT: VkImageAspectFlags = 0x0000_0002;

pub const VK_IMAGE_USAGE_TRANSFER_SRC_BIT: VkImageUsageFlags = 0x0000_0001;
pub const VK_IMAGE_USAGE_SAMPLED_BIT: VkImageUsageFlags = 0x0000_0004;
pub const VK_IMAGE_USAGE_DEPTH_STENCIL_ATTACHMENT_BIT: VkImageUsageFlags = 0x0000_0020;

pub const VK_IMAGE_LAYOUT_DEPTH_STENCIL_ATTACHMENT_OPTIMAL: VkImageLayout = 3;
pub const VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL: VkImageLayout = 5;
pub const VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL: VkImageLayout = 6;
pub const VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL: VkImageLayout = 7;

pub const VK_BUFFER_USAGE_TRANSFER_SRC_BIT: VkFlags = 0x0000_0001;
pub const VK_BUFFER_USAGE_TRANSFER_DST_BIT: VkFlags = 0x0000_0002;
pub const VK_BUFFER_USAGE_INDEX_BUFFER_BIT: VkFlags = 0x0000_0040;
pub const VK_BUFFER_USAGE_VERTEX_BUFFER_BIT: VkFlags = 0x0000_0080;

pub const VK_SHADER_STAGE_VERTEX_BIT: VkShaderStageFlags = 0x0000_0001;
pub const VK_SHADER_STAGE_FRAGMENT_BIT: VkShaderStageFlags = 0x0000_0010;

pub const VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER: u32 = 1;
pub const VK_VERTEX_INPUT_RATE_VERTEX: u32 = 0;
pub const VK_PRIMITIVE_TOPOLOGY_TRIANGLE_LIST: u32 = 3;
pub const VK_POLYGON_MODE_FILL: u32 = 0;
pub const VK_CULL_MODE_NONE: u32 = 0;
pub const VK_FRONT_FACE_COUNTER_CLOCKWISE: u32 = 0;
pub const VK_COMPARE_OP_LESS: u32 = 1;
pub const VK_BLEND_FACTOR_SRC_ALPHA: u32 = 6;
pub const VK_BLEND_FACTOR_ONE_MINUS_SRC_ALPHA: u32 = 7;
pub const VK_BLEND_FACTOR_ONE: u32 = 1;
pub const VK_BLEND_FACTOR_ZERO: u32 = 0;
pub const VK_BLEND_OP_ADD: u32 = 0;
pub const VK_COLOR_COMPONENT_RGBA: VkFlags = 0xF;
pub const VK_DYNAMIC_STATE_VIEWPORT: u32 = 0;
pub const VK_DYNAMIC_STATE_SCISSOR: u32 = 1;
pub const VK_PIPELINE_BIND_POINT_GRAPHICS: u32 = 0;
pub const VK_INDEX_TYPE_UINT16: u32 = 0;
pub const VK_FILTER_NEAREST: u32 = 0;
pub const VK_SAMPLER_MIPMAP_MODE_NEAREST: u32 = 0;
pub const VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE: u32 = 2;

pub const VK_PIPELINE_STAGE_2_EARLY_FRAGMENT_TESTS_BIT: VkPipelineStageFlags2 = 0x0000_0100;
pub const VK_PIPELINE_STAGE_2_LATE_FRAGMENT_TESTS_BIT: VkPipelineStageFlags2 = 0x0000_0200;
pub const VK_PIPELINE_STAGE_2_FRAGMENT_SHADER_BIT: VkPipelineStageFlags2 = 0x0000_0080;
pub const VK_PIPELINE_STAGE_2_TRANSFER_BIT: VkPipelineStageFlags2 = 0x0000_1000;
pub const VK_PIPELINE_STAGE_2_HOST_BIT: VkPipelineStageFlags2 = 0x0000_4000;

pub const VK_ACCESS_2_SHADER_SAMPLED_READ_BIT: VkAccessFlags2 = 0x0000_0001_0000_0000;
pub const VK_ACCESS_2_DEPTH_STENCIL_ATTACHMENT_READ_BIT: VkAccessFlags2 = 0x0000_0200;
pub const VK_ACCESS_2_DEPTH_STENCIL_ATTACHMENT_WRITE_BIT: VkAccessFlags2 = 0x0000_0400;
pub const VK_ACCESS_2_TRANSFER_READ_BIT: VkAccessFlags2 = 0x0000_0800;
pub const VK_ACCESS_2_TRANSFER_WRITE_BIT: VkAccessFlags2 = 0x0000_1000;
pub const VK_ACCESS_2_HOST_READ_BIT: VkAccessFlags2 = 0x0000_2000;

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct VkMemoryRequirements {
    pub size: VkDeviceSize,
    pub alignment: VkDeviceSize,
    pub memoryTypeBits: u32,
}

#[repr(C)]
pub struct VkMemoryAllocateInfo {
    pub sType: VkStructureType,
    pub pNext: *const c_void,
    pub allocationSize: VkDeviceSize,
    pub memoryTypeIndex: u32,
}

#[repr(C)]
pub struct VkBufferCreateInfo {
    pub sType: VkStructureType,
    pub pNext: *const c_void,
    pub flags: VkFlags,
    pub size: VkDeviceSize,
    pub usage: VkFlags,
    pub sharingMode: VkSharingMode,
    pub queueFamilyIndexCount: u32,
    pub pQueueFamilyIndices: *const u32,
}

#[repr(C)]
pub struct VkImageCreateInfo {
    pub sType: VkStructureType,
    pub pNext: *const c_void,
    pub flags: VkFlags,
    pub imageType: u32,
    pub format: VkFormat,
    pub extent: VkExtent3D,
    pub mipLevels: u32,
    pub arrayLayers: u32,
    pub samples: VkSampleCountFlags,
    pub tiling: VkImageTiling,
    pub usage: VkImageUsageFlags,
    pub sharingMode: VkSharingMode,
    pub queueFamilyIndexCount: u32,
    pub pQueueFamilyIndices: *const u32,
    pub initialLayout: VkImageLayout,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct VkImageSubresourceLayers {
    pub aspectMask: VkImageAspectFlags,
    pub mipLevel: u32,
    pub baseArrayLayer: u32,
    pub layerCount: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct VkOffset3D {
    pub x: i32,
    pub y: i32,
    pub z: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct VkBufferImageCopy {
    pub bufferOffset: VkDeviceSize,
    pub bufferRowLength: u32,
    pub bufferImageHeight: u32,
    pub imageSubresource: VkImageSubresourceLayers,
    pub imageOffset: VkOffset3D,
    pub imageExtent: VkExtent3D,
}

#[repr(C)]
pub struct VkShaderModuleCreateInfo {
    pub sType: VkStructureType,
    pub pNext: *const c_void,
    pub flags: VkFlags,
    pub codeSize: usize,
    pub pCode: *const u32,
}

#[repr(C)]
pub struct VkSamplerCreateInfo {
    pub sType: VkStructureType,
    pub pNext: *const c_void,
    pub flags: VkFlags,
    pub magFilter: u32,
    pub minFilter: u32,
    pub mipmapMode: u32,
    pub addressModeU: u32,
    pub addressModeV: u32,
    pub addressModeW: u32,
    pub mipLodBias: f32,
    pub anisotropyEnable: VkBool32,
    pub maxAnisotropy: f32,
    pub compareEnable: VkBool32,
    pub compareOp: u32,
    pub minLod: f32,
    pub maxLod: f32,
    pub borderColor: u32,
    pub unnormalizedCoordinates: VkBool32,
}

#[repr(C)]
pub struct VkDescriptorSetLayoutBinding {
    pub binding: u32,
    pub descriptorType: u32,
    pub descriptorCount: u32,
    pub stageFlags: VkShaderStageFlags,
    pub pImmutableSamplers: *const VkSampler,
}

#[repr(C)]
pub struct VkDescriptorSetLayoutCreateInfo {
    pub sType: VkStructureType,
    pub pNext: *const c_void,
    pub flags: VkFlags,
    pub bindingCount: u32,
    pub pBindings: *const VkDescriptorSetLayoutBinding,
}

#[repr(C)]
pub struct VkDescriptorPoolSize {
    pub r#type: u32,
    pub descriptorCount: u32,
}

#[repr(C)]
pub struct VkDescriptorPoolCreateInfo {
    pub sType: VkStructureType,
    pub pNext: *const c_void,
    pub flags: VkFlags,
    pub maxSets: u32,
    pub poolSizeCount: u32,
    pub pPoolSizes: *const VkDescriptorPoolSize,
}

#[repr(C)]
pub struct VkDescriptorSetAllocateInfo {
    pub sType: VkStructureType,
    pub pNext: *const c_void,
    pub descriptorPool: VkDescriptorPool,
    pub descriptorSetCount: u32,
    pub pSetLayouts: *const VkDescriptorSetLayout,
}

#[repr(C)]
pub struct VkDescriptorImageInfo {
    pub sampler: VkSampler,
    pub imageView: VkImageView,
    pub imageLayout: VkImageLayout,
}

#[repr(C)]
pub struct VkWriteDescriptorSet {
    pub sType: VkStructureType,
    pub pNext: *const c_void,
    pub dstSet: VkDescriptorSet,
    pub dstBinding: u32,
    pub dstArrayElement: u32,
    pub descriptorCount: u32,
    pub descriptorType: u32,
    pub pImageInfo: *const VkDescriptorImageInfo,
    pub pBufferInfo: *const c_void,
    pub pTexelBufferView: *const c_void,
}

#[repr(C)]
pub struct VkPipelineLayoutCreateInfo {
    pub sType: VkStructureType,
    pub pNext: *const c_void,
    pub flags: VkFlags,
    pub setLayoutCount: u32,
    pub pSetLayouts: *const VkDescriptorSetLayout,
    pub pushConstantRangeCount: u32,
    pub pPushConstantRanges: *const c_void,
}

#[repr(C)]
pub struct VkPipelineShaderStageCreateInfo {
    pub sType: VkStructureType,
    pub pNext: *const c_void,
    pub flags: VkFlags,
    pub stage: VkShaderStageFlags,
    pub module: VkShaderModule,
    pub pName: *const c_char,
    pub pSpecializationInfo: *const c_void,
}

#[repr(C)]
pub struct VkVertexInputBindingDescription {
    pub binding: u32,
    pub stride: u32,
    pub inputRate: u32,
}

#[repr(C)]
pub struct VkVertexInputAttributeDescription {
    pub location: u32,
    pub binding: u32,
    pub format: VkFormat,
    pub offset: u32,
}

#[repr(C)]
pub struct VkPipelineVertexInputStateCreateInfo {
    pub sType: VkStructureType,
    pub pNext: *const c_void,
    pub flags: VkFlags,
    pub vertexBindingDescriptionCount: u32,
    pub pVertexBindingDescriptions: *const VkVertexInputBindingDescription,
    pub vertexAttributeDescriptionCount: u32,
    pub pVertexAttributeDescriptions: *const VkVertexInputAttributeDescription,
}

#[repr(C)]
pub struct VkPipelineInputAssemblyStateCreateInfo {
    pub sType: VkStructureType,
    pub pNext: *const c_void,
    pub flags: VkFlags,
    pub topology: u32,
    pub primitiveRestartEnable: VkBool32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct VkViewport {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub minDepth: f32,
    pub maxDepth: f32,
}

#[repr(C)]
pub struct VkPipelineViewportStateCreateInfo {
    pub sType: VkStructureType,
    pub pNext: *const c_void,
    pub flags: VkFlags,
    pub viewportCount: u32,
    pub pViewports: *const VkViewport,
    pub scissorCount: u32,
    pub pScissors: *const VkRect2D,
}

#[repr(C)]
pub struct VkPipelineRasterizationStateCreateInfo {
    pub sType: VkStructureType,
    pub pNext: *const c_void,
    pub flags: VkFlags,
    pub depthClampEnable: VkBool32,
    pub rasterizerDiscardEnable: VkBool32,
    pub polygonMode: u32,
    pub cullMode: VkFlags,
    pub frontFace: u32,
    pub depthBiasEnable: VkBool32,
    pub depthBiasConstantFactor: f32,
    pub depthBiasClamp: f32,
    pub depthBiasSlopeFactor: f32,
    pub lineWidth: f32,
}

#[repr(C)]
pub struct VkPipelineMultisampleStateCreateInfo {
    pub sType: VkStructureType,
    pub pNext: *const c_void,
    pub flags: VkFlags,
    pub rasterizationSamples: VkSampleCountFlags,
    pub sampleShadingEnable: VkBool32,
    pub minSampleShading: f32,
    pub pSampleMask: *const u32,
    pub alphaToCoverageEnable: VkBool32,
    pub alphaToOneEnable: VkBool32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct VkStencilOpState {
    pub failOp: u32,
    pub passOp: u32,
    pub depthFailOp: u32,
    pub compareOp: u32,
    pub compareMask: u32,
    pub writeMask: u32,
    pub reference: u32,
}

#[repr(C)]
pub struct VkPipelineDepthStencilStateCreateInfo {
    pub sType: VkStructureType,
    pub pNext: *const c_void,
    pub flags: VkFlags,
    pub depthTestEnable: VkBool32,
    pub depthWriteEnable: VkBool32,
    pub depthCompareOp: u32,
    pub depthBoundsTestEnable: VkBool32,
    pub stencilTestEnable: VkBool32,
    pub front: VkStencilOpState,
    pub back: VkStencilOpState,
    pub minDepthBounds: f32,
    pub maxDepthBounds: f32,
}

#[repr(C)]
pub struct VkPipelineColorBlendAttachmentState {
    pub blendEnable: VkBool32,
    pub srcColorBlendFactor: u32,
    pub dstColorBlendFactor: u32,
    pub colorBlendOp: u32,
    pub srcAlphaBlendFactor: u32,
    pub dstAlphaBlendFactor: u32,
    pub alphaBlendOp: u32,
    pub colorWriteMask: VkFlags,
}

#[repr(C)]
pub struct VkPipelineColorBlendStateCreateInfo {
    pub sType: VkStructureType,
    pub pNext: *const c_void,
    pub flags: VkFlags,
    pub logicOpEnable: VkBool32,
    pub logicOp: u32,
    pub attachmentCount: u32,
    pub pAttachments: *const VkPipelineColorBlendAttachmentState,
    pub blendConstants: [f32; 4],
}

#[repr(C)]
pub struct VkPipelineDynamicStateCreateInfo {
    pub sType: VkStructureType,
    pub pNext: *const c_void,
    pub flags: VkFlags,
    pub dynamicStateCount: u32,
    pub pDynamicStates: *const u32,
}

#[repr(C)]
pub struct VkPipelineRenderingCreateInfo {
    pub sType: VkStructureType,
    pub pNext: *const c_void,
    pub viewMask: u32,
    pub colorAttachmentCount: u32,
    pub pColorAttachmentFormats: *const VkFormat,
    pub depthAttachmentFormat: VkFormat,
    pub stencilAttachmentFormat: VkFormat,
}

#[repr(C)]
pub struct VkGraphicsPipelineCreateInfo {
    pub sType: VkStructureType,
    pub pNext: *const c_void,
    pub flags: VkFlags,
    pub stageCount: u32,
    pub pStages: *const VkPipelineShaderStageCreateInfo,
    pub pVertexInputState: *const VkPipelineVertexInputStateCreateInfo,
    pub pInputAssemblyState: *const VkPipelineInputAssemblyStateCreateInfo,
    pub pTessellationState: *const c_void,
    pub pViewportState: *const VkPipelineViewportStateCreateInfo,
    pub pRasterizationState: *const VkPipelineRasterizationStateCreateInfo,
    pub pMultisampleState: *const VkPipelineMultisampleStateCreateInfo,
    pub pDepthStencilState: *const VkPipelineDepthStencilStateCreateInfo,
    pub pColorBlendState: *const VkPipelineColorBlendStateCreateInfo,
    pub pDynamicState: *const VkPipelineDynamicStateCreateInfo,
    pub layout: VkPipelineLayout,
    pub renderPass: u64,
    pub subpass: u32,
    pub basePipelineHandle: VkPipeline,
    pub basePipelineIndex: i32,
}

// Device function pointers loaded for VK02 rendering & resource management
pub struct RenderDeviceFns {
    pub create_buffer: unsafe extern "system" fn(
        VkDevice,
        *const VkBufferCreateInfo,
        *const c_void,
        *mut VkBuffer,
    ) -> VkResult,
    pub destroy_buffer: unsafe extern "system" fn(VkDevice, VkBuffer, *const c_void),
    pub get_buffer_memory_requirements:
        unsafe extern "system" fn(VkDevice, VkBuffer, *mut VkMemoryRequirements),
    pub bind_buffer_memory:
        unsafe extern "system" fn(VkDevice, VkBuffer, VkDeviceMemory, VkDeviceSize) -> VkResult,

    pub create_image: unsafe extern "system" fn(
        VkDevice,
        *const VkImageCreateInfo,
        *const c_void,
        *mut VkImage,
    ) -> VkResult,
    pub destroy_image: unsafe extern "system" fn(VkDevice, VkImage, *const c_void),
    pub get_image_memory_requirements:
        unsafe extern "system" fn(VkDevice, VkImage, *mut VkMemoryRequirements),
    pub bind_image_memory:
        unsafe extern "system" fn(VkDevice, VkImage, VkDeviceMemory, VkDeviceSize) -> VkResult,

    pub allocate_memory: unsafe extern "system" fn(
        VkDevice,
        *const VkMemoryAllocateInfo,
        *const c_void,
        *mut VkDeviceMemory,
    ) -> VkResult,
    pub free_memory: unsafe extern "system" fn(VkDevice, VkDeviceMemory, *const c_void),
    pub map_memory: unsafe extern "system" fn(
        VkDevice,
        VkDeviceMemory,
        VkDeviceSize,
        VkDeviceSize,
        VkFlags,
        *mut *mut c_void,
    ) -> VkResult,
    pub unmap_memory: unsafe extern "system" fn(VkDevice, VkDeviceMemory),

    pub create_shader_module: unsafe extern "system" fn(
        VkDevice,
        *const VkShaderModuleCreateInfo,
        *const c_void,
        *mut VkShaderModule,
    ) -> VkResult,
    pub destroy_shader_module:
        unsafe extern "system" fn(VkDevice, VkShaderModule, *const c_void),

    pub create_sampler: unsafe extern "system" fn(
        VkDevice,
        *const VkSamplerCreateInfo,
        *const c_void,
        *mut VkSampler,
    ) -> VkResult,
    pub destroy_sampler: unsafe extern "system" fn(VkDevice, VkSampler, *const c_void),

    pub create_descriptor_set_layout: unsafe extern "system" fn(
        VkDevice,
        *const VkDescriptorSetLayoutCreateInfo,
        *const c_void,
        *mut VkDescriptorSetLayout,
    ) -> VkResult,
    pub destroy_descriptor_set_layout:
        unsafe extern "system" fn(VkDevice, VkDescriptorSetLayout, *const c_void),
    pub create_descriptor_pool: unsafe extern "system" fn(
        VkDevice,
        *const VkDescriptorPoolCreateInfo,
        *const c_void,
        *mut VkDescriptorPool,
    ) -> VkResult,
    pub destroy_descriptor_pool:
        unsafe extern "system" fn(VkDevice, VkDescriptorPool, *const c_void),
    pub allocate_descriptor_sets: unsafe extern "system" fn(
        VkDevice,
        *const VkDescriptorSetAllocateInfo,
        *mut VkDescriptorSet,
    ) -> VkResult,
    pub update_descriptor_sets: unsafe extern "system" fn(
        VkDevice,
        u32,
        *const VkWriteDescriptorSet,
        u32,
        *const c_void,
    ),

    pub create_pipeline_layout: unsafe extern "system" fn(
        VkDevice,
        *const VkPipelineLayoutCreateInfo,
        *const c_void,
        *mut VkPipelineLayout,
    ) -> VkResult,
    pub destroy_pipeline_layout:
        unsafe extern "system" fn(VkDevice, VkPipelineLayout, *const c_void),
    pub create_graphics_pipelines: unsafe extern "system" fn(
        VkDevice,
        VkPipelineCache,
        u32,
        *const VkGraphicsPipelineCreateInfo,
        *const c_void,
        *mut VkPipeline,
    ) -> VkResult,
    pub destroy_pipeline: unsafe extern "system" fn(VkDevice, VkPipeline, *const c_void),
    pub get_pipeline_cache_data:
        unsafe extern "system" fn(VkDevice, VkPipelineCache, *mut usize, *mut c_void) -> VkResult,

    pub cmd_copy_buffer_to_image: unsafe extern "system" fn(
        VkCommandBuffer,
        VkBuffer,
        VkImage,
        VkImageLayout,
        u32,
        *const VkBufferImageCopy,
    ),
    pub cmd_copy_image_to_buffer: unsafe extern "system" fn(
        VkCommandBuffer,
        VkImage,
        VkImageLayout,
        VkBuffer,
        u32,
        *const VkBufferImageCopy,
    ),
    pub cmd_bind_pipeline: unsafe extern "system" fn(VkCommandBuffer, u32, VkPipeline),
    pub cmd_bind_descriptor_sets: unsafe extern "system" fn(
        VkCommandBuffer,
        u32,
        VkPipelineLayout,
        u32,
        u32,
        *const VkDescriptorSet,
        u32,
        *const u32,
    ),
    pub cmd_set_viewport: unsafe extern "system" fn(VkCommandBuffer, u32, u32, *const VkViewport),
    pub cmd_set_scissor: unsafe extern "system" fn(VkCommandBuffer, u32, u32, *const VkRect2D),
    pub cmd_bind_vertex_buffers: unsafe extern "system" fn(
        VkCommandBuffer,
        u32,
        u32,
        *const VkBuffer,
        *const VkDeviceSize,
    ),
    pub cmd_bind_index_buffer:
        unsafe extern "system" fn(VkCommandBuffer, VkBuffer, VkDeviceSize, u32),
    pub cmd_draw_indexed:
        unsafe extern "system" fn(VkCommandBuffer, u32, u32, u32, i32, u32),
}

impl RenderDeviceFns {
    unsafe fn req<T>(
        get_proc: PFN_vkGetDeviceProcAddr,
        device: VkDevice,
        name: &std::ffi::CStr,
    ) -> Result<T, VkError> {
        let p = unsafe { get_proc(device, name.as_ptr()) }.ok_or_else(|| {
            VkError::Loader(format!("missing Vulkan render symbol {}", name.to_string_lossy()))
        })?;
        Ok(unsafe { std::mem::transmute_copy(&p) })
    }

    pub unsafe fn load(
        get_proc: PFN_vkGetDeviceProcAddr,
        device: VkDevice,
    ) -> Result<Self, VkError> {
        unsafe {
            Ok(Self {
                create_buffer: Self::req(get_proc, device, c"vkCreateBuffer")?,
                destroy_buffer: Self::req(get_proc, device, c"vkDestroyBuffer")?,
                get_buffer_memory_requirements: Self::req(
                    get_proc,
                    device,
                    c"vkGetBufferMemoryRequirements",
                )?,
                bind_buffer_memory: Self::req(get_proc, device, c"vkBindBufferMemory")?,
                create_image: Self::req(get_proc, device, c"vkCreateImage")?,
                destroy_image: Self::req(get_proc, device, c"vkDestroyImage")?,
                get_image_memory_requirements: Self::req(
                    get_proc,
                    device,
                    c"vkGetImageMemoryRequirements",
                )?,
                bind_image_memory: Self::req(get_proc, device, c"vkBindImageMemory")?,
                allocate_memory: Self::req(get_proc, device, c"vkAllocateMemory")?,
                free_memory: Self::req(get_proc, device, c"vkFreeMemory")?,
                map_memory: Self::req(get_proc, device, c"vkMapMemory")?,
                unmap_memory: Self::req(get_proc, device, c"vkUnmapMemory")?,
                create_shader_module: Self::req(get_proc, device, c"vkCreateShaderModule")?,
                destroy_shader_module: Self::req(get_proc, device, c"vkDestroyShaderModule")?,
                create_sampler: Self::req(get_proc, device, c"vkCreateSampler")?,
                destroy_sampler: Self::req(get_proc, device, c"vkDestroySampler")?,
                create_descriptor_set_layout: Self::req(
                    get_proc,
                    device,
                    c"vkCreateDescriptorSetLayout",
                )?,
                destroy_descriptor_set_layout: Self::req(
                    get_proc,
                    device,
                    c"vkDestroyDescriptorSetLayout",
                )?,
                create_descriptor_pool: Self::req(get_proc, device, c"vkCreateDescriptorPool")?,
                destroy_descriptor_pool: Self::req(get_proc, device, c"vkDestroyDescriptorPool")?,
                allocate_descriptor_sets: Self::req(
                    get_proc,
                    device,
                    c"vkAllocateDescriptorSets",
                )?,
                update_descriptor_sets: Self::req(get_proc, device, c"vkUpdateDescriptorSets")?,
                create_pipeline_layout: Self::req(get_proc, device, c"vkCreatePipelineLayout")?,
                destroy_pipeline_layout: Self::req(get_proc, device, c"vkDestroyPipelineLayout")?,
                create_graphics_pipelines: Self::req(
                    get_proc,
                    device,
                    c"vkCreateGraphicsPipelines",
                )?,
                destroy_pipeline: Self::req(get_proc, device, c"vkDestroyPipeline")?,
                get_pipeline_cache_data: Self::req(get_proc, device, c"vkGetPipelineCacheData")?,
                cmd_copy_buffer_to_image: Self::req(
                    get_proc,
                    device,
                    c"vkCmdCopyBufferToImage",
                )?,
                cmd_copy_image_to_buffer: Self::req(
                    get_proc,
                    device,
                    c"vkCmdCopyImageToBuffer",
                )?,
                cmd_bind_pipeline: Self::req(get_proc, device, c"vkCmdBindPipeline")?,
                cmd_bind_descriptor_sets: Self::req(
                    get_proc,
                    device,
                    c"vkCmdBindDescriptorSets",
                )?,
                cmd_set_viewport: Self::req(get_proc, device, c"vkCmdSetViewport")?,
                cmd_set_scissor: Self::req(get_proc, device, c"vkCmdSetScissor")?,
                cmd_bind_vertex_buffers: Self::req(get_proc, device, c"vkCmdBindVertexBuffers")?,
                cmd_bind_index_buffer: Self::req(get_proc, device, c"vkCmdBindIndexBuffer")?,
                cmd_draw_indexed: Self::req(get_proc, device, c"vkCmdDrawIndexed")?,
            })
        }
    }
}

pub fn pick_memory_type(
    ctx: &crate::device::VkContext,
    type_bits: u32,
    usage: MemoryClass,
) -> Result<u32, VkError> {
    let preferred = match usage {
        MemoryClass::DeviceLocal => &[
            ctx.memory.device_local_type,
            ctx.memory.rebar_device_host_type,
            ctx.memory.host_upload_type,
        ][..],
        MemoryClass::RebarUpload => &[
            ctx.memory.rebar_device_host_type,
            ctx.memory.host_upload_type,
            ctx.memory.host_readback_type,
        ][..],
        MemoryClass::HostUpload => &[
            ctx.memory.host_upload_type,
            ctx.memory.rebar_device_host_type,
            ctx.memory.host_readback_type,
        ][..],
        MemoryClass::HostReadback => &[
            ctx.memory.host_readback_type,
            ctx.memory.host_upload_type,
            ctx.memory.rebar_device_host_type,
        ][..],
    };
    for idx in preferred.iter().flatten() {
        if (type_bits & (1u32 << *idx)) != 0 {
            return Ok(*idx);
        }
    }
    for bit in 0..32u32 {
        if (type_bits & (1u32 << bit)) != 0 {
            return Ok(bit);
        }
    }
    Err(VkError::Unsupported(
        "no compatible Vulkan memory type for resource".into(),
    ))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemoryClass {
    /// Pure VRAM (`DEVICE_LOCAL`), ideal for render targets, depth buffers, textures.
    DeviceLocal,
    /// Intel Arc Xe2 ReBAR (`DEVICE_LOCAL | HOST_VISIBLE | HOST_COHERENT`), zero-copy CPU->VRAM.
    RebarUpload,
    /// System RAM staging (`HOST_VISIBLE | HOST_COHERENT`).
    HostUpload,
    /// Cached system RAM readback (`HOST_VISIBLE | HOST_COHERENT | HOST_CACHED`).
    HostReadback,
}

pub fn make_buffer(
    ctx: &crate::device::VkContext,
    fns: &RenderDeviceFns,
    size: u64,
    usage: VkFlags,
    class: MemoryClass,
) -> Result<(VkBuffer, VkDeviceMemory, u64), VkError> {
    let ci = VkBufferCreateInfo {
        sType: VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO,
        pNext: ptr::null(),
        flags: 0,
        size,
        usage,
        sharingMode: VK_SHARING_MODE_EXCLUSIVE,
        queueFamilyIndexCount: 0,
        pQueueFamilyIndices: ptr::null(),
    };
    let mut buf = VK_NULL_HANDLE;
    VkError::check("vkCreateBuffer", unsafe {
        (fns.create_buffer)(ctx.device, &ci, ptr::null(), &mut buf)
    })?;
    let mut req = VkMemoryRequirements::default();
    unsafe { (fns.get_buffer_memory_requirements)(ctx.device, buf, &mut req) };
    let mem_type = pick_memory_type(ctx, req.memoryTypeBits, class)?;
    let ai = VkMemoryAllocateInfo {
        sType: VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
        pNext: ptr::null(),
        allocationSize: req.size,
        memoryTypeIndex: mem_type,
    };
    let mut mem = VK_NULL_HANDLE;
    if let Err(e) = VkError::check("vkAllocateMemory(buffer)", unsafe {
        (fns.allocate_memory)(ctx.device, &ai, ptr::null(), &mut mem)
    }) {
        unsafe { (fns.destroy_buffer)(ctx.device, buf, ptr::null()) };
        return Err(e);
    }
    if let Err(e) = VkError::check("vkBindBufferMemory", unsafe {
        (fns.bind_buffer_memory)(ctx.device, buf, mem, 0)
    }) {
        unsafe {
            (fns.free_memory)(ctx.device, mem, ptr::null());
            (fns.destroy_buffer)(ctx.device, buf, ptr::null());
        }
        return Err(e);
    }
    Ok((buf, mem, req.size))
}

#[allow(clippy::too_many_arguments)]
pub fn make_image_2d(
    ctx: &crate::device::VkContext,
    fns: &RenderDeviceFns,
    width: u32,
    height: u32,
    format: VkFormat,
    usage: VkImageUsageFlags,
    aspect: VkImageAspectFlags,
    class: MemoryClass,
) -> Result<(VkImage, VkDeviceMemory, VkImageView, u64), VkError> {
    let ci = VkImageCreateInfo {
        sType: VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO,
        pNext: ptr::null(),
        flags: 0,
        imageType: VK_IMAGE_TYPE_2D,
        format,
        extent: VkExtent3D {
            width,
            height,
            depth: 1,
        },
        mipLevels: 1,
        arrayLayers: 1,
        samples: VK_SAMPLE_COUNT_1_BIT,
        tiling: VK_IMAGE_TILING_OPTIMAL,
        usage,
        sharingMode: VK_SHARING_MODE_EXCLUSIVE,
        queueFamilyIndexCount: 0,
        pQueueFamilyIndices: ptr::null(),
        initialLayout: VK_IMAGE_LAYOUT_UNDEFINED,
    };
    let mut img = VK_NULL_HANDLE;
    VkError::check("vkCreateImage", unsafe {
        (fns.create_image)(ctx.device, &ci, ptr::null(), &mut img)
    })?;
    let mut req = VkMemoryRequirements::default();
    unsafe { (fns.get_image_memory_requirements)(ctx.device, img, &mut req) };
    let mem_type = pick_memory_type(ctx, req.memoryTypeBits, class)?;
    let ai = VkMemoryAllocateInfo {
        sType: VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
        pNext: ptr::null(),
        allocationSize: req.size,
        memoryTypeIndex: mem_type,
    };
    let mut mem = VK_NULL_HANDLE;
    if let Err(e) = VkError::check("vkAllocateMemory(image)", unsafe {
        (fns.allocate_memory)(ctx.device, &ai, ptr::null(), &mut mem)
    }) {
        unsafe { (fns.destroy_image)(ctx.device, img, ptr::null()) };
        return Err(e);
    }
    if let Err(e) = VkError::check("vkBindImageMemory", unsafe {
        (fns.bind_image_memory)(ctx.device, img, mem, 0)
    }) {
        unsafe {
            (fns.free_memory)(ctx.device, mem, ptr::null());
            (fns.destroy_image)(ctx.device, img, ptr::null());
        }
        return Err(e);
    }
    let iv_ci = VkImageViewCreateInfo {
        sType: VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO,
        pNext: ptr::null(),
        flags: 0,
        image: img,
        viewType: VK_IMAGE_VIEW_TYPE_2D,
        format,
        components: VkComponentMapping::default(),
        subresourceRange: VkImageSubresourceRange {
            aspectMask: aspect,
            baseMipLevel: 0,
            levelCount: 1,
            baseArrayLayer: 0,
            layerCount: 1,
        },
    };
    let mut view = VK_NULL_HANDLE;
    if let Err(e) = VkError::check("vkCreateImageView(2d)", unsafe {
        (ctx.device_fns.create_image_view)(ctx.device, &iv_ci, ptr::null(), &mut view)
    }) {
        unsafe {
            (fns.free_memory)(ctx.device, mem, ptr::null());
            (fns.destroy_image)(ctx.device, img, ptr::null());
        }
        return Err(e);
    }
    Ok((img, mem, view, req.size))
}
