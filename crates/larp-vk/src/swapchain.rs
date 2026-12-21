// SPDX-License-Identifier: GPL-3.0-or-later
//! Win32 surface (`VK_KHR_win32_surface`), swapchain (`VK_KHR_swapchain`),
//! and Vulkan 1.3 `synchronization2` + `dynamicRendering` + Timeline Semaphore
//! frame presentation (VK01).
//!
//! Strictly base frames only (`crate::BASE_FRAMES_ONLY == true`): no Frame
//! Generation, no Multi Frame Generation, no synthetic frames.

use std::ptr;

use windows_sys::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassW, UnregisterClassW, WNDCLASSW,
    GetClientRect, SetWindowPos, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOZORDER, WS_POPUP,
};

use crate::device::VkContext;
use crate::ffi::*;
use crate::VkError;

const FRAMES_IN_FLIGHT: usize = 2;

/// Summary returned after presenting one or more frames through the Vulkan swapchain.
#[derive(Debug, Clone)]
pub struct SwapchainPresentReport {
    pub width: u32,
    pub height: u32,
    pub image_count: u32,
    pub format: VkFormat,
    pub present_mode: VkPresentModeKHR,
    pub frames_presented: u64,
    pub timeline_value_reached: u64,
}

// See VkSwapchainCreateInfoKHR::oldSwapchain. Images become usable
// only after recreation successfully sets up every view and semaphore.
fn finish_replacement(
    current: &mut VkSwapchainKHR,
    images: &mut Vec<VkImage>,
    result: VkResult,
    new_chain: VkSwapchainKHR,
    retire: impl FnOnce(VkSwapchainKHR),
) -> Result<(), VkError> {
    images.clear();
    let old = std::mem::replace(current, VK_NULL_HANDLE);
    if old != VK_NULL_HANDLE {
        retire(old);
    }
    VkError::check("vkCreateSwapchainKHR", result)?;
    *current = new_chain;
    Ok(())
}

fn finish_present(images: &mut Vec<VkImage>, result: VkResult) -> Result<(), VkError> {
    if matches!(result, VK_SUCCESS | VK_SUBOPTIMAL_KHR) {
        return Ok(());
    }
    images.clear();
    Err(VkError::Vulkan("vkQueuePresentKHR", result))
}

struct FrameSync {
    cmd: VkCommandBuffer,
    image_available: VkSemaphore,
    in_flight: VkFence,
}

/// Swapchain presenter bound to a Win32 `HWND` over `VK_KHR_win32_surface`.
pub struct VkSwapchainPresenter<'a> {
    ctx: &'a VkContext,
    surface: VkSurfaceKHR,
    swapchain: VkSwapchainKHR,
    format: VkFormat,
    color_space: VkColorSpaceKHR,
    present_mode: VkPresentModeKHR,
    extent: VkExtent2D,
    images: Vec<VkImage>,
    views: Vec<VkImageView>,
    // A submit fence does not guarantee that presentation consumed its wait.
    // Reacquiring the same image does. See Khronos swapchain semaphore reuse.
    render_finished: Vec<VkSemaphore>,
    pending_submit: bool,
    submitted: u64,
    cmd_pool: VkCommandPool,
    frames: Vec<FrameSync>,
    timeline_sem: VkSemaphore,
    frame_index: usize,
    presented_frames: u64,
}

