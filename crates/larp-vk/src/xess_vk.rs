// SPDX-License-Identifier: GPL-3.0-or-later
//! Official Intel XeSS Super Resolution (SR) Vulkan probe over `libxess.dll`.
//!
//! Strictly Super Resolution ONLY — Frame Generation (`xefg`) is prohibited and
//! never loaded or invoked.

use std::ffi::{CStr, c_char};
use std::path::{Path, PathBuf};
use std::ptr;

use windows_sys::Win32::Foundation::{FreeLibrary, HMODULE};
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

use crate::device::VkVersion;
use crate::ffi::{VkInstance, VkPhysicalDevice};

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct XessVersion {
    pub major: u16,
    pub minor: u16,
    pub patch: u16,
    pub reserved: u16,
}

type PfnXessGetVersion = unsafe extern "C" fn(*mut XessVersion) -> i32;
type PfnXessVkGetRequiredInstanceExtensions =
    unsafe extern "C" fn(*mut u32, *mut *const *const c_char, *mut u32) -> i32;
type PfnXessVkGetRequiredDeviceExtensions = unsafe extern "C" fn(
    VkInstance,
    VkPhysicalDevice,
    *mut u32,
    *mut *const *const c_char,
) -> i32;

/// Probe result for Intel XeSS Super Resolution Vulkan support on this host.
#[derive(Debug, Clone)]
pub struct XessVulkanProbe {
    pub library_path: PathBuf,
    pub version: XessVersion,
    pub vk_exports_present: bool,
    pub min_vk_api_version: Option<VkVersion>,
    pub required_instance_extensions: Vec<String>,
    pub required_device_extensions: Vec<String>,
}

fn find_xess_dll() -> Option<PathBuf> {
    if let Ok(dir) = std::env::var("LARP_XESS_PATH") {
        let p = PathBuf::from(&dir);
        if p.is_file() {
            return Some(p);
        }
        let dll = p.join("libxess.dll");
        if dll.is_file() {
            return Some(dll);
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            for candidate in [dir.join("xess").join("libxess.dll"), dir.join("libxess.dll")] {
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    None
}

fn load_wide(path: &Path) -> HMODULE {
    let mut wide: Vec<u16> = path.as_os_str().to_string_lossy().encode_utf16().collect();
    wide.push(0);
    unsafe { LoadLibraryW(wide.as_ptr()) }
}

/// Probes `libxess.dll` for official Intel XeSS Vulkan Super Resolution support
/// and queries the exact instance & device extensions required for `instance`/`physical`.
pub fn probe_xess_vulkan(
    instance: VkInstance,
    physical: VkPhysicalDevice,
) -> Option<XessVulkanProbe> {
    let library_path = find_xess_dll()?;
    let module = load_wide(&library_path);
    if module.is_null() {
        return None;
    }

    let result = unsafe {
        let get_ver: Option<PfnXessGetVersion> =
            GetProcAddress(module, c"xessGetVersion".as_ptr().cast())
                .map(|p| std::mem::transmute(p));
        let mut version = XessVersion::default();
        if let Some(f) = get_ver {
            let _ = f(&mut version);
        }

        let req_inst: Option<PfnXessVkGetRequiredInstanceExtensions> =
            GetProcAddress(module, c"xessVKGetRequiredInstanceExtensions".as_ptr().cast())
                .map(|p| std::mem::transmute(p));
        let req_dev: Option<PfnXessVkGetRequiredDeviceExtensions> =
            GetProcAddress(module, c"xessVKGetRequiredDeviceExtensions".as_ptr().cast())
                .map(|p| std::mem::transmute(p));
        let has_create =
            GetProcAddress(module, c"xessVKCreateContext".as_ptr().cast()).is_some();
        let has_init = GetProcAddress(module, c"xessVKInit".as_ptr().cast()).is_some();
        let has_exec = GetProcAddress(module, c"xessVKExecute".as_ptr().cast()).is_some();

        let vk_exports_present =
            req_inst.is_some() && req_dev.is_some() && has_create && has_init && has_exec;

        let mut min_vk_api_version = None;
        let mut required_instance_extensions = Vec::new();
        if let Some(f) = req_inst {
            let mut count = 0u32;
            let mut exts: *const *const c_char = ptr::null();
            let mut min_api = 0u32;
            if f(&mut count, &mut exts, &mut min_api) == 0 {
                if min_api != 0 {
                    min_vk_api_version = Some(VkVersion::new(min_api));
                }
                if !exts.is_null() {
                    for i in 0..count as usize {
                        let p = *exts.add(i);
                        if !p.is_null() {
                            required_instance_extensions
                                .push(CStr::from_ptr(p).to_string_lossy().into_owned());
                        }
                    }
                }
            }
        }

        let mut required_device_extensions = Vec::new();
        if let Some(f) = req_dev {
            let mut count = 0u32;
            let mut exts: *const *const c_char = ptr::null();
            if f(instance, physical, &mut count, &mut exts) == 0 && !exts.is_null() {
                for i in 0..count as usize {
                    let p = *exts.add(i);
                    if !p.is_null() {
                        required_device_extensions
                            .push(CStr::from_ptr(p).to_string_lossy().into_owned());
                    }
                }
            }
        }

        XessVulkanProbe {
            library_path,
            version,
            vk_exports_present,
            min_vk_api_version,
            required_instance_extensions,
            required_device_extensions,
        }
    };

    unsafe {
        FreeLibrary(module);
    }
    Some(result)
}
