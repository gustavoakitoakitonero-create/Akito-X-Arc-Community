// SPDX-License-Identifier: GPL-3.0-or-later
//! Observe actual staged buffer views and bracket potential grid writers.
//! Never infer a store from binding alone. No addresses or buffer data logged.
use super::{HostList, OnceLock, Pool, Wait, strips, wait};
use crate::descriptor::{host::buffer_range, stage::Taken};
use std::sync::atomic::{AtomicUsize, Ordering};
use windows::Win32::Graphics::Direct3D12::{D3D12_RANGE, ID3D12Resource};

const TILE: usize = 32 * 13;
const GRID: u64 = (510 * TILE * 4) as u64;
const TILES: [usize; 7] = [0, 63, 126, 127, 128, 255, 509];
const HALF: usize = TILE * TILES.len() * 4;

pub(crate) fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var("LARP_ARC_LIGHT_WRITERS").as_deref() == Ok("1")
            && super::light::enabled()
            && super::hdr::enabled()
    })
}

fn record() -> Option<u64> {
    static N: AtomicUsize = AtomicUsize::new(0);
    let w = super::window()?;
    let i = N.fetch_add(1, Ordering::Relaxed);
    if i == 24000 {
        tracing::warn!("Arc writer log truncated");
    }
    (i < 24000).then_some(w)
}

pub(crate) fn copied(list: u64, src: u64, at: u64, dst: u64, into: u64, len: u64) {
    if let Some(window) = record() {
        tracing::info!(window, list, src, at, dst, into, len, "Arc writer copy");
    }
}

fn checked(base: u64, resource: u64, offset: u64, len: u64, width: u64) -> bool {
    len > 0
        && offset >= base
        && offset
            .checked_add(len)
            .is_some_and(|end| end <= width && end - base <= resource)
}

pub(super) fn observe(
    list: &HostList,
    cs: &str,
    user: u32,
    slot: usize,
    word: u32,
    t: &Taken,
    fmt: u32,
    uav: bool,
) {
    let Some(((shadow, address, resource), _, _)) = t.answer() else {
        return;
    };
    let Some((start, len)) = buffer_range(t.view()) else {
        return;
    };
    let Some(base) = shadow.offset_in(address) else {
        return;
    };
    let Some(offset) = shadow.offset_in(start) else {
        return;
    };
    let Some(window) = record() else { return };
    let id = shadow.id();
    let valid =
        checked(base, resource, offset, len, shadow.host_shape().0) && shadow.left(start) >= len;
    tracing::info!(
        window,
        list = list.id(),
        cs,
        user,
        slot,
        word,
        fmt,
        uav,
        id,
        base,
        resource,
        offset,
        len,
        valid,
        "Arc writer view"
    );
    // Restrict GPU copies to candidates with the expected payload and at most
    // the backing store's final 64 KiB alignment padding.
    if uav && valid && offset % 4 == 0 && (GRID..=GRID.next_multiple_of(65536)).contains(&len) {
        super::uav::writer(
            list,
            Region {
                slot,
                src: shadow.buffer.clone(),
                id,
                offset,
                len,
            },
        );
    }
}

#[derive(Clone)]
pub(super) struct Region {
    slot: usize,
    src: ID3D12Resource,
    id: u64,
    offset: u64,
    len: u64,
}

impl Region {
    pub(super) fn same(&self, r: &Self) -> bool {
        self.id == r.id && self.offset == r.offset && self.len == r.len
    }
    pub(super) fn begin(self, list: &HostList) -> Option<Pair> {
        strips::reserve(HALF * 2)?;
        let dest = super::super::host()?.read_back_buffer(Pool::Diagnostics, (HALF * 2) as u64)?;
        let p = Pair { region: self, dest };
        p.copy(list, 0);
        Some(p)
    }
}

pub(super) struct Pair {
    region: Region,
    dest: ID3D12Resource,
}

