// SPDX-License-Identifier: GPL-3.0-or-later
//! Akito B580 experiment, following VODKA RC.3 rt.rs fast_trace_flags.
//! Header normalization precedes BOTH sizing and job construction. Leave
//! the dedicated Intel empty structure, geometry and BLAS policy alone.
use super::{ALLOW_UPDATE, PERFORM_UPDATE, PREFER_FAST_BUILD, PREFER_FAST_TRACE};
use std::sync::{
    OnceLock,
    atomic::{AtomicU64, Ordering::Relaxed},
};
static MEASURE: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];

pub(super) fn enabled() -> bool {
    static FLAG: OnceLock<bool> = OnceLock::new();
    *FLAG.get_or_init(|| {
        std::env::var("AKITO_BM4_RT_TLAS").as_deref() == Ok("trace")
            && std::env::var_os("LARP_RT_FAST_TRACE").is_none()
            && crate::host::is_intel()
            && crate::host::host_device_id() == 0xe20b
    })
}

fn prefer(flags: u32) -> u32 {
    (flags & !PREFER_FAST_BUILD) | PREFER_FAST_TRACE
}

pub(super) fn normalize(top: bool, flags: u32) -> u32 {
    if !top || !enabled() {
        return flags;
    }
    let f = prefer(flags);
    MEASURE[0].fetch_add(1, Relaxed);
    MEASURE[1].fetch_add(u64::from(flags != f), Relaxed);
    f
}
pub(super) fn record(top: bool, flags: u32) {
    if !top || !enabled() {
        return;
    }
    MEASURE[2].fetch_add(1, Relaxed);
    MEASURE[3].fetch_add(u64::from(flags & ALLOW_UPDATE != 0), Relaxed);
    MEASURE[4].fetch_add(u64::from(flags & PERFORM_UPDATE != 0), Relaxed);
    MEASURE[5].fetch_add(u64::from(prefer(flags) != flags), Relaxed);
}
pub(super) fn report(frames: f64) {
    if frames <= 0.0 || !enabled() {
        return;
    }
    let [headers, changed, jobs, dynamic, updates, mismatch] =
        MEASURE.each_ref().map(|x| x.swap(0, Relaxed));
    tracing::info!(
        "BM4 TLAS frames={frames:.0} headers={headers} changed={changed} jobs={jobs} dynamic={dynamic} updates={updates} mismatch={mismatch}"
    );
}
#[cfg(test)]
mod tests {
    use super::super::{effective_build_flags_with, host_inputs};
    use super::*;
    use windows::{Win32::Graphics::Direct3D12::*, core::Interface};

    #[test]
    fn bm4_rt_preserves_updates_and_build_modes() {
        for raw in 0..=0x3fu32 {
            let f = prefer(raw);
            assert_eq!(
                f & (PREFER_FAST_TRACE | PREFER_FAST_BUILD),
                PREFER_FAST_TRACE
            );
            assert_eq!(
                f & !(PREFER_FAST_TRACE | PREFER_FAST_BUILD),
                raw & !(PREFER_FAST_TRACE | PREFER_FAST_BUILD)
            );
            assert_eq!(prefer(f), f);
            assert_eq!(normalize(false, raw), raw);
            assert_eq!(
                effective_build_flags_with(true, f & !PERFORM_UPDATE, false),
                f & !PERFORM_UPDATE
            );
            assert_eq!(prefer(raw & !PERFORM_UPDATE), f & !PERFORM_UPDATE);
        }
    }
    #[test]
    #[ignore = "isolated B580 DXR hardware"]
    fn bm4_rt_tlas_b580_sizes() {
        let h = crate::host::host().unwrap();
        assert!(enabled());
        let device = h.device.cast::<ID3D12Device5>().unwrap();
        let mut probes = 0;
        for n in [1u32, 16, 256, 4096, 16384, 65536] {
            for orig in [
                0,
                PREFER_FAST_BUILD,
                ALLOW_UPDATE,
                PREFER_FAST_BUILD | ALLOW_UPDATE,
            ] {
                let mut results = Vec::new();
                for flags in [orig, normalize(true, orig)] {
                    let inputs = host_inputs(true, flags, n, &[], 0);
                    let mut info = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO::default();
                    // SAFETY: size query only. TLAS instance data is not accessed.
                    unsafe {
                        device.GetRaytracingAccelerationStructurePrebuildInfo(&inputs, &mut info);
                    }
                    assert_ne!(info.ResultDataMaxSizeInBytes, 0);
                    assert_ne!(info.ScratchDataSizeInBytes, 0);
                    if flags & ALLOW_UPDATE != 0 {
                        assert_ne!(info.UpdateScratchDataSizeInBytes, 0);
                    }
                    results.push([
                        info.ResultDataMaxSizeInBytes,
                        info.ScratchDataSizeInBytes,
                        info.UpdateScratchDataSizeInBytes,
                    ]);
                }
                probes += 1;
                eprintln!(
                    "B580 TLAS n={n} old={orig} bm2={:?} trace={:?}",
                    results[0], results[1]
                );
            }
        }
        unsafe {
            h.device.GetDeviceRemovedReason().unwrap();
        }
        eprintln!("B580 TLAS prebuild pairs={probes}");
    }
}
