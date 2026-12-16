// SPDX-License-Identifier: GPL-3.0-or-later
//! Offline QA for PID 22720. Sample actual texels in the DIRECT stream.
//! Point, pair, list and recording clock are distinct. No shader substitution.
//! Depth plane 0 is always copied in full as required by CopyTextureRegion.
use super::super::{HostList, Pool};
use super::Ticket;
use crate::{barriers, host, object::This};
use std::sync::{
    OnceLock,
    atomic::{AtomicUsize, Ordering::Relaxed},
};
use windows::Win32::Graphics::Direct3D12::*;
use windows::core::Interface;
pub(crate) mod field;
pub(crate) mod surface;

// Full HD coordinates from the PNGs. Keep controls on both sides of the lower band.
// No inversion of jitter or temporal filtering is implied by this nominal grid.
const AT: [(u32, u32); 10] = [
    (1000, 809),
    (1000, 928),
    (1156, 297),
    (851, 149),
    (545, 520),
    (1298, 255),
    (643, 71),
    (360, 809),
    (1520, 809),
    (960, 540),
];
// PID 2588: interior points of four disjoint flashing components.
// Preserve the six historical probes at the beginning of the grid and
// the original footprint, including when the profile is disabled.
fn grid_for(reprojection: bool) -> [(u32, u32); AT.len()] {
    let mut grid = AT;
    if reprojection {
        grid[6..].copy_from_slice(&[(48, 446), (825, 221), (772, 690), (214, 468)]);
    }
    grid
}

// Fixed for the process. A new clock can start between recording a draw
// and XeSS, so changing the coordinates per clock would mix samples.
// Nominal Full HD points measured on PID 14376. Do not assume that a
// repeat run has the same camera, object or presentation at this clock.
const DISTANCE: [(u32, u32); AT.len()] = [
    (851, 149),  // reference outside the transient sky surface
    (1000, 90),  // 4933 sky
    (1357, 141), // 5135 missing strip
    (1122, 683), // 13800 dark band on dock
    (810, 231),  // 14000 second reddish area
    (1797, 231), // 17001 bars at right
    (207, 986),  // 17001 green band
    (1605, 484), // 23548 background at fence
    (374, 562),  // nearby red bush
    (1114, 572), // bicycle
];

fn grid() -> [(u32, u32); AT.len()] {
    use crate::host::arc_args::visibility::{ProbeScene, probe_scene};
    match probe_scene() {
        ProbeScene::Original => grid_for(false),
        ProbeScene::Motion3540 => grid_for(true),
        ProbeScene::Distance14376 => DISTANCE,
    }
}

const STEP: usize = 512;
const LANE: usize = STEP * AT.len();
const CAP: usize = 32 << 20;
const SLOTS: usize = 12;
static USED: AtomicUsize = AtomicUsize::new(0);
static SEQ: AtomicUsize = AtomicUsize::new(1);

pub(crate) fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        matches!(
            std::env::var("LARP_ARC_POINTS").as_deref(),
            Ok("bridge-v1" | "motion-v1")
        ) && super::enabled()
            && crate::pipeline::arc_trace::visibility()
    })
}
fn window() -> Option<u64> {
    enabled()
        .then(crate::host::arc_args::window)
        .flatten()
        .or_else(surface::recording)
}
fn points(w: u64, h: u32) -> Option<[(u32, u32); AT.len()]> {
    map_points(grid(), w, h)
}

fn map_points(layout: [(u32, u32); AT.len()], w: u64, h: u32) -> Option<[(u32, u32); AT.len()]> {
    if !matches!((w, h), (1280, 720) | (1920, 1080)) {
        return None;
    }
    Some(layout.map(|(x, y)| (((2 * x + 1) * w as u32) / 3840, ((2 * y + 1) * h) / 2160)))
}
struct Reservation(usize);
impl Reservation {
    fn take(n: usize) -> Option<Self> {
        let limit =
            CAP.min(host::optional_copy_budget(crate::pipeline::avail_memory_headroom()) as usize);
        let charge = n.max(65536);
        USED.fetch_update(Relaxed, Relaxed, |v| {
            v.checked_add(charge).filter(|&t| t <= limit)
        })
        .ok()?;
        Some(Self(charge))
    }
}
impl Drop for Reservation {
    fn drop(&mut self) {
        USED.fetch_sub(self.0, Relaxed);
    }
}