impl<'a> VkSwapchainPresenter<'a> {
    pub fn new(
        ctx: &'a VkContext,
        hinstance: HINSTANCE,
        hwnd: HWND,
        desired_width: u32,
        desired_height: u32,
        vsync: bool,
    ) -> Result<Self, VkError> {
        let create_surface = ctx
            .instance_fns
            .create_win32_surface_khr
            .ok_or_else(|| VkError::Unsupported("vkCreateWin32SurfaceKHR unavailable".into()))?;
        let get_support = ctx
            .instance_fns
            .get_physical_device_surface_support_khr
            .ok_or_else(|| {
                VkError::Unsupported("vkGetPhysicalDeviceSurfaceSupportKHR unavailable".into())
            })?;

        if ctx.instance_fns.destroy_surface_khr.is_none() {
            return Err(VkError::Unsupported("vkDestroySurfaceKHR unavailable".into()));
        }
        let surface_ci = VkWin32SurfaceCreateInfoKHR {
            sType: VK_STRUCTURE_TYPE_WIN32_SURFACE_CREATE_INFO_KHR,
            pNext: ptr::null(),
            flags: 0,
            hinstance,
            hwnd,
        };
        let mut surface: VkSurfaceKHR = VK_NULL_HANDLE;
        VkError::check("vkCreateWin32SurfaceKHR", unsafe {
            create_surface(ctx.instance, &surface_ci, ptr::null(), &mut surface)
        })?;

        // Publish each successful allocation immediately to the existing
        // destructor. Vulkan output handles on a failed call are not owned.
        let mut presenter = Self {
            ctx,
            surface,
            swapchain: VK_NULL_HANDLE,
            format: VK_FORMAT_B8G8R8A8_UNORM,
            color_space: VK_COLOR_SPACE_SRGB_NONLINEAR_KHR,
            present_mode: VK_PRESENT_MODE_FIFO_KHR,
            extent: VkExtent2D {
                width: desired_width.max(1),
                height: desired_height.max(1),
            },
            images: Vec::new(),
            views: Vec::new(),
            render_finished: Vec::new(),
            pending_submit: false,
            submitted: 0,
            cmd_pool: VK_NULL_HANDLE,
            frames: Vec::with_capacity(FRAMES_IN_FLIGHT),
            timeline_sem: VK_NULL_HANDLE,
            frame_index: 0,
            presented_frames: 0,
        };
        let mut supported: VkBool32 = VK_FALSE;
        VkError::check("vkGetPhysicalDeviceSurfaceSupportKHR", unsafe {
            get_support(
                ctx.physical_device,
                ctx.queues.graphics_family,
                surface,
                &mut supported,
            )
        })?;
        if supported == VK_FALSE {
            return Err(VkError::Unsupported(
                "selected graphics queue family cannot present to Win32 surface".into(),
            ));
        }

        // Command pool for presentation command buffers.
        let pool_ci = VkCommandPoolCreateInfo {
            sType: VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO,
            pNext: ptr::null(),
            flags: VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT,
            queueFamilyIndex: ctx.queues.graphics_family,
        };
        let mut cmd_pool: VkCommandPool = VK_NULL_HANDLE;
        VkError::check("vkCreateCommandPool", unsafe {
            (ctx.device_fns.create_command_pool)(ctx.device, &pool_ci, ptr::null(), &mut cmd_pool)
        })?;

        presenter.cmd_pool = cmd_pool;
        let alloc_ci = VkCommandBufferAllocateInfo {
            sType: VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO,
            pNext: ptr::null(),
            commandPool: cmd_pool,
            level: VK_COMMAND_BUFFER_LEVEL_PRIMARY,
            commandBufferCount: FRAMES_IN_FLIGHT as u32,
        };
        let mut cmds = vec![ptr::null_mut(); FRAMES_IN_FLIGHT];
        VkError::check("vkAllocateCommandBuffers", unsafe {
            (ctx.device_fns.allocate_command_buffers)(ctx.device, &alloc_ci, cmds.as_mut_ptr())
        })?;

        // Binary per-frame sync + signaled fences.
        let sem_ci = VkSemaphoreCreateInfo {
            sType: VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO,
            pNext: ptr::null(),
            flags: 0,
        };
        let fence_ci = VkFenceCreateInfo {
            sType: VK_STRUCTURE_TYPE_FENCE_CREATE_INFO,
            pNext: ptr::null(),
            flags: VK_FENCE_CREATE_SIGNALED_BIT,
        };
        for cmd in cmds {
            let mut image_available = VK_NULL_HANDLE;
            let mut in_flight = VK_NULL_HANDLE;
            VkError::check("vkCreateSemaphore(image_available)", unsafe {
                (ctx.device_fns.create_semaphore)(
                    ctx.device,
                    &sem_ci,
                    ptr::null(),
                    &mut image_available,
                )
            })?;
            presenter.frames.push(FrameSync {
                cmd,
                image_available,
                in_flight: VK_NULL_HANDLE,
            });
            VkError::check("vkCreateFence", unsafe {
                (ctx.device_fns.create_fence)(ctx.device, &fence_ci, ptr::null(), &mut in_flight)
            })?;
            presenter.frames.last_mut().unwrap().in_flight = in_flight;
        }

        // Timeline semaphore to verify Vulkan 1.2/1.3 timeline completion tracking.
        let tl_type_ci = VkSemaphoreTypeCreateInfo {
            sType: VK_STRUCTURE_TYPE_SEMAPHORE_TYPE_CREATE_INFO,
            pNext: ptr::null(),
            semaphoreType: VK_SEMAPHORE_TYPE_TIMELINE,
            initialValue: 0,
        };
        let tl_ci = VkSemaphoreCreateInfo {
            sType: VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO,
            pNext: (&tl_type_ci as *const _) as *const _,
            flags: 0,
        };
        let mut timeline_sem = VK_NULL_HANDLE;
        VkError::check("vkCreateSemaphore(timeline)", unsafe {
            (ctx.device_fns.create_semaphore)(ctx.device, &tl_ci, ptr::null(), &mut timeline_sem)
        })?;

        presenter.timeline_sem = timeline_sem;
        presenter.recreate(desired_width, desired_height, vsync)?;
        Ok(presenter)
    }

