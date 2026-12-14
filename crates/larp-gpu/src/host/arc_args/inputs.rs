// SPDX-License-Identifier: GPL-3.0-or-later
//! Observe only the live inputs of CS_PrescalarizeLightLoop. Never use a
//! guest address as a CPU pointer. Readback is owned by the submitted list.
use super::{Arc, HostList, Pool, Wait, strips, wait};
use crate::{descriptor::stage::Taken, resource::HostTexture};
use windows::Win32::Graphics::Direct3D12::*;

const W: usize = 120;
const H: usize = 68;
const WORDS: usize = 510 * 32 * 13;
const PITCH: usize = 512;
const BYTES: usize = WORDS * 4;
const LAYER: usize = PITCH * H;
const SIZE: usize = map_at(3);

#[derive(Default)]
pub(super) struct Inputs {
    maps: [Option<Arc<HostTexture>>; 3],
    grid: Option<(ID3D12Resource, u64)>,
    dims: Option<(ID3D12Resource, u64)>,
}

impl Inputs {
    pub(super) fn capture(&mut self, t: &Taken, user: u32, index: usize, fmt: u32, dim: u32) {
        if user == 5 && index < 3 && dim == 4 && fmt == [57, 57, 42][index] {
            self.maps[index] = t.texture().and_then(|s| s.side.copy.clone());
            return;
        }
        if user != 4 || dim != 1 || !matches!((index, fmt), (24, 0) | (35, 42)) {
            return;
        }
        let Some(((shadow, resource, extent), _, _)) = t.answer() else {
            return;
        };
        let Some((address, len)) = crate::descriptor::host::buffer_range(t.view()) else {
            return;
        };
        if !address
            .checked_sub(resource)
            .and_then(|skip| skip.checked_add(len))
            .is_some_and(|end| end <= extent)
        {
            return;
        };
        let Some(base) = shadow.offset_in(address) else {
            return;
        };
        let (delta, bytes) = if index == 24 {
            (1296u64, 8u64)
        } else {
            (0, BYTES as u64)
        };
        if delta + bytes > len || delta + bytes > shadow.left(address) || base % 4 != 0 {
            return;
        }
        let Some(offset) = base.checked_add(delta) else {
            return;
        };
        let Some(end) = offset.checked_add(bytes) else {
            return;
        };
        if end > shadow.host_shape().0 {
            return;
        }
        let region = Some((shadow.buffer.clone(), offset));
        if index == 24 {
            self.dims = region;
        } else {
            self.grid = region;
        }
    }
    pub(super) fn begin(self, list: &HostList) -> Option<Read> {
        if self.maps.iter().all(Option::is_none) && self.dims.is_none() && self.grid.is_none() {
            return None;
        }
        strips::reserve(SIZE)?;
        let dest = super::super::host()?.read_back_buffer(Pool::Diagnostics, SIZE as u64)?;
        let mut maps = [false; 3];
        wait(list, Wait::CopyBefore);
        for (i, src) in self.maps.iter().enumerate() {
            let Some(src) = src else { continue };
            if list.last_use(src) != Some(super::super::TEXTURE_READ) || src.rest().is_some() {
                continue;
            }
            // SAFETY: retained single subresource in GENERIC_READ, 512-byte aligned rows and offsets.
            unsafe {
                let d = src.texture.GetDesc();
                if d.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D
                    || d.SampleDesc.Count != 1
                    || d.Width != W as u64
                    || d.Height != H as u32
                    || d.MipLevels != 1
                    || d.DepthOrArraySize != 1
                    || !(if i == 2 {
                        matches!(d.Format.0, 39 | 42)
                    } else {
                        matches!(d.Format.0, 53 | 57)
                    })
                {
                    continue;
                }
                let from = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(&src.texture),
                    Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                        SubresourceIndex: 0,
                    },
                };
                let to = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(&dest),
                    Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                        PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                            Offset: map_at(i) as u64,
                            Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                                Format: d.Format,
                                Width: W as u32,
                                Height: H as u32,
                                Depth: 1,
                                RowPitch: PITCH as u32,
                            },
                        },
                    },
                };
                list.list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
                maps[i] = true;
            }
        }
        // SAFETY: shadow ranges checked against both the staged view and the backing buffer.
        // All offsets are disjoint inside the private COPY_DEST.
        unsafe {
            if let Some((src, at)) = &self.grid {
                list.list.CopyBufferRegion(&dest, 0, src, *at, BYTES as u64);
            }
            if let Some((src, at)) = &self.dims {
                list.list.CopyBufferRegion(&dest, BYTES as u64, src, *at, 8);
            }
        }
        wait(list, Wait::CopyAfter);
        Some(Read {
            dest,
            maps,
            src: self,
        })
    }
}
const fn map_at(i: usize) -> usize {
    (BYTES + 8).div_ceil(512) * 512 + i * LAYER
}
const _: () = assert!(map_at(0) >= BYTES + 8 && map_at(0) % 512 == 0);
pub(super) struct Read {
    dest: ID3D12Resource,
    maps: [bool; 3],
    src: Inputs,
}

#[derive(Debug, PartialEq, Default)]
struct Counts {
    // Per side: grid tiles with masks; nonzero light words; active cells of
    // input 2; out of bounds references; cells reaching a nonempty word;
    // same after selecting the min/max range, reversed min/max.
    sides: [[u32; 7]; 2],
    grid_cols: [u16; 30],
    gate_cols: [u16; 30],
    selected_cols: [u16; 30],
}