struct Layout {
    at: [(u32, u32); AT.len()],
    fp: D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
    bytes: usize,
    stride: usize,
    whole: bool,
}
fn layout(
    device: &ID3D12Device,
    d: &D3D12_RESOURCE_DESC,
    depth: bool,
    expand: bool,
) -> Option<Layout> {
    let at = points(d.Width, d.Height)?;
    if d.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D
        || d.SampleDesc.Count != 1
        || d.DepthOrArraySize != 1
        || d.MipLevels != 1
        || d.Flags.contains(D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL) != depth
    {
        return None;
    }
    if !depth && !expand {
        let bpp = match d.Format.0 {
            9..=11 => 8,
            23..=24 | 26..=29 | 33..=35 | 87 | 90 | 91 => 4,
            _ => return None,
        };
        return Some(Layout {
            at,
            fp: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                Offset: 0,
                Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                    Format: d.Format,
                    Width: 1,
                    Height: 1,
                    Depth: 1,
                    RowPitch: 256,
                },
            },
            bytes: 2 * LANE,
            stride: bpp,
            whole: false,
        });
    }
    if (depth && d.Format.0 != 19) || (!depth && !matches!(d.Format.0, 10 | 34)) {
        return None;
    }
    let (mut fp, mut rows, mut row, mut total) = (
        D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default(),
        0u32,
        0u64,
        0u64,
    );
    // SAFETY: one live, non-MSAA 2D surface. Only subresource 0.
    unsafe {
        device.GetCopyableFootprints(
            d,
            0,
            1,
            0,
            Some(&mut fp),
            Some(&mut rows),
            Some(&mut row),
            Some(&mut total),
        )
    };
    if fp.Offset != 0
        || fp.Footprint.Width as u64 != d.Width
        || fp.Footprint.Height != d.Height
        || rows != d.Height
        || row % d.Width != 0
        || !matches!(row / d.Width, 4 | 8)
        || u64::from(fp.Footprint.RowPitch) < row
        || total > 16 << 20
        || total < (rows - 1) as u64 * fp.Footprint.RowPitch as u64 + row
    {
        return None;
    }
    Some(Layout {
        at,
        fp,
        bytes: total as usize,
        stride: (row / d.Width) as usize,
        whole: true,
    })
}