    /// Creates or recreates the swapchain and its image views cleanly.
    pub fn recreate(
        &mut self,
        desired_width: u32,
        desired_height: u32,
        vsync: bool,
    ) -> Result<(), VkError> {
        if self.pending_submit {
            return Err(VkError::Unsupported("Rebuild presenter after incomplete submit".into()));
        }
        self.ctx.wait_idle()?;

        let get_caps = self
            .ctx
            .instance_fns
            .get_physical_device_surface_capabilities_khr
            .ok_or_else(|| {
                VkError::Unsupported("vkGetPhysicalDeviceSurfaceCapabilitiesKHR missing".into())
            })?;
        let get_formats = self
            .ctx
            .instance_fns
            .get_physical_device_surface_formats_khr
            .ok_or_else(|| {
                VkError::Unsupported("vkGetPhysicalDeviceSurfaceFormatsKHR missing".into())
            })?;
        let get_modes = self
            .ctx
            .instance_fns
            .get_physical_device_surface_present_modes_khr
            .ok_or_else(|| {
                VkError::Unsupported("vkGetPhysicalDeviceSurfacePresentModesKHR missing".into())
            })?;
        let create_sc = self
            .ctx
            .device_fns
            .create_swapchain_khr
            .ok_or_else(|| VkError::Unsupported("vkCreateSwapchainKHR missing".into()))?;
        let destroy_sc = self
            .ctx
            .device_fns
            .destroy_swapchain_khr
            .ok_or_else(|| VkError::Unsupported("vkDestroySwapchainKHR missing".into()))?;
        let get_sc_images = self
            .ctx
            .device_fns
            .get_swapchain_images_khr
            .ok_or_else(|| VkError::Unsupported("vkGetSwapchainImagesKHR missing".into()))?;

        let mut caps = VkSurfaceCapabilitiesKHR::default();
        VkError::check("vkGetPhysicalDeviceSurfaceCapabilitiesKHR", unsafe {
            get_caps(self.ctx.physical_device, self.surface, &mut caps)
        })?;

        let mut fmt_count = 0u32;
        VkError::check("vkGetPhysicalDeviceSurfaceFormatsKHR(count)", unsafe {
            get_formats(
                self.ctx.physical_device,
                self.surface,
                &mut fmt_count,
                ptr::null_mut(),
            )
        })?;
        let mut formats = vec![VkSurfaceFormatKHR::default(); fmt_count as usize];
        if fmt_count > 0 {
            VkError::check("vkGetPhysicalDeviceSurfaceFormatsKHR(list)", unsafe {
                get_formats(
                    self.ctx.physical_device,
                    self.surface,
                    &mut fmt_count,
                    formats.as_mut_ptr(),
                )
            })?;
        }
        formats.truncate(fmt_count as usize);
        let chosen_fmt = formats
            .iter()
            .copied()
            .find(|f| {
                f.format == VK_FORMAT_B8G8R8A8_UNORM
                    && f.colorSpace == VK_COLOR_SPACE_SRGB_NONLINEAR_KHR
            })
            .or_else(|| {
                formats.iter().copied().find(|f| {
                    f.format == VK_FORMAT_B8G8R8A8_SRGB
                        && f.colorSpace == VK_COLOR_SPACE_SRGB_NONLINEAR_KHR
                })
            })
            .or_else(|| formats.first().copied())
            .ok_or_else(|| VkError::Unsupported("surface exposed zero formats".into()))?;

        let mut mode_count = 0u32;
        VkError::check("vkGetPhysicalDeviceSurfacePresentModesKHR(count)", unsafe {
            get_modes(
                self.ctx.physical_device,
                self.surface,
                &mut mode_count,
                ptr::null_mut(),
            )
        })?;
        let mut modes = vec![VK_PRESENT_MODE_FIFO_KHR; mode_count as usize];
        if mode_count > 0 {
            VkError::check("vkGetPhysicalDeviceSurfacePresentModesKHR(list)", unsafe {
                get_modes(
                    self.ctx.physical_device,
                    self.surface,
                    &mut mode_count,
                    modes.as_mut_ptr(),
                )
            })?;
        }
        modes.truncate(mode_count as usize);
        let chosen_mode = if vsync {
            VK_PRESENT_MODE_FIFO_KHR
        } else if modes.contains(&VK_PRESENT_MODE_MAILBOX_KHR) {
            VK_PRESENT_MODE_MAILBOX_KHR
        } else if modes.contains(&VK_PRESENT_MODE_IMMEDIATE_KHR) {
            VK_PRESENT_MODE_IMMEDIATE_KHR
        } else {
            VK_PRESENT_MODE_FIFO_KHR
        };

        let extent = if caps.currentExtent.width != u32::MAX {
            caps.currentExtent
        } else {
            VkExtent2D {
                width: desired_width.clamp(
                    caps.minImageExtent.width.max(1),
                    caps.maxImageExtent.width.max(1),
                ),
                height: desired_height.clamp(
                    caps.minImageExtent.height.max(1),
                    caps.maxImageExtent.height.max(1),
                ),
            }
        };

        if extent.width == 0 || extent.height == 0 {
            return Err(VkError::Vulkan("surface minimized", VK_ERROR_OUT_OF_DATE_KHR));
        }
        let mut min_images = caps.minImageCount.max(3);
        if caps.maxImageCount > 0 && min_images > caps.maxImageCount {
            min_images = caps.maxImageCount;
        }

        let old_swapchain = self.swapchain;
        let sc_ci = VkSwapchainCreateInfoKHR {
            sType: VK_STRUCTURE_TYPE_SWAPCHAIN_CREATE_INFO_KHR,
            pNext: ptr::null(),
            flags: 0,
            surface: self.surface,
            minImageCount: min_images,
            imageFormat: chosen_fmt.format,
            imageColorSpace: chosen_fmt.colorSpace,
            imageExtent: extent,
            imageArrayLayers: 1,
            imageUsage: VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT | VK_IMAGE_USAGE_TRANSFER_DST_BIT,
            imageSharingMode: VK_SHARING_MODE_EXCLUSIVE,
            queueFamilyIndexCount: 0,
            pQueueFamilyIndices: ptr::null(),
            preTransform: caps.currentTransform,
            compositeAlpha: VK_COMPOSITE_ALPHA_OPAQUE_BIT_KHR,
            presentMode: chosen_mode,
            clipped: VK_TRUE,
            oldSwapchain: old_swapchain,
        };

        let mut new_swapchain = VK_NULL_HANDLE;
        let result = unsafe {
            create_sc(self.ctx.device, &sc_ci, ptr::null(), &mut new_swapchain)
        };
        // The old chain is retired even if creation failed. Release its
        // dependents before the chain and never acquire from it again.
        for sem in self.render_finished.drain(..) {
            unsafe { (self.ctx.device_fns.destroy_semaphore)(self.ctx.device, sem, ptr::null()) };
        }
        for view in self.views.drain(..) {
            unsafe { (self.ctx.device_fns.destroy_image_view)(self.ctx.device, view, ptr::null()) };
        }
        let device = self.ctx.device;
        finish_replacement(&mut self.swapchain, &mut self.images, result, new_swapchain,
            |old| unsafe { destroy_sc(device, old, ptr::null()) })?;

        let mut img_count = 0u32;
        VkError::check("vkGetSwapchainImagesKHR(count)", unsafe {
            get_sc_images(self.ctx.device, new_swapchain, &mut img_count, ptr::null_mut())
        })?;
        if img_count == 0 {
            return Err(VkError::Unsupported("swapchain has no images".into()));
        }
        let mut images = vec![VK_NULL_HANDLE; img_count as usize];
        VkError::check("vkGetSwapchainImagesKHR(list)", unsafe {
            get_sc_images(
                self.ctx.device,
                new_swapchain,
                &mut img_count,
                images.as_mut_ptr(),
            )
        })?;

        if img_count == 0 || img_count as usize > images.len() {
            return Err(VkError::Unsupported("swapchain image count changed".into()));
        }
        images.truncate(img_count as usize);
        let sem_ci = VkSemaphoreCreateInfo {
            sType: VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO,
            pNext: ptr::null(),
            flags: 0,
        };
        for &image in &images {
            let iv_ci = VkImageViewCreateInfo {
                sType: VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO,
                pNext: ptr::null(),
                flags: 0,
                image,
                viewType: VK_IMAGE_VIEW_TYPE_2D,
                format: chosen_fmt.format,
                components: VkComponentMapping::default(),
                subresourceRange: VkImageSubresourceRange {
                    aspectMask: VK_IMAGE_ASPECT_COLOR_BIT,
                    baseMipLevel: 0,
                    levelCount: 1,
                    baseArrayLayer: 0,
                    layerCount: 1,
                },
            };
            let mut view = VK_NULL_HANDLE;
            VkError::check("vkCreateImageView", unsafe {
                (self.ctx.device_fns.create_image_view)(
                    self.ctx.device,
                    &iv_ci,
                    ptr::null(),
                    &mut view,
                )
            })?;
            self.views.push(view);
            let mut sem = VK_NULL_HANDLE;
            VkError::check("vkCreateSemaphore(render_finished)", unsafe {
                (self.ctx.device_fns.create_semaphore)(self.ctx.device, &sem_ci, ptr::null(), &mut sem)
            })?;
            self.render_finished.push(sem);
        }

        self.format = chosen_fmt.format;
        self.color_space = chosen_fmt.colorSpace;
        self.present_mode = chosen_mode;
        self.extent = extent;
        self.images = images;
        Ok(())
    }

