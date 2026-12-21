// SPDX-License-Identifier: GPL-3.0-or-later
//! Minimal, zero-dependency Vulkan 1.3/1.4 FFI bindings and dynamic loader for
//! Windows (`vulkan-1.dll`).
//!
//! Architecture inspired by PengVIn's dynamic Vulkan loader design (GPL-3.0-or-later),
//! rewritten cleanly for Windows (`LoadLibraryW` / `GetProcAddress`, `VK_KHR_win32_surface`)
//! and Intel Arc Xe2 (Vulkan 1.4, GPL, Extended Dynamic State, Mesh Shaders, Ray Tracing).
//! No AMD/RADV/Linux-only extensions are assumed or required.

#![allow(non_camel_case_types, non_snake_case, dead_code, clippy::upper_case_acronyms)]

use std::ffi::{CStr, c_char, c_void};
use std::ptr;

use windows_sys::Win32::Foundation::{FreeLibrary, HINSTANCE, HMODULE, HWND};
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

use crate::VkError;

// ---------------------------------------------------------------------------
// Fundamental Vulkan scalar types & handles
// ---------------------------------------------------------------------------

pub type VkBool32 = u32;
pub type VkDeviceSize = u64;
pub type VkFlags = u32;
pub type VkFlags64 = u64;
pub type VkResult = i32;
pub type VkStructureType = u32;
pub type VkFormat = i32;
pub type VkColorSpaceKHR = i32;
pub type VkPresentModeKHR = i32;
pub type VkSharingMode = u32;
pub type VkImageLayout = i32;
pub type VkImageTiling = u32;
pub type VkImageUsageFlags = VkFlags;
pub type VkImageAspectFlags = VkFlags;
pub type VkImageViewType = u32;
pub type VkComponentSwizzle = u32;
pub type VkSampleCountFlags = VkFlags;
pub type VkQueueFlags = VkFlags;
pub type VkMemoryPropertyFlags = VkFlags;
pub type VkMemoryHeapFlags = VkFlags;
pub type VkCommandPoolCreateFlags = VkFlags;
pub type VkCommandBufferLevel = u32;
pub type VkCommandBufferUsageFlags = VkFlags;
pub type VkCommandBufferResetFlags = VkFlags;
pub type VkFenceCreateFlags = VkFlags;
pub type VkSemaphoreType = u32;
pub type VkPipelineStageFlags2 = VkFlags64;
pub type VkAccessFlags2 = VkFlags64;
pub type VkAttachmentLoadOp = u32;
pub type VkAttachmentStoreOp = u32;
pub type VkRenderingFlags = VkFlags;
pub type VkResolveModeFlags = VkFlags;
pub type VkCompositeAlphaFlagsKHR = VkFlags;
pub type VkSurfaceTransformFlagsKHR = VkFlags;
pub type VkPhysicalDeviceType = u32;
pub type VkDriverId = u32;
pub type VkShaderStageFlags = VkFlags;
pub type VkSubgroupFeatureFlags = VkFlags;

// Dispatchable handles (pointers)
pub type VkInstance = *mut c_void;
pub type VkPhysicalDevice = *mut c_void;
pub type VkDevice = *mut c_void;
pub type VkQueue = *mut c_void;
pub type VkCommandBuffer = *mut c_void;

// Non-dispatchable handles (always 64-bit on x64 and spec-guaranteed u64)
pub type VkSurfaceKHR = u64;
pub type VkSwapchainKHR = u64;
pub type VkImage = u64;
pub type VkImageView = u64;
pub type VkSemaphore = u64;
pub type VkFence = u64;
pub type VkCommandPool = u64;
pub type VkPipelineCache = u64;
pub type VkDeviceMemory = u64;
pub type VkBuffer = u64;

pub const VK_NULL_HANDLE: u64 = 0;
pub const VK_FALSE: VkBool32 = 0;
pub const VK_TRUE: VkBool32 = 1;
pub const VK_QUEUE_FAMILY_IGNORED: u32 = u32::MAX;
pub const VK_MAX_PHYSICAL_DEVICE_NAME_SIZE: usize = 256;
pub const VK_MAX_EXTENSION_NAME_SIZE: usize = 256;
pub const VK_MAX_DRIVER_NAME_SIZE: usize = 256;
pub const VK_MAX_DRIVER_INFO_SIZE: usize = 256;
pub const VK_UUID_SIZE: usize = 16;
pub const VK_MAX_MEMORY_TYPES: usize = 32;
pub const VK_MAX_MEMORY_HEAPS: usize = 16;

// API Version helpers
#[inline]
pub const fn vk_make_api_version(variant: u32, major: u32, minor: u32, patch: u32) -> u32 {
    (variant << 29) | (major << 22) | (minor << 12) | patch
}
#[inline]
pub const fn vk_api_version_major(v: u32) -> u32 {
    (v >> 22) & 0x7F
}
#[inline]
pub const fn vk_api_version_minor(v: u32) -> u32 {
    (v >> 12) & 0x3FF
}
#[inline]
pub const fn vk_api_version_patch(v: u32) -> u32 {
    v & 0xFFF
}

pub const VK_API_VERSION_1_0: u32 = vk_make_api_version(0, 1, 0, 0);
pub const VK_API_VERSION_1_3: u32 = vk_make_api_version(0, 1, 3, 0);
pub const VK_API_VERSION_1_4: u32 = vk_make_api_version(0, 1, 4, 0);

// VkResult codes
pub const VK_SUCCESS: VkResult = 0;
pub const VK_NOT_READY: VkResult = 1;
pub const VK_TIMEOUT: VkResult = 2;
pub const VK_SUBOPTIMAL_KHR: VkResult = 1000001003;
pub const VK_ERROR_OUT_OF_DATE_KHR: VkResult = -1000001004;
pub const VK_ERROR_DEVICE_LOST: VkResult = -4;
pub const VK_ERROR_EXTENSION_NOT_PRESENT: VkResult = -7;
pub const VK_ERROR_FEATURE_NOT_PRESENT: VkResult = -8;

// Structure types
pub const VK_STRUCTURE_TYPE_APPLICATION_INFO: VkStructureType = 0;
pub const VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO: VkStructureType = 1;
pub const VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO: VkStructureType = 2;
pub const VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO: VkStructureType = 3;
pub const VK_STRUCTURE_TYPE_FENCE_CREATE_INFO: VkStructureType = 8;
pub const VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO: VkStructureType = 9;
pub const VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO: VkStructureType = 15;
pub const VK_STRUCTURE_TYPE_PIPELINE_CACHE_CREATE_INFO: VkStructureType = 17;
pub const VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO: VkStructureType = 39;
pub const VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO: VkStructureType = 40;
pub const VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO: VkStructureType = 42;
pub const VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FEATURES_2: VkStructureType = 1000059000;
pub const VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PROPERTIES_2: VkStructureType = 1000059001;
pub const VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_MEMORY_PROPERTIES_2: VkStructureType = 1000059006;
pub const VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SUBGROUP_PROPERTIES: VkStructureType = 1000094000;
pub const VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_1_FEATURES: VkStructureType = 49;
pub const VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_2_FEATURES: VkStructureType = 51;
pub const VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_3_FEATURES: VkStructureType = 53;
pub const VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_4_FEATURES: VkStructureType = 55;
pub const VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DRIVER_PROPERTIES: VkStructureType = 1000196000;
pub const VK_STRUCTURE_TYPE_SEMAPHORE_TYPE_CREATE_INFO: VkStructureType = 1000207002;
pub const VK_STRUCTURE_TYPE_SEMAPHORE_WAIT_INFO: VkStructureType = 1000207004;
pub const VK_STRUCTURE_TYPE_SEMAPHORE_SIGNAL_INFO: VkStructureType = 1000207005;
pub const VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SUBGROUP_SIZE_CONTROL_PROPERTIES: VkStructureType = 1000225000;
pub const VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_MEMORY_BUDGET_PROPERTIES_EXT: VkStructureType = 1000237000;
pub const VK_STRUCTURE_TYPE_WIN32_SURFACE_CREATE_INFO_KHR: VkStructureType = 1000009000;
pub const VK_STRUCTURE_TYPE_SWAPCHAIN_CREATE_INFO_KHR: VkStructureType = 1000001000;
pub const VK_STRUCTURE_TYPE_PRESENT_INFO_KHR: VkStructureType = 1000001001;
pub const VK_STRUCTURE_TYPE_RENDERING_INFO: VkStructureType = 1000044000;
pub const VK_STRUCTURE_TYPE_RENDERING_ATTACHMENT_INFO: VkStructureType = 1000044001;
pub const VK_STRUCTURE_TYPE_DEPENDENCY_INFO: VkStructureType = 1000314003;
pub const VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2: VkStructureType = 1000314002;
pub const VK_STRUCTURE_TYPE_SEMAPHORE_SUBMIT_INFO: VkStructureType = 1000314004;
pub const VK_STRUCTURE_TYPE_COMMAND_BUFFER_SUBMIT_INFO: VkStructureType = 1000314005;
pub const VK_STRUCTURE_TYPE_SUBMIT_INFO_2: VkStructureType = 1000314006;