struct Plane {
    _reserve: Reservation,
    src: ID3D12Resource,
    dest: ID3D12Resource,
    layout: Layout,
    initial: u32,
    owner: usize,
    format: i32,
}
impl Plane {
    fn new(
        list: &HostList,
        id: This,
        expected: Option<&ID3D12Resource>,
        fmt: Option<i32>,
        depth: bool,
        draw: bool,
    ) -> Option<Self> {
        if id.is_null() || list.compute {
            return None;
        }
        let tex = crate::resource::host_copy_made(id)?;
        let src = &tex.texture;
        if tex.rest().is_some() || expected.is_some_and(|e| e.as_raw() != src.as_raw()) {
            return None;
        }
        let initial = list.layout_of_now(&tex, 0)?;
        let last = list.last_use(&tex)?;
        if draw {
            if last != 4 || initial != D3D12_BARRIER_LAYOUT_RENDER_TARGET.0 as u32 {
                return None;
            }
        } else if last != host::TEXTURE_READ
            || !barriers::holds(initial, barriers::ACCESS_SHADER_RESOURCE)
        {
            return None;
        }
        // SAFETY: src is retained by tex and by the list.
        let d = unsafe { src.GetDesc() };
        if fmt.is_some_and(|i| d.Format.0 != i)
            || (draw && !d.Flags.contains(D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET))
        {
            return None;
        }
        let gpu = host::host()?;
        let expand = !draw && !depth && field::on() && d.Width == 1280 && d.Height == 720;
        let reserve_for = |full| {
            let l = layout(&gpu.device, &d, depth, full)?;
            let charge = Reservation::take(l.bytes)?;
            let dest = gpu.read_back_buffer(Pool::Diagnostics, l.bytes as u64)?;
            Some((l, charge, dest))
        };
        // Keep the old samples if a full optional plane is too expensive.
        let (layout, reserve, dest) =
            reserve_for(expand).or_else(|| expand.then(|| reserve_for(false)).flatten())?;
        let owner = crate::host::arc_args::point_owner(&tex);
        Some(Self {
            src: src.clone(),
            dest,
            initial,
            layout,
            owner,
            format: d.Format.0,
            _reserve: reserve,
        })
    }
    fn copy(&self, list: &HostList, second: bool) {
        let lay = &self.layout;
        let [to_read, back] = barriers::around(
            &self.src,
            [0; 6],
            self.initial,
            barriers::ACCESS_COPY_SOURCE,
        );
        let transition = !barriers::holds(self.initial, barriers::ACCESS_COPY_SOURCE);
        if transition {
            barriers::record_textures(&list.list, &[to_read]);
        }
        // SAFETY: both resources are held by this list until its normal reset.
        // Point copies use disjoint 512-byte offsets. No stencil read.
        unsafe {
            let from = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&self.src),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    SubresourceIndex: 0,
                },
            };
            for (i, &(x, y)) in lay.at.iter().enumerate() {
                let mut placed = lay.fp;
                if !lay.whole {
                    placed.Offset = (i * STEP + usize::from(second) * LANE) as u64;
                }
                let to = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(&self.dest),
                    Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                        PlacedFootprint: placed,
                    },
                };
                let rect = D3D12_BOX {
                    left: x,
                    top: y,
                    right: x + 1,
                    bottom: y + 1,
                    front: 0,
                    back: 1,
                };
                list.list.CopyTextureRegion(
                    &to,
                    0,
                    0,
                    0,
                    &from,
                    if lay.whole {
                        None
                    } else {
                        Some(&rect as *const _)
                    },
                );
                if lay.whole {
                    break;
                }
            }
        }
        if transition {
            barriers::record_textures(&list.list, &[back]);
        }
    }
    fn read(&self, second: bool) -> Option<[u64; AT.len()]> {
        let lay = &self.layout;
        if second && lay.whole {
            return None;
        }
        let (start, n) = if lay.whole {
            (0, lay.bytes)
        } else {
            (usize::from(second) * LANE, LANE)
        };
        let mut ptr = std::ptr::null_mut();
        // SAFETY: called only after the consuming fence. Read just initialized
        // texels, including only the first four bytes of the depth plane.
        unsafe {
            self.dest
                .Map(
                    0,
                    Some(&D3D12_RANGE {
                        Begin: start,
                        End: start + n,
                    }),
                    Some(&mut ptr),
                )
                .ok()?;
            let mut result = None;
            if !ptr.is_null() {
                let words = lay.at.map(|(x, y)| {
                    if lay.whole {
                        let at = y as usize * lay.fp.Footprint.RowPitch as usize
                            + x as usize * lay.stride;
                        let p = ptr.cast::<u8>().add(at);
                        if self.format == 10 && lay.stride == 8 {
                            p.cast::<u64>().read_unaligned()
                        } else {
                            u64::from(p.cast::<u32>().read_unaligned())
                        }
                    } else {
                        0
                    }
                });
                let mut words = words;
                if !lay.whole {
                    for (i, q) in words.iter_mut().enumerate() {
                        let src = ptr.cast::<u8>().add(start + i * STEP);
                        *q = if lay.stride == 8 {
                            src.cast::<u64>().read_unaligned()
                        } else {
                            u64::from(src.cast::<u32>().read_unaligned())
                        };
                    }
                }
                result = Some(words);
            }
            self.dest.Unmap(0, Some(&D3D12_RANGE::default()));
            result
        }
    }
}
pub(crate) struct Sample {
    source: Plane,
    window: u64,
    pair: u64,
    label: String,
    seq: usize,
}
impl Sample {
    pub(crate) fn landed(&self, list: u64) {
        let s = &self.source;
        // SAFETY: the source is retained until this list is recycled.
        let shape = unsafe { s.src.GetDesc() };
        let Some(before) = s.read(false) else {
            tracing::warn!(list, seq = self.seq, "Arc point unreadable");
            return;
        };
        let after = if self.pair == 0 { s.read(true) } else { None };
        if self.pair == 0 && after.is_none() {
            tracing::warn!(list, seq = self.seq, "Arc point lost after");
            return;
        }
        tracing::info!(window=self.window,list,seq=self.seq,pair=self.pair,owner=s.owner,format=s.format,
            width=shape.Width,height=shape.Height,footprint=s.layout.fp.Footprint.Format.0,
            ?before,?after,label=%self.label,"Arc point landed");
        if self.pair != 0 && field::on() {
            field::landed(self, list);
        }
    }
    pub(crate) fn finish(self, list: &HostList) {
        self.source.copy(list, true);
        list.observe_point(self);
    }
}
pub(super) fn input(
    list: &HostList,
    d: &crate::xess::Dispatch,
    t: &Ticket,
    color: &ID3D12Resource,
    z: &ID3D12Resource,
    motion: &ID3D12Resource,
) {
    if !enabled() || d.upscale != [1920, 1080] || d.render != [1280, 720] {
        return;
    }
    if field::on() {
        field::remember(d, motion, z);
    }
    if !super::late_target(t.clock, crate::host::arc_args::point_windows())
        && !surface::includes(t.clock)
    {
        return;
    }
    tracing::info!(window=t.clock,pair=t.pair,list=list.id(),points=?grid(),render=?d.render,jitter=?d.jitter,
        mvscale=?d.vectors_scale,reset=d.reset,"Arc point XeSS input");
    let mut inputs = [
        ("color", d.color, 10, color),
        ("motion", d.vectors, 34, motion),
        ("depth", d.depth, 19, z),
    ];
    if field::on() {
        inputs.rotate_left(1);
    }
    for (name, id, fmt, src) in inputs {
        if let Some(source) = Plane::new(list, id, Some(src), Some(fmt), name == "depth", false) {
            source.copy(list, false);
            list.observe_point(Sample {
                source,
                window: t.clock,
                pair: t.pair,
                seq: SEQ.fetch_add(1, Relaxed),
                label: name.into(),
            });
        } else {
            tracing::info!(
                window = t.clock,
                pair = t.pair,
                name,
                "Arc point unavailable"
            );
        }
    }
}