    /// Acquires the next swapchain image, clears it via Vulkan 1.3 `dynamicRendering`
    /// + `synchronization2` (`vkCmdPipelineBarrier2` + `vkQueueSubmit2`), signals the
    /// timeline semaphore, and presents one real base frame (`vkQueuePresentKHR`).
    pub fn present_clear_frame(&mut self, clear_rgba: [f32; 4]) -> Result<u64, VkError> {
        let acquire = self
            .ctx
            .device_fns
            .acquire_next_image_khr
            .ok_or_else(|| VkError::Unsupported("vkAcquireNextImageKHR missing".into()))?;
        let present = self
            .ctx
            .device_fns
            .queue_present_khr
            .ok_or_else(|| VkError::Unsupported("vkQueuePresentKHR missing".into()))?;

        if self.pending_submit || self.images.is_empty() {
            return Err(VkError::Unsupported("Rebuild Vulkan presenter after incomplete initialization or submit".into()));
        }
        let frame = &self.frames[self.frame_index];
        VkError::check("vkWaitForFences", unsafe {
            (self.ctx.device_fns.wait_for_fences)(
                self.ctx.device,
                1,
                &frame.in_flight,
                VK_TRUE,
                u64::MAX,
            )
        })?;
        let mut img_index = 0u32;
        let acq_res = unsafe {
            acquire(
                self.ctx.device,
                self.swapchain,
                u64::MAX,
                frame.image_available,
                VK_NULL_HANDLE,
                &mut img_index,
            )
        };
        if acq_res != VK_SUCCESS && acq_res != VK_SUBOPTIMAL_KHR {
            return Err(VkError::Vulkan("vkAcquireNextImageKHR", acq_res));
        }

        // A failure after successful acquire leaves the binary semaphore signalled
        // or a reset fence unsignalled. Never wait again on that frame slot.
        self.pending_submit = true;
        let finished = self.render_finished[img_index as usize];
        let image = self.images[img_index as usize];
        let view = self.views[img_index as usize];

        VkError::check("vkResetCommandBuffer", unsafe {
            (self.ctx.device_fns.reset_command_buffer)(frame.cmd, 0)
        })?;
        let begin_ci = VkCommandBufferBeginInfo {
            sType: VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO,
            pNext: ptr::null(),
            flags: VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT,
            pInheritanceInfo: ptr::null(),
        };
        VkError::check("vkBeginCommandBuffer", unsafe {
            (self.ctx.device_fns.begin_command_buffer)(frame.cmd, &begin_ci)
        })?;

        let subrange = VkImageSubresourceRange {
            aspectMask: VK_IMAGE_ASPECT_COLOR_BIT,
            baseMipLevel: 0,
            levelCount: 1,
            baseArrayLayer: 0,
            layerCount: 1,
        };

        // Transition UNDEFINED -> COLOR_ATTACHMENT_OPTIMAL (Synchronization2).
        let to_color = VkImageMemoryBarrier2 {
            sType: VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2,
            pNext: ptr::null(),
            srcStageMask: VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT,
            srcAccessMask: VK_ACCESS_2_NONE,
            dstStageMask: VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT,
            dstAccessMask: VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT,
            oldLayout: VK_IMAGE_LAYOUT_UNDEFINED,
            newLayout: VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL,
            srcQueueFamilyIndex: VK_QUEUE_FAMILY_IGNORED,
            dstQueueFamilyIndex: VK_QUEUE_FAMILY_IGNORED,
            image,
            subresourceRange: subrange,
        };
        let dep_in = VkDependencyInfo {
            sType: VK_STRUCTURE_TYPE_DEPENDENCY_INFO,
            pNext: ptr::null(),
            dependencyFlags: 0,
            memoryBarrierCount: 0,
            pMemoryBarriers: ptr::null(),
            bufferMemoryBarrierCount: 0,
            pBufferMemoryBarriers: ptr::null(),
            imageMemoryBarrierCount: 1,
            pImageMemoryBarriers: &to_color,
        };
        unsafe { (self.ctx.device_fns.cmd_pipeline_barrier2)(frame.cmd, &dep_in) };

        // Dynamic Rendering clear pass (no VkRenderPass / VkFramebuffer boilerplate).
        let color_att = VkRenderingAttachmentInfo {
            sType: VK_STRUCTURE_TYPE_RENDERING_ATTACHMENT_INFO,
            pNext: ptr::null(),
            imageView: view,
            imageLayout: VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL,
            resolveMode: VK_RESOLVE_MODE_NONE,
            resolveImageView: VK_NULL_HANDLE,
            resolveImageLayout: VK_IMAGE_LAYOUT_UNDEFINED,
            loadOp: VK_ATTACHMENT_LOAD_OP_CLEAR,
            storeOp: VK_ATTACHMENT_STORE_OP_STORE,
            clearValue: VkClearValue {
                color: VkClearColorValue {
                    float32: clear_rgba,
                },
            },
        };
        let render_info = VkRenderingInfo {
            sType: VK_STRUCTURE_TYPE_RENDERING_INFO,
            pNext: ptr::null(),
            flags: 0,
            renderArea: VkRect2D {
                offset: VkOffset2D { x: 0, y: 0 },
                extent: self.extent,
            },
            layerCount: 1,
            viewMask: 0,
            colorAttachmentCount: 1,
            pColorAttachments: &color_att,
            pDepthAttachment: ptr::null(),
            pStencilAttachment: ptr::null(),
        };
        unsafe {
            (self.ctx.device_fns.cmd_begin_rendering)(frame.cmd, &render_info);
            (self.ctx.device_fns.cmd_end_rendering)(frame.cmd);
        }

        // Transition COLOR_ATTACHMENT_OPTIMAL -> PRESENT_SRC_KHR.
        let to_present = VkImageMemoryBarrier2 {
            sType: VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2,
            pNext: ptr::null(),
            srcStageMask: VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT,
            srcAccessMask: VK_ACCESS_2_COLOR_ATTACHMENT_WRITE_BIT,
            dstStageMask: VK_PIPELINE_STAGE_2_NONE,
            dstAccessMask: VK_ACCESS_2_NONE,
            oldLayout: VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL,
            newLayout: VK_IMAGE_LAYOUT_PRESENT_SRC_KHR,
            srcQueueFamilyIndex: VK_QUEUE_FAMILY_IGNORED,
            dstQueueFamilyIndex: VK_QUEUE_FAMILY_IGNORED,
            image,
            subresourceRange: subrange,
        };
        let dep_out = VkDependencyInfo {
            sType: VK_STRUCTURE_TYPE_DEPENDENCY_INFO,
            pNext: ptr::null(),
            dependencyFlags: 0,
            memoryBarrierCount: 0,
            pMemoryBarriers: ptr::null(),
            bufferMemoryBarrierCount: 0,
            pBufferMemoryBarriers: ptr::null(),
            imageMemoryBarrierCount: 1,
            pImageMemoryBarriers: &to_present,
        };
        unsafe { (self.ctx.device_fns.cmd_pipeline_barrier2)(frame.cmd, &dep_out) };

        VkError::check("vkEndCommandBuffer", unsafe {
            (self.ctx.device_fns.end_command_buffer)(frame.cmd)
        })?;

        let next_timeline = self.submitted + 1;
        let wait_info = VkSemaphoreSubmitInfo {
            sType: VK_STRUCTURE_TYPE_SEMAPHORE_SUBMIT_INFO,
            pNext: ptr::null(),
            semaphore: frame.image_available,
            value: 0,
            stageMask: VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT,
            deviceIndex: 0,
        };
        let cmd_info = VkCommandBufferSubmitInfo {
            sType: VK_STRUCTURE_TYPE_COMMAND_BUFFER_SUBMIT_INFO,
            pNext: ptr::null(),
            commandBuffer: frame.cmd,
            deviceMask: 0,
        };
        let signal_infos = [
            VkSemaphoreSubmitInfo {
                sType: VK_STRUCTURE_TYPE_SEMAPHORE_SUBMIT_INFO,
                pNext: ptr::null(),
                semaphore: finished,
                value: 0,
                stageMask: VK_PIPELINE_STAGE_2_COLOR_ATTACHMENT_OUTPUT_BIT,
                deviceIndex: 0,
            },
            VkSemaphoreSubmitInfo {
                sType: VK_STRUCTURE_TYPE_SEMAPHORE_SUBMIT_INFO,
                pNext: ptr::null(),
                semaphore: self.timeline_sem,
                value: next_timeline,
                stageMask: VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT,
                deviceIndex: 0,
            },
        ];
        let submit = VkSubmitInfo2 {
            sType: VK_STRUCTURE_TYPE_SUBMIT_INFO_2,
            pNext: ptr::null(),
            flags: 0,
            waitSemaphoreInfoCount: 1,
            pWaitSemaphoreInfos: &wait_info,
            commandBufferInfoCount: 1,
            pCommandBufferInfos: &cmd_info,
            signalSemaphoreInfoCount: signal_infos.len() as u32,
            pSignalSemaphoreInfos: signal_infos.as_ptr(),
        };
        VkError::check("vkResetFences", unsafe {
            (self.ctx.device_fns.reset_fences)(self.ctx.device, 1, &frame.in_flight)
        })?;

        VkError::check("vkQueueSubmit2", unsafe {
            (self.ctx.device_fns.queue_submit2)(
                self.ctx.graphics_queue,
                1,
                &submit,
                frame.in_flight,
            )
        })?;

        self.pending_submit = false;
        self.submitted = next_timeline;
        self.frame_index = (self.frame_index + 1) % FRAMES_IN_FLIGHT;
        let present_info = VkPresentInfoKHR {
            sType: VK_STRUCTURE_TYPE_PRESENT_INFO_KHR,
            pNext: ptr::null(),
            waitSemaphoreCount: 1,
            pWaitSemaphores: &finished,
            swapchainCount: 1,
            pSwapchains: &self.swapchain,
            pImageIndices: &img_index,
            pResults: ptr::null_mut(),
        };
        let pres_res = unsafe { present(self.ctx.graphics_queue, &present_info) };
        // On enqueue failure a binary wait may never have been consumed.
        // No further acquisition until recreate has installed fresh semaphores.
        finish_present(&mut self.images, pres_res)?;

        self.presented_frames += 1;
        Ok(next_timeline)
    }

