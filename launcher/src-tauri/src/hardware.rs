use serde::Serialize;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Hardware {
    pub gpu: Option<String>,
    pub vendor_id: Option<u32>,
    driver_version: Option<String>,
    device_id: Option<u32>,
    pub intel_arc: bool,
    vram_bytes: Option<usize>,
    logical_cores: usize,
    os: String,
}

impl Hardware {
    pub fn is_b580(&self) -> bool {
        self.vendor_id == Some(0x8086) && self.device_id == Some(0xe20b)
    }
}

#[cfg(windows)]
pub fn detect() -> Hardware {
    use windows::{
        Wdk::System::SystemServices::RtlGetVersion,
        Win32::System::SystemInformation::OSVERSIONINFOW,
    };
    let mut version = OSVERSIONINFOW {
        dwOSVersionInfoSize: std::mem::size_of::<OSVERSIONINFOW>() as u32,
        ..Default::default()
    };
    let gpu = crate::arc_adapter::hardware().into_iter().next();
    let driver_version = gpu.as_ref().and_then(|(a, _)| {
        use windows::{Win32::Graphics::Dxgi::IDXGIDevice, core::Interface};
        // SAFETY: query only, against the live adapter selected for this runtime.
        let umd = unsafe { a.CheckInterfaceSupport(&IDXGIDevice::IID).ok()? } as u64;
        (umd != 0).then(|| format!("{}.{}.{}.{}", umd >> 48, (umd >> 32) & 65535,
            (umd >> 16) & 65535, umd & 65535))
    });
    let adapter = gpu.map(|(_, desc)| desc);
    // SAFETY: ntdll receives the initialized size of the version structure.
    let os = if unsafe { RtlGetVersion(&mut version) }.is_ok() {
        let name = if version.dwBuildNumber >= 22000 {
            "Windows 11"
        } else {
            "Windows"
        };
        format!(
            "{name} · {}.{}.{}",
            version.dwMajorVersion, version.dwMinorVersion, version.dwBuildNumber
        )
    } else {
        "Windows".into()
    };
    Hardware {
        driver_version,
        gpu: adapter.as_ref().map(|desc| {
            String::from_utf16_lossy(&desc.Description)
                .trim_end_matches('\0')
                .to_owned()
        }),
        vendor_id: adapter.as_ref().map(|d| d.VendorId),
        device_id: adapter.as_ref().map(|d| d.DeviceId),
        intel_arc: adapter.as_ref().is_some_and(|d| {
            is_arc(d.VendorId, d.DeviceId, &String::from_utf16_lossy(&d.Description))
        }),
        vram_bytes: adapter.map(|desc| desc.DedicatedVideoMemory),
        logical_cores: std::thread::available_parallelism().map_or(1, usize::from),
        os,
    }
}

#[cfg(not(windows))]
pub fn detect() -> Hardware {
    Hardware {
        gpu: None,
        vendor_id: None,
        driver_version: None,
        device_id: None,
        intel_arc: false,
        vram_bytes: None,
        logical_cores: std::thread::available_parallelism().map_or(1, usize::from),
        os: std::env::consts::OS.to_owned(),
    }
}

pub(crate) use crate::arc_adapter::is_arc;
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arc_identification() {
        assert!(is_arc(0x8086, 0xe20b, ""));
        assert!(is_arc(0x8086, 0, "Intel(R) Arc(TM) A770"));
        assert!(!is_arc(0x8086, 0, "Intel UHD Graphics 630"));
        assert!(!is_arc(0x8086, 0, "Intel Architecture"));
        assert!(!is_arc(0x10de, 0xe20b, "Arc"));
    }

    #[test]
    fn report_adapter() {
        let detected = detect();
        println!("Adapter {}", serde_json::to_string(&detected).unwrap());
        if detected.vendor_id == Some(0x8086) && detected.device_id == Some(0xe20b) {
            assert!(detected.intel_arc);
        }
    }
}