// PID 13656 and 1684: frequent MV bindings with no landed draw samples.
// Use part of the existing SurfaceTrace allowance only when explicitly requested.
const MESH_PAIRS: [(&str, &str); 5] = [
    ("3a087a87f2a2ad3c", "89069e131eabee03"),
    ("45f081396c2c59ba", "59b1ba494f18c894"),
    ("41746154e1045330", "1b76a3859a228436"),
    ("0a2ea81ca59d6510", "4b3d2c8f7a15e7a1"),
    ("7cf19b4fb4254927", "0f875cb82084eaae"),
];
const PAIR_LIMIT: usize = 4;
const GENERAL: usize = 96 - PAIR_LIMIT * MESH_PAIRS.len();
const FIRST_EDGE: usize = 5 + MESH_PAIRS.len();
const STARTS: usize = FIRST_EDGE + 3;
const LANES: usize = STARTS + 1;
const START_LIMIT: usize = 36;
const REST: usize = GENERAL - 3 * PAIR_LIMIT - START_LIMIT;

// In pairs-v3, cover the run boundaries observed in PID 32600. A clock
// change or list split breaks adjacency; never guess from an ordinal alone.
fn boundary_lane(edge: Option<usize>, base: Option<(usize, usize)>, ordinal: Option<usize>) -> Option<(usize, usize)> {
    match (edge, base, ordinal) {
        (Some(e @ 0..=2), _, _) => Some((FIRST_EDGE + e, PAIR_LIMIT)),
        (_, Some((5, _)), Some(1)) => Some((STARTS, START_LIMIT)),
        (_, Some((4, _)), _) => Some((4, REST)),
        _ => base,
    }
}

#[test]
fn arc_mesh_transition_budget() {
    assert_eq!(boundary_lane(None, Some((4, GENERAL)), Some(1)), Some((4, 28)));
    assert_eq!(boundary_lane(None, Some((5, 4)), Some(1)), Some((STARTS, 36)));
    assert_eq!(boundary_lane(None, Some((5, 4)), Some(2)), Some((5, 4)));
    for e in 0..3 {
        assert_eq!(boundary_lane(Some(e), Some((5, 4)), Some(17)), Some((FIRST_EDGE + e, 4)));
    }
    let mut total = 0;
    for phase in 0..3 {
        let quota = |n| burst_allowance(n, Some(phase));
        total += quota(REST) + quota(START_LIMIT) + (MESH_PAIRS.len()+3) * quota(PAIR_LIMIT);
    }
    assert_eq!(total, 96);
}

fn mesh_point_lane(active: bool, mesh: &str, pixel: &str, ordinal: Option<usize>) -> Option<(usize, usize)> {
    if active {
        if let Some(pair) = MESH_PAIRS.iter().position(|&p| p == (mesh, pixel)) {
            return Some((5 + pair, PAIR_LIMIT));
        }
    }
    matches!(ordinal, Some(1 | 17)).then_some((4, if active { GENERAL } else { 96 }))
}