    pub fn wait_timeline(&self, target: u64) -> Result<u64, VkError> {
        if target > self.submitted {
            return Err(VkError::Unsupported("timeline target was never submitted".into()));
        }
        let wait_info = VkSemaphoreWaitInfo {
            sType: VK_STRUCTURE_TYPE_SEMAPHORE_WAIT_INFO,
            pNext: ptr::null(),
            flags: 0,
            semaphoreCount: 1,
            pSemaphores: &self.timeline_sem,
            pValues: &target,
        };
        VkError::check("vkWaitSemaphores", unsafe {
            (self.ctx.device_fns.wait_semaphores)(self.ctx.device, &wait_info, u64::MAX)
        })?;
        let mut current = 0u64;
        VkError::check("vkGetSemaphoreCounterValue", unsafe {
            (self.ctx.device_fns.get_semaphore_counter_value)(
                self.ctx.device,
                self.timeline_sem,
                &mut current,
            )
        })?;
        Ok(current)
    }

    pub fn report(&self) -> Result<SwapchainPresentReport, VkError> {
        let timeline_value_reached = if self.submitted > 0 {
            self.wait_timeline(self.submitted)?
        } else {
            0
        };
        Ok(SwapchainPresentReport {
            width: self.extent.width,
            height: self.extent.height,
            image_count: self.images.len() as u32,
            format: self.format,
            present_mode: self.present_mode,
            frames_presented: self.presented_frames,
            timeline_value_reached,
        })
    }
}

