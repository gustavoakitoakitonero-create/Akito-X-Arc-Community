// SPDX-License-Identifier: GPL-3.0-or-later
//! Motion probes in resource coordinates. Keep input and output grids distinct.
//! The compact rows fit alongside the original ten point reads in 64 KiB.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Scan {
    pub width: u32,
    pub height: u32,
}

impl Scan {
    pub const WORDS: usize = 6 * 1024 + 768;
    pub fn new(width: u64, height: u32) -> Option<Self> {
        matches!((width, height), (1120, 624) | (1280, 720)).then_some(Self {
            width: width as u32,
            height,
        })
    }
    // Pixel centres, not a reprojection. The last two rows target the two
    // observed onsets in PID 2928, including the missed (669,60) component.
    pub fn row(self, i: usize) -> (u32, u32, u32) {
        let y = [75, 103, 195, 231, 319, 60, 26][i];
        // The stripe originated at Full HD row 479. Map directly from the
        // original centre to avoid losing a row through double rounding.
        let y = if i == 4 {
            959 * self.height / 2160
        } else {
            ((2 * y + 1) * self.height) / 1440
        };
        let width = if i == 6 { 768 } else { 1024 };
        let x = match i {
            3 | 4 => self.width - width,
            6 => 0,
            _ => (self.width - width) / 2,
        };
        (x, y, width)
    }
    // Fourth strip, render row 231 at 720p or 200 at 624p.
    pub fn middle(index: usize) -> bool {
        (3 * 1024..4 * 1024).contains(&index)
    }
    pub fn keep_middle(changed: usize) -> bool {
        changed >= 64
    }
    pub fn coord(self, index: usize) -> (usize, u32) {
        let (x, y, _) = self.row(index / 1024);
        (x as usize + index % 1024, y)
    }
    pub fn index(self, row: usize, reference_x: u32) -> usize {
        let (left, _, width) = self.row(row);
        let x = ((2 * reference_x + 1) * self.width) / 2560;
        debug_assert!((left..left + width).contains(&x));
        row * 1024 + (x - left) as usize
    }
    // Plane 0 must still be copied in full on the GPU. Select the same
    // texels as motion on the CPU, only after the list's fence retires.
    pub fn depth_rows(self, pitch: u32, allocation: usize) -> Option<[(usize, usize); 7]> {
        let (active, end) = self.packed(19, 39, pitch, allocation)?;
        let mut ranges = [(0, 0); 7];
        for (i, range) in ranges.iter_mut().enumerate() {
            let (x, y, w) = self.row(i);
            let left = x as usize * 4;
            let bytes = w as usize * 4;
            let start = y as usize * pitch as usize + left;
            if left + bytes > active || start + bytes > end {
                return None;
            }
            *range = (start, bytes);
        }
        Some(ranges)
    }

    // A 4-byte texel at width 1120 has 4480 active bytes, not 4608.
    // D3D12 can omit the alignment gap at the end of the final row.
    pub fn packed(
        self,
        format: i32,
        footprint: i32,
        pitch: u32,
        allocation: usize,
    ) -> Option<(usize, usize)> {
        let bytes = match (format, footprint) {
            (19, 39) | (34, 34) => 4,
            (10, 10) => 8,
            _ => return None,
        };
        let active = self.width * bytes;
        if pitch != active.next_multiple_of(256) {
            return None;
        }
        let end = ((self.height - 1) * pitch + active) as usize;
        if !(end..=(pitch * self.height) as usize).contains(&allocation) {
            return None;
        }
        Some((active as usize, end))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn vk04_scan_disjoint_aligned_and_covers_both_events() {
        for (w, h) in [(1120, 624), (1280, 720)] {
            let s = Scan::new(w, h).unwrap();
            let mut end = 10240;
            for side in 0..2 {
                for i in 0..7 {
                    let (left, y, width) = s.row(i);
                    assert!(left + width <= s.width && y < h);
                    assert_eq!(width * 4 % 256, 0);
                    let offset = 10240 + 4 * (side * Scan::WORDS + 1024 * i);
                    assert_eq!(offset % 512, 0);
                    assert_eq!(offset, end);
                    end = offset + width as usize * 4;
                }
            }
            assert_eq!(end, 65536);
            let pts = [
                s.coord(s.index(5, 669)),
                s.coord(s.index(6, 79)),
                s.coord(s.index(4, 1254)),
            ];
            assert_eq!(
                pts,
                if h == 720 {
                    [(669, 60), (79, 26), (1254, 319)]
                } else {
                    [(585, 52), (69, 22), (1097, 277)]
                }
            );
            let cells = (0..Scan::WORDS)
                .map(|i| s.coord(i))
                .collect::<std::collections::HashSet<_>>();
            assert_eq!(cells.len(), 6912);
        }
        assert!(Scan::new(1120, 626).is_none() && Scan::new(1920, 1080).is_none());
    }

    #[test]
    fn vk04_middle_row_is_bounded_and_independent_of_upper_rows() {
        for (w, h, y) in [(1120, 624, 200), (1280, 720, 231)] {
            let s = Scan::new(w, h).unwrap();
            for i in 0..Scan::WORDS {
                assert_eq!(Scan::middle(i), s.coord(i).1 == y);
            }
        }
        assert!(!Scan::keep_middle(63));
        assert!(Scan::keep_middle(64));
        assert!(Scan::keep_middle(173));
    }

    #[test]
    fn vk04_depth_strips_skip_padding_and_match_motion_order() {
        for (w, h) in [(1120, 624), (1280, 720)] {
            let s = Scan::new(w, h).unwrap();
            let pitch = (s.width * 4).next_multiple_of(256);
            let end = ((h - 1) * pitch + s.width * 4) as usize;
            assert!(s.depth_rows(pitch, end - 1).is_none());
            assert!(s.depth_rows(pitch - 256, end).is_none());
            for n in [end, (pitch * h) as usize] {
                let mut i = 0;
                for (offset, bytes) in s.depth_rows(pitch, n).unwrap() {
                    assert!(offset + bytes <= n);
                    for j in (offset..offset + bytes).step_by(4) {
                        let (x, y) = s.coord(i);
                        assert_eq!(j, y as usize * pitch as usize + 4 * x);
                        assert!(x < w as usize);
                        i += 1;
                    }
                }
                assert_eq!(i, Scan::WORDS);
            }
        }
    }

    #[test]
    fn vk04_scan_rejects_unknown_pitches_and_truncated_rows() {
        for (w, h) in [(1120, 624), (1280, 720)] {
            let s = Scan::new(w, h).unwrap();
            for (fmt, fp, stride) in [(19, 39, 4), (34, 34, 4), (10, 10, 8)] {
                let active = s.width * stride;
                let pitch = active.next_multiple_of(256);
                let last = ((h - 1) * pitch + active) as usize;
                let full = (pitch * h) as usize;
                for allocated in [last, full] {
                    assert_eq!(
                        s.packed(fmt, fp, pitch, allocated),
                        Some((active as usize, last))
                    );
                }
                assert!(s.packed(fmt, fp, pitch, last - 1).is_none());
                assert!(s.packed(fmt, fp, pitch, full + 1).is_none());
                assert!(s.packed(fmt, fp, pitch + 256, full).is_none());
                assert!(s.packed(fmt, 19, pitch, full).is_none());
            }
        }
    }
}
