//! Akito X Arc. Shared selection policy for the launcher and D3D12 host.
//! Keep DXGI high-performance order for ties. Never infer a driver feature from a name.

pub(crate) fn is_arc(vendor: u32, device: u32, name: &str) -> bool {
    vendor == 0x8086
        && (device == 0xe20b
            || name
                .split(|c: char| !c.is_ascii_alphanumeric())
                .any(|s| s.eq_ignore_ascii_case("arc")))
}

fn rank(vendor: u32, device: u32, name: &str) -> u8 {
    if vendor == 0x8086 && device == 0xe20b {
        return 0;
    }
    if is_arc(vendor, device, name)
        && name.split(|c: char| !c.is_ascii_alphanumeric()).any(|s| {
            let b = s.as_bytes();
            (b.len() == 4 || (b.len() == 5 && b[4].eq_ignore_ascii_case(&b'm')))
                && matches!(b[0], b'a' | b'A' | b'b' | b'B')
                && b[1..4].iter().all(u8::is_ascii_digit)
        })
    {
        return 1;
    }
    2
}

#[cfg(windows)]
use windows::{Win32::Graphics::Dxgi::*, core::Interface};

#[cfg(windows)]
pub(crate) fn hardware() -> Vec<(IDXGIAdapter1, DXGI_ADAPTER_DESC1)> {
    // SAFETY: DXGI owns the descriptors' backing adapters and returns COM references.
    unsafe {
        let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() else {
            return Vec::new();
        };
        let preferred = factory.cast::<IDXGIFactory6>().ok();
        let mut hardware: Vec<_> = (0..)
            .map_while(|i| match &preferred {
                Some(f) => f
                    .EnumAdapterByGpuPreference::<IDXGIAdapter1>(
                        i,
                        DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE,
                    )
                    .ok(),
                None => factory.EnumAdapters1(i).ok(),
            })
            .filter_map(|a| a.GetDesc1().ok().map(|d| (a, d)))
            .filter(|(_, d)| {
                d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 == 0
                    && (d.DedicatedVideoMemory > 0
                        || matches!(d.VendorId, 0x8086 | 0x1002 | 0x10de))
            })
            .collect();
        hardware.sort_by_key(|(_, d)| {
            rank(
                d.VendorId,
                d.DeviceId,
                &String::from_utf16_lossy(&d.Description),
            )
        });
        hardware
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prioritize_b580_without_boosting_integrated_or_unrelated_devices() {
        assert_eq!(rank(0x8086, 0xe20b, ""), 0);
        assert_eq!(rank(0x8086, 0, "Intel(R) Arc(TM) A770"), 1);
        assert_eq!(rank(0x8086, 0, "Intel Arc B570 Graphics"), 1);
        assert_eq!(rank(0x8086, 0, "Intel Arc 140V"), 2);
        assert_eq!(rank(0x8086, 0, "Intel UHD Graphics 630"), 2);
        assert_eq!(rank(0x10de, 0xe20b, "Arc B580"), 2);
    }
}