impl Drop for VkSwapchainPresenter<'_> {
    fn drop(&mut self) {
        let _ = self.ctx.wait_idle();
        unsafe {
            if self.timeline_sem != VK_NULL_HANDLE {
                (self.ctx.device_fns.destroy_semaphore)(
                    self.ctx.device,
                    self.timeline_sem,
                    ptr::null(),
                );
            }
            for &sem in &self.render_finished {
                (self.ctx.device_fns.destroy_semaphore)(self.ctx.device, sem, ptr::null());
            }
            for f in &self.frames {
                if f.in_flight != VK_NULL_HANDLE {
                    (self.ctx.device_fns.destroy_fence)(self.ctx.device, f.in_flight, ptr::null());
                }
                (self.ctx.device_fns.destroy_semaphore)(
                    self.ctx.device,
                    f.image_available,
                    ptr::null(),
                );
            }
            if self.cmd_pool != VK_NULL_HANDLE {
                (self.ctx.device_fns.destroy_command_pool)(
                    self.ctx.device,
                    self.cmd_pool,
                    ptr::null(),
                );
            }
            for &v in &self.views {
                (self.ctx.device_fns.destroy_image_view)(self.ctx.device, v, ptr::null());
            }
            if self.swapchain != VK_NULL_HANDLE {
                if let Some(destroy_sc) = self.ctx.device_fns.destroy_swapchain_khr {
                    destroy_sc(self.ctx.device, self.swapchain, ptr::null());
                }
            }
            if self.surface != VK_NULL_HANDLE {
                if let Some(destroy_surface) = self.ctx.instance_fns.destroy_surface_khr {
                    destroy_surface(self.ctx.instance, self.surface, ptr::null());
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vk04_replacement_retires_old_chain_even_on_failure() {
        let mut current = 7;
        let mut images = vec![70, 71];
        let mut retired = Vec::new();
        // Simulate an undefined output value from a failed creation.
        let error = finish_replacement(&mut current, &mut images,
            VK_ERROR_OUT_OF_DATE_KHR, 999, |h| retired.push(h));
        assert_eq!(error, Err(VkError::Vulkan("vkCreateSwapchainKHR", VK_ERROR_OUT_OF_DATE_KHR)));
        assert_eq!(current, VK_NULL_HANDLE);
        assert!(images.is_empty());
        assert_eq!(retired, [7]);
        finish_replacement(&mut current, &mut images, VK_SUCCESS, 8, |h| retired.push(h)).unwrap();
        assert_eq!(current, 8);
        assert!(images.is_empty());
        assert_eq!(retired, [7]);
        images.push(80);
        finish_replacement(&mut current, &mut images, VK_SUCCESS, 9, |h| retired.push(h)).unwrap();
        assert_eq!(current, 9);
        assert!(images.is_empty());
        assert_eq!(retired, [7, 8]);
    }

    #[test]
    fn vk04_presentation_error_requires_fresh_images() {
        for code in [VK_SUCCESS, VK_SUBOPTIMAL_KHR] {
            let mut images = vec![1, 2, 3];
            finish_present(&mut images, code).unwrap();
            assert_eq!(images, [1, 2, 3]);
        }
        for code in [VK_ERROR_OUT_OF_DATE_KHR, VK_ERROR_DEVICE_LOST, -1, -2] {
            let mut images = vec![4, 5];
            assert_eq!(finish_present(&mut images, code), Err(VkError::Vulkan("vkQueuePresentKHR", code)));
            assert!(images.is_empty());
        }
    }
}

/// Lightweight native Win32 window for VK01 swapchain & presentation validation.
pub struct Win32ValidationWindow {
    class_name: Vec<u16>,
    pub hinstance: HINSTANCE,
    pub hwnd: HWND,
}

unsafe extern "system" fn validation_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

impl Win32ValidationWindow {
    pub(crate) fn resize(&self, width: i32, height: i32) -> Result<(), VkError> {
        // No screen-mode changes, z-order changes, activation or SWP_SHOWWINDOW.
        let ok = unsafe {
            SetWindowPos(self.hwnd, ptr::null_mut(), 0, 0, width, height,
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE)
        };
        if ok == 0 {
            return Err(VkError::Loader("could not resize hidden Vulkan probe".into()));
        }
        self.check_size(width, height)
    }

    pub(crate) fn check_size(&self, width: i32, height: i32) -> Result<(), VkError> {
        let mut r = windows_sys::Win32::Foundation::RECT { left: 0, top: 0, right: 0, bottom: 0 };
        if unsafe { GetClientRect(self.hwnd, &mut r) } == 0 {
            return Err(VkError::Loader("could not measure hidden Vulkan probe".into()));
        }
        if (r.right - r.left, r.bottom - r.top) != (width, height) {
            return Err(VkError::Unsupported(format!("probe client area differs from {width}x{height}")));
        }
        Ok(())
    }

    pub fn new(width: i32, height: i32) -> Result<Self, VkError> {
        let hinstance = unsafe { GetModuleHandleW(ptr::null()) };
        let unique = format!(
            "AkitoXArcVkProbe_{}_{}\0",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        );
        let class_name: Vec<u16> = unique.encode_utf16().collect();
        let wc = WNDCLASSW {
            style: 0,
            lpfnWndProc: Some(validation_wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: ptr::null_mut(),
            hCursor: ptr::null_mut(),
            hbrBackground: ptr::null_mut(),
            lpszMenuName: ptr::null(),
            lpszClassName: class_name.as_ptr(),
        };
        let atom = unsafe { RegisterClassW(&wc) };
        if atom == 0 {
            return Err(VkError::Loader("RegisterClassW failed for Vulkan probe window".into()));
        }
        let title: Vec<u16> = "Akito X ARC — Vulkan VK01 Probe\0".encode_utf16().collect();
        let hwnd = unsafe {
            CreateWindowExW(
                0,
                class_name.as_ptr(),
                title.as_ptr(),
                // Keep the probe hidden. No border or title bar changes
                // the client size requested for the native Vulkan surface.
                WS_POPUP,
                0,
                0,
                width.max(64),
                height.max(64),
                ptr::null_mut(),
                ptr::null_mut(),
                hinstance,
                ptr::null(),
            )
        };
        if hwnd.is_null() {
            unsafe { UnregisterClassW(class_name.as_ptr(), hinstance) };
            return Err(VkError::Loader("CreateWindowExW failed for Vulkan probe window".into()));
        }
        Ok(Self {
            class_name,
            hinstance,
            hwnd,
        })
    }
}

impl Drop for Win32ValidationWindow {
    fn drop(&mut self) {
        unsafe {
            if !self.hwnd.is_null() {
                DestroyWindow(self.hwnd);
            }
            UnregisterClassW(self.class_name.as_ptr(), self.hinstance);
        }
    }
}