// Optional extension feature structure types (queried only when extension exists)
pub const VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_MESH_SHADER_FEATURES_EXT: VkStructureType = 1000328000;
pub const VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DESCRIPTOR_BUFFER_FEATURES_EXT: VkStructureType = 1000316002;
pub const VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_GRAPHICS_PIPELINE_LIBRARY_FEATURES_EXT: VkStructureType = 1000320000;
pub const VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_ACCELERATION_STRUCTURE_FEATURES_KHR: VkStructureType = 1000150013;
pub const VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_RAY_QUERY_FEATURES_KHR: VkStructureType = 1000348013;
pub const VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_RAY_TRACING_PIPELINE_FEATURES_KHR: VkStructureType = 1000347000;

// Device types & driver IDs
pub const VK_PHYSICAL_DEVICE_TYPE_OTHER: VkPhysicalDeviceType = 0;
pub const VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU: VkPhysicalDeviceType = 1;
pub const VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU: VkPhysicalDeviceType = 2;
pub const VK_PHYSICAL_DEVICE_TYPE_VIRTUAL_GPU: VkPhysicalDeviceType = 3;
pub const VK_PHYSICAL_DEVICE_TYPE_CPU: VkPhysicalDeviceType = 4;

pub const VK_VENDOR_ID_INTEL: u32 = 0x8086;

// Queue flags
pub const VK_QUEUE_GRAPHICS_BIT: VkQueueFlags = 0x0000_0001;
pub const VK_QUEUE_COMPUTE_BIT: VkQueueFlags = 0x0000_0002;
pub const VK_QUEUE_TRANSFER_BIT: VkQueueFlags = 0x0000_0004;
pub const VK_QUEUE_SPARSE_BINDING_BIT: VkQueueFlags = 0x0000_0008;

// Memory flags
pub const VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT: VkMemoryPropertyFlags = 0x0000_0001;
pub const VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT: VkMemoryPropertyFlags = 0x0000_0002;
pub const VK_MEMORY_PROPERTY_HOST_COHERENT_BIT: VkMemoryPropertyFlags = 0x0000_0004;
pub const VK_MEMORY_PROPERTY_HOST_CACHED_BIT: VkMemoryPropertyFlags = 0x0000_0008;
pub const VK_MEMORY_HEAP_DEVICE_LOCAL_BIT: VkMemoryHeapFlags = 0x0000_0001;

// Formats & color spaces
pub const VK_FORMAT_B8G8R8A8_UNORM: VkFormat = 44;
pub const VK_FORMAT_B8G8R8A8_SRGB: VkFormat = 50;
pub const VK_FORMAT_R8G8B8A8_UNORM: VkFormat = 37;
pub const VK_FORMAT_R8G8B8A8_SRGB: VkFormat = 43;
pub const VK_COLOR_SPACE_SRGB_NONLINEAR_KHR: VkColorSpaceKHR = 0;

// Present modes
pub const VK_PRESENT_MODE_IMMEDIATE_KHR: VkPresentModeKHR = 0;
pub const VK_PRESENT_MODE_MAILBOX_KHR: VkPresentModeKHR = 1;
pub const VK_PRESENT_MODE_FIFO_KHR: VkPresentModeKHR = 2;
pub const VK_PRESENT_MODE_FIFO_RELAXED_KHR: VkPresentModeKHR = 3;

// Image layouts, usage, views, sharing
pub const VK_SHARING_MODE_EXCLUSIVE: VkSharingMode = 0;
pub const VK_IMAGE_LAYOUT_UNDEFINED: VkImageLayout = 0;
pub const VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL: VkImageLayout = 2;
pub const VK_IMAGE_LAYOUT_PRESENT_SRC_KHR: VkImageLayout = 1000001002;
pub const VK_IMAGE_USAGE_TRANSFER_DST_BIT: VkImageUsageFlags = 0x0000_0002;
pub const VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT: VkImageUsageFlags = 0x0000_0010;
pub const VK_IMAGE_ASPECT_COLOR_BIT: VkImageAspectFlags = 0x0000_0001;
pub const VK_IMAGE_VIEW_TYPE_2D: VkImageViewType = 1;
pub const VK_COMPONENT_SWIZZLE_IDENTITY: VkComponentSwizzle = 0;
pub const VK_COMPOSITE_ALPHA_OPAQUE_BIT_KHR: VkCompositeAlphaFlagsKHR = 0x0000_0001;
pub const VK_SURFACE_TRANSFORM_IDENTITY_BIT_KHR: VkSurfaceTransformFlagsKHR = 0x0000_0001;

// Command buffers, fences, semaphores
pub const VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT: VkCommandPoolCreateFlags = 0x0000_0002;
pub const VK_COMMAND_BUFFER_LEVEL_PRIMARY: VkCommandBufferLevel = 0;
pub const VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT: VkCommandBufferUsageFlags = 0x0000_0001;
pub const VK_FENCE_CREATE_SIGNALED_BIT: VkFenceCreateFlags = 0x0000_0001;
pub const VK_SEMAPHORE_TYPE_BINARY: VkSemaphoreType = 0;
pub const VK_SEMAPHORE_TYPE_TIMELINE: VkSemaphoreType = 1;

// Sync2 stages & access
pub const VK_PIPELINE_STAGE_2_NONE: VkPipelineStageFlags2 = 0;
pub const VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT: VkPipelineStageFlags2 = 0x0000_0400;
pub const VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT: VkPipelineStageFlags2 = 0x0001_0000;
pub const VK_ACCESS_2_NONE: VkAccessFlags2 = 0;
pub const VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT: VkAccessFlags2 = 0x0000_0100;

// Dynamic rendering load/store
pub const VK_ATTACHMENT_LOAD_OP_CLEAR: VkAttachmentLoadOp = 1;
pub const VK_ATTACHMENT_STORE_OP_STORE: VkAttachmentStoreOp = 0;
pub const VK_RESOLVE_MODE_NONE: VkResolveModeFlags = 0;

// ---------------------------------------------------------------------------
// Vulkan C structs (ABI-matched to Khronos vulkan_core.h + vulkan_win32.h)
// ---------------------------------------------------------------------------

#[repr(C)]
pub struct VkApplicationInfo {
    pub sType: VkStructureType,
    pub pNext: *const c_void,
    pub pApplicationName: *const c_char,
    pub applicationVersion: u32,
    pub pEngineName: *const c_char,
    pub engineVersion: u32,
    pub apiVersion: u32,
}

#[repr(C)]
pub struct VkInstanceCreateInfo {
    pub sType: VkStructureType,
    pub pNext: *const c_void,
    pub flags: VkFlags,
    pub pApplicationInfo: *const VkApplicationInfo,
    pub enabledLayerCount: u32,
    pub ppEnabledLayerNames: *const *const c_char,
    pub enabledExtensionCount: u32,
    pub ppEnabledExtensionNames: *const *const c_char,
}

#[repr(C)]
#[derive(Clone)]
pub struct VkExtensionProperties {
    pub extensionName: [c_char; VK_MAX_EXTENSION_NAME_SIZE],
    pub specVersion: u32,
}

impl Default for VkExtensionProperties {
    fn default() -> Self {
        Self {
            extensionName: [0; VK_MAX_EXTENSION_NAME_SIZE],
            specVersion: 0,
        }
    }
}

