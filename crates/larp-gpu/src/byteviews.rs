//! Buffer shader resource views by byte offset.
//!
//! `ID3D12Device::CreateShaderResourceView` places a buffer view by element
//! and, on Microsoft's runtime, takes none that ends past the buffer's
//! first 4 GiB: it removes the device (DXGI_ERROR_INVALID_CALL), with or
//! without the debug layer, for raw, typed and structured views alike
//! (measured on D3D12Core 10.0.26100.9278 and on the Agility SDK's
//! 1.620.2; a raw view ending at byte
//! 0xFFFFFFC0 is taken, one ending at 0xFFFFFFF0 is not; unordered access
//! views are not held to it; vkd3d-proton takes any). A view inside a
//! host copy longer than 4 GiB needs a byte offset; the buffers of pieces
//! (`crate::pieces`) are far shorter.
//!
//! `ID3D12Device15::TryCreateShaderResourceView` with
//! `D3D12_SRV_DIMENSION_BUFFER_BYTE_OFFSET` places the view by a 64-bit
//! byte offset and size (Microsoft's `D3D12RevisedCreateViews.md`), is
//! taken anywhere in the buffer, and answers a view it refuses with an
//! error in place of the removal. It needs the Agility SDK's runtime
//! (`apps/larp` names it to the loader) and a driver that reports
//! `D3D12_OPTIONS22.CreateByteOffsetViewsSupported`. Where the device has
//! it every buffer view is made that way; where it has not (vkd3d-proton),
//! by element as before.

use crate::feature_query::FeatureQuery as _;
use std::ffi::c_void;
use std::sync::OnceLock;

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;
use windows::core::{GUID, HRESULT, IUnknown, Interface};

#[cfg(test)]
pub(crate) fn supports_float3_test(device: &ID3D12Device) -> bool {
    by_offset(device).is_some()
}

/// DirectX-Specs, D3D12RevisedCreateViews, Validation: R32G32B32_FLOAT
/// requires channel (4 byte) alignment for BUFFER_BYTE_OFFSET views.
/// Preserve the exact requested span. No alias, raw reinterpretation or
/// rounding; callers still validate format support and handle refusal.
fn float3_span(offset: u64, first: u64, count: u32, width: u64) -> Option<(u64, u64)> {
    if count == 0 || !offset.is_multiple_of(4) {
        return None;
    }
    let begin = offset.checked_add(first.checked_mul(12)?)?;
    let bytes = u64::from(count) * 12;
    (begin.checked_add(bytes)? <= width).then_some((begin, bytes))
}

pub(crate) fn try_float3(
    device: &ID3D12Device, buffer: &ID3D12Resource, at: D3D12_CPU_DESCRIPTOR_HANDLE,
    offset: u64, first: u64, count: u32, width: u64,
) -> bool {
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32G32B32_FLOAT;
    let Some((offset, size)) = float3_span(offset, first, count, width) else { return false };
    let Some(api) = by_offset(device) else { return false };
    let desc = Desc {
        format: DXGI_FORMAT_R32G32B32_FLOAT,
        dimension: BYTE_OFFSET,
        mapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        offset, size, stride: 0, flags: D3D12_BUFFER_SRV_FLAGS(0),
    };
    // SAFETY: same device and ABI as srv. A live resource and descriptor
    // slot, supported typed format and a fully checked byte range.
    let hr = unsafe { (api.create)(api.device.as_raw(), buffer.as_raw(), &desc, at) };
    if hr.is_err() {
        static WARN: std::sync::Once = std::sync::Once::new();
        WARN.call_once(|| tracing::warn!(?hr, offset, size, "Arc float3 byte SRV refused"));
        return false;
    }
    crate::shows::wrote(at, Some(buffer), "as a buffer view");
    static LOG: std::sync::Once = std::sync::Once::new();
    LOG.call_once(|| tracing::info!(offset, size, width, "Arc float3 byte SRV created"));
    true
}

#[test]
fn arc_float3_span_checked() {
    assert_eq!(float3_span(47440, 0, 18, 47656), Some((47440, 216)));
    assert_eq!(float3_span(92924, 3, 18, 93176), Some((92960, 216)));
    for (base, first, count, width) in [
        (92960, 0, 18, 93175), (5, 0, 1, 100), (4, 0, 0, 20),
        (4, u64::MAX, 1, u64::MAX), (u64::MAX-3, 0, 1, u64::MAX),
        (u64::MAX-3, 1, 1, u64::MAX),
    ] {
        assert_eq!(float3_span(base,first,count,width),None);
    }
}

/// `ID3D12Device15`.
const DEVICE15: GUID = GUID::from_u128(0x76cff76f_1e9b_4450_8cdc_34f1af788e5b);
/// `D3D12_FEATURE_D3D12_OPTIONS22`.
const OPTIONS22: D3D12_FEATURE = D3D12_FEATURE(65);
/// `D3D12_SRV_DIMENSION_BUFFER_BYTE_OFFSET`.
const BYTE_OFFSET: D3D12_SRV_DIMENSION = D3D12_SRV_DIMENSION(12);

/// `D3D12_SHADER_RESOURCE_VIEW_DESC` with its `D3D12_BUFFER_SRV_BYTE_OFFSET`.
#[repr(C)]
struct Desc {
    format: DXGI_FORMAT,
    dimension: D3D12_SRV_DIMENSION,
    mapping: u32,
    offset: u64,
    size: u64,
    stride: u32,
    flags: D3D12_BUFFER_SRV_FLAGS,
}
const _: () = assert!(size_of::<Desc>() == size_of::<D3D12_SHADER_RESOURCE_VIEW_DESC>());

type TryCreate =
    unsafe extern "system" fn(*mut c_void, *mut c_void, *const Desc, D3D12_CPU_DESCRIPTOR_HANDLE) -> HRESULT;

