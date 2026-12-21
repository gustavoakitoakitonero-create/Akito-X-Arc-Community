// SPDX-License-Identifier: GPL-3.0-or-later
//! Physical device detection, capability/extension probing, memory budget
//! classification (10 GiB VRAM cap), and logical `VkDevice` + queue creation
//! tailored for Windows 11 x64 and Intel Arc B580 (Xe2).

use std::collections::HashSet;
use std::ffi::{CString, c_char, c_void};
use std::fmt;
use std::ptr;

use crate::VkError;
use crate::ffi::*;

/// Project operational limits (Windows 11 + Intel Arc B580 12 GB / 32 GB RAM).
pub const OPERATIONAL_VRAM_CAP_BYTES: u64 = 10 * 1024 * 1024 * 1024; // 10 GiB
pub const OPERATIONAL_RAM_CAP_BYTES: u64 = 26 * 1024 * 1024 * 1024; // 26 GiB

/// Human-readable semantic Vulkan version (`major.minor.patch`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct VkVersion {
    pub raw: u32,
}

impl VkVersion {
    pub const fn new(raw: u32) -> Self {
        Self { raw }
    }
    pub const fn major(self) -> u32 {
        vk_api_version_major(self.raw)
    }
    pub const fn minor(self) -> u32 {
        vk_api_version_minor(self.raw)
    }
    pub const fn patch(self) -> u32 {
        vk_api_version_patch(self.raw)
    }
}

impl fmt::Display for VkVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major(), self.minor(), self.patch())
    }
}

/// Hardware & driver identity of the selected physical GPU.
#[derive(Debug, Clone)]
pub struct DeviceIdentity {
    pub name: String,
    pub vendor_id: u32,
    pub device_id: u32,
    pub device_type: VkPhysicalDeviceType,
    pub api_version: VkVersion,
    pub driver_version_raw: u32,
    pub driver_id: u32,
    pub driver_name: String,
    pub driver_info: String,
    pub conformance: [u8; 4],
    pub pipeline_cache_uuid: [u8; VK_UUID_SIZE],
}

impl DeviceIdentity {
    pub fn is_intel(&self) -> bool {
        self.vendor_id == VK_VENDOR_ID_INTEL
    }

    pub fn is_discrete_intel_arc(&self) -> bool {
        self.is_intel() && self.device_type == VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU
    }

    pub fn device_type_label(&self) -> &'static str {
        match self.device_type {
            VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU => "discrete",
            VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU => "integrated",
            VK_PHYSICAL_DEVICE_TYPE_VIRTUAL_GPU => "virtual",
            VK_PHYSICAL_DEVICE_TYPE_CPU => "cpu",
            _ => "other",
        }
    }
}

/// Queue family selection for graphics, dedicated async compute, and async transfer.
#[derive(Debug, Clone, Copy)]
pub struct QueueSelection {
    pub graphics_family: u32,
    pub compute_family: Option<u32>,
    pub transfer_family: Option<u32>,
    pub has_dedicated_compute: bool,
    pub has_dedicated_transfer: bool,
}

/// Memory topology and live budget on the selected GPU.
#[derive(Debug, Clone, Copy)]
pub struct MemoryTopology {
    pub device_local_heap_bytes: u64,
    pub device_local_budget_bytes: u64,
    pub device_local_usage_bytes: u64,
    pub operational_vram_cap_bytes: u64,
    pub system_heap_bytes: u64,
    pub system_budget_bytes: u64,
    pub device_local_type: Option<u32>,
    /// Intel Arc Xe2 ReBAR type (`DEVICE_LOCAL | HOST_VISIBLE | HOST_COHERENT`).
    pub rebar_device_host_type: Option<u32>,
    pub host_upload_type: Option<u32>,
    pub host_readback_type: Option<u32>,
}

/// Probed Vulkan 1.3/1.4 feature and extension matrix (never assumed from GPU family).
#[derive(Debug, Clone, Default)]
pub struct VkCapabilities {
    pub instance_version: Option<VkVersion>,
    pub vulkan_1_3: bool,
    pub vulkan_1_4: bool,
    pub dynamic_rendering: bool,
    pub dynamic_rendering_local_read: bool,
    pub synchronization2: bool,
    pub timeline_semaphore: bool,
    pub descriptor_indexing: bool,
    pub descriptor_buffer: bool,
    pub buffer_device_address: bool,
    pub graphics_pipeline_library: bool,
    pub pipeline_binary: bool,
    pub extended_dynamic_state: bool,
    pub extended_dynamic_state2: bool,
    pub extended_dynamic_state3: bool,
    pub vertex_input_dynamic_state: bool,
    pub color_write_enable: bool,
    pub depth_clip_enable: bool,
    pub shader_object: bool,
    pub subgroup_size: u32,
    pub min_subgroup_size: u32,
    pub max_subgroup_size: u32,
    pub subgroup_size_control: bool,
    pub mesh_shader: bool,
    pub task_shader: bool,
    pub acceleration_structure: bool,
    pub ray_query: bool,
    pub ray_tracing_pipeline: bool,
    pub memory_budget: bool,
    pub memory_priority: bool,
    pub pageable_device_local_memory: bool,
    pub push_descriptor: bool,
    pub mutable_descriptor_type: bool,
    pub robustness2: bool,
    pub maintenance4: bool,
    pub maintenance5: bool,
    pub maintenance6: bool,
    pub swapchain: bool,
    pub swapchain_mutable_format: bool,
    pub swapchain_colorspace: bool,
    pub win32_surface: bool,
    pub full_screen_exclusive: bool,
    pub external_memory_win32: bool,
    pub external_semaphore_win32: bool,
    pub intel_device_info: bool,
    pub scalar_block_layout: bool,
    pub shader_integer_dot_product: bool,
    pub shader_float16: bool,
    pub shader_int8: bool,
    pub max_descriptor_set_sampled_images: u32,
    pub max_push_constants_size: u32,
    pub enabled_instance_extensions: Vec<String>,
    pub enabled_device_extensions: Vec<String>,
}