#[test]
fn arc_mesh_point_reservations() {
    let mut budget = 0;
    for (i, &(ms, ps)) in MESH_PAIRS.iter().enumerate() {
        let (lane, limit) = mesh_point_lane(true, ms, ps, Some(8)).unwrap();
        assert_eq!(lane, 5 + i);
        assert_eq!(mesh_point_lane(true, ms, ps, Some(1)), Some((lane, limit)));
        assert_eq!(mesh_point_lane(true, ms, "", Some(8)), None);
        assert_eq!(mesh_point_lane(false, ms, ps, Some(8)), None);
        assert_eq!(mesh_point_lane(false, ms, ps, Some(17)), Some((4, 96)));
        budget += limit;
    }
    assert_eq!(mesh_point_lane(true, "", "", Some(17)), Some((4, 96 - budget)));
    assert_eq!(mesh_point_lane(true, "", "", None), None);
}

// PID 32600: all four samples per pair landed on the first presentation
// of a burst, leaving the stripe at 7960 uncovered. Preserve each lane's
// total and isolate recording clocks so late probes cannot be starved.
fn burst_allowance(limit: usize, phase: Option<usize>) -> usize {
    match phase {
        None => limit,
        Some(0 | 1) => limit / 3,
        Some(2) => limit - 2 * (limit / 3),
        _ => 0,
    }
}

#[test]
fn arc_mesh_burst_budget() {
    for limit in [24, 18, 10, 12, GENERAL, PAIR_LIMIT] {
        assert_eq!(burst_allowance(limit, None), limit);
        let shares = [0, 1, 2].map(|n| burst_allowance(limit, Some(n)));
        assert_eq!(shares.iter().sum::<usize>(), limit);
        assert!(shares.iter().all(|&n| n > 0));
        if limit == PAIR_LIMIT {
            assert_eq!(shares, [1, 1, 2]);
        }
    }
}

pub(crate) fn draw(
    list: &HostList,
    pipeline: This,
    targets: &[usize],
    depth: usize,
    kind: &'static str,
) -> Option<Sample> {
    let clock = window()?;
    if list.compute || pipeline.is_null() {
        return None;
    }
    const TOTAL: usize = SLOTS + 3 * surface::MAX;
    static FOCUS: OnceLock<u8> = OnceLock::new();
    let mode = if surface::on() {
        *FOCUS.get_or_init(|| match std::env::var("LARP_ARC_MESH_POINTS").as_deref() {
            Ok("pairs-v1") => 1,
            Ok("pairs-v2") => 2,
            Ok("pairs-v3") => 3,
            _ => 0,
        })
    } else {
        0
    };
    let mut phase = None;
    let idx = if let Some(slot) = surface::slot(clock, 1) {
        if mode >= 2 {
            phase = Some(surface::phase(slot, clock)?);
        }
        SLOTS + 3 * slot + phase.unwrap_or(0)
    } else {
        crate::host::arc_args::point_windows()
            .binary_search(&clock)
            .ok()?
    };
    if idx >= TOTAL {
        return None;
    }
    let p = crate::pipeline::host_pipeline(pipeline)?;
    if p.compute {
        return None;
    }
    let target = if field::on() {
        field::graphics(list, &p, clock, kind, targets, depth)?
    } else {
        targets.first().copied().filter(|t| *t != 0)?
    };
    // Independent quotas prevent early geometry from consuming every sample.
    static COUNTS: [[AtomicUsize; LANES]; TOTAL] =
        [const { [const { AtomicUsize::new(0) }; LANES] }; TOTAL];
    // PID 13656 consumed its mesh quota on the first 18 bindings. Keep
    // a separate quota across lists, including passes after those draws.
    let (ordinal, edge) = if surface::on() {
        list.arc_motion_ordinal(mode == 3)
            .map_or((None, None), |(n, edge)| (Some(n), edge))
    } else {
        (None, None)
    };
    let watched = p.stages.iter().any(|s| {
        crate::pipeline::arc_trace::watched(&s.shader.hash)
            || matches!(
                s.shader.hash.as_str(),
                "05a8a301c0003780" | "c4a269f4eeba3cac"
            )
    });
    let active = mode != 0;
    let hash = |stage| {
        p.stages.iter().find(|s| s.shader.stage == stage)
            .map_or("", |s| s.shader.hash.as_str())
    };
    let (ms, ps) = if active && p.mesh { (hash("mesh"), hash("pixel")) } else { ("", "") };
    let mut reservation = mesh_point_lane(active, ms, ps, ordinal);
    if mode == 3 {
        reservation = boundary_lane(edge, reservation, ordinal);
    }
    let (lane, limit) = if let Some(slot) = reservation {
        slot
    } else if watched {
        (0, 24)
    } else if p.mesh {
        (1, 18)
    } else if kind == "indexed" {
        (2, 10)
    } else {
        (3, 12)
    };
    let limit = burst_allowance(limit, phase);
    let counter = &COUNTS[idx][lane];
    if counter.load(Relaxed) > limit {
        return None;
    }
    let Some(source) = Plane::new(list, target as This, None, None, false, true) else {
        if lane >= 5 {
            static MISSED: [[AtomicUsize; LANES - 5]; TOTAL] =
                [const { [const { AtomicUsize::new(0) }; LANES - 5] }; TOTAL];
            if MISSED[idx][lane - 5].fetch_add(1, Relaxed) == 0 {
                tracing::info!(window = clock, lane, ms, ps, "Arc mesh point plane unavailable");
            }
        }
        return None;
    };
    let n = counter.fetch_add(1, Relaxed);
    if n >= limit {
        if n == limit {
            tracing::info!(window = clock, lane, limit, "Arc point partial coverage");
        }
        return None;
    }
    let mut label = format!("{kind} {}", p.name);
    if let Some(n) = ordinal {
        use std::fmt::Write;
        let _ = write!(label, " mv_draw={n}");
    }
    if let Some(phase) = phase {
        use std::fmt::Write;
        let _ = write!(label, " burst_phase={phase}");
    }
    if lane >= 5 {
        use std::fmt::Write;
        let _ = write!(label, " mesh_probe={lane}");
    }
    for s in &p.stages {
        use std::fmt::Write;
        let _ = write!(
            label,
            " {}={} fallback={}",
            s.shader.stage, s.shader.hash, s.fallback
        );
        if ordinal.is_some() {
            let _ = write!(label, " tag={:?}", s.shader.arc_point_name());
        }
    }
    let seq = SEQ.fetch_add(1, Relaxed);
    source.copy(list, false);
    Some(Sample {
        source,
        window: clock,
        pair: 0,
        label,
        seq,
    })
}