fn count(
    dims: Option<[u32; 2]>,
    grid: Option<&[u32]>,
    mut input: impl FnMut(usize, usize, usize) -> Option<u32>,
) -> Counts {
    let mut c = Counts::default();
    if let Some(words) = grid {
        for (i, tile) in words.chunks_exact(32 * 13).take(510).enumerate() {
            let n = tile
                .chunks_exact(13)
                .map(|b| b[1..].iter().filter(|v| **v != 0).count() as u32)
                .sum::<u32>();
            c.grid_cols[i / 17] += u16::from(n != 0);
            let side = &mut c.sides[usize::from(i >= 128)];
            side[0] += u32::from(n != 0);
            side[1] += n;
        }
    }
    for x in 0..W {
        for y in 0..H {
            let tile = (x / 4) * 17 + y / 4;
            let side = &mut c.sides[usize::from(tile >= 128)];
            let Some(mut gate) = input(2, x, y) else {
                continue;
            };
            if gate == 0 {
                continue;
            }
            c.gate_cols[x / 4] += 1;
            side[2] += 1;
            let (Some([rows, bins]), Some(words)) = (dims, grid) else {
                continue;
            };
            let start = (x as u32 / 4)
                .wrapping_mul(rows)
                .wrapping_add(y as u32 / 4)
                .wrapping_mul(bins);
            let range = input(0, x, y)
                .zip(input(1, x, y))
                .map(|(l, h)| ((l / 32).min(11) as usize, (h / 32).min(11) as usize));
            if range.is_some_and(|(a, b)| a > b) {
                side[6] += 1;
            }
            let (mut hit, mut selected) = (false, false);
            while gate != 0 {
                let bit = gate.trailing_zeros();
                gate &= gate - 1;
                let at = start.wrapping_add(bit).wrapping_mul(13).wrapping_add(1) as usize;
                let Some(mask) = words.get(at..at + 12) else {
                    side[3] += 1;
                    continue;
                };
                hit |= mask.iter().any(|w| *w != 0);
                if let Some((lo, hi)) = range
                    && lo <= hi
                {
                    selected |= mask[lo..=hi].iter().any(|w| *w != 0);
                }
            }
            side[4] += u32::from(hit);
            side[5] += u32::from(selected);
            c.selected_cols[x / 4] += u16::from(selected);
        }
    }
    c
}

impl Read {
    pub(super) fn log(&self, window: u64, list: u64, ordinal: usize) {
        let mut p = std::ptr::null_mut();
        // SAFETY: only after completion, only read the regions actually copied.
        unsafe {
            if self
                .dest
                .Map(
                    0,
                    Some(&D3D12_RANGE {
                        Begin: 0,
                        End: SIZE,
                    }),
                    Some(&mut p),
                )
                .is_err()
                || p.is_null()
            {
                tracing::warn!(window, list, ordinal, "Arc cluster inputs missing");
                return;
            }
            let base = p.cast::<u8>();
            let grid = self
                .src
                .grid
                .is_some()
                .then(|| std::slice::from_raw_parts(base.cast::<u32>(), WORDS));
            let dims = self
                .src
                .dims
                .is_some()
                .then(|| base.add(BYTES).cast::<[u32; 2]>().read_unaligned());
            let c = count(dims, grid, |i, x, y| {
                self.maps[i].then(|| {
                    let row = base.add(map_at(i) + y * PITCH);
                    if i == 2 {
                        row.cast::<u32>().add(x).read_unaligned()
                    } else {
                        row.cast::<u16>().add(x).read_unaligned() as u32
                    }
                })
            });
            self.dest.Unmap(0, Some(&D3D12_RANGE::default()));
            tracing::info!(window,list,ordinal,maps=?self.maps,grid=self.src.grid.is_some(),?dims,sides=?c.sides,tiles=?c.grid_cols,gates=?c.gate_cols,selected=?c.selected_cols,"Arc cluster inputs");
        }
    }
}

#[test]
fn distinguish_gate_grid_and_index_limits() {
    let mut grid = vec![0u32; WORDS];
    for b in grid.chunks_exact_mut(13) {
        b[2] = 1
    }
    let active = |i, _, _| Some([32u32, 63, 0x80000000][i]);
    let ok = count(Some([17, 32]), Some(&grid), active);
    assert_eq!(ok.sides[1], [382, 382 * 32, 6112, 0, 6112, 6112, 0]);
    let gated = count(Some([17, 32]), Some(&grid), |i, x, y| {
        if i == 2 && x / 4 * 17 + y / 4 >= 128 {
            Some(0)
        } else {
            active(i, x, y)
        }
    });
    assert_eq!(gated.sides[1][2], 0);
    assert_eq!(gated.sides[1][0], 382);
    let wide = count(Some([17, 128]), Some(&grid), active);
    assert_eq!(wide.sides[1][3], 6112);
    grid[128 * 32 * 13..].fill(0);
    let limited = count(Some([17, 32]), Some(&grid), active);
    assert_eq!(limited.sides[1], [0, 0, 6112, 0, 0, 0, 0]);
    assert_eq!(limited.sides[0][5], 2048);
}
