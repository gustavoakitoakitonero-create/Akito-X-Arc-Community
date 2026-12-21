// SPDX-License-Identifier: GPL-3.0-or-later
//! Guard the optional D16 precision experiment. A bitwise copy is not
//! a numeric conversion. Keep the ordinary D3D12 and Vulkan policy intact.
use crate::resource::HostTexture;

#[derive(Clone, Copy)]
pub(super) struct Side {
    format: u32,
    promoted: bool,
}

impl Side {
    pub(super) fn texture(t: &HostTexture) -> Self {
        Self { format: t.format(), promoted: t.promoted_from_d16 }
    }

    pub(super) fn rows(format: u32) -> Self {
        Self { format, promoted: false }
    }
}

fn conflict(src: Side, dst: Side, whole: bool) -> bool {
    (src.promoted || dst.promoted)
        && (!whole || crate::resource::family(src.format) != 39 || crate::resource::family(dst.format) != 39)
}

pub(super) fn reject(op: &'static str, src: Side, dst: Side, whole: bool) -> bool {
    if !conflict(src, dst, whole) {
        return false;
    }
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    static INVALID: AtomicU64 = AtomicU64::new(0);
    let count = INVALID.fetch_add(1, Relaxed) + 1;
    if count <= 8 || count.is_power_of_two() {
        tracing::error!(
            op, count, whole, src_format = src.format, dst_format = dst.format,
            src_promoted = src.promoted, dst_promoted = dst.promoted,
            "D16_TRIAL_INVALID: incompatible depth copy withheld"
        );
    }
    true
}

#[test]
fn vk04_depth_copy_untouched_when_no_promotion() {
    for src in 0..=191 {
        for dst in 0..=191 {
            for whole in [false, true] {
                assert!(!conflict(Side::rows(src), Side::rows(dst), whole));
            }
        }
    }
}

#[test]
fn vk04_depth_copy_requires_compatible_rows_in_both_directions() {
    for format in [39, 40] {
        let depth = Side { format, promoted: true };
        for peer in 0..=191 {
            let rows = Side::rows(peer);
            let incompatible = !(39..=43).contains(&peer);
            assert_eq!(conflict(depth, rows, true), incompatible);
            assert_eq!(conflict(rows, depth, true), incompatible);
            assert!(conflict(depth, rows, false));
            assert!(conflict(rows, depth, false));
        }
        assert!(!conflict(depth, depth, true));
        assert!(conflict(depth, depth, false));
    }
}