#[test]
fn arc_points_distance_scene_uses_distinct_motion_cells() {
    assert_eq!(map_points(DISTANCE, 1920, 1080), Some(DISTANCE));
    let cells = map_points(DISTANCE, 1280, 720).unwrap();
    assert_eq!(cells, [
        (567, 99), (667, 60), (905, 94), (748, 455), (540, 154),
        (1198, 154), (138, 657), (1070, 323), (249, 375), (743, 381),
    ]);
    assert_eq!(cells.iter().collect::<std::collections::HashSet<_>>().len(), AT.len());
}

#[test]
fn arc_points_reprojection_matches_captured_motion_cells() {
    let grid = grid_for(true);
    assert_eq!(grid_for(false), AT);
    assert_eq!(&grid[..6], &AT[..6]);
    assert_eq!(map_points(grid, 1920, 1080), Some(grid));
    let mv = map_points(grid, 1280, 720).unwrap();
    assert_eq!(&mv[6..], &[(32, 297), (550, 147), (515, 460), (143, 312)]);
    assert_eq!(mv.iter().collect::<std::collections::HashSet<_>>().len(), AT.len());
}

#[test]
fn arc_points_nominal_are_inside_selected_texels() {
    let grid = points(1280, 720).unwrap();
    assert_eq!(grid[0], (667, 539));
    assert_eq!(grid[1], (667, 619));
    assert_eq!(grid[2], (771, 198));
    assert!(grid.iter().all(|&(x, y)| x < 1280 && y < 720));
    assert_eq!(points(1920, 1080), Some(self::grid()));
    assert!(points(1280, 719).is_none());
    assert!(points(u64::MAX, u32::MAX).is_none());
}