/// The device as `ID3D12Device15`, with its `TryCreateShaderResourceView`.
struct ByOffset {
    device: IUnknown,
    create: TryCreate,
}
// SAFETY: a D3D12 device is free-threaded.
unsafe impl Send for ByOffset {}
// SAFETY: as above.
unsafe impl Sync for ByOffset {}

/// Asked of the host device once, and said.
fn by_offset(device: &ID3D12Device) -> Option<&'static ByOffset> {
    static BY_OFFSET: OnceLock<Option<ByOffset>> = OnceLock::new();
    BY_OFFSET
        .get_or_init(|| {
            // `D3D12_FEATURE_DATA_D3D12_OPTIONS22`: BOOL ShaderExecutionReorderingActuallyReorders,
            // BOOL CreateByteOffsetViewsSupported, UINT Max1DDispatchSize, UINT Max1DDispatchMeshSize.
            let mut options = [0i32; 4];
            // SAFETY: writes `options` of the given size.
            let asked =
                unsafe { device.check_feature(OPTIONS22, options.as_mut_ptr().cast(), size_of_val(&options) as u32) };
            let supported = asked.is_ok() && options[1] != 0;
            let mut raw: *mut c_void = std::ptr::null_mut();
            // SAFETY: a live device; `raw` takes a reference of its own.
            let device15 = unsafe { device.query(&DEVICE15, &mut raw) }
                .ok()
                .ok()
                .filter(|()| !raw.is_null())
                // SAFETY: the reference `query` gave.
                .map(|()| unsafe { IUnknown::from_raw(raw) });
            tracing::info!(
                device15 = device15.is_some(),
                asked = ?asked.as_ref().err(),
                supported,
                "buffer views by byte offset (ID3D12Device15, D3D12_OPTIONS22): without them a view ending past a \
                 buffer's first 4 GiB is refused by Microsoft's runtime, which removes the device"
            );
            let device = device15.filter(|_| supported)?;
            // `ID3D12Device15` adds RegisterTrimNotificationCallback,
            // UnregisterTrimNotificationCallback and then
            // TryCreateShaderResourceView to `ID3D12Device14`'s methods.
            let index = size_of::<ID3D12Device14_Vtbl>() / size_of::<usize>() + 2;
            // SAFETY: a COM object's first word is its table of methods,
            // which for this interface has more than `index` entries.
            let create = unsafe { *(*device.as_raw().cast::<*const TryCreate>()).add(index) };
            Some(ByOffset { device, create })
        })
        .as_ref()
}

/// The buffer view `desc` (dimension BUFFER) of `buffer` into the slot `at`:
/// by byte offset where the device has it, else by element. `element` is the
/// bytes of one of its elements (4 for a raw view, the stride of a
/// structured one, the format's size of a typed one). On a byte-view refusal,
/// explicitly null the writable slot and return false. A failed TryCreate
/// does not publish a new descriptor (ExzoTikStyle, larpcity/larp#6858).
#[must_use]
pub(crate) fn srv(
    device: &ID3D12Device,
    buffer: &ID3D12Resource,
    desc: &D3D12_SHADER_RESOURCE_VIEW_DESC,
    element: u64,
    at: D3D12_CPU_DESCRIPTOR_HANDLE,
) -> bool {
    let Some(by_offset) = by_offset(device).filter(|_| element > 0) else {
        // SAFETY: a live buffer and a slot of a heap of ours.
        unsafe { device.CreateShaderResourceView(buffer, Some(desc), at) };
        crate::shows::wrote(at, Some(buffer), "as a buffer view");
        return true;
    };
    // SAFETY: the caller's view is a buffer's.
    let view = unsafe { desc.Anonymous.Buffer };
    let by_bytes = Desc {
        format: desc.Format,
        dimension: BYTE_OFFSET,
        mapping: desc.Shader4ComponentMapping,
        offset: view.FirstElement * element,
        size: u64::from(view.NumElements) * element,
        stride: view.StructureByteStride,
        flags: view.Flags,
    };
    // SAFETY: the device's own method, a live buffer, a slot of a heap of ours.
    let made = unsafe { (by_offset.create)(by_offset.device.as_raw(), buffer.as_raw(), &by_bytes, at) };
    if made.is_err() {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::warn!(
                error = %windows::core::Error::from(made),
                format = desc.Format.0,
                offset = format_args!("{:#x}", by_bytes.offset),
                size = format_args!("{:#x}", by_bytes.size),
                stride = by_bytes.stride,
                flags = by_bytes.flags.0,
                "buffer view by byte offset: refused, replacing stale slot with null"
            );
        });
    }
    finish_buffer_view(device, buffer, at, desc, made)
}

#[must_use]
pub(crate) fn finish_buffer_view(
    device: &ID3D12Device,
    buffer: &ID3D12Resource,
    at: D3D12_CPU_DESCRIPTOR_HANDLE,
    desc: &D3D12_SHADER_RESOURCE_VIEW_DESC,
    result: HRESULT,
) -> bool {
    if result.is_ok() {
        crate::shows::wrote(at, Some(buffer), "as a buffer view");
        return true;
    }
    // Preserve the descriptor's raw/structured/typed contract, never the
    // refused offset or length. 'at' belongs to the current writer.
    let mut null = *desc;
    null.Anonymous.Buffer.FirstElement = 0;
    null.Anonymous.Buffer.NumElements = 1;
    // SAFETY: valid BUFFER descriptor, no resource, exclusive destination.
    unsafe { device.CreateShaderResourceView(None::<&ID3D12Resource>, Some(&null), at) };
    crate::shows::wrote(at, None, "null after refused buffer view");
    false
}