impl Pair {
    pub(super) fn source(&self) -> Option<Region> {
        (self.region.slot == 0 && self.region.len == GRID).then(|| self.region.clone())
    }
    fn copy(&self, list: &HostList, half: usize) {
        wait(list, Wait::CopyBefore);
        for (i, tile) in TILES.into_iter().enumerate() {
            // SAFETY: checked view fully contains GRID and each sample lies inside
            // GRID. Destination is private. The submitted list retains both.
            unsafe {
                list.list.CopyBufferRegion(
                    &self.dest,
                    (half + i * TILE * 4) as u64,
                    &self.region.src,
                    self.region.offset + (tile * TILE * 4) as u64,
                    (TILE * 4) as u64,
                );
            }
        }
        wait(list, Wait::CopyAfter);
    }
    pub(super) fn end(&self, list: &HostList) {
        self.copy(list, HALF);
    }
    pub(super) fn log(&self, window: u64, list: u64, ordinal: usize, pipeline: &str) {
        let Some(stats) = self.stats() else {
            tracing::warn!(window, list, ordinal, "Arc writer map failed");
            return;
        };
        if let Some(label) = pipeline.strip_prefix("watch ") {
            tracing::info!(window,list,ordinal,label,id=self.region.id,offset=self.region.offset,len=self.region.len,tiles=?TILES,?stats,"Arc writer bracket");
        } else {
            tracing::info!(window,list,ordinal,pipeline,id=self.region.id,offset=self.region.offset,len=self.region.len,tiles=?TILES,?stats,"Arc writer samples");
        }
    }
    fn stats(&self) -> Option<[[u16; 4]; TILES.len()]> {
        let mut p = std::ptr::null_mut();
        // SAFETY: called from the retired batch, after completion. Each half
        // is fully initialized by the corresponding seven nonoverlapping copies.
        let stats = unsafe {
            if self
                .dest
                .Map(
                    0,
                    Some(&D3D12_RANGE {
                        Begin: 0,
                        End: HALF * 2,
                    }),
                    Some(&mut p),
                )
                .is_err()
                || p.is_null()
            {
                return None;
            }
            let words = std::slice::from_raw_parts(p.cast::<u32>(), HALF * 2 / 4);
            let stats = summarize(words);
            self.dest.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
            stats
        };
        Some(stats)
    }
}

fn summarize(words: &[u32]) -> [[u16; 4]; TILES.len()] {
    let (before, after) = words.split_at(HALF / 4);
    std::array::from_fn(|i| {
        let mut stats = [0u16; 4];
        for j in 0..TILE {
            let k = i * TILE + j;
            if j % 13 == 0 {
                stats[3] += u16::from(before[k] != after[k]);
                continue;
            }
            stats[0] += u16::from(before[k] != 0);
            stats[1] += u16::from(after[k] != 0);
            stats[2] += u16::from(before[k] != after[k]);
        }
        stats
    })
}

#[test]
fn arc_writer_subviews_and_boundary() {
    assert!(checked(128, GRID + 4, 132, GRID, GRID + 132));
    assert!(!checked(128, GRID, 132, GRID, GRID + 132));
    assert!(!checked(128, GRID, 127, GRID, GRID + 132));
    assert!(!checked(0, u64::MAX, u64::MAX, 1, u64::MAX));
    assert_eq!(TILES.last().unwrap() + 1, 510);
    let mut w = vec![0; HALF / 2];
    w[3 * TILE + 1] = 1;
    w[HALF / 4 + 3 * TILE + 1] = 2;
    w[HALF / 4 + 4 * TILE] = 8;
    w[HALF / 4 + 4 * TILE + 14] = 16;
    let stats = summarize(&w);
    assert_eq!(stats[3], [1, 1, 1, 0]);
    assert_eq!(stats[4], [0, 1, 1, 1]);
    assert_eq!(stats[6], [0; 4]);
}

#[test]
#[ignore = "B580 with debug layer and a private buffer"]
fn arc_b580_writer_grid() {
    let gpu = super::super::host().unwrap();
    assert!(gpu.is_arc_b580());
    let offset = 256;
    let src = gpu.uav_buffer(Pool::Diagnostics, GRID + offset).unwrap();
    let (upload, ptr) = gpu.upload_buffer(Pool::Diagnostics, 2 * GRID).unwrap();
    let list = gpu.new_list().unwrap();
    list.note_gpu_work();
    // SAFETY: upload holds two grids, both buffer ranges validated by construction.
    // Keep the upload, list, source and readback live until execute returns.
    unsafe {
        ptr.write_bytes(0, (2 * GRID) as usize);
        for tile in 0..510 {
            let start = if tile < 128 { 0 } else { GRID as usize };
            ptr.add(start + (tile * TILE + 1) * 4)
                .cast::<u32>()
                .write_unaligned(7);
        }
        upload.Unmap(0, None);
        list.list.CopyBufferRegion(&src, offset, &upload, 0, GRID);
        let pair = Region {
            slot: 0,
            src: src.clone(),
            id: 1,
            offset,
            len: GRID,
        }
        .begin(&list)
        .unwrap();
        list.list
            .CopyBufferRegion(&src, offset, &upload, GRID, GRID);
        pair.end(&list);
        list.close();
        gpu.execute(&[&list]);
        let stats = pair.stats().unwrap();
        for (i, tile) in TILES.into_iter().enumerate() {
            assert_eq!(
                stats[i],
                if tile < 128 {
                    [1, 0, 1, 0]
                } else {
                    [0, 1, 1, 0]
                }
            );
        }
        list.release();
        assert!(gpu.log_messages().is_none());
    }
}
