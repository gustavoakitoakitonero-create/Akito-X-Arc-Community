// SPDX-License-Identifier: GPL-3.0-or-later
//! Submission-time expansion for pipelines without a rectangle stage.
use crate::{host::HostList, pipeline::host::Input};
use std::sync::Arc;

// Adapted from ExzoTikStyle, larpcity/larp#6285 (aef59fad, GPL-3.0).
use crate::pieces::{self, RectError};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
static COUNTS: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];

pub(crate) fn tick(frame: u64) {
    let [plain, current, released, reissued, oversize, unreadable] =
        COUNTS.each_ref().map(|n| n.swap(0, Relaxed));
    tracing::info!(
        frame,
        plain,
        current,
        released,
        reissued,
        oversize,
        unreadable,
        "Arc deferred rectangle window"
    );
}

pub(super) fn region(
    base: u64,
    first: u32,
    count: u32,
    stride: u32,
    size: u32,
) -> Option<(u64, u64, u32)> {
    if stride == 0 || base == 0 {
        return None;
    }
    let start = first.checked_mul(stride)?;
    let bytes = count.checked_mul(stride)?;
    if start.checked_add(bytes)? > size {
        return None;
    }
    let address = base.checked_add(u64::from(start))?;
    address.checked_add(u64::from(bytes))?;
    let input = (count / 3) * 3 * stride;
    Some((address, u64::from(input), input.checked_mul(2)?))
}

/// # Safety
/// The list must own the writable six-vertex output through every submission.
/// The caller has checked the full source and scratch extents for overflow.
pub(crate) unsafe fn record(
    list: &HostList,
    from: u64,
    to: *mut u8,
    rects: u64,
    stride: u64,
    inputs: Arc<[Input]>,
    (start, end): (u8, u8),
) -> bool {
    let (from, owner) = pieces::resolve_read(from, rects * 3 * stride, pieces::Reader::Rects);
    if pieces::holds(from, 1) {
        return false;
    }
    let list_id = list.id();
    let qa = crate::pipeline::arc_trace::visibility();
    let (from, to, stride) = (from as usize, to as usize, stride as usize);
    let n = rects as usize;
    list.defer_host_read(from as *const u8, n * 3 * stride, move || {
        let elements = inputs[usize::from(start)..usize::from(end)]
            .iter()
            .map(|e| (e.offset, e.format));
        // The vertices are read in place, at submission: no change
        // of mapping under the read (see
        // `crate::watch::title_memory_reading`).
        let _mapped = crate::watch::title_memory_reading(from, n * 3 * stride);
        // SAFETY: the scratch memory is the list's.
        let dst = unsafe { std::slice::from_raw_parts_mut(to as *mut u8, n * 6 * stride) };
        if let Some(owner)=owner {
            thread_local! {
                static TEMP: std::cell::RefCell<Vec<u8>> = const { std::cell::RefCell::new(Vec::new()) };
            }
            let len = n * 3 * stride;
            let copied = TEMP.with_borrow_mut(|tmp| {
                let result = owner.snapshot(tmp,len);
                if result.is_ok() {
                    // No pieces or pager lock during expansion.
                    crate::primitive::expand_rects(&tmp[..len], dst, stride, elements);
                }
                // Keep only small scratch between calls. A spike must not pin
                // an arbitrary high-water mark on each submission worker.
                if tmp.capacity() > 256*1024 {
                    *tmp=Vec::new();
                }
                result
            });
            if let Err(reason)=copied {
                // Existing invalid-read behavior. Never take another owner's
                // vertices, including aligned padding beyond its real payload.
                dst.fill(0);
                pieces::rects_gone();
                if qa {
                    static EVENTS:AtomicU64=AtomicU64::new(0);
                    let occurrence=EVENTS.fetch_add(1,Relaxed)+1;
                    if occurrence<=16 || occurrence.is_power_of_two(){
                        tracing::warn!(list=list_id,len,occurrence,?reason,"Arc invalid deferred rectangle read");
                    }
                }
            }
            if qa{
                let category=match copied {
                    Ok(()) => 1,
                    Err(RectError::Released)=>2, Err(RectError::Reissued)=>3,
                    Err(RectError::BeyondPayload)=>4, Err(RectError::Unreadable)=>5,
                };
                COUNTS[category].fetch_add(1,Relaxed);
            }
            return;
        }
        if qa { COUNTS[0].fetch_add(1,Relaxed); }
        // SAFETY: the vertices lie in a title buffer (checked when
        // recorded).
        let src = unsafe { std::slice::from_raw_parts(from as *const u8, n * 3 * stride) };
        crate::primitive::expand_rects(src, dst, stride, elements);
    });
    true
}

#[test]
fn arc_rect_ranges_preserve_valid_extents_and_reject_wrap() {
    assert_eq!(region(0x1000, 1, 3, 16, 64), Some((0x1010, 48, 96)));
    assert_eq!(region(0x1000, 1, 3, 16, 63), None);
    assert_eq!(region(u64::MAX - 47, 0, 3, 16, 64), None);
    assert_eq!(region(1, u32::MAX, 3, 1, u32::MAX), None);
    assert_eq!(region(1, 0, u32::MAX, 1, u32::MAX), None);
    assert_eq!(region(1, 0, 4, 4, 16), Some((1, 12, 24)));
}
