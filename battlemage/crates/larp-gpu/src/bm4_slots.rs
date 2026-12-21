// SPDX-License-Identifier: GPL-3.0-or-later
//! BM4 opt-in port of Akito opt01 and LarpCity #195 (0b890a9bb).
//! Keep the current renderer's size validation, held resources, descriptor
//! keys and refresh protocol. Only the scan and the initialized prefix change.
use super::D3D12_VERTEX_BUFFER_VIEW as View;
use std::mem::MaybeUninit;

const NULL_VIEW: View = View {
    BufferLocation: 0,
    SizeInBytes: 0,
    StrideInBytes: 0,
};
const EMPTY: [View; 32] = [NULL_VIEW; 32];

#[inline]
pub(super) fn enabled() -> bool {
    static ON: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
        let on = std::env::var("AKITO_BM4_VB_SLOTS").as_deref() == Ok("1");
        if on {
            tracing::info!("BM4 active VB slots: enabled; checked backed sizes");
        }
        on
    });
    *ON
}

// The highest referenced slot is inclusive. Holes must still unbind old
// state, even when a slot is zero-sized or an address is not backed. The
// typed slice makes the untouched tail unreachable to IASetVertexBuffers.
#[inline]
pub(super) fn init(storage: &mut [MaybeUninit<View>; 32], mask: u32, trim: bool) -> &mut [View] {
    let len = if trim {
        (32 - mask.leading_zeros()) as usize
    } else {
        storage.len()
    };
    storage[..len].write_copy_of_slice(&EMPTY[..len])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bm4_vertex_slots_match_original_bindings() {
        let poison = View {
            BufferLocation: u64::MAX,
            SizeInBytes: u32::MAX,
            StrideInBytes: u32::MAX,
        };
        for mask in (0..=u16::MAX as u32).flat_map(|lo| [lo, lo << 16]).chain([
            u32::MAX,
            1 << 31 | 1,
            0xaaaaaaaa,
            0x55555555,
        ]) {
            let mut storage = [MaybeUninit::new(poison); 32];
            let scan = init(&mut storage, mask, true);
            let mut last = 0;
            for i in 0..32 {
                if mask & (1 << i) != 0 {
                    last = i + 1;
                }
            }
            assert_eq!(scan.len(), last);
            assert!(
                scan.iter()
                    .all(|v| v.BufferLocation == 0 && v.SizeInBytes == 0 && v.StrideInBytes == 0)
            );
            assert_eq!(init(&mut storage, mask, false).len(), 32);
        }
    }
}

// Akito opt02 / LarpCity #219 on native D3D12 only. The four clamped
// dispatch records and their barriers are unchanged. A zero X dimension
// cannot execute any group. MaxCommandCount=1 preserves every nonempty
// dispatch even when the count word is larger than one.
#[inline]
pub(super) fn use_counts() -> bool {
    static ON: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
        let on = std::env::var("AKITO_BM4_COUNT_TAILS").as_deref() == Ok("1");
        if on {
            tracing::info!("BM4 ExecuteIndirect: count-gated compute tails enabled");
        }
        on
    });
    *ON
}

#[inline]
pub(super) fn count_tail(on: bool, part: u32, at: u64) -> bool {
    on && part > 0 && part < crate::indirect::SPLIT && at % 4 == 0
}

#[test]
fn bm4_count_tails_cover_same_groups() {
    use crate::indirect::{PART, PART_BYTES, SPLIT};
    assert_eq!(PART_BYTES, 12);
    assert!(!count_tail(false, 1, 12));
    assert!(!count_tail(true, 1, 13));
    assert!(!count_tail(true, 0, 0));
    for n in [
        0,
        1,
        PART - 1,
        PART,
        PART + 1,
        2 * PART,
        2 * PART + 1,
        4 * PART,
    ] {
        let mut groups = 0;
        for part in 0..SPLIT {
            let at = 4096 + PART_BYTES * u64::from(part);
            let x = n.saturating_sub(part * PART).min(PART);
            let execute = if count_tail(true, part, at) {
                x.min(1)
            } else {
                1
            };
            groups += x * execute;
        }
        assert_eq!(groups, n);
    }
}