#[test]
#[ignore = "requires an idle B580 and the DX12 debug layer"]
fn arc_b580_point_planes() {
    use windows::Win32::Graphics::Dxgi::Common::*;
    use windows::core::Interface;
    let gpu = host::host().unwrap();
    assert!(gpu.is_arc_b580());
    let old = host::TEST_VALIDATION_MESSAGES.load(Relaxed);
    let props = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_DEFAULT,
        CreationNodeMask: 1,
        VisibleNodeMask: 1,
        ..Default::default()
    };
    for (fmt, depth, bits) in [
        (
            DXGI_FORMAT_R32G8X24_TYPELESS,
            true,
            0.625f32.to_bits() as u64,
        ),
        (DXGI_FORMAT_R16G16_FLOAT, false, 0x38003c00),
        (DXGI_FORMAT_R16G16B16A16_FLOAT, false, 0x3c00340038003c00),
        (DXGI_FORMAT_R8G8B8A8_UNORM, false, 0xff4080ff),
    ] {
        let flags = if depth {
            D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL
        } else {
            D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET
        };
        let d = D3D12_RESOURCE_DESC1 {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: 1280,
            Height: 720,
            MipLevels: 1,
            DepthOrArraySize: 1,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Format: fmt,
            Flags: flags,
            ..Default::default()
        };
        let state = if depth {
            D3D12_BARRIER_LAYOUT_DEPTH_STENCIL_WRITE
        } else {
            D3D12_BARRIER_LAYOUT_RENDER_TARGET
        };
        let dev: ID3D12Device10 = gpu.device.cast().unwrap();
        let mut resource: Option<ID3D12Resource> = None;
        let optimized = if depth {
            D3D12_CLEAR_VALUE {
                Format: DXGI_FORMAT_D32_FLOAT_S8X24_UINT,
                Anonymous: D3D12_CLEAR_VALUE_0 {
                    DepthStencil: D3D12_DEPTH_STENCIL_VALUE {
                        Depth: 0.625,
                        Stencil: 0,
                    },
                },
            }
        } else {
            D3D12_CLEAR_VALUE {
                Format: fmt,
                Anonymous: D3D12_CLEAR_VALUE_0 { Color: [0.; 4] },
            }
        };
        // SAFETY: isolated typed test targets, list and heap retained through completion.
        unsafe {
            dev.CreateCommittedResource3(
                &props,
                D3D12_HEAP_FLAG_NONE,
                &d,
                state,
                Some(&optimized),
                None,
                None,
                &mut resource,
            )
            .unwrap();
            let src = resource.unwrap();
            let shape = src.GetDesc();
            let lay = layout(&gpu.device, &shape, depth, false).unwrap();
            let n = lay.bytes;
            let dest = gpu.read_back_buffer(Pool::Diagnostics, n as u64).unwrap();
            let (poison, addr) = gpu.upload_buffer(Pool::Diagnostics, n as u64).unwrap();
            assert!(!addr.is_null());
            addr.cast::<u8>().write_bytes(0xa5, n);
            let sample = Plane {
                src,
                dest,
                _reserve: Reservation::take(n).unwrap(),
                layout: lay,
                owner: 0,
                format: fmt.0,
                initial: state.0 as u32,
            };
            let heap: ID3D12DescriptorHeap = dev
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: if depth {
                        D3D12_DESCRIPTOR_HEAP_TYPE_DSV
                    } else {
                        D3D12_DESCRIPTOR_HEAP_TYPE_RTV
                    },
                    NumDescriptors: 1,
                    ..Default::default()
                })
                .unwrap();
            let slot = heap.GetCPUDescriptorHandleForHeapStart();
            let list = gpu.new_list().unwrap();
            list.note_gpu_work();
            list.list
                .CopyBufferRegion(&sample.dest, 0, &poison, 0, n as u64);
            crate::barriers::wait(&list, crate::barriers::Wait::CopyBefore);
            if depth {
                let view = D3D12_DEPTH_STENCIL_VIEW_DESC {
                    Format: DXGI_FORMAT_D32_FLOAT_S8X24_UINT,
                    ViewDimension: D3D12_DSV_DIMENSION_TEXTURE2D,
                    ..Default::default()
                };
                dev.CreateDepthStencilView(&sample.src, Some(&view), slot);
                list.list
                    .ClearDepthStencilView(slot, D3D12_CLEAR_FLAG_DEPTH, 0.625, 0, None);
                let [before, after] = barriers::around(
                    &sample.src,
                    [0; 6],
                    state.0 as u32,
                    barriers::ACCESS_SHADER_RESOURCE,
                );
                barriers::record_textures(&list.list, &[before]);
                let depth_view = Plane {
                    initial: D3D12_BARRIER_LAYOUT_SHADER_RESOURCE.0 as u32,
                    ..sample
                };
                depth_view.copy(&list, false);
                barriers::record_textures(&list.list, &[after]);
                list.close();
                gpu.execute(&[&list]);
                assert_eq!(depth_view.read(false).unwrap(), [bits; AT.len()]);
                assert!(depth_view.read(true).is_none());
                let mut raw = Vec::new();
                assert_eq!(field::write(&depth_view, &mut raw).unwrap(), 1280 * 720 * 4);
                assert!(raw.chunks_exact(4).all(|x| x == 0.625f32.to_le_bytes()));
                println!(
                    "depth plane=0 src={} stride={} format={} depth=0.625 x10",
                    fmt.0, depth_view.layout.stride, depth_view.layout.fp.Footprint.Format.0
                );
                list.release();
            } else {
                dev.CreateRenderTargetView(&sample.src, None, slot);
                list.list.ClearRenderTargetView(slot, &[0.0; 4], None);
                sample.copy(&list, false);
                // Upload a single, deterministic raw texel. Keep all other texels at
                // the optimized clear value and poison the entire readback first.
                let (upload, at) = gpu.upload_buffer(Pool::Diagnostics, 512).unwrap();
                assert!(!at.is_null());
                at.cast::<u64>().write_unaligned(bits);
                let to = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(&sample.src),
                    Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                        SubresourceIndex: 0,
                    },
                };
                let from = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(&upload),
                    Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                        PlacedFootprint: sample.layout.fp,
                    },
                };
                let [a, b] = barriers::around(
                    &sample.src,
                    [0; 6],
                    sample.initial,
                    barriers::ACCESS_COPY_DEST,
                );
                barriers::record_textures(&list.list, &[a]);
                list.list.CopyTextureRegion(&to, 667, 539, 0, &from, None);
                if fmt.0 == 34 {
                    let (extra, p) = gpu.upload_buffer(Pool::Diagnostics, 512).unwrap();
                    assert!(!p.is_null());
                    p.cast::<u32>().write_unaligned(0xfe00fe00);
                    let from2 = D3D12_TEXTURE_COPY_LOCATION {
                        pResource: std::mem::transmute_copy(&extra),
                        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                            PlacedFootprint: sample.layout.fp,
                        },
                    };
                    list.list.CopyTextureRegion(&to, 687, 195, 0, &from2, None);
                    list.hold(Box::new(extra));
                }
                barriers::record_textures(&list.list, &[b]);
                sample.copy(&list, true);
                let whole = if matches!(fmt.0, 10 | 34) {
                    let lay = layout(&gpu.device, &shape, false, true).unwrap();
                    let n = lay.bytes;
                    let full = Plane {
                        _reserve: Reservation::take(n).unwrap(),
                        src: sample.src.clone(),
                        dest: gpu.read_back_buffer(Pool::Diagnostics, n as u64).unwrap(),
                        layout: lay,
                        initial: sample.initial,
                        owner: 0,
                        format: fmt.0,
                    };
                    full.copy(&list, false);
                    Some(full)
                } else {
                    None
                };
                list.close();
                gpu.execute(&[&list]);
                let a = sample.read(false).unwrap();
                let b = sample.read(true).unwrap();
                assert_eq!(a, [0; AT.len()]);
                assert_eq!(b[0], bits);
                assert_eq!(&b[1..], &a[1..]);
                if let Some(full) = whole {
                    assert_eq!(full.read(false).unwrap(), b);
                    let mut raw = Vec::new();
                    let stride = full.layout.stride;
                    assert_eq!(field::write(&full, &mut raw).unwrap(), 1280 * 720 * stride);
                    for (index, t) in raw.chunks_exact(stride).enumerate() {
                        let expected: u64 = match (index % 1280, index / 1280) {
                            (667, 539) => bits,
                            (687, 195) if fmt.0 == 34 => 0xfe00fe00,
                            _ => 0,
                        };
                        assert_eq!(t, &expected.to_le_bytes()[..stride], "texel {index}");
                    }
                    println!("full plane={} verified {} texels", fmt.0, 1280 * 720);
                }
                println!(
                    "src={} changed = (667,539), raw={:x}, 9 controls unchanged",
                    fmt.0, b[0]
                );
                list.release();
            }
        }
        assert!(gpu.log_messages().is_none());
        assert_eq!(host::TEST_VALIDATION_MESSAGES.load(Relaxed), old);
    }
    assert_eq!(USED.load(Relaxed), 0);
}