/// Owned Vulkan instance + selected physical device + logical device + queues + pipeline cache.
pub struct VkContext {
    #[allow(dead_code)]
    pub(crate) lib: VulkanLibrary,
    pub instance: VkInstance,
    pub(crate) instance_fns: InstanceFns,
    pub physical_device: VkPhysicalDevice,
    pub device: VkDevice,
    pub(crate) device_fns: DeviceFns,
    pub identity: DeviceIdentity,
    pub capabilities: VkCapabilities,
    pub queues: QueueSelection,
    pub memory: MemoryTopology,
    pub graphics_queue: VkQueue,
    pub compute_queue: VkQueue,
    pub transfer_queue: VkQueue,
    pub pipeline_cache: VkPipelineCache,
}

// SAFETY: Vulkan handles are owned exclusively by `VkContext`; queue submission
// synchronization is enforced by callers / swapchain ownership.
unsafe impl Send for VkContext {}
unsafe impl Sync for VkContext {}

fn c_char_array_to_string(buf: &[c_char]) -> String {
    let len = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    let bytes: Vec<u8> = buf[..len].iter().map(|&b| b as u8).collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

fn score_physical_device(id: &DeviceIdentity) -> u32 {
    // Prioritize physical discrete Intel Arc GPU (target hardware: Arc B580).
    let mut score = 0u32;
    if id.is_discrete_intel_arc() {
        score += 10_000;
    } else if id.device_type == VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU {
        score += 5_000;
    } else if id.is_intel() {
        score += 2_000;
    } else if id.device_type == VK_PHYSICAL_DEVICE_TYPE_INTEGRATED_GPU {
        score += 1_000;
    }
    if id.api_version.raw >= VK_API_VERSION_1_4 {
        score += 400;
    } else if id.api_version.raw >= VK_API_VERSION_1_3 {
        score += 300;
    }
    score
}

impl VkContext {
    /// Initializes Vulkan, detects the best physical GPU (preferring Intel Arc B580),
    /// probes real extensions/features/memory budget, creates the logical `VkDevice`,
    /// acquires graphics/async-compute/async-transfer queues, and creates a `VkPipelineCache`.
    pub fn new(require_surface: bool) -> Result<Self, VkError> {
        let lib = VulkanLibrary::load()?;

        // 1. Query loader instance version (1.0 fallback if symbol absent).
        let instance_api_raw = unsafe {
            match lib.load_instance_fn::<PFN_vkEnumerateInstanceVersion>(
                ptr::null_mut(),
                c"vkEnumerateInstanceVersion",
            ) {
                Some(func) => {
                    let mut v = VK_API_VERSION_1_0;
                    VkError::check("vkEnumerateInstanceVersion", func(&mut v))?;
                    v
                }
                None => VK_API_VERSION_1_0,
            }
        };
        let instance_version = VkVersion::new(instance_api_raw);
        if instance_api_raw < VK_API_VERSION_1_3 {
            return Err(VkError::Unsupported(format!(
                "Vulkan 1.3+ required, loader reported {instance_version}"
            )));
        }

        // 2. Enumerate available instance extensions.
        let enum_inst_ext: PFN_vkEnumerateInstanceExtensionProperties = unsafe {
            lib.require_instance_fn(ptr::null_mut(), c"vkEnumerateInstanceExtensionProperties")?
        };
        let mut ext_count = 0u32;
        VkError::check(
            "vkEnumerateInstanceExtensionProperties(count)",
            unsafe { enum_inst_ext(ptr::null(), &mut ext_count, ptr::null_mut()) },
        )?;
        let mut inst_ext_props = vec![VkExtensionProperties::default(); ext_count as usize];
        if ext_count > 0 {
            VkError::check(
                "vkEnumerateInstanceExtensionProperties(list)",
                unsafe { enum_inst_ext(ptr::null(), &mut ext_count, inst_ext_props.as_mut_ptr()) },
            )?;
        }
        let avail_inst_exts: HashSet<String> = inst_ext_props
            .iter()
            .map(|p| p.name().to_string())
            .collect();

        let has_surface = avail_inst_exts.contains("VK_KHR_surface");
        let has_win32_surface = avail_inst_exts.contains("VK_KHR_win32_surface");
        let has_colorspace = avail_inst_exts.contains("VK_EXT_swapchain_colorspace");
        let _has_surface_caps2 = avail_inst_exts.contains("VK_KHR_get_surface_capabilities2");

        if require_surface && (!has_surface || !has_win32_surface) {
            return Err(VkError::Unsupported(
                "VK_KHR_surface / VK_KHR_win32_surface not available on host loader".into(),
            ));
        }

        let mut enabled_inst_names: Vec<CString> = Vec::new();
        for name in [
            "VK_KHR_surface",
            "VK_KHR_win32_surface",
            "VK_EXT_swapchain_colorspace",
            "VK_KHR_get_surface_capabilities2",
        ] {
            if avail_inst_exts.contains(name) {
                enabled_inst_names.push(CString::new(name).expect("static ASCII extension"));
            }
        }
        let enabled_inst_ptrs: Vec<*const c_char> =
            enabled_inst_names.iter().map(|s| s.as_ptr()).collect();

        // 3. Create VkInstance requesting Vulkan 1.4 when loader supports it (else 1.3).
        let requested_api = if instance_api_raw >= VK_API_VERSION_1_4 {
            VK_API_VERSION_1_4
        } else {
            VK_API_VERSION_1_3
        };
        let app_info = VkApplicationInfo {
            sType: VK_STRUCTURE_TYPE_APPLICATION_INFO,
            pNext: ptr::null(),
            pApplicationName: c"Akito X ARC".as_ptr(),
            applicationVersion: vk_make_api_version(0, 0, 6, 1),
            pEngineName: c"AkitoXArc-Vulkan".as_ptr(),
            engineVersion: vk_make_api_version(0, 0, 1, 0),
            apiVersion: requested_api,
        };
        let inst_ci = VkInstanceCreateInfo {
            sType: VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO,
            pNext: ptr::null(),
            flags: 0,
            pApplicationInfo: &app_info,
            enabledLayerCount: 0,
            ppEnabledLayerNames: ptr::null(),
            enabledExtensionCount: enabled_inst_ptrs.len() as u32,
            ppEnabledExtensionNames: enabled_inst_ptrs.as_ptr(),
        };
        let create_instance: PFN_vkCreateInstance =
            unsafe { lib.require_instance_fn(ptr::null_mut(), c"vkCreateInstance")? };
        let mut instance: VkInstance = ptr::null_mut();
        VkError::check("vkCreateInstance", unsafe {
            create_instance(&inst_ci, ptr::null(), &mut instance)
        })?;

        let instance_fns = match unsafe { InstanceFns::load(&lib, instance) } {
            Ok(fns) => fns,
            Err(e) => {
                if let Some(destroy) = unsafe {
                    lib.load_instance_fn::<PFN_vkDestroyInstance>(instance, c"vkDestroyInstance")
                } {
                    unsafe { destroy(instance, ptr::null()) };
                }
                return Err(e);
            }
        };

        let result = Self::init_device(
            lib,
            instance,
            instance_fns,
            instance_version,
            enabled_inst_names
                .into_iter()
                .map(|s| s.to_string_lossy().into_owned())
                .collect(),
            has_win32_surface && has_surface,
            has_colorspace,
            require_surface,
        );
        result
    }

    #[allow(clippy::too_many_arguments)]
    fn init_device(
        lib: VulkanLibrary,
        instance: VkInstance,
        instance_fns: InstanceFns,
        instance_version: VkVersion,
        enabled_instance_extensions: Vec<String>,
        win32_surface: bool,
        swapchain_colorspace: bool,
        require_surface: bool,
    ) -> Result<Self, VkError> {
        let cleanup_instance = |fns: &InstanceFns| {
            unsafe { (fns.destroy_instance)(instance, ptr::null()) };
        };

        // 4. Enumerate physical devices and pick the highest-scoring GPU (Intel Arc B580 first).
        let mut dev_count = 0u32;
        if let Err(e) = VkError::check("vkEnumeratePhysicalDevices(count)", unsafe {
            (instance_fns.enumerate_physical_devices)(instance, &mut dev_count, ptr::null_mut())
        }) {
            cleanup_instance(&instance_fns);
            return Err(e);
        }
        if dev_count == 0 {
            cleanup_instance(&instance_fns);
            return Err(VkError::Unsupported("no Vulkan physical devices found".into()));
        }
        let mut physicals = vec![ptr::null_mut(); dev_count as usize];
        if let Err(e) = VkError::check("vkEnumeratePhysicalDevices(list)", unsafe {
            (instance_fns.enumerate_physical_devices)(
                instance,
                &mut dev_count,
                physicals.as_mut_ptr(),
            )
        }) {
            cleanup_instance(&instance_fns);
            return Err(e);
        }

        let mut best: Option<(u32, VkPhysicalDevice, DeviceIdentity, u32, u32, u32, u32, u32)> =
            None;
        for &phys in &physicals {
            let mut driver_props = VkPhysicalDeviceDriverProperties::default();
            let mut subgroup_props = VkPhysicalDeviceSubgroupProperties::default();
            let mut subgroup_ctrl_props = VkPhysicalDeviceSubgroupSizeControlProperties::default();
            subgroup_props.pNext = (&mut subgroup_ctrl_props as *mut _) as *mut c_void;
            driver_props.pNext = (&mut subgroup_props as *mut _) as *mut c_void;

            let mut props2 = VkPhysicalDeviceProperties2::default();
            props2.pNext = (&mut driver_props as *mut _) as *mut c_void;
            unsafe {
                (instance_fns.get_physical_device_properties2)(phys, &mut props2);
            }
            let p = &props2.properties;
            let id = DeviceIdentity {
                name: c_char_array_to_string(&p.deviceName),
                vendor_id: p.vendorID,
                device_id: p.deviceID,
                device_type: p.deviceType,
                api_version: VkVersion::new(p.apiVersion),
                driver_version_raw: p.driverVersion,
                driver_id: driver_props.driverID,
                driver_name: c_char_array_to_string(&driver_props.driverName),
                driver_info: c_char_array_to_string(&driver_props.driverInfo),
                conformance: [
                    driver_props.conformanceVersion.major,
                    driver_props.conformanceVersion.minor,
                    driver_props.conformanceVersion.subminor,
                    driver_props.conformanceVersion.patch,
                ],
                pipeline_cache_uuid: p.pipelineCacheUUID,
            };
            let score = score_physical_device(&id);
            if best.as_ref().is_none_or(|b| score > b.0) {
                best = Some((
                    score,
                    phys,
                    id,
                    subgroup_props.subgroupSize,
                    subgroup_ctrl_props.minSubgroupSize,
                    subgroup_ctrl_props.maxSubgroupSize,
                    p.limits.maxDescriptorSetSampledImages,
                    p.limits.maxPushConstantsSize,
                ));
            }
        }

        let (
            _,
            physical_device,
            identity,
            subgroup_size,
            min_subgroup_size,
            max_subgroup_size,
            max_sampled_images,
            max_push_constants_size,
        ) = best.expect("non-empty physical device list");

        if identity.api_version.raw < VK_API_VERSION_1_3 {
            cleanup_instance(&instance_fns);
            return Err(VkError::Unsupported(format!(
                "{} reports Vulkan {}, but Vulkan 1.3+ is required",
                identity.name, identity.api_version
            )));
        }

        // 5. Enumerate device extensions actually supported by this physical GPU.
        let mut dev_ext_count = 0u32;
        if let Err(e) = VkError::check("vkEnumerateDeviceExtensionProperties(count)", unsafe {
            (instance_fns.enumerate_device_extension_properties)(
                physical_device,
                ptr::null(),
                &mut dev_ext_count,
                ptr::null_mut(),
            )
        }) {
            cleanup_instance(&instance_fns);
            return Err(e);
        }
        let mut dev_ext_props = vec![VkExtensionProperties::default(); dev_ext_count as usize];
        if dev_ext_count > 0 {
            if let Err(e) = VkError::check("vkEnumerateDeviceExtensionProperties(list)", unsafe {
                (instance_fns.enumerate_device_extension_properties)(
                    physical_device,
                    ptr::null(),
                    &mut dev_ext_count,
                    dev_ext_props.as_mut_ptr(),
                )
            }) {
                cleanup_instance(&instance_fns);
                return Err(e);
            }
        }
        let avail_dev_exts: HashSet<String> = dev_ext_props
            .iter()
            .map(|p| p.name().to_string())
            .collect();
        let has_ext = |name: &str| avail_dev_exts.contains(name);

        if require_surface && !has_ext("VK_KHR_swapchain") {
            cleanup_instance(&instance_fns);
            return Err(VkError::Unsupported(format!(
                "{} does not expose VK_KHR_swapchain",
                identity.name
            )));
        }

        // 6. Probe core + Vulkan 1.2/1.3/1.4 + optional extension features.
        let is_vk14 = identity.api_version.raw >= VK_API_VERSION_1_4;
        let mut f12 = VkPhysicalDeviceVulkan12Features::default();
        let mut f13 = VkPhysicalDeviceVulkan13Features::default();
        let mut f14 = VkPhysicalDeviceVulkan14Features::default();
        let mut f_mesh = VkPhysicalDeviceMeshShaderFeaturesEXT::default();
        let mut f_desc_buf = VkPhysicalDeviceDescriptorBufferFeaturesEXT::default();
        let mut f_gpl = VkPhysicalDeviceGraphicsPipelineLibraryFeaturesEXT::default();
        let mut f_as = VkPhysicalDeviceAccelerationStructureFeaturesKHR::default();
        let mut f_rq = VkPhysicalDeviceRayQueryFeaturesKHR::default();
        let mut f_rt = VkPhysicalDeviceRayTracingPipelineFeaturesKHR::default();

        // Build query pNext chain strictly with structs supported by the device.
        let mut head: *mut c_void = ptr::null_mut();
        macro_rules! push_query {
            ($var:ident) => {
                $var.pNext = head;
                head = (&mut $var as *mut _) as *mut c_void;
            };
        }
        if has_ext("VK_KHR_ray_tracing_pipeline") {
            push_query!(f_rt);
        }
        if has_ext("VK_KHR_ray_query") {
            push_query!(f_rq);
        }
        if has_ext("VK_KHR_acceleration_structure") {
            push_query!(f_as);
        }
        if has_ext("VK_EXT_graphics_pipeline_library") {
            push_query!(f_gpl);
        }
        if has_ext("VK_EXT_descriptor_buffer") {
            push_query!(f_desc_buf);
        }
        if has_ext("VK_EXT_mesh_shader") {
            push_query!(f_mesh);
        }
        if is_vk14 {
            push_query!(f14);
        }
        push_query!(f13);
        push_query!(f12);

        let mut features2 = VkPhysicalDeviceFeatures2::default();
        features2.pNext = head;
        unsafe {
            (instance_fns.get_physical_device_features2)(physical_device, &mut features2);
        }

        // Verify mandatory Vulkan 1.3 baseline features.
        for (name, flag) in [
            ("synchronization2", f13.synchronization2),
            ("dynamicRendering", f13.dynamicRendering),
            ("timelineSemaphore", f12.timelineSemaphore),
            ("bufferDeviceAddress", f12.bufferDeviceAddress),
            ("descriptorIndexing", f12.descriptorIndexing),
            ("maintenance4", f13.maintenance4),
        ] {
            if flag == VK_FALSE {
                cleanup_instance(&instance_fns);
                return Err(VkError::Unsupported(format!(
                    "{} lacks mandatory Vulkan 1.3 feature `{name}`",
                    identity.name
                )));
            }
        }

        // 7. Enumerate queue families (graphics + optional dedicated compute & transfer).
        let mut qf_count = 0u32;
        unsafe {
            (instance_fns.get_physical_device_queue_family_properties)(
                physical_device,
                &mut qf_count,
                ptr::null_mut(),
            );
        }
        let mut qf_props = vec![VkQueueFamilyProperties::default(); qf_count as usize];
        if qf_count > 0 {
            unsafe {
                (instance_fns.get_physical_device_queue_family_properties)(
                    physical_device,
                    &mut qf_count,
                    qf_props.as_mut_ptr(),
                );
            }
        }

        let graphics_family = qf_props
            .iter()
            .enumerate()
            .find_map(|(i, q)| {
                (q.queueCount > 0 && (q.queueFlags & VK_QUEUE_GRAPHICS_BIT) != 0).then_some(i as u32)
            })
            .ok_or_else(|| {
                cleanup_instance(&instance_fns);
                VkError::Unsupported("no graphics-capable Vulkan queue family".into())
            })?;

        let dedicated_compute = qf_props.iter().enumerate().find_map(|(i, q)| {
            (i as u32 != graphics_family
                && q.queueCount > 0
                && (q.queueFlags & VK_QUEUE_COMPUTE_BIT) != 0
                && (q.queueFlags & VK_QUEUE_GRAPHICS_BIT) == 0)
                .then_some(i as u32)
        });

        let dedicated_transfer = qf_props.iter().enumerate().find_map(|(i, q)| {
            (i as u32 != graphics_family
                && Some(i as u32) != dedicated_compute
                && q.queueCount > 0
                && (q.queueFlags & VK_QUEUE_TRANSFER_BIT) != 0
                && (q.queueFlags & (VK_QUEUE_GRAPHICS_BIT | VK_QUEUE_COMPUTE_BIT)) == 0)
                .then_some(i as u32)
        });

        let queues = QueueSelection {
            graphics_family,
            compute_family: dedicated_compute.or(Some(graphics_family)),
            transfer_family: dedicated_transfer.or(Some(graphics_family)),
            has_dedicated_compute: dedicated_compute.is_some(),
            has_dedicated_transfer: dedicated_transfer.is_some(),
        };

        // 8. Query memory heaps, ReBAR type, and live VK_EXT_memory_budget.
        let has_mem_budget = has_ext("VK_EXT_memory_budget");
        let mut mem_budget = VkPhysicalDeviceMemoryBudgetPropertiesEXT::default();
        let mut mem_props2 = VkPhysicalDeviceMemoryProperties2::default();
        if has_mem_budget {
            mem_props2.pNext = (&mut mem_budget as *mut _) as *mut c_void;
        }
        unsafe {
            (instance_fns.get_physical_device_memory_properties2)(physical_device, &mut mem_props2);
        }
        let memory = classify_memory(&mem_props2.memoryProperties, has_mem_budget.then_some(&mem_budget));

        // 9. Select verified device extensions to enable on VkDevice.
        let candidate_exts = [
            "VK_KHR_swapchain",
            "VK_KHR_swapchain_mutable_format",
            "VK_EXT_memory_budget",
            "VK_EXT_memory_priority",
            "VK_EXT_pageable_device_local_memory",
            "VK_EXT_graphics_pipeline_library",
            "VK_KHR_pipeline_library",
            "VK_EXT_extended_dynamic_state",
            "VK_EXT_extended_dynamic_state2",
            "VK_EXT_extended_dynamic_state3",
            "VK_EXT_vertex_input_dynamic_state",
            "VK_EXT_color_write_enable",
            "VK_EXT_depth_clip_enable",
            "VK_EXT_descriptor_buffer",
            "VK_KHR_push_descriptor",
            "VK_EXT_mutable_descriptor_type",
            "VK_EXT_robustness2",
            "VK_EXT_mesh_shader",
            "VK_KHR_deferred_host_operations",
            "VK_KHR_acceleration_structure",
            "VK_KHR_ray_query",
            "VK_KHR_ray_tracing_pipeline",
            "VK_KHR_ray_tracing_maintenance1",
            "VK_KHR_external_memory_win32",
            "VK_KHR_external_semaphore_win32",
        ];
        let mut enabled_dev_cstrs: Vec<CString> = Vec::new();
        for name in candidate_exts {
            if has_ext(name) {
                enabled_dev_cstrs.push(CString::new(name).expect("static ASCII extension"));
            }
        }
        let enabled_dev_ptrs: Vec<*const c_char> =
            enabled_dev_cstrs.iter().map(|s| s.as_ptr()).collect();

        // 10. Prepare queue create infos (deduplicated by family index).
        let priority = 1.0f32;
        let mut unique_families = vec![graphics_family];
        if let Some(c) = dedicated_compute {
            unique_families.push(c);
        }
        if let Some(t) = dedicated_transfer {
            unique_families.push(t);
        }
        let queue_cis: Vec<VkDeviceQueueCreateInfo> = unique_families
            .iter()
            .map(|&family| VkDeviceQueueCreateInfo {
                sType: VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO,
                pNext: ptr::null(),
                flags: 0,
                queueFamilyIndex: family,
                queueCount: 1,
                pQueuePriorities: &priority,
            })
            .collect();

        // Enable verified core + Vulkan 1.2 + Vulkan 1.3 (+ 1.4 when supported) features.
        let mut en_core = VkPhysicalDeviceFeatures::default();
        en_core.samplerAnisotropy = features2.features.samplerAnisotropy;
        en_core.multiDrawIndirect = features2.features.multiDrawIndirect;
        en_core.drawIndirectFirstInstance = features2.features.drawIndirectFirstInstance;
        en_core.depthClamp = features2.features.depthClamp;
        en_core.fillModeNonSolid = features2.features.fillModeNonSolid;
        en_core.independentBlend = features2.features.independentBlend;
        en_core.fragmentStoresAndAtomics = features2.features.fragmentStoresAndAtomics;
        en_core.vertexPipelineStoresAndAtomics = features2.features.vertexPipelineStoresAndAtomics;
        en_core.shaderStorageImageReadWithoutFormat =
            features2.features.shaderStorageImageReadWithoutFormat;
        en_core.shaderStorageImageWriteWithoutFormat =
            features2.features.shaderStorageImageWriteWithoutFormat;
        en_core.shaderInt64 = features2.features.shaderInt64;
        en_core.shaderInt16 = features2.features.shaderInt16;
        en_core.shaderFloat64 = features2.features.shaderFloat64;
        en_core.textureCompressionBC = features2.features.textureCompressionBC;
        en_core.imageCubeArray = features2.features.imageCubeArray;
        en_core.fullDrawIndexUint32 = features2.features.fullDrawIndexUint32;

        let mut en_12 = VkPhysicalDeviceVulkan12Features::default();
        en_12.descriptorIndexing = f12.descriptorIndexing;
        en_12.runtimeDescriptorArray = f12.runtimeDescriptorArray;
        en_12.descriptorBindingPartiallyBound = f12.descriptorBindingPartiallyBound;
        en_12.descriptorBindingUpdateUnusedWhilePending =
            f12.descriptorBindingUpdateUnusedWhilePending;
        en_12.descriptorBindingSampledImageUpdateAfterBind =
            f12.descriptorBindingSampledImageUpdateAfterBind;
        en_12.descriptorBindingStorageImageUpdateAfterBind =
            f12.descriptorBindingStorageImageUpdateAfterBind;
        en_12.descriptorBindingStorageBufferUpdateAfterBind =
            f12.descriptorBindingStorageBufferUpdateAfterBind;
        en_12.descriptorBindingUniformBufferUpdateAfterBind =
            f12.descriptorBindingUniformBufferUpdateAfterBind;
        en_12.shaderSampledImageArrayNonUniformIndexing =
            f12.shaderSampledImageArrayNonUniformIndexing;
        en_12.shaderStorageBufferArrayNonUniformIndexing =
            f12.shaderStorageBufferArrayNonUniformIndexing;
        en_12.shaderStorageImageArrayNonUniformIndexing =
            f12.shaderStorageImageArrayNonUniformIndexing;
        en_12.scalarBlockLayout = f12.scalarBlockLayout;
        en_12.timelineSemaphore = f12.timelineSemaphore;
        en_12.bufferDeviceAddress = f12.bufferDeviceAddress;
        en_12.shaderFloat16 = f12.shaderFloat16;
        en_12.shaderInt8 = f12.shaderInt8;
        en_12.storageBuffer8BitAccess = f12.storageBuffer8BitAccess;
        en_12.uniformAndStorageBuffer8BitAccess = f12.uniformAndStorageBuffer8BitAccess;
        en_12.vulkanMemoryModel = f12.vulkanMemoryModel;
        en_12.vulkanMemoryModelDeviceScope = f12.vulkanMemoryModelDeviceScope;
        en_12.drawIndirectCount = f12.drawIndirectCount;
        en_12.hostQueryReset = f12.hostQueryReset;

        let mut en_13 = VkPhysicalDeviceVulkan13Features::default();
        en_13.synchronization2 = f13.synchronization2;
        en_13.dynamicRendering = f13.dynamicRendering;
        en_13.maintenance4 = f13.maintenance4;
        en_13.subgroupSizeControl = f13.subgroupSizeControl;
        en_13.computeFullSubgroups = f13.computeFullSubgroups;
        en_13.shaderIntegerDotProduct = f13.shaderIntegerDotProduct;
        en_13.pipelineCreationCacheControl = f13.pipelineCreationCacheControl;

        let mut en_14 = VkPhysicalDeviceVulkan14Features::default();
        en_14.dynamicRenderingLocalRead = f14.dynamicRenderingLocalRead;
        en_14.maintenance5 = f14.maintenance5;
        en_14.maintenance6 = f14.maintenance6;
        en_14.pushDescriptor = f14.pushDescriptor;
        en_14.indexTypeUint8 = f14.indexTypeUint8;

        let mut en_gpl = VkPhysicalDeviceGraphicsPipelineLibraryFeaturesEXT::default();
        en_gpl.graphicsPipelineLibrary = f_gpl.graphicsPipelineLibrary;

        let mut en_mesh = VkPhysicalDeviceMeshShaderFeaturesEXT::default();
        en_mesh.taskShader = f_mesh.taskShader;
        en_mesh.meshShader = f_mesh.meshShader;

        let mut en_head: *mut c_void = ptr::null_mut();
        macro_rules! push_enable {
            ($var:ident) => {
                $var.pNext = en_head;
                en_head = (&mut $var as *mut _) as *mut c_void;
            };
        }
        if has_ext("VK_EXT_mesh_shader") && f_mesh.meshShader == VK_TRUE {
            push_enable!(en_mesh);
        }
        if has_ext("VK_EXT_graphics_pipeline_library") && f_gpl.graphicsPipelineLibrary == VK_TRUE {
            push_enable!(en_gpl);
        }
        if is_vk14 {
            push_enable!(en_14);
        }
        push_enable!(en_13);
        push_enable!(en_12);

        let mut en_features2 = VkPhysicalDeviceFeatures2 {
            sType: VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FEATURES_2,
            pNext: en_head,
            features: en_core,
        };

        let dev_ci = VkDeviceCreateInfo {
            sType: VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO,
            pNext: (&mut en_features2 as *mut _) as *const c_void,
            flags: 0,
            queueCreateInfoCount: queue_cis.len() as u32,
            pQueueCreateInfos: queue_cis.as_ptr(),
            enabledLayerCount: 0,
            ppEnabledLayerNames: ptr::null(),
            enabledExtensionCount: enabled_dev_ptrs.len() as u32,
            ppEnabledExtensionNames: enabled_dev_ptrs.as_ptr(),
            pEnabledFeatures: ptr::null(), // Features provided via VkPhysicalDeviceFeatures2 in pNext
        };

        let mut device: VkDevice = ptr::null_mut();
        if let Err(e) = VkError::check("vkCreateDevice", unsafe {
            (instance_fns.create_device)(physical_device, &dev_ci, ptr::null(), &mut device)
        }) {
            cleanup_instance(&instance_fns);
            return Err(e);
        }

        let device_fns = match unsafe { DeviceFns::load(instance_fns.get_device_proc_addr, device) }
        {
            Ok(fns) => fns,
            Err(e) => {
                if let Some(destroy_dev) = unsafe {
                    (instance_fns.get_device_proc_addr)(device, c"vkDestroyDevice".as_ptr())
                } {
                    let destroy_dev: PFN_vkDestroyDevice =
                        unsafe { std::mem::transmute_copy(&destroy_dev) };
                    unsafe { destroy_dev(device, ptr::null()) };
                }
                cleanup_instance(&instance_fns);
                return Err(e);
            }
        };

        // 11. Fetch logical queues.
        let mut graphics_queue: VkQueue = ptr::null_mut();
        unsafe {
            (device_fns.get_device_queue)(device, graphics_family, 0, &mut graphics_queue);
        }
        let compute_queue = if let Some(cf) = dedicated_compute {
            let mut q = ptr::null_mut();
            unsafe { (device_fns.get_device_queue)(device, cf, 0, &mut q) };
            q
        } else {
            graphics_queue
        };
        let transfer_queue = if let Some(tf) = dedicated_transfer {
            let mut q = ptr::null_mut();
            unsafe { (device_fns.get_device_queue)(device, tf, 0, &mut q) };
            q
        } else {
            graphics_queue
        };

        // 12. Native VkPipelineCache. Never read the D3D12/vkd3d blob trees.
        let initial = crate::cache::load(&identity).unwrap_or_default();
        let mut cache_ci = VkPipelineCacheCreateInfo {
            sType: VK_STRUCTURE_TYPE_PIPELINE_CACHE_CREATE_INFO,
            pNext: ptr::null(),
            flags: 0,
            initialDataSize: initial.len(),
            pInitialData: if initial.is_empty() { ptr::null() } else { initial.as_ptr().cast() },
        };
        let mut pipeline_cache: VkPipelineCache = VK_NULL_HANDLE;
        let create = |ci: &VkPipelineCacheCreateInfo, output: &mut VkPipelineCache| unsafe {
            (device_fns.create_pipeline_cache)(device, ci, ptr::null(), output)
        };
        let mut result = create(&cache_ci, &mut pipeline_cache);
        if result != VK_SUCCESS && !initial.is_empty() {
            tracing::warn!(result, "Native pipeline cache rejected, retrying empty");
            cache_ci.initialDataSize = 0;
            cache_ci.pInitialData = ptr::null();
            result = create(&cache_ci, &mut pipeline_cache);
        }
        tracing::info!(initial_bytes = cache_ci.initialDataSize, result, "Native VkPipelineCache");
        if let Err(e) = VkError::check("vkCreatePipelineCache", result) {
            unsafe { (device_fns.destroy_device)(device, ptr::null()) };
            cleanup_instance(&instance_fns);
            return Err(e);
        }

        let capabilities = VkCapabilities {
            instance_version: Some(instance_version),
            vulkan_1_3: identity.api_version.raw >= VK_API_VERSION_1_3,
            vulkan_1_4: is_vk14,
            dynamic_rendering: f13.dynamicRendering == VK_TRUE,
            dynamic_rendering_local_read: f14.dynamicRenderingLocalRead == VK_TRUE
                || has_ext("VK_KHR_dynamic_rendering_local_read"),
            synchronization2: f13.synchronization2 == VK_TRUE,
            timeline_semaphore: f12.timelineSemaphore == VK_TRUE,
            descriptor_indexing: f12.descriptorIndexing == VK_TRUE,
            descriptor_buffer: f_desc_buf.descriptorBuffer == VK_TRUE,
            buffer_device_address: f12.bufferDeviceAddress == VK_TRUE,
            graphics_pipeline_library: f_gpl.graphicsPipelineLibrary == VK_TRUE,
            pipeline_binary: has_ext("VK_KHR_pipeline_binary"),
            extended_dynamic_state: has_ext("VK_EXT_extended_dynamic_state"),
            extended_dynamic_state2: has_ext("VK_EXT_extended_dynamic_state2"),
            extended_dynamic_state3: has_ext("VK_EXT_extended_dynamic_state3"),
            vertex_input_dynamic_state: has_ext("VK_EXT_vertex_input_dynamic_state"),
            color_write_enable: has_ext("VK_EXT_color_write_enable"),
            depth_clip_enable: has_ext("VK_EXT_depth_clip_enable"),
            shader_object: has_ext("VK_EXT_shader_object"),
            subgroup_size,
            min_subgroup_size,
            max_subgroup_size,
            subgroup_size_control: f13.subgroupSizeControl == VK_TRUE,
            mesh_shader: f_mesh.meshShader == VK_TRUE,
            task_shader: f_mesh.taskShader == VK_TRUE,
            acceleration_structure: f_as.accelerationStructure == VK_TRUE,
            ray_query: f_rq.rayQuery == VK_TRUE,
            ray_tracing_pipeline: f_rt.rayTracingPipeline == VK_TRUE,
            memory_budget: has_mem_budget,
            memory_priority: has_ext("VK_EXT_memory_priority"),
            pageable_device_local_memory: has_ext("VK_EXT_pageable_device_local_memory"),
            push_descriptor: f14.pushDescriptor == VK_TRUE || has_ext("VK_KHR_push_descriptor"),
            mutable_descriptor_type: has_ext("VK_EXT_mutable_descriptor_type"),
            robustness2: has_ext("VK_EXT_robustness2"),
            maintenance4: f13.maintenance4 == VK_TRUE,
            maintenance5: f14.maintenance5 == VK_TRUE || has_ext("VK_KHR_maintenance5"),
            maintenance6: f14.maintenance6 == VK_TRUE || has_ext("VK_KHR_maintenance6"),
            swapchain: has_ext("VK_KHR_swapchain"),
            swapchain_mutable_format: has_ext("VK_KHR_swapchain_mutable_format"),
            swapchain_colorspace,
            win32_surface,
            full_screen_exclusive: has_ext("VK_EXT_full_screen_exclusive"),
            external_memory_win32: has_ext("VK_KHR_external_memory_win32"),
            external_semaphore_win32: has_ext("VK_KHR_external_semaphore_win32"),
            intel_device_info: has_ext("VK_INTEL_device_info"),
            scalar_block_layout: f12.scalarBlockLayout == VK_TRUE,
            shader_integer_dot_product: f13.shaderIntegerDotProduct == VK_TRUE,
            shader_float16: f12.shaderFloat16 == VK_TRUE,
            shader_int8: f12.shaderInt8 == VK_TRUE,
            max_descriptor_set_sampled_images: max_sampled_images,
            max_push_constants_size,
            enabled_instance_extensions,
            enabled_device_extensions: enabled_dev_cstrs
                .into_iter()
                .map(|s| s.to_string_lossy().into_owned())
                .collect(),
        };

        tracing::info!(
            gpu = %identity.name,
            vendor = format_args!("0x{:04X}", identity.vendor_id),
            device = format_args!("0x{:04X}", identity.device_id),
            api = %identity.api_version,
            driver = %identity.driver_info,
            gpl = capabilities.graphics_pipeline_library,
            mesh = capabilities.mesh_shader,
            ray_query = capabilities.ray_query,
            desc_buf = capabilities.descriptor_buffer,
            rebar = memory.rebar_device_host_type.is_some(),
            vram_cap_mib = memory.operational_vram_cap_bytes / (1024 * 1024),
            "Vulkan backend initialized (VK01)"
        );

        Ok(Self {
            lib,
            instance,
            instance_fns,
            physical_device,
            device,
            device_fns,
            identity,
            capabilities,
            queues,
            memory,
            graphics_queue,
            compute_queue,
            transfer_queue,
            pipeline_cache,
        })
    }

    pub fn wait_idle(&self) -> Result<(), VkError> {
        VkError::check("vkDeviceWaitIdle", unsafe {
            (self.device_fns.device_wait_idle)(self.device)
        })
    }
}

impl Drop for VkContext {
    fn drop(&mut self) {
        unsafe {
            let _ = (self.device_fns.device_wait_idle)(self.device);
            if self.pipeline_cache != VK_NULL_HANDLE {
                (self.device_fns.destroy_pipeline_cache)(
                    self.device,
                    self.pipeline_cache,
                    ptr::null(),
                );
            }
            (self.device_fns.destroy_device)(self.device, ptr::null());
            (self.instance_fns.destroy_instance)(self.instance, ptr::null());
        }
    }
}

fn classify_memory(
    props: &VkPhysicalDeviceMemoryProperties,
    budget: Option<&VkPhysicalDeviceMemoryBudgetPropertiesEXT>,
) -> MemoryTopology {
    let mut device_local_heap = 0u64;
    let mut device_local_budget = 0u64;
    let mut device_local_usage = 0u64;
    let mut system_heap = 0u64;
    let mut system_budget = 0u64;

    for i in 0..(props.memoryHeapCount as usize).min(VK_MAX_MEMORY_HEAPS) {
        let h = props.memoryHeaps[i];
        let b = budget.map(|mb| mb.heapBudget[i]).unwrap_or(h.size);
        let u = budget.map(|mb| mb.heapUsage[i]).unwrap_or(0);
        if (h.flags & VK_MEMORY_HEAP_DEVICE_LOCAL_BIT) != 0 {
            if h.size > device_local_heap {
                device_local_heap = h.size;
                device_local_budget = b;
                device_local_usage = u;
            }
        } else if h.size > system_heap {
            system_heap = h.size;
            system_budget = b;
        }
    }

    let mut device_local_type = None;
    let mut rebar_device_host_type = None;
    let mut host_upload_type = None;
    let mut host_readback_type = None;

    for i in 0..(props.memoryTypeCount as usize).min(VK_MAX_MEMORY_TYPES) {
        let flags = props.memoryTypes[i].propertyFlags;
        let is_dev = (flags & VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT) != 0;
        let is_vis = (flags & VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT) != 0;
        let is_coh = (flags & VK_MEMORY_PROPERTY_HOST_COHERENT_BIT) != 0;
        let is_cached = (flags & VK_MEMORY_PROPERTY_HOST_CACHED_BIT) != 0;

        if is_dev && !is_vis && device_local_type.is_none() {
            device_local_type = Some(i as u32);
        }
        if is_dev && is_vis && is_coh && rebar_device_host_type.is_none() {
            rebar_device_host_type = Some(i as u32);
        }
        if !is_dev && is_vis && is_coh && !is_cached && host_upload_type.is_none() {
            host_upload_type = Some(i as u32);
        }
        if !is_dev && is_vis && is_coh && is_cached && host_readback_type.is_none() {
            host_readback_type = Some(i as u32);
        }
    }

    let effective_budget = if device_local_budget > 0 {
        device_local_budget
    } else {
        device_local_heap
    };

    MemoryTopology {
        device_local_heap_bytes: device_local_heap,
        device_local_budget_bytes: effective_budget,
        device_local_usage_bytes: device_local_usage,
        operational_vram_cap_bytes: effective_budget.min(OPERATIONAL_VRAM_CAP_BYTES),
        system_heap_bytes: system_heap,
        system_budget_bytes: system_budget,
        device_local_type,
        rebar_device_host_type,
        host_upload_type,
        host_readback_type,
    }
}