impl VkExtensionProperties {
    pub fn name(&self) -> &str {
        // SAFETY: Vulkan driver writes null-terminated ASCII extension names.
        unsafe { CStr::from_ptr(self.extensionName.as_ptr()) }
            .to_str()
            .unwrap_or("")
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkPhysicalDeviceLimits {
    // 504 bytes on x64 per Khronos spec; we keep raw opaque backing for ABI exactness
    // and expose the first fields we need directly via accessors.
    pub maxImageDimension1D: u32,
    pub maxImageDimension2D: u32,
    pub maxImageDimension3D: u32,
    pub maxImageDimensionCube: u32,
    pub maxImageArrayLayers: u32,
    pub maxTexelBufferElements: u32,
    pub maxUniformBufferRange: u32,
    pub maxStorageBufferRange: u32,
    pub maxPushConstantsSize: u32,
    pub maxMemoryAllocationCount: u32,
    pub maxSamplerAllocationCount: u32,
    pub _pad0: u32,
    pub bufferImageGranularity: VkDeviceSize,
    pub sparseAddressSpaceSize: VkDeviceSize,
    pub maxBoundDescriptorSets: u32,
    pub maxPerStageDescriptorSamplers: u32,
    pub maxPerStageDescriptorUniformBuffers: u32,
    pub maxPerStageDescriptorStorageBuffers: u32,
    pub maxPerStageDescriptorSampledImages: u32,
    pub maxPerStageDescriptorStorageImages: u32,
    pub maxPerStageDescriptorInputAttachments: u32,
    pub maxPerStageResources: u32,
    pub maxDescriptorSetSamplers: u32,
    pub maxDescriptorSetUniformBuffers: u32,
    pub maxDescriptorSetUniformBuffersDynamic: u32,
    pub maxDescriptorSetStorageBuffers: u32,
    pub maxDescriptorSetStorageBuffersDynamic: u32,
    pub maxDescriptorSetSampledImages: u32,
    pub maxDescriptorSetStorageImages: u32,
    pub maxDescriptorSetInputAttachments: u32,
    pub _rest: [u8; 504 - 128],
}

const _: () = assert!(size_of::<VkPhysicalDeviceLimits>() == 504);

impl Default for VkPhysicalDeviceLimits {
    fn default() -> Self {
        // SAFETY: all-zero is valid for plain integer/byte C struct.
        unsafe { std::mem::zeroed() }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct VkPhysicalDeviceSparseProperties {
    pub residencyStandard2DBlockShape: VkBool32,
    pub residencyStandard2DMultisampleBlockShape: VkBool32,
    pub residencyStandard3DBlockShape: VkBool32,
    pub residencyAlignedMipSize: VkBool32,
    pub residencyNonResidentStrict: VkBool32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkPhysicalDeviceProperties {
    pub apiVersion: u32,
    pub driverVersion: u32,
    pub vendorID: u32,
    pub deviceID: u32,
    pub deviceType: VkPhysicalDeviceType,
    pub deviceName: [c_char; VK_MAX_PHYSICAL_DEVICE_NAME_SIZE],
    pub pipelineCacheUUID: [u8; VK_UUID_SIZE],
    pub limits: VkPhysicalDeviceLimits,
    pub sparseProperties: VkPhysicalDeviceSparseProperties,
}

const _: () = assert!(size_of::<VkPhysicalDeviceProperties>() == 824);

impl Default for VkPhysicalDeviceProperties {
    fn default() -> Self {
        // SAFETY: plain C struct.
        unsafe { std::mem::zeroed() }
    }
}

#[repr(C)]
pub struct VkPhysicalDeviceProperties2 {
    pub sType: VkStructureType,
    pub pNext: *mut c_void,
    pub properties: VkPhysicalDeviceProperties,
}

impl Default for VkPhysicalDeviceProperties2 {
    fn default() -> Self {
        Self {
            sType: VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_PROPERTIES_2,
            pNext: ptr::null_mut(),
            properties: VkPhysicalDeviceProperties::default(),
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct VkConformanceVersion {
    pub major: u8,
    pub minor: u8,
    pub subminor: u8,
    pub patch: u8,
}

#[repr(C)]
pub struct VkPhysicalDeviceDriverProperties {
    pub sType: VkStructureType,
    pub pNext: *mut c_void,
    pub driverID: VkDriverId,
    pub driverName: [c_char; VK_MAX_DRIVER_NAME_SIZE],
    pub driverInfo: [c_char; VK_MAX_DRIVER_INFO_SIZE],
    pub conformanceVersion: VkConformanceVersion,
}

impl Default for VkPhysicalDeviceDriverProperties {
    fn default() -> Self {
        Self {
            sType: VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DRIVER_PROPERTIES,
            pNext: ptr::null_mut(),
            driverID: 0,
            driverName: [0; VK_MAX_DRIVER_NAME_SIZE],
            driverInfo: [0; VK_MAX_DRIVER_INFO_SIZE],
            conformanceVersion: VkConformanceVersion::default(),
        }
    }
}

#[repr(C)]
pub struct VkPhysicalDeviceSubgroupProperties {
    pub sType: VkStructureType,
    pub pNext: *mut c_void,
    pub subgroupSize: u32,
    pub supportedStages: VkShaderStageFlags,
    pub supportedOperations: VkSubgroupFeatureFlags,
    pub quadOperationsInAllStages: VkBool32,
}

impl Default for VkPhysicalDeviceSubgroupProperties {
    fn default() -> Self {
        Self {
            sType: VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SUBGROUP_PROPERTIES,
            pNext: ptr::null_mut(),
            subgroupSize: 0,
            supportedStages: 0,
            supportedOperations: 0,
            quadOperationsInAllStages: 0,
        }
    }
}

#[repr(C)]
pub struct VkPhysicalDeviceSubgroupSizeControlProperties {
    pub sType: VkStructureType,
    pub pNext: *mut c_void,
    pub minSubgroupSize: u32,
    pub maxSubgroupSize: u32,
    pub maxComputeWorkgroupSubgroups: u32,
    pub requiredSubgroupSizeStages: VkShaderStageFlags,
}

impl Default for VkPhysicalDeviceSubgroupSizeControlProperties {
    fn default() -> Self {
        Self {
            sType: VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SUBGROUP_SIZE_CONTROL_PROPERTIES,
            pNext: ptr::null_mut(),
            minSubgroupSize: 0,
            maxSubgroupSize: 0,
            maxComputeWorkgroupSubgroups: 0,
            requiredSubgroupSizeStages: 0,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct VkExtent3D {
    pub width: u32,
    pub height: u32,
    pub depth: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct VkExtent2D {
    pub width: u32,
    pub height: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct VkOffset2D {
    pub x: i32,
    pub y: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct VkRect2D {
    pub offset: VkOffset2D,
    pub extent: VkExtent2D,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct VkQueueFamilyProperties {
    pub queueFlags: VkQueueFlags,
    pub queueCount: u32,
    pub timestampValidBits: u32,
    pub minImageTransferGranularity: VkExtent3D,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct VkMemoryType {
    pub propertyFlags: VkMemoryPropertyFlags,
    pub heapIndex: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct VkMemoryHeap {
    pub size: VkDeviceSize,
    pub flags: VkMemoryHeapFlags,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct VkPhysicalDeviceMemoryProperties {
    pub memoryTypeCount: u32,
    pub memoryTypes: [VkMemoryType; VK_MAX_MEMORY_TYPES],
    pub memoryHeapCount: u32,
    pub memoryHeaps: [VkMemoryHeap; VK_MAX_MEMORY_HEAPS],
}

#[repr(C)]
pub struct VkPhysicalDeviceMemoryProperties2 {
    pub sType: VkStructureType,
    pub pNext: *mut c_void,
    pub memoryProperties: VkPhysicalDeviceMemoryProperties,
}

impl Default for VkPhysicalDeviceMemoryProperties2 {
    fn default() -> Self {
        Self {
            sType: VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_MEMORY_PROPERTIES_2,
            pNext: ptr::null_mut(),
            memoryProperties: VkPhysicalDeviceMemoryProperties::default(),
        }
    }
}

#[repr(C)]
pub struct VkPhysicalDeviceMemoryBudgetPropertiesEXT {
    pub sType: VkStructureType,
    pub pNext: *mut c_void,
    pub heapBudget: [VkDeviceSize; VK_MAX_MEMORY_HEAPS],
    pub heapUsage: [VkDeviceSize; VK_MAX_MEMORY_HEAPS],
}

impl Default for VkPhysicalDeviceMemoryBudgetPropertiesEXT {
    fn default() -> Self {
        Self {
            sType: VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_MEMORY_BUDGET_PROPERTIES_EXT,
            pNext: ptr::null_mut(),
            heapBudget: [0; VK_MAX_MEMORY_HEAPS],
            heapUsage: [0; VK_MAX_MEMORY_HEAPS],
        }
    }
}

// Core Vulkan 1.0 features (55 VkBool32 fields = 220 bytes)
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct VkPhysicalDeviceFeatures {
    pub robustBufferAccess: VkBool32,
    pub fullDrawIndexUint32: VkBool32,
    pub imageCubeArray: VkBool32,
    pub independentBlend: VkBool32,
    pub geometryShader: VkBool32,
    pub tessellationShader: VkBool32,
    pub sampleRateShading: VkBool32,
    pub dualSrcBlend: VkBool32,
    pub logicOp: VkBool32,
    pub multiDrawIndirect: VkBool32,
    pub drawIndirectFirstInstance: VkBool32,
    pub depthClamp: VkBool32,
    pub depthBiasClamp: VkBool32,
    pub fillModeNonSolid: VkBool32,
    pub depthBounds: VkBool32,
    pub wideLines: VkBool32,
    pub largePoints: VkBool32,
    pub alphaToOne: VkBool32,
    pub multiViewport: VkBool32,
    pub samplerAnisotropy: VkBool32,
    pub textureCompressionETC2: VkBool32,
    pub textureCompressionASTC_LDR: VkBool32,
    pub textureCompressionBC: VkBool32,
    pub occlusionQueryPrecise: VkBool32,
    pub pipelineStatisticsQuery: VkBool32,
    pub vertexPipelineStoresAndAtomics: VkBool32,
    pub fragmentStoresAndAtomics: VkBool32,
    pub shaderTessellationAndGeometryPointSize: VkBool32,
    pub shaderImageGatherExtended: VkBool32,
    pub shaderStorageImageExtendedFormats: VkBool32,
    pub shaderStorageImageMultisample: VkBool32,
    pub shaderStorageImageReadWithoutFormat: VkBool32,
    pub shaderStorageImageWriteWithoutFormat: VkBool32,
    pub shaderUniformBufferArrayDynamicIndexing: VkBool32,
    pub shaderSampledImageArrayDynamicIndexing: VkBool32,
    pub shaderStorageBufferArrayDynamicIndexing: VkBool32,
    pub shaderStorageImageArrayDynamicIndexing: VkBool32,
    pub shaderClipDistance: VkBool32,
    pub shaderCullDistance: VkBool32,
    pub shaderFloat64: VkBool32,
    pub shaderInt64: VkBool32,
    pub shaderInt16: VkBool32,
    pub shaderResourceResidency: VkBool32,
    pub shaderResourceMinLod: VkBool32,
    pub sparseBinding: VkBool32,
    pub sparseResidencyBuffer: VkBool32,
    pub sparseResidencyImage2D: VkBool32,
    pub sparseResidencyImage3D: VkBool32,
    pub sparseResidency2Samples: VkBool32,
    pub sparseResidency4Samples: VkBool32,
    pub sparseResidency8Samples: VkBool32,
    pub sparseResidency16Samples: VkBool32,
    pub sparseResidencyAliased: VkBool32,
    pub variableMultisampleRate: VkBool32,
    pub inheritedQueries: VkBool32,
}

const _: () = assert!(size_of::<VkPhysicalDeviceFeatures>() == 55 * 4);

#[repr(C)]
pub struct VkPhysicalDeviceFeatures2 {
    pub sType: VkStructureType,
    pub pNext: *mut c_void,
    pub features: VkPhysicalDeviceFeatures,
}

impl Default for VkPhysicalDeviceFeatures2 {
    fn default() -> Self {
        Self {
            sType: VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FEATURES_2,
            pNext: ptr::null_mut(),
            features: VkPhysicalDeviceFeatures::default(),
        }
    }
}

#[repr(C)]
pub struct VkPhysicalDeviceVulkan12Features {
    pub sType: VkStructureType,
    pub pNext: *mut c_void,
    pub samplerMirrorClampToEdge: VkBool32,
    pub drawIndirectCount: VkBool32,
    pub storageBuffer8BitAccess: VkBool32,
    pub uniformAndStorageBuffer8BitAccess: VkBool32,
    pub storagePushConstant8: VkBool32,
    pub shaderBufferInt64Atomics: VkBool32,
    pub shaderSharedInt64Atomics: VkBool32,
    pub shaderFloat16: VkBool32,
    pub shaderInt8: VkBool32,
    pub descriptorIndexing: VkBool32,
    pub shaderInputAttachmentArrayDynamicIndexing: VkBool32,
    pub shaderUniformTexelBufferArrayDynamicIndexing: VkBool32,
    pub shaderStorageTexelBufferArrayDynamicIndexing: VkBool32,
    pub shaderUniformBufferArrayNonUniformIndexing: VkBool32,
    pub shaderSampledImageArrayNonUniformIndexing: VkBool32,
    pub shaderStorageBufferArrayNonUniformIndexing: VkBool32,
    pub shaderStorageImageArrayNonUniformIndexing: VkBool32,
    pub shaderInputAttachmentArrayNonUniformIndexing: VkBool32,
    pub shaderUniformTexelBufferArrayNonUniformIndexing: VkBool32,
    pub shaderStorageTexelBufferArrayNonUniformIndexing: VkBool32,
    pub descriptorBindingUniformBufferUpdateAfterBind: VkBool32,
    pub descriptorBindingSampledImageUpdateAfterBind: VkBool32,
    pub descriptorBindingStorageImageUpdateAfterBind: VkBool32,
    pub descriptorBindingStorageBufferUpdateAfterBind: VkBool32,
    pub descriptorBindingUniformTexelBufferUpdateAfterBind: VkBool32,
    pub descriptorBindingStorageTexelBufferUpdateAfterBind: VkBool32,
    pub descriptorBindingUpdateUnusedWhilePending: VkBool32,
    pub descriptorBindingPartiallyBound: VkBool32,
    pub descriptorBindingVariableDescriptorCount: VkBool32,
    pub runtimeDescriptorArray: VkBool32,
    pub samplerFilterMinmax: VkBool32,
    pub scalarBlockLayout: VkBool32,
    pub imagelessFramebuffer: VkBool32,
    pub uniformBufferStandardLayout: VkBool32,
    pub shaderSubgroupExtendedTypes: VkBool32,
    pub separateDepthStencilLayouts: VkBool32,
    pub hostQueryReset: VkBool32,
    pub timelineSemaphore: VkBool32,
    pub bufferDeviceAddress: VkBool32,
    pub bufferDeviceAddressCaptureReplay: VkBool32,
    pub bufferDeviceAddressMultiDevice: VkBool32,
    pub vulkanMemoryModel: VkBool32,
    pub vulkanMemoryModelDeviceScope: VkBool32,
    pub vulkanMemoryModelAvailabilityVisibilityChains: VkBool32,
    pub shaderOutputViewportIndex: VkBool32,
    pub shaderOutputLayer: VkBool32,
    pub subgroupBroadcastDynamicId: VkBool32,
}

impl Default for VkPhysicalDeviceVulkan12Features {
    fn default() -> Self {
        // SAFETY: plain integer fields; set sType explicitly.
        let mut s: Self = unsafe { std::mem::zeroed() };
        s.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_2_FEATURES;
        s
    }
}

#[repr(C)]
pub struct VkPhysicalDeviceVulkan13Features {
    pub sType: VkStructureType,
    pub pNext: *mut c_void,
    pub robustImageAccess: VkBool32,
    pub inlineUniformBlock: VkBool32,
    pub descriptorBindingInlineUniformBlockUpdateAfterBind: VkBool32,
    pub pipelineCreationCacheControl: VkBool32,
    pub privateData: VkBool32,
    pub shaderDemoteToHelperInvocation: VkBool32,
    pub shaderTerminateInvocation: VkBool32,
    pub subgroupSizeControl: VkBool32,
    pub computeFullSubgroups: VkBool32,
    pub synchronization2: VkBool32,
    pub textureCompressionASTC_HDR: VkBool32,
    pub shaderZeroInitializeWorkgroupMemory: VkBool32,
    pub dynamicRendering: VkBool32,
    pub shaderIntegerDotProduct: VkBool32,
    pub maintenance4: VkBool32,
}

impl Default for VkPhysicalDeviceVulkan13Features {
    fn default() -> Self {
        // SAFETY: plain integer fields.
        let mut s: Self = unsafe { std::mem::zeroed() };
        s.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_3_FEATURES;
        s
    }
}

#[repr(C)]
pub struct VkPhysicalDeviceVulkan14Features {
    pub sType: VkStructureType,
    pub pNext: *mut c_void,
    pub globalPriorityQuery: VkBool32,
    pub shaderSubgroupRotate: VkBool32,
    pub shaderSubgroupRotateClustered: VkBool32,
    pub shaderFloatControls2: VkBool32,
    pub shaderExpectAssume: VkBool32,
    pub rectangularLines: VkBool32,
    pub bresenhamLines: VkBool32,
    pub smoothLines: VkBool32,
    pub stippledRectangularLines: VkBool32,
    pub stippledBresenhamLines: VkBool32,
    pub stippledSmoothLines: VkBool32,
    pub vertexAttributeInstanceRateDivisor: VkBool32,
    pub vertexAttributeInstanceRateZeroDivisor: VkBool32,
    pub indexTypeUint8: VkBool32,
    pub dynamicRenderingLocalRead: VkBool32,
    pub maintenance5: VkBool32,
    pub maintenance6: VkBool32,
    pub pipelineProtectedAccess: VkBool32,
    pub pipelineRobustness: VkBool32,
    pub hostImageCopy: VkBool32,
    pub pushDescriptor: VkBool32,
}

impl Default for VkPhysicalDeviceVulkan14Features {
    fn default() -> Self {
        // SAFETY: plain integer fields.
        let mut s: Self = unsafe { std::mem::zeroed() };
        s.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_4_FEATURES;
        s
    }
}

#[repr(C)]
pub struct VkPhysicalDeviceMeshShaderFeaturesEXT {
    pub sType: VkStructureType,
    pub pNext: *mut c_void,
    pub taskShader: VkBool32,
    pub meshShader: VkBool32,
    pub multiviewMeshShader: VkBool32,
    pub primitiveFragmentShadingRateMeshShader: VkBool32,
    pub meshShaderQueries: VkBool32,
}

impl Default for VkPhysicalDeviceMeshShaderFeaturesEXT {
    fn default() -> Self {
        let mut s: Self = unsafe { std::mem::zeroed() };
        s.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_MESH_SHADER_FEATURES_EXT;
        s
    }
}

#[repr(C)]
pub struct VkPhysicalDeviceDescriptorBufferFeaturesEXT {
    pub sType: VkStructureType,
    pub pNext: *mut c_void,
    pub descriptorBuffer: VkBool32,
    pub descriptorBufferCaptureReplay: VkBool32,
    pub descriptorBufferImageLayoutIgnored: VkBool32,
    pub descriptorBufferPushDescriptors: VkBool32,
}

impl Default for VkPhysicalDeviceDescriptorBufferFeaturesEXT {
    fn default() -> Self {
        let mut s: Self = unsafe { std::mem::zeroed() };
        s.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DESCRIPTOR_BUFFER_FEATURES_EXT;
        s
    }
}

#[repr(C)]
pub struct VkPhysicalDeviceGraphicsPipelineLibraryFeaturesEXT {
    pub sType: VkStructureType,
    pub pNext: *mut c_void,
    pub graphicsPipelineLibrary: VkBool32,
}

impl Default for VkPhysicalDeviceGraphicsPipelineLibraryFeaturesEXT {
    fn default() -> Self {
        Self {
            sType: VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_GRAPHICS_PIPELINE_LIBRARY_FEATURES_EXT,
            pNext: ptr::null_mut(),
            graphicsPipelineLibrary: 0,
        }
    }
}

#[repr(C)]
pub struct VkPhysicalDeviceAccelerationStructureFeaturesKHR {
    pub sType: VkStructureType,
    pub pNext: *mut c_void,
    pub accelerationStructure: VkBool32,
    pub accelerationStructureCaptureReplay: VkBool32,
    pub accelerationStructureIndirectBuild: VkBool32,
    pub accelerationStructureHostCommands: VkBool32,
    pub descriptorBindingAccelerationStructureUpdateAfterBind: VkBool32,
}

impl Default for VkPhysicalDeviceAccelerationStructureFeaturesKHR {
    fn default() -> Self {
        let mut s: Self = unsafe { std::mem::zeroed() };
        s.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_ACCELERATION_STRUCTURE_FEATURES_KHR;
        s
    }
}

#[repr(C)]
pub struct VkPhysicalDeviceRayQueryFeaturesKHR {
    pub sType: VkStructureType,
    pub pNext: *mut c_void,
    pub rayQuery: VkBool32,
}

impl Default for VkPhysicalDeviceRayQueryFeaturesKHR {
    fn default() -> Self {
        Self {
            sType: VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_RAY_QUERY_FEATURES_KHR,
            pNext: ptr::null_mut(),
            rayQuery: 0,
        }
    }
}

#[repr(C)]
pub struct VkPhysicalDeviceRayTracingPipelineFeaturesKHR {
    pub sType: VkStructureType,
    pub pNext: *mut c_void,
    pub rayTracingPipeline: VkBool32,
    pub rayTracingPipelineShaderGroupHandleCaptureReplay: VkBool32,
    pub rayTracingPipelineShaderGroupHandleCaptureReplayMixed: VkBool32,
    pub rayTracingPipelineTraceRaysIndirect: VkBool32,
    pub rayTraversalPrimitiveCulling: VkBool32,
}

impl Default for VkPhysicalDeviceRayTracingPipelineFeaturesKHR {
    fn default() -> Self {
        let mut s: Self = unsafe { std::mem::zeroed() };
        s.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_RAY_TRACING_PIPELINE_FEATURES_KHR;
        s
    }
}

#[repr(C)]
pub struct VkDeviceQueueCreateInfo {
    pub sType: VkStructureType,
    pub pNext: *const c_void,
    pub flags: VkFlags,
    pub queueFamilyIndex: u32,
    pub queueCount: u32,
    pub pQueuePriorities: *const f32,
}

#[repr(C)]
pub struct VkDeviceCreateInfo {
    pub sType: VkStructureType,
    pub pNext: *const c_void,
    pub flags: VkFlags,
    pub queueCreateInfoCount: u32,
    pub pQueueCreateInfos: *const VkDeviceQueueCreateInfo,
    pub enabledLayerCount: u32,
    pub ppEnabledLayerNames: *const *const c_char,
    pub enabledExtensionCount: u32,
    pub ppEnabledExtensionNames: *const *const c_char,
    pub pEnabledFeatures: *const VkPhysicalDeviceFeatures,
}

// Surface & Swapchain structs
#[repr(C)]
pub struct VkWin32SurfaceCreateInfoKHR {
    pub sType: VkStructureType,
    pub pNext: *const c_void,
    pub flags: VkFlags,
    pub hinstance: HINSTANCE,
    pub hwnd: HWND,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct VkSurfaceCapabilitiesKHR {
    pub minImageCount: u32,
    pub maxImageCount: u32,
    pub currentExtent: VkExtent2D,
    pub minImageExtent: VkExtent2D,
    pub maxImageExtent: VkExtent2D,
    pub maxImageArrayLayers: u32,
    pub supportedTransforms: VkSurfaceTransformFlagsKHR,
    pub currentTransform: VkSurfaceTransformFlagsKHR,
    pub supportedCompositeAlpha: VkCompositeAlphaFlagsKHR,
    pub supportedUsageFlags: VkImageUsageFlags,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct VkSurfaceFormatKHR {
    pub format: VkFormat,
    pub colorSpace: VkColorSpaceKHR,
}

#[repr(C)]
pub struct VkSwapchainCreateInfoKHR {
    pub sType: VkStructureType,
    pub pNext: *const c_void,
    pub flags: VkFlags,
    pub surface: VkSurfaceKHR,
    pub minImageCount: u32,
    pub imageFormat: VkFormat,
    pub imageColorSpace: VkColorSpaceKHR,
    pub imageExtent: VkExtent2D,
    pub imageArrayLayers: u32,
    pub imageUsage: VkImageUsageFlags,
    pub imageSharingMode: VkSharingMode,
    pub queueFamilyIndexCount: u32,
    pub pQueueFamilyIndices: *const u32,
    pub preTransform: VkSurfaceTransformFlagsKHR,
    pub compositeAlpha: VkCompositeAlphaFlagsKHR,
    pub presentMode: VkPresentModeKHR,
    pub clipped: VkBool32,
    pub oldSwapchain: VkSwapchainKHR,
}

#[repr(C)]
pub struct VkPresentInfoKHR {
    pub sType: VkStructureType,
    pub pNext: *const c_void,
    pub waitSemaphoreCount: u32,
    pub pWaitSemaphores: *const VkSemaphore,
    pub swapchainCount: u32,
    pub pSwapchains: *const VkSwapchainKHR,
    pub pImageIndices: *const u32,
    pub pResults: *mut VkResult,
}

// Views, pools, buffers, sync, dynamic rendering
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct VkComponentMapping {
    pub r: VkComponentSwizzle,
    pub g: VkComponentSwizzle,
    pub b: VkComponentSwizzle,
    pub a: VkComponentSwizzle,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct VkImageSubresourceRange {
    pub aspectMask: VkImageAspectFlags,
    pub baseMipLevel: u32,
    pub levelCount: u32,
    pub baseArrayLayer: u32,
    pub layerCount: u32,
}

#[repr(C)]
pub struct VkImageViewCreateInfo {
    pub sType: VkStructureType,
    pub pNext: *const c_void,
    pub flags: VkFlags,
    pub image: VkImage,
    pub viewType: VkImageViewType,
    pub format: VkFormat,
    pub components: VkComponentMapping,
    pub subresourceRange: VkImageSubresourceRange,
}

#[repr(C)]
pub struct VkCommandPoolCreateInfo {
    pub sType: VkStructureType,
    pub pNext: *const c_void,
    pub flags: VkCommandPoolCreateFlags,
    pub queueFamilyIndex: u32,
}

#[repr(C)]
pub struct VkCommandBufferAllocateInfo {
    pub sType: VkStructureType,
    pub pNext: *const c_void,
    pub commandPool: VkCommandPool,
    pub level: VkCommandBufferLevel,
    pub commandBufferCount: u32,
}

#[repr(C)]
pub struct VkCommandBufferBeginInfo {
    pub sType: VkStructureType,
    pub pNext: *const c_void,
    pub flags: VkCommandBufferUsageFlags,
    pub pInheritanceInfo: *const c_void,
}

#[repr(C)]
pub struct VkSemaphoreCreateInfo {
    pub sType: VkStructureType,
    pub pNext: *const c_void,
    pub flags: VkFlags,
}

#[repr(C)]
pub struct VkSemaphoreTypeCreateInfo {
    pub sType: VkStructureType,
    pub pNext: *const c_void,
    pub semaphoreType: VkSemaphoreType,
    pub initialValue: u64,
}

#[repr(C)]
pub struct VkSemaphoreWaitInfo {
    pub sType: VkStructureType,
    pub pNext: *const c_void,
    pub flags: VkFlags,
    pub semaphoreCount: u32,
    pub pSemaphores: *const VkSemaphore,
    pub pValues: *const u64,
}

#[repr(C)]
pub struct VkFenceCreateInfo {
    pub sType: VkStructureType,
    pub pNext: *const c_void,
    pub flags: VkFlags,
}

#[repr(C)]
pub struct VkPipelineCacheCreateInfo {
    pub sType: VkStructureType,
    pub pNext: *const c_void,
    pub flags: VkFlags,
    pub initialDataSize: usize,
    pub pInitialData: *const c_void,
}

#[repr(C)]
pub struct VkImageMemoryBarrier2 {
    pub sType: VkStructureType,
    pub pNext: *const c_void,
    pub srcStageMask: VkPipelineStageFlags2,
    pub srcAccessMask: VkAccessFlags2,
    pub dstStageMask: VkPipelineStageFlags2,
    pub dstAccessMask: VkAccessFlags2,
    pub oldLayout: VkImageLayout,
    pub newLayout: VkImageLayout,
    pub srcQueueFamilyIndex: u32,
    pub dstQueueFamilyIndex: u32,
    pub image: VkImage,
    pub subresourceRange: VkImageSubresourceRange,
}

#[repr(C)]
pub struct VkDependencyInfo {
    pub sType: VkStructureType,
    pub pNext: *const c_void,
    pub dependencyFlags: VkFlags,
    pub memoryBarrierCount: u32,
    pub pMemoryBarriers: *const c_void,
    pub bufferMemoryBarrierCount: u32,
    pub pBufferMemoryBarriers: *const c_void,
    pub imageMemoryBarrierCount: u32,
    pub pImageMemoryBarriers: *const VkImageMemoryBarrier2,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub union VkClearColorValue {
    pub float32: [f32; 4],
    pub int32: [i32; 4],
    pub uint32: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct VkClearDepthStencilValue {
    pub depth: f32,
    pub stencil: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub union VkClearValue {
    pub color: VkClearColorValue,
    pub depthStencil: VkClearDepthStencilValue,
}

#[repr(C)]
pub struct VkRenderingAttachmentInfo {
    pub sType: VkStructureType,
    pub pNext: *const c_void,
    pub imageView: VkImageView,
    pub imageLayout: VkImageLayout,
    pub resolveMode: VkResolveModeFlags,
    pub resolveImageView: VkImageView,
    pub resolveImageLayout: VkImageLayout,
    pub loadOp: VkAttachmentLoadOp,
    pub storeOp: VkAttachmentStoreOp,
    pub clearValue: VkClearValue,
}

#[repr(C)]
pub struct VkRenderingInfo {
    pub sType: VkStructureType,
    pub pNext: *const c_void,
    pub flags: VkRenderingFlags,
    pub renderArea: VkRect2D,
    pub layerCount: u32,
    pub viewMask: u32,
    pub colorAttachmentCount: u32,
    pub pColorAttachments: *const VkRenderingAttachmentInfo,
    pub pDepthAttachment: *const VkRenderingAttachmentInfo,
    pub pStencilAttachment: *const VkRenderingAttachmentInfo,
}

#[repr(C)]
pub struct VkSemaphoreSubmitInfo {
    pub sType: VkStructureType,
    pub pNext: *const c_void,
    pub semaphore: VkSemaphore,
    pub value: u64,
    pub stageMask: VkPipelineStageFlags2,
    pub deviceIndex: u32,
}

#[repr(C)]
pub struct VkCommandBufferSubmitInfo {
    pub sType: VkStructureType,
    pub pNext: *const c_void,
    pub commandBuffer: VkCommandBuffer,
    pub deviceMask: u32,
}

#[repr(C)]
pub struct VkSubmitInfo2 {
    pub sType: VkStructureType,
    pub pNext: *const c_void,
    pub flags: VkFlags,
    pub waitSemaphoreInfoCount: u32,
    pub pWaitSemaphoreInfos: *const VkSemaphoreSubmitInfo,
    pub commandBufferInfoCount: u32,
    pub pCommandBufferInfos: *const VkCommandBufferSubmitInfo,
    pub signalSemaphoreInfoCount: u32,
    pub pSignalSemaphoreInfos: *const VkSemaphoreSubmitInfo,
}

// ---------------------------------------------------------------------------
// Function pointer types
// ---------------------------------------------------------------------------

pub type PFN_vkVoidFunction = unsafe extern "system" fn();
pub type PFN_vkGetInstanceProcAddr =
    unsafe extern "system" fn(VkInstance, *const c_char) -> Option<PFN_vkVoidFunction>;
pub type PFN_vkGetDeviceProcAddr =
    unsafe extern "system" fn(VkDevice, *const c_char) -> Option<PFN_vkVoidFunction>;

pub type PFN_vkEnumerateInstanceVersion = unsafe extern "system" fn(*mut u32) -> VkResult;
pub type PFN_vkEnumerateInstanceExtensionProperties =
    unsafe extern "system" fn(*const c_char, *mut u32, *mut VkExtensionProperties) -> VkResult;
pub type PFN_vkCreateInstance =
    unsafe extern "system" fn(*const VkInstanceCreateInfo, *const c_void, *mut VkInstance) -> VkResult;
pub type PFN_vkDestroyInstance = unsafe extern "system" fn(VkInstance, *const c_void);

pub type PFN_vkEnumeratePhysicalDevices =
    unsafe extern "system" fn(VkInstance, *mut u32, *mut VkPhysicalDevice) -> VkResult;
pub type PFN_vkEnumerateDeviceExtensionProperties = unsafe extern "system" fn(
    VkPhysicalDevice,
    *const c_char,
    *mut u32,
    *mut VkExtensionProperties,
) -> VkResult;
pub type PFN_vkGetPhysicalDeviceProperties2 =
    unsafe extern "system" fn(VkPhysicalDevice, *mut VkPhysicalDeviceProperties2);
pub type PFN_vkGetPhysicalDeviceFeatures2 =
    unsafe extern "system" fn(VkPhysicalDevice, *mut VkPhysicalDeviceFeatures2);
pub type PFN_vkGetPhysicalDeviceMemoryProperties2 =
    unsafe extern "system" fn(VkPhysicalDevice, *mut VkPhysicalDeviceMemoryProperties2);
pub type PFN_vkGetPhysicalDeviceQueueFamilyProperties =
    unsafe extern "system" fn(VkPhysicalDevice, *mut u32, *mut VkQueueFamilyProperties);
pub type PFN_vkCreateDevice = unsafe extern "system" fn(
    VkPhysicalDevice,
    *const VkDeviceCreateInfo,
    *const c_void,
    *mut VkDevice,
) -> VkResult;

pub type PFN_vkCreateWin32SurfaceKHR = unsafe extern "system" fn(
    VkInstance,
    *const VkWin32SurfaceCreateInfoKHR,
    *const c_void,
    *mut VkSurfaceKHR,
) -> VkResult;
pub type PFN_vkDestroySurfaceKHR =
    unsafe extern "system" fn(VkInstance, VkSurfaceKHR, *const c_void);
pub type PFN_vkGetPhysicalDeviceSurfaceSupportKHR =
    unsafe extern "system" fn(VkPhysicalDevice, u32, VkSurfaceKHR, *mut VkBool32) -> VkResult;
pub type PFN_vkGetPhysicalDeviceSurfaceCapabilitiesKHR = unsafe extern "system" fn(
    VkPhysicalDevice,
    VkSurfaceKHR,
    *mut VkSurfaceCapabilitiesKHR,
) -> VkResult;
pub type PFN_vkGetPhysicalDeviceSurfaceFormatsKHR = unsafe extern "system" fn(
    VkPhysicalDevice,
    VkSurfaceKHR,
    *mut u32,
    *mut VkSurfaceFormatKHR,
) -> VkResult;
pub type PFN_vkGetPhysicalDeviceSurfacePresentModesKHR = unsafe extern "system" fn(
    VkPhysicalDevice,
    VkSurfaceKHR,
    *mut u32,
    *mut VkPresentModeKHR,
) -> VkResult;

pub type PFN_vkDestroyDevice = unsafe extern "system" fn(VkDevice, *const c_void);
pub type PFN_vkDeviceWaitIdle = unsafe extern "system" fn(VkDevice) -> VkResult;
pub type PFN_vkGetDeviceQueue = unsafe extern "system" fn(VkDevice, u32, u32, *mut VkQueue);
pub type PFN_vkQueueWaitIdle = unsafe extern "system" fn(VkQueue) -> VkResult;
pub type PFN_vkQueueSubmit2 =
    unsafe extern "system" fn(VkQueue, u32, *const VkSubmitInfo2, VkFence) -> VkResult;

pub type PFN_vkCreateSwapchainKHR = unsafe extern "system" fn(
    VkDevice,
    *const VkSwapchainCreateInfoKHR,
    *const c_void,
    *mut VkSwapchainKHR,
) -> VkResult;
pub type PFN_vkDestroySwapchainKHR =
    unsafe extern "system" fn(VkDevice, VkSwapchainKHR, *const c_void);
pub type PFN_vkGetSwapchainImagesKHR =
    unsafe extern "system" fn(VkDevice, VkSwapchainKHR, *mut u32, *mut VkImage) -> VkResult;
pub type PFN_vkAcquireNextImageKHR = unsafe extern "system" fn(
    VkDevice,
    VkSwapchainKHR,
    u64,
    VkSemaphore,
    VkFence,
    *mut u32,
) -> VkResult;
pub type PFN_vkQueuePresentKHR = unsafe extern "system" fn(VkQueue, *const VkPresentInfoKHR) -> VkResult;

pub type PFN_vkCreateImageView = unsafe extern "system" fn(
    VkDevice,
    *const VkImageViewCreateInfo,
    *const c_void,
    *mut VkImageView,
) -> VkResult;
pub type PFN_vkDestroyImageView = unsafe extern "system" fn(VkDevice, VkImageView, *const c_void);

pub type PFN_vkCreateCommandPool = unsafe extern "system" fn(
    VkDevice,
    *const VkCommandPoolCreateInfo,
    *const c_void,
    *mut VkCommandPool,
) -> VkResult;
pub type PFN_vkDestroyCommandPool =
    unsafe extern "system" fn(VkDevice, VkCommandPool, *const c_void);
pub type PFN_vkAllocateCommandBuffers = unsafe extern "system" fn(
    VkDevice,
    *const VkCommandBufferAllocateInfo,
    *mut VkCommandBuffer,
) -> VkResult;
pub type PFN_vkResetCommandBuffer =
    unsafe extern "system" fn(VkCommandBuffer, VkCommandBufferResetFlags) -> VkResult;
pub type PFN_vkBeginCommandBuffer =
    unsafe extern "system" fn(VkCommandBuffer, *const VkCommandBufferBeginInfo) -> VkResult;
pub type PFN_vkEndCommandBuffer = unsafe extern "system" fn(VkCommandBuffer) -> VkResult;
pub type PFN_vkCmdPipelineBarrier2 =
    unsafe extern "system" fn(VkCommandBuffer, *const VkDependencyInfo);
pub type PFN_vkCmdBeginRendering =
    unsafe extern "system" fn(VkCommandBuffer, *const VkRenderingInfo);
pub type PFN_vkCmdEndRendering = unsafe extern "system" fn(VkCommandBuffer);

pub type PFN_vkCreateSemaphore = unsafe extern "system" fn(
    VkDevice,
    *const VkSemaphoreCreateInfo,
    *const c_void,
    *mut VkSemaphore,
) -> VkResult;
pub type PFN_vkDestroySemaphore = unsafe extern "system" fn(VkDevice, VkSemaphore, *const c_void);
pub type PFN_vkWaitSemaphores =
    unsafe extern "system" fn(VkDevice, *const VkSemaphoreWaitInfo, u64) -> VkResult;
pub type PFN_vkGetSemaphoreCounterValue =
    unsafe extern "system" fn(VkDevice, VkSemaphore, *mut u64) -> VkResult;

pub type PFN_vkCreateFence = unsafe extern "system" fn(
    VkDevice,
    *const VkFenceCreateInfo,
    *const c_void,
    *mut VkFence,
) -> VkResult;
pub type PFN_vkDestroyFence = unsafe extern "system" fn(VkDevice, VkFence, *const c_void);
pub type PFN_vkWaitForFences =
    unsafe extern "system" fn(VkDevice, u32, *const VkFence, VkBool32, u64) -> VkResult;
pub type PFN_vkResetFences = unsafe extern "system" fn(VkDevice, u32, *const VkFence) -> VkResult;

pub type PFN_vkCreatePipelineCache = unsafe extern "system" fn(
    VkDevice,
    *const VkPipelineCacheCreateInfo,
    *const c_void,
    *mut VkPipelineCache,
) -> VkResult;
pub type PFN_vkDestroyPipelineCache =
    unsafe extern "system" fn(VkDevice, VkPipelineCache, *const c_void);

// ---------------------------------------------------------------------------
// Dynamic loader over Windows `vulkan-1.dll`
// ---------------------------------------------------------------------------

pub struct VulkanLibrary {
    module: HMODULE,
    get_instance_proc_addr: PFN_vkGetInstanceProcAddr,
}

// SAFETY: HMODULE and vkGetInstanceProcAddr are process-wide immutable handles.
unsafe impl Send for VulkanLibrary {}
unsafe impl Sync for VulkanLibrary {}

impl VulkanLibrary {
    pub fn load() -> Result<Self, VkError> {
        let wide: Vec<u16> = "vulkan-1.dll\0".encode_utf16().collect();
        let module = unsafe { LoadLibraryW(wide.as_ptr()) };
        if module.is_null() {
            return Err(VkError::Loader(
                "failed to load vulkan-1.dll from Windows System32".into(),
            ));
        }
        let raw = unsafe { GetProcAddress(module, c"vkGetInstanceProcAddr".as_ptr().cast()) };
        let Some(sym) = raw else {
            unsafe {
                FreeLibrary(module);
            }
            return Err(VkError::Loader(
                "vulkan-1.dll does not export vkGetInstanceProcAddr".into(),
            ));
        };
        let get_instance_proc_addr: PFN_vkGetInstanceProcAddr =
            unsafe { std::mem::transmute(sym) };
        Ok(Self {
            module,
            get_instance_proc_addr,
        })
    }

    /// Loads a global or instance-level Vulkan function pointer.
    pub unsafe fn load_instance_fn<T>(&self, instance: VkInstance, name: &CStr) -> Option<T> {
        let p = unsafe { (self.get_instance_proc_addr)(instance, name.as_ptr()) }?;
        Some(unsafe { std::mem::transmute_copy(&p) })
    }

    pub unsafe fn require_instance_fn<T>(
        &self,
        instance: VkInstance,
        name: &CStr,
    ) -> Result<T, VkError> {
        unsafe { self.load_instance_fn(instance, name) }.ok_or_else(|| {
            VkError::Loader(format!(
                "missing Vulkan instance symbol {}",
                name.to_string_lossy()
            ))
        })
    }
}

impl Drop for VulkanLibrary {
    fn drop(&mut self) {
        if !self.module.is_null() {
            unsafe {
                FreeLibrary(self.module);
            }
        }
    }
}

pub struct InstanceFns {
    pub destroy_instance: PFN_vkDestroyInstance,
    pub enumerate_physical_devices: PFN_vkEnumeratePhysicalDevices,
    pub enumerate_device_extension_properties: PFN_vkEnumerateDeviceExtensionProperties,
    pub get_physical_device_properties2: PFN_vkGetPhysicalDeviceProperties2,
    pub get_physical_device_features2: PFN_vkGetPhysicalDeviceFeatures2,
    pub get_physical_device_memory_properties2: PFN_vkGetPhysicalDeviceMemoryProperties2,
    pub get_physical_device_queue_family_properties: PFN_vkGetPhysicalDeviceQueueFamilyProperties,
    pub create_device: PFN_vkCreateDevice,
    pub get_device_proc_addr: PFN_vkGetDeviceProcAddr,
    pub create_win32_surface_khr: Option<PFN_vkCreateWin32SurfaceKHR>,
    pub destroy_surface_khr: Option<PFN_vkDestroySurfaceKHR>,
    pub get_physical_device_surface_support_khr: Option<PFN_vkGetPhysicalDeviceSurfaceSupportKHR>,
    pub get_physical_device_surface_capabilities_khr:
        Option<PFN_vkGetPhysicalDeviceSurfaceCapabilitiesKHR>,
    pub get_physical_device_surface_formats_khr: Option<PFN_vkGetPhysicalDeviceSurfaceFormatsKHR>,
    pub get_physical_device_surface_present_modes_khr:
        Option<PFN_vkGetPhysicalDeviceSurfacePresentModesKHR>,
}

impl InstanceFns {
    pub unsafe fn load(lib: &VulkanLibrary, instance: VkInstance) -> Result<Self, VkError> {
        unsafe {
            Ok(Self {
                destroy_instance: lib.require_instance_fn(instance, c"vkDestroyInstance")?,
                enumerate_physical_devices: lib
                    .require_instance_fn(instance, c"vkEnumeratePhysicalDevices")?,
                enumerate_device_extension_properties: lib
                    .require_instance_fn(instance, c"vkEnumerateDeviceExtensionProperties")?,
                get_physical_device_properties2: lib
                    .require_instance_fn(instance, c"vkGetPhysicalDeviceProperties2")?,
                get_physical_device_features2: lib
                    .require_instance_fn(instance, c"vkGetPhysicalDeviceFeatures2")?,
                get_physical_device_memory_properties2: lib
                    .require_instance_fn(instance, c"vkGetPhysicalDeviceMemoryProperties2")?,
                get_physical_device_queue_family_properties: lib
                    .require_instance_fn(instance, c"vkGetPhysicalDeviceQueueFamilyProperties")?,
                create_device: lib.require_instance_fn(instance, c"vkCreateDevice")?,
                get_device_proc_addr: lib
                    .require_instance_fn(instance, c"vkGetDeviceProcAddr")?,
                create_win32_surface_khr: lib
                    .load_instance_fn(instance, c"vkCreateWin32SurfaceKHR"),
                destroy_surface_khr: lib.load_instance_fn(instance, c"vkDestroySurfaceKHR"),
                get_physical_device_surface_support_khr: lib
                    .load_instance_fn(instance, c"vkGetPhysicalDeviceSurfaceSupportKHR"),
                get_physical_device_surface_capabilities_khr: lib
                    .load_instance_fn(instance, c"vkGetPhysicalDeviceSurfaceCapabilitiesKHR"),
                get_physical_device_surface_formats_khr: lib
                    .load_instance_fn(instance, c"vkGetPhysicalDeviceSurfaceFormatsKHR"),
                get_physical_device_surface_present_modes_khr: lib
                    .load_instance_fn(instance, c"vkGetPhysicalDeviceSurfacePresentModesKHR"),
            })
        }
    }
}

pub struct DeviceFns {
    pub destroy_device: PFN_vkDestroyDevice,
    pub device_wait_idle: PFN_vkDeviceWaitIdle,
    pub get_device_queue: PFN_vkGetDeviceQueue,
    pub queue_wait_idle: PFN_vkQueueWaitIdle,
    pub queue_submit2: PFN_vkQueueSubmit2,
    pub create_swapchain_khr: Option<PFN_vkCreateSwapchainKHR>,
    pub destroy_swapchain_khr: Option<PFN_vkDestroySwapchainKHR>,
    pub get_swapchain_images_khr: Option<PFN_vkGetSwapchainImagesKHR>,
    pub acquire_next_image_khr: Option<PFN_vkAcquireNextImageKHR>,
    pub queue_present_khr: Option<PFN_vkQueuePresentKHR>,
    pub create_image_view: PFN_vkCreateImageView,
    pub destroy_image_view: PFN_vkDestroyImageView,
    pub create_command_pool: PFN_vkCreateCommandPool,
    pub destroy_command_pool: PFN_vkDestroyCommandPool,
    pub allocate_command_buffers: PFN_vkAllocateCommandBuffers,
    pub reset_command_buffer: PFN_vkResetCommandBuffer,
    pub begin_command_buffer: PFN_vkBeginCommandBuffer,
    pub end_command_buffer: PFN_vkEndCommandBuffer,
    pub cmd_pipeline_barrier2: PFN_vkCmdPipelineBarrier2,
    pub cmd_begin_rendering: PFN_vkCmdBeginRendering,
    pub cmd_end_rendering: PFN_vkCmdEndRendering,
    pub create_semaphore: PFN_vkCreateSemaphore,
    pub destroy_semaphore: PFN_vkDestroySemaphore,
    pub wait_semaphores: PFN_vkWaitSemaphores,
    pub get_semaphore_counter_value: PFN_vkGetSemaphoreCounterValue,
    pub create_fence: PFN_vkCreateFence,
    pub destroy_fence: PFN_vkDestroyFence,
    pub wait_for_fences: PFN_vkWaitForFences,
    pub reset_fences: PFN_vkResetFences,
    pub create_pipeline_cache: PFN_vkCreatePipelineCache,
    pub destroy_pipeline_cache: PFN_vkDestroyPipelineCache,
}

impl DeviceFns {
    unsafe fn load_opt<T>(
        get_proc: PFN_vkGetDeviceProcAddr,
        device: VkDevice,
        name: &CStr,
    ) -> Option<T> {
        let p = unsafe { get_proc(device, name.as_ptr()) }?;
        Some(unsafe { std::mem::transmute_copy(&p) })
    }

    unsafe fn require<T>(
        get_proc: PFN_vkGetDeviceProcAddr,
        device: VkDevice,
        name: &CStr,
    ) -> Result<T, VkError> {
        unsafe { Self::load_opt(get_proc, device, name) }.ok_or_else(|| {
            VkError::Loader(format!(
                "missing Vulkan device symbol {}",
                name.to_string_lossy()
            ))
        })
    }

    pub unsafe fn load(
        get_proc: PFN_vkGetDeviceProcAddr,
        device: VkDevice,
    ) -> Result<Self, VkError> {
        unsafe {
            Ok(Self {
                destroy_device: Self::require(get_proc, device, c"vkDestroyDevice")?,
                device_wait_idle: Self::require(get_proc, device, c"vkDeviceWaitIdle")?,
                get_device_queue: Self::require(get_proc, device, c"vkGetDeviceQueue")?,
                queue_wait_idle: Self::require(get_proc, device, c"vkQueueWaitIdle")?,
                queue_submit2: Self::require(get_proc, device, c"vkQueueSubmit2")?,
                create_swapchain_khr: Self::load_opt(get_proc, device, c"vkCreateSwapchainKHR"),
                destroy_swapchain_khr: Self::load_opt(get_proc, device, c"vkDestroySwapchainKHR"),
                get_swapchain_images_khr: Self::load_opt(
                    get_proc,
                    device,
                    c"vkGetSwapchainImagesKHR",
                ),
                acquire_next_image_khr: Self::load_opt(
                    get_proc,
                    device,
                    c"vkAcquireNextImageKHR",
                ),
                queue_present_khr: Self::load_opt(get_proc, device, c"vkQueuePresentKHR"),
                create_image_view: Self::require(get_proc, device, c"vkCreateImageView")?,
                destroy_image_view: Self::require(get_proc, device, c"vkDestroyImageView")?,
                create_command_pool: Self::require(get_proc, device, c"vkCreateCommandPool")?,
                destroy_command_pool: Self::require(get_proc, device, c"vkDestroyCommandPool")?,
                allocate_command_buffers: Self::require(
                    get_proc,
                    device,
                    c"vkAllocateCommandBuffers",
                )?,
                reset_command_buffer: Self::require(get_proc, device, c"vkResetCommandBuffer")?,
                begin_command_buffer: Self::require(get_proc, device, c"vkBeginCommandBuffer")?,
                end_command_buffer: Self::require(get_proc, device, c"vkEndCommandBuffer")?,
                cmd_pipeline_barrier2: Self::require(get_proc, device, c"vkCmdPipelineBarrier2")?,
                cmd_begin_rendering: Self::require(get_proc, device, c"vkCmdBeginRendering")?,
                cmd_end_rendering: Self::require(get_proc, device, c"vkCmdEndRendering")?,
                create_semaphore: Self::require(get_proc, device, c"vkCreateSemaphore")?,
                destroy_semaphore: Self::require(get_proc, device, c"vkDestroySemaphore")?,
                wait_semaphores: Self::require(get_proc, device, c"vkWaitSemaphores")?,
                get_semaphore_counter_value: Self::require(
                    get_proc,
                    device,
                    c"vkGetSemaphoreCounterValue",
                )?,
                create_fence: Self::require(get_proc, device, c"vkCreateFence")?,
                destroy_fence: Self::require(get_proc, device, c"vkDestroyFence")?,
                wait_for_fences: Self::require(get_proc, device, c"vkWaitForFences")?,
                reset_fences: Self::require(get_proc, device, c"vkResetFences")?,
                create_pipeline_cache: Self::require(get_proc, device, c"vkCreatePipelineCache")?,
                destroy_pipeline_cache: Self::require(
                    get_proc,
                    device,
                    c"vkDestroyPipelineCache",
                )?,
            })
        }
    }
}
