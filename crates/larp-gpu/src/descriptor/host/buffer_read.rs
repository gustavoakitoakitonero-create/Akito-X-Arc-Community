//! Indexed SRVs and UAVs use the same backing for refresh as at creation.
//! Adapted from LarpCity #6873, ExzoTikStyle, 4317541bd (GPL-3.0-or-later).
type Range = (u64, u64); // address, byte count

pub(super) fn elements(base: u64, first: u64, count: u32, size: u64) -> Option<Range> {
    let start = base.checked_add(first.checked_mul(size)?)?;
    let len = u64::from(count).checked_mul(size)?;
    start.checked_add(len)?;
    Some((start, len))
}

// Keep the original watch even if only padding is visible. The allocation
// may later expand. Never look up a second backing at the padded address.
pub(super) fn watched<T>(
    read: Range,
    extent: Option<Range>,
    lookup: impl FnOnce(u64, u64) -> Option<T>,
    span: impl FnOnce(&T) -> Range,
) -> (Option<((T, u64, u64), Range)>, Range) {
    let (address, len) = read;
    let (base, width) = extent.unwrap_or(read);
    let watch = (
        base.min(address),
        base.saturating_add(width.max(1))
            .max(address.saturating_add(len)),
    );
    let found = (|| {
        let end = address.checked_add(len)?.min(base.checked_add(width)?);
        if address < base || address >= end {
            return None;
        }
        let backing = lookup(base, width)?;
        let (start, bytes) = span(&backing);
        let end = end.min(start.checked_add(bytes)?);
        if address < start || address >= end {
            return None;
        }
        Some(((backing, address, end - address), (base, width)))
    })();
    (found, watch)
}

// A staged slot may cache an answer only for the extent covered by its
// change stamp. Never resolve padding by looking up a neighbouring object.
pub(super) fn staged<T>(
    read: Range,
    extent: Range,
    stamp: (u64, u64),
    installed: T,
    span: impl FnOnce(&T) -> Range,
) -> Option<(T, u64, u64)> {
    if extent.0 < stamp.0 || extent.0.checked_add(extent.1.max(1))? > stamp.1 {
        return None;
    }
    watched(read, Some(extent), |_, _| Some(installed), span)
        .0
        .map(|(v, _)| v)
}

#[cfg(test)]
mod tests {
    #[test]
    fn vk04_stage_rejects_unwatched_or_padded_bytes() {
        let installed = (1024, 64);
        let make = |read, stamp| super::staged(read, (1024, 16), stamp, installed, |s| *s);
        assert_eq!(make((1040, 8), (1024, 1088)), None);
        assert_eq!(make((1024, 4), (1024, 1039)), None);
        assert_eq!(make((1032, 16), (1024, 1040)), Some((installed, 1032, 8)));
        assert_eq!(
            super::staged((u64::MAX, 1), (u64::MAX, 8), (0, u64::MAX), (), |_| (0, 1)),
            None
        );
    }

    use super::*;

    #[test]
    fn vk04_padded_view_keeps_watch_without_borrowing_neighbour() {
        let read = elements(1024, 8, 1, 4).unwrap();
        let skipped = watched(
            read,
            Some((1024, 16)),
            |_, _| -> Option<Range> { panic!("padding must not select the next buffer") },
            |s| *s,
        );
        assert_eq!(skipped, (None, (1024, 1060)));
        let expanded = watched(read, Some((1024, 64)), |a, n| Some((a, n)), |s| *s);
        assert_eq!(expanded.0, Some((((1024, 64), 1056, 4), (1024, 64))));
    }

    #[test]
    fn vk04_no_retarget_when_full_extent_is_missing() {
        let (picked, watch) = watched(
            (24, 8),
            Some((16, 24)),
            |a, n| {
                assert_eq!((a, n), (16, 24));
                None::<Range>
            },
            |s| *s,
        );
        assert_eq!((picked, watch), (None, (16, 40)));
    }

    #[test]
    fn vk04_refresh_clips_to_logical_backing_and_extent() {
        for (width, backing, expected) in [(64, 20, 4), (24, 64, 8), (64, 64, 12)] {
            let (picked, _) = watched(
                (80, 12),
                Some((64, width)),
                |_, _| Some((64, backing)),
                |s| *s,
            );
            assert_eq!(picked.unwrap().0.2, expected);
        }
        let outside = watched((80, 12), Some((64, 64)), |_, _| Some((64, 16)), |s| *s);
        assert_eq!(outside, (None, (64, 128)));
    }

    #[test]
    fn vk04_reject_wrapped_element_ranges() {
        assert_eq!(elements(1, u64::MAX, 1, 4), None);
        assert_eq!(elements(u64::MAX, 1, 1, 1), None);
        assert_eq!(elements(u64::MAX - 1, 0, 2, 1), None);
        assert_eq!(elements(1024, 3, 8, 12), Some((1060, 96)));
    }
}
