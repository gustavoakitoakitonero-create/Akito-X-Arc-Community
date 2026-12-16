// SPDX-License-Identifier: GPL-3.0-or-later
//! Versioned capability queries for the Agility 620 runtime shipped with
//! the launcher. windows 0.62.2 exposes the device only through revision 14.
//! ABI: Microsoft.Direct3D.D3D12 1.620.2, build/native/include/d3d12.h,
//! ID3D12Device16Vtbl. See also Microsoft's d3dx12_check_feature_support.h.

use std::ffi::c_void;

use windows::Win32::Foundation::E_NOINTERFACE;
use windows::Win32::Graphics::Direct3D12::{D3D12_FEATURE, ID3D12Device, ID3D12Device14_Vtbl};
use windows::core::{GUID, HRESULT, IUnknown, Interface, Result};

pub(crate) const SDK: u32 = 620;

#[repr(transparent)]
#[derive(Clone)]
struct Device16(IUnknown);

// SAFETY: the SDK interface inherits IUnknown, has this IID and is obtained
// only via QueryInterface. The returned reference belongs to this wrapper.
unsafe impl Interface for Device16 {
    type Vtable = Device16Table;
    const IID: GUID = GUID::from_u128(0xb34a50dd_e102_428f_82a0_82294a27bbe6);
}

#[repr(C)]
struct Device16Table {
    base: ID3D12Device14_Vtbl,
    // RegisterTrimNotificationCallback through ResolveQueryData.
    device15: [usize; 11],
    // GetTextureLayoutCount through DeleteShaderCache.
    layouts_and_cache: [usize; 9],
    check: unsafe extern "system" fn(*mut c_void, D3D12_FEATURE, *mut c_void, u32, u32) -> HRESULT,
}

const _: () = assert!(std::mem::offset_of!(Device16Table, check) == 103 * size_of::<usize>());

pub(crate) trait FeatureQuery {
    /// # Safety
    /// data must point to the writable structure matching feature, with
    /// any required input fields initialized, for the full length of size.
    unsafe fn check_feature(&self, feature: D3D12_FEATURE, data: *mut c_void, size: u32) -> Result<()>;
}

impl FeatureQuery for ID3D12Device {
    unsafe fn check_feature(&self, feature: D3D12_FEATURE, data: *mut c_void, size: u32) -> Result<()> {
        match self.cast::<Device16>() {
            // SAFETY: Device16 is alive through the call. The caller
            // supplies the feature's documented buffer and its size.
            Ok(api) => unsafe { (api.vtable().check)(api.as_raw(), feature, data, size, SDK).ok() },
            // Only a missing interface permits the legacy query. A failed
            // versioned query must stay visible to the original caller.
            Err(e) if e.code() == E_NOINTERFACE => unsafe { self.CheckFeatureSupport(feature, data, size) },
            Err(e) => Err(e),
        }
    }
}
