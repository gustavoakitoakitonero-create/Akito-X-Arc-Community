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
pub(crate) mod direction;
pub(crate) mod boundary;
pub(crate) mod surface;
pub(crate) mod spare;
mod bridge;
mod scan;
pub(crate) mod alpha;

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

// One extra location in the dark component on the right in PID 9332.
// The control remains (1605,484). Keep the bush and bicycle in slots 8/9.
const STRIPE_9332: [(u32, u32); AT.len()] = {
    let mut grid = DISTANCE;
    grid[6] = (1881, 479);
    grid
};

fn grid() -> [(u32, u32); AT.len()] {
    use crate::host::arc_args::visibility::{ProbeScene, probe_scene};
    if bridge::v3() && crate::host::arc_args::mesh_input::stripe_9332() {
        let mut v3 = STRIPE_9332;
        v3[1] = (1003, 90); // (669,60) on the 720p grid of PID 2928
        v3[2] = (118, 39); // (79,26) in the same recording
        return v3;
    }
    match probe_scene() {
        ProbeScene::Original => grid_for(false),
        ProbeScene::Motion3540 => grid_for(true),
        ProbeScene::Distance14376 if crate::host::arc_args::mesh_input::stripe_9332() => STRIPE_9332,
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
    if !matches!((w, h), (1280, 720) | (1920, 1080) | (1120, 624)) {
        return None;
    }
    Some(layout.map(|(x, y)| (((2 * x + 1) * w as u32) / 3840, ((2 * y + 1) * h) / 2160)))
}
enum Reservation { Live(usize), Slot(u32) }
impl Reservation {
    fn take(n: usize) -> Option<Self> {
        let limit =
            CAP.min(host::optional_copy_budget(crate::pipeline::avail_memory_headroom()) as usize);
        let charge = n.max(65536);
        USED.fetch_update(Relaxed, Relaxed, |v| {
            v.checked_add(charge).filter(|&t| t <= limit)
        })
        .ok()?;
        Some(Self::Live(charge))
    }
}
impl Drop for Reservation {
    fn drop(&mut self) {
        match *self {
            Self::Live(bytes) => { USED.fetch_sub(bytes, Relaxed); }
            Self::Slot(slot) => spare::retire(slot),
        }
    }
}

struct Layout {
    scan: Option<scan::Scan>,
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
    if d.Width == 1120 && !bridge::v3() {return None;}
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
            scan: None,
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
        scan: None,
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
        allow_spare: bool,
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
        let expand = !draw && !depth && field::on() && scan::Scan::new(d.Width,d.Height).is_some();
        let compact = bridge::v3() && d.Format.0 == 34;
        let reserve_for = |full| {
            let mut l = layout(&gpu.device, &d, depth, full)?;
            if draw || compact { bridge::extend(&mut l, &d); }
            let charge = Reservation::take(l.bytes)?;
            let dest = gpu.read_back_buffer(Pool::Diagnostics, l.bytes as u64)?;
            Some((l, charge, dest))
        };
        // Keep the old samples if a full optional plane is too expensive.
        let (layout, reserve, dest) = reserve_for(expand)
            .or_else(|| expand.then(|| reserve_for(false)).flatten())
            .or_else(|| {
                if !allow_spare { return None; }
                // Only reuse a validated, existing destination. Depth stays whole.
                let mut l = layout(&gpu.device, &d, depth, false)?;
                if compact { bridge::extend(&mut l, &d); }
                let (charge, dest) = spare::take(l.bytes, depth, draw)?;
                Some((l, charge, dest))
            })?;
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
            bridge::copy(self, list, second, &from);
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
// QA.9 only. Offset 256 is past the first 1x1 footprint, before the
// second 512-aligned point. Keep the existing 64 KiB reservation.
const ARG_OFFSET: usize = 256;
use host::arc_args::mesh_input::{EXTRA as PACK_BYTES, Probe as PackProbe};
const PACK_OFFSET: usize = ARG_OFFSET + 16;
const _: () = assert!(PACK_OFFSET + PACK_BYTES <= STEP && PACK_BYTES % 4 == 0);

pub(crate) fn bridge_reserved() -> bool { spare::ready() }

pub(crate) fn bridge_input_clock() -> Option<u64> {
    if bridge::args_enabled() && burst_only() && host::arc_args::point_windows().is_empty() {
        surface::recording()
    } else {
        None
    }
}

fn copy_mesh_record(
    plane: &Plane,
    list: &HostList,
    args: (&ID3D12Resource, u64),
    count: Option<(&ID3D12Resource, u64)>,
    packed: Option<&PackProbe>,
) -> Option<bool> {
    let l = &plane.layout;
    if list.compute || l.scan.is_none() || l.whole || l.bytes != 65536 || plane.format != 34
        || l.fp.Footprint.RowPitch != 256 || l.fp.Footprint.Height != 1
        || l.fp.Footprint.Width != 1 || l.fp.Footprint.Depth != 1
        || !host::arc_args::valid(args, 12) || count.is_some_and(|c| !host::arc_args::valid(c, 4))
    {
        return None;
    }
    barriers::wait(list, barriers::Wait::CopyBefore);
    // SAFETY: the same checked, retained buffers as the single unsplit
    // DispatchMesh. The COPY_DEST has non-overlapping texture footprints.
    unsafe {
        list.list.CopyBufferRegion(&plane.dest, ARG_OFFSET as u64, args.0, args.1, 12);
        if let Some((src, at)) = count {
            list.list.CopyBufferRegion(&plane.dest, ARG_OFFSET as u64 + 12, src, at, 4);
        }
    }
    if let Some(probe) = packed {
        probe.copy(list, &plane.dest, PACK_OFFSET as u64);
    }
    barriers::wait(list, barriers::Wait::CopyAfter);
    Some(count.is_some())
}

fn read_mesh_record(plane: &Plane, counted: bool) -> Option<([u32; 3], Option<u32>)> {
    let range = D3D12_RANGE { Begin: ARG_OFFSET, End: ARG_OFFSET + if counted {16} else {12} };
    let mut ptr = std::ptr::null_mut();
    // SAFETY: called only on a recorded copy after fence completion.
    // Never inspect the fourth word of an uncounted command.
    unsafe {
        plane.dest.Map(0, Some(&range), Some(&mut ptr)).ok()?;
        let result = if ptr.is_null() { None } else {
            let p = ptr.cast::<u8>().add(ARG_OFFSET).cast::<u32>();
            Some((p.cast::<[u32; 3]>().read_unaligned(), counted.then(|| p.add(3).read_unaligned())))
        };
        plane.dest.Unmap(0, Some(&D3D12_RANGE::default()));
        result
    }
}

fn read_pack_detail(
    plane: &Plane,
    decode: impl FnOnce(&dyn Fn(usize) -> u32) -> Option<String>,
) -> Option<String> {
    let range = D3D12_RANGE { Begin: PACK_OFFSET, End: PACK_OFFSET + PACK_BYTES };
    let mut ptr = std::ptr::null_mut();
    // SAFETY: the probe is retained on this exact sample until the fence.
    // The decoder skips unavailable words, even when a source was short.
    unsafe {
        plane.dest.Map(0, Some(&range), Some(&mut ptr)).ok()?;
        let detail = if ptr.is_null() { None } else {
            let p = ptr.cast::<u8>().add(PACK_OFFSET).cast::<u32>();
            decode(&|i| {
                assert!(i < PACK_BYTES / 4);
                p.add(i).read_unaligned()
            })
        };
        plane.dest.Unmap(0, Some(&D3D12_RANGE::default()));
        detail
    }
}

pub(crate) struct Sample {
    packed: Option<Box<PackProbe>>,
    mesh_counted: Option<bool>,
    alpha: Option<alpha::Read>,
    source: Plane,
    window: u64,
    pair: u64,
    pub(crate) label: String,
    seq: usize,
}
impl Sample {
    pub(crate) fn mesh_record(
        &mut self,
        list: &HostList,
        args: (&ID3D12Resource, u64),
        count: Option<(&ID3D12Resource, u64)>,
        packed: Option<Box<PackProbe>>,
        k: Option<u32>,
        live: &crate::descriptor::stage::Live,
    ) {
        if self.pair == 0 && self.mesh_counted.is_none() && burst_only()
            && bridge::args_enabled()
        {
            let mut packed = packed;
            let reserved = matches!(self.source._reserve, Reservation::Slot(_));
            let status = match packed.as_mut() {
                Some(probe) => probe.bridge_state(list, self.window, k, reserved),
                None if k == Some(0) => "unpacked",
                None => "unavailable",
            };
            let copy = matches!(status, "live" | "reserved");
            self.mesh_counted = copy_mesh_record(&self.source, list, args, count, packed.as_deref().filter(|_| copy));
            if self.mesh_counted.is_some() {
                self.label.push_str(&format!(" bridge_input={status}"));
                if !matches!(status, "mismatch" | "unbound")
                    && let Some(probe) = packed.as_ref()
                {
                    probe.motion_detail(&mut self.label, live);
                }
                self.packed = packed.filter(|_| copy);
            }
        }
    }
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
        let mut detail = String::new();
        if let Some(counted) = self.mesh_counted {
            if let Some(([x,y,z], count)) = read_mesh_record(s, counted) {
                if let Some(probe) = self.packed.as_deref() {
                    if let Some(record) = read_pack_detail(s, |read| probe.bridge_detail(read)) {
                        detail = record;
                    } else {
                        tracing::warn!(list, seq=self.seq, "Arc bridge packed input map failed");
                    }
                }
                detail.push_str(&format!(" bridge_xyz={x},{y},{z} bridge_count={count:?}"));
            } else {
                tracing::warn!(list, seq=self.seq, "Arc bridge argument map failed");
            }
        }
        tracing::info!(window=self.window,list,seq=self.seq,pair=self.pair,owner=s.owner,format=s.format,
            width=shape.Width,height=shape.Height,footprint=s.layout.fp.Footprint.Format.0,
            ?before,?after,label=%format_args!("{}{}",self.label,detail),"Arc point landed");
        bridge::landed(self, list);
        if let Some(read)=&self.alpha {read.landed(list,self);}
        if let Reservation::Slot(slot) = s._reserve {
            field::reserved_depth(self, list);
            tracing::info!(window=self.window, list, pair=self.pair, seq=self.seq, slot,
                owner=s.owner, initial=s.initial, restored=s.initial,
                copied=barriers::ACCESS_COPY_SOURCE, target=before[6], control=before[7],
                "Arc stripe reserved read");
        } else if self.pair != 0 && field::on() {
            field::landed(self, list);
        }
    }
    pub(crate) fn finish(self, list: &HostList) {
        self.source.copy(list, true);
        list.observe_point(self);
    }
}
fn point_input(d: &crate::xess::Dispatch) -> bool {
    enabled() && d.upscale == [1920, 1080]
        && (d.render == [1280, 720] || (bridge::v3() && d.render == [1120, 624]))
}

fn point_window(t: &Ticket) -> bool {
    super::late_target(t.clock, crate::host::arc_args::point_windows()) || surface::includes(t.clock)
}

pub(crate) fn bridge_camera_key(d: &crate::xess::Dispatch, t: &Ticket) -> Option<(u64, u64)> {
    (bridge::v3() && (bridge::args_enabled() || resolve_probe()) && point_input(d) && point_window(t)).then_some((t.clock, t.pair))
}

pub(super) fn input(
    list: &HostList,
    d: &crate::xess::Dispatch,
    t: &Ticket,
    color: &ID3D12Resource,
    z: &ID3D12Resource,
    motion: &ID3D12Resource,
) {
    if !point_input(d) {
        return;
    }
    if field::on() {
        field::remember(d, motion, z);
    }
    if !point_window(t) {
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
        if let Some(source) = Plane::new(list, id, Some(src), Some(fmt), name == "depth", false, true) {
            source.copy(list, false);
            list.observe_point(Sample {
                packed: None,
                mesh_counted: None,
                alpha:None,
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
                name, list=list.id(), used=USED.load(Relaxed),
                budget=host::optional_copy_budget(crate::pipeline::avail_memory_headroom()),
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
const BLIT: usize = STARTS + 1;
const LANES: usize = BLIT + 1;
pub(crate) fn burst_only() -> bool { bridge::v3() && surface::on() }
pub(crate) fn upper_enabled() -> bool { bridge::upper() && bridge::on() }

// PID 2928, frames 9398/16999/17000. Heat haze was already sampled.
// A separate DX12 probe adds one before/after pair per GBuffer resolve
// variant in each capture phase. Only hashes observed with the motion UAV.
const RESOLVE_MOTION: [&str; 8] = [
    "1c8165626a581de4", "0ccc14877cbec21e", "a83a0864ccef9b67", "738350c1a01b713a",
    "d240837d597ce9d1", "f7fecc64e2b98ed5", "0c0380d9ec648626", "54bcc8478432ba15",
];
fn motion_producer(hash: &str, resolve: bool) -> Option<usize> {
    if hash == "731a39171b568298" { return Some(0); }
    if !resolve { return None; }
    RESOLVE_MOTION.iter().position(|&h| h == hash).map(|n| n + 1)
}
fn resolve_probe() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("LARP_ARC_BRIDGE_RESOLVE").as_deref() == Ok("tiled-v1")
        && bridge::v3() && !host::on_vkd3d() && host::host().is_some_and(|gpu|gpu.is_arc_b580()))
}

#[test]
fn vk04_dx10_motion_writer_lanes_are_disjoint() {
    for enabled in [true,false] {
        assert_eq!(motion_producer("731a39171b568298",enabled),Some(0));
        assert_eq!(motion_producer("9b330a4c15bc3e97",enabled),None);
        for (i,hash) in RESOLVE_MOTION.iter().enumerate() {
            assert_eq!(motion_producer(hash,enabled),enabled.then_some(i+1));
        }
    }
}
// Use the exact bound
// texture, only on a DIRECT list with known state. Do not walk guest tables.
pub(crate) fn motion_dispatch(
    list: &HostList,
    p: &crate::pipeline::host::HostPipeline,
    views: Option<&crate::host::arc_args::uav::Bindings>,
    label: impl FnOnce(&mut String),
) -> Option<Sample> {
    let b = views?;
    let Some(tex) = b.motion_tex.as_ref() else {
        return direction::compute(list,p,b);
    };
    if list.compute || !p.compute || !upper_enabled() || tex.rest().is_some() {
        return None;
    }
    let lane = p.stages.iter().find_map(|s| motion_producer(s.shader.hash.as_str(), resolve_probe()))?;
    let owner = field::bound(tex)?;
    let initial = list.layout_of_now(tex,0)?;
    if initial != barriers::LAYOUT_UNORDERED_ACCESS || list.last_use(tex)? != 0x8 {
        tracing::info!(list=list.id(), owner, initial, "Arc bridge UAV state unavailable");
        return None;
    }
    // SAFETY: this dispatch retains the exact UAV, with no twin.
    let d = unsafe { tex.texture.GetDesc() };
    if !d.Flags.contains(D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS) {return None;}
    let gpu=host::host()?;
    let mut layout = layout(&gpu.device, &d, false, false)?;
    bridge::extend(&mut layout, &d);
    if layout.bytes != 65536 { return None; }
    const STRIDE: usize = 1 + RESOLVE_MOTION.len();
    const CAP: usize = (SLOTS + 3 * surface::MAX) * STRIDE;
    static N: [AtomicUsize; CAP] = [const {AtomicUsize::new(0)}; CAP];
    let clock=b.window;
    let idx=if let Some(slot)=surface::slot(clock,1) {
        SLOTS + 3*slot + surface::phase(slot,clock)?
    } else {crate::host::arc_args::point_windows().binary_search(&clock).ok()?};
    let count = N.get(idx * STRIDE + lane)?;
    let limit = if lane == 0 { 2 } else { 1 };
    if count.load(Relaxed) >= limit { return None; }
    let (reserve,dest) = Reservation::take(layout.bytes)
        .and_then(|r| Some((r,gpu.read_back_buffer(Pool::Diagnostics, layout.bytes as u64)?)))
        // Preserve the dedicated emergency readbacks for the original probe.
        .or_else(|| layout.scan.filter(|_| lane == 0).and_then(|_| spare::take(layout.bytes,false,true)))?;
    count.fetch_update(Relaxed, Relaxed, |n| (n < limit).then_some(n + 1)).ok()?;
    let source=Plane{src:tex.texture.clone(),dest,layout,initial,owner,format:34,_reserve:reserve};
    let mut info=format!("motion_uav {} desc_seq={} writes={}",p.name,crate::descriptor::stage::seq(),list.texture_writes());
    if lane != 0 { info.push_str(&format!(" resolve_tiled={}", lane - 1)); }
    label(&mut info);
    let seq=SEQ.fetch_add(1,Relaxed);
    source.copy(list,false);
    Some(Sample{packed:None,mesh_counted:None,alpha:None,source,window:clock,pair:0,label:info,seq})
}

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

// PID 19716, observed change of MV owner 1 between samples #1621 and
// #1627. These are candidates, not a shader blacklist. In alternating
// on-demand captures redistribute the existing mesh budget. The original
// slots and the other bursts remain unchanged. No change to draw arguments.
const REGION: [(&str, &str, usize, usize); 5] = [
    ("41746154e1045330", "1b76a3859a228436", 22, 6),
    ("16451b587a429a6b", "bb26fb1f5e4f2b64", 11, 1),
    ("82585ef9bcdc4f9f", "794198ca2f7c9b67", 4, 1),
    ("bad29c92addfa881", "26319e68357cef57", 8, 3),
    ("3a087a87f2a2ad3c", "89069e131eabee03", 3, 1),
];

fn region_lane(ms: &str, ps: &str, n: Option<usize>, burst: usize, phase: usize) -> Option<(usize, usize)> {
    let n = n?.checked_sub(1)?;
    let (i, &(_, _, limit, step)) = REGION.iter().enumerate()
        .find(|(_, (m, p, _, _))| *m == ms && *p == ps)?;
    if phase > 2 || burst >= surface::MAX || burst % 2 != 0 { return None; }
    let shift = 3 * (burst / 2) + phase;
    if i == 4 {
        // Only the first six ordinals of the boundary list are relevant.
        if n >= 6 { return None; }
    } else if n % step != shift % step { return None; }
    Some((5 + i, limit))
}

#[test]
fn arc_19716_isolated_motion_budget() {
    let mut max_per_phase = 0;
    for (i, &(ms, ps, cap, step)) in REGION.iter().enumerate() {
        max_per_phase += cap;
        assert_eq!(region_lane(ms, ps, Some(1), 0, 0), Some((5+i, cap)));
        for n in 1..=if i==4 {6} else {32} {
            let covered = [0,2].into_iter().flat_map(|b| (0..3).map(move |k| (b,k)))
                .filter(|&(b,k)| region_lane(ms, ps, Some(n), b, k).is_some()).count();
            assert_eq!(covered, 6/step);
        }
        for (n, b, k) in [(None,0,0),(Some(0),0,0),(Some(1),1,0),(Some(1),0,3),(Some(1),surface::MAX,0)] {
            assert_eq!(region_lane(ms, ps, n, b, k),None);
        }
        assert_eq!(region_lane(ms, "other", Some(1), 0, 0),None);
    }
    assert_eq!(region_lane(REGION[4].0, REGION[4].1, Some(7), 0, 0),None);
    // 48 geometry, one blit + one alpha input, at most two UAV copies.
    assert_eq!(3*(max_per_phase+4),156);
    assert!(5 + REGION.len() <= FIRST_EDGE);
}

// Alternate the two disjoint intervals without a second sample pool.
// Slots 1 and 5 (one-based requests 2 and 6) use the common pairs at
// 950..955, 1044..1046 and 1508..1514. Counts are per pair and phase,
// across lists in recording order. A binding alone is not a writer.
const EARLY_REGION: [(&str, &str, usize, usize); 4] = [
    ("8f690b0f5dbbce02", "271a87c54ac648a5", 26, 4),
    ("9bfc2a16c35cb95b", "6590393ed93ff071", 12, 3),
    ("3ce15f2bd17b699c", "ef111e39488b7561", 5, 1),
    ("7f7b42a21c8e68e3", "b5640b1075483a54", 5, 1),
];

fn early_shift(burst: usize, phase: usize) -> Option<usize> {
    if burst >= surface::MAX || burst % 4 != 1 || phase >= 3 { return None; }
    Some((burst / 4) * 3 + phase)
}

fn early_lane(ms: &str, ps: &str, shift: usize, counts: &[AtomicUsize; 4])
    -> Option<(usize, usize, usize)>
{
    let (i, &(_, _, cap, stride)) = EARLY_REGION.iter().enumerate()
        .find(|(_, (m, p, _, _))| *m == ms && *p == ps)?;
    let n = counts[i].fetch_add(1, Relaxed);
    if n % stride != shift % stride { return None; }
    Some((5 + i, cap, n))
}

#[test]
fn arc_19716_early_interval_coverage() {
    assert_eq!(early_shift(0, 0), None);
    assert_eq!(early_shift(1, 3), None);
    assert_eq!(early_shift(9, 1), None);
    assert_eq!(EARLY_REGION.iter().map(|e| e.2).sum::<usize>(), 48);
    for (i, &(ms, ps, cap, stride)) in EARLY_REGION.iter().enumerate() {
        let mut seen=vec![false;cap*stride];
        for b in 0..surface::MAX {
            for phase in 0..3 {
                let Some(shift)=early_shift(b,phase) else {
                    assert!(b!=1 && b!=5);
                    continue;
                };
                let counts=[const { AtomicUsize::new(0) };4];
                assert_eq!(early_lane(ms, "other", shift, &counts),None);
                assert_eq!(region_lane(ms, ps, Some(1), b, phase), None);
                let mut kept=0;
                for (n, item) in seen.iter_mut().enumerate() {
                    if let Some(actual)=early_lane(ms, ps, shift, &counts) {
                        assert_eq!(actual, (5+i,cap,n));
                        *item=true;
                        kept+=1;
                    }
                }
                assert_eq!(kept,cap);
            }
        }
        assert!(seen.iter().all(|v| *v));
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
    if field::on() {
        direction::record(list, &p, clock, kind);
        if let Some(sample) = direction::pixel(list, &p, clock, targets) {
            return Some(sample);
        }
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
    let dx11 = ordinal.and_then(|n|boundary::visit(list,&p,clock,target,depth,n));
    if dx11==Some(false) {return None;}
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
    let focused = mode == 3 && upper_enabled();
    let blit = focused && hash("vertex") == "e2d6ef45c2cec159" && hash("pixel") == "00ae3e9b98a0ae26";
    let (lane, limit) = if blit { (BLIT, 3) } else if let Some(slot) = reservation {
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
    // Take blit, alpha source and UAV samples out of REST, charging every readback.
    let limit = burst_allowance(limit, phase);
    let limit = if focused && lane==4 {limit.saturating_sub(if phase.is_some(){4}else{8})} else {limit};
    static EARLY_COUNTS: [[AtomicUsize; 4]; TOTAL] =
        [const { [const { AtomicUsize::new(0) }; 4] }; TOTAL];
    let burst = idx.checked_sub(SLOTS).map(|i| i / 3);
    let early = burst.zip(phase).and_then(|(b,k)| early_shift(b,k));
    let region = dx11.is_none() && focused && phase.is_some() && burst.is_some_and(|b| b % 2 == 0 || early.is_some());
    let mut pair_index = None;
    let (lane, limit) = if region && !blit {
        if let Some(shift) = early {
            let (lane, cap, pos) = early_lane(ms, ps, shift, &EARLY_COUNTS[idx])?;
            pair_index = Some(pos);
            (lane, cap)
        } else {
            region_lane(ms, ps, ordinal, burst?, phase?)?
        }
    } else { (lane, limit) };
    let counter = &COUNTS[idx][lane];
    if dx11.is_none() && counter.load(Relaxed) > limit {
        return None;
    }
    let Some(source) = Plane::new(list, target as This, None, None, false, true, true) else {
        if lane >= 5 {
            static MISSED: [[AtomicUsize; LANES - 5]; TOTAL] =
                [const { [const { AtomicUsize::new(0) }; LANES - 5] }; TOTAL];
            if MISSED[idx][lane - 5].fetch_add(1, Relaxed) == 0 {
                tracing::info!(window = clock, lane, ms, ps, "Arc mesh point plane unavailable");
            }
        }
        return None;
    };
    let n = if dx11.is_some() {0} else {counter.fetch_add(1, Relaxed)};
    if dx11.is_none() && n >= limit {
        if n == limit {
            tracing::info!(window = clock, lane, limit, "Arc point partial coverage");
        }
        return None;
    }
    let mut label = format!("{kind} {}", p.name);
    if dx11.is_some() { label.push_str(" dx11_focus=1"); }
    if burst_only() {
        use std::fmt::Write;
        let _ = write!(label, " z_owner={}", field::depth_owner(depth).unwrap_or(0));
    }
    if region && !blit {
        label.push_str(" arc_region=19716");
        if let Some(pos) = pair_index {
            use std::fmt::Write;
            let _ = write!(label, " interval=early pair_index={pos}");
        }
    }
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
        packed: None,
        mesh_counted: None,
        alpha:None,
        source,
        window: clock,
        pair: 0,
        label,
        seq,
    })
}

#[test]
fn arc_stripe_points_inside_both_regions() {
    assert_eq!(&STRIPE_9332[..6], &DISTANCE[..6]);
    assert_eq!(&STRIPE_9332[7..], &DISTANCE[7..]);
    let cells = map_points(STRIPE_9332, 1280, 720).unwrap();
    let balanced = map_points(STRIPE_9332, 1120, 624).unwrap();
    assert_eq!(balanced[6], (1097,277));
    assert_eq!(balanced[7], (936,279));
    assert_eq!(cells[6], (1254, 319));
    assert_eq!(cells[7], (1070, 323));
    assert_eq!(cells.iter().collect::<std::collections::HashSet<_>>().len(), AT.len());
    assert_eq!(map_points(STRIPE_9332, 1920, 1080), Some(STRIPE_9332));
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
    let grid = map_points(AT, 1280, 720).unwrap();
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
    // Independent expected coordinates. Test the transient region itself and
    // require the nine remaining points, including the control, to stay zero.
    for &(width,height) in if bridge::v3() { &[(1280usize,720usize),(1120,624)][..] } else { &[(1280,720)][..] } {
    let (lane, tx, ty) = match grid() {
        _ if bridge::v3() && width==1120 => (6,1097,277),
        _ if bridge::v3() => (6,1254,319),
        STRIPE_9332 => (6, 1254u32, 319u32),
        DISTANCE => (0, 567, 99),
        _ => (0, 667, 539),
    };
    let selected = points(width as u64, height as u32).unwrap();
    let [invalid, upper, marker] = if width==1120 {[(601u32,169u32),(69,22),(584,89)]}
        else {[(687,195),(79,26),(667,103)]};
    if bridge::v3() {
        assert_eq!(selected[1],if width==1120 {(585,52)} else {(669,60)});
        assert_eq!(selected[2],upper);
    }
    assert_eq!(selected[lane], (tx, ty));
    assert!(!selected.contains(&(687, 195)));
    use windows::core::Interface;
    let gpu = host::host().unwrap();
    assert!(gpu.is_arc_b580());
    if bridge::v3() && !host::on_vkd3d() && (bridge::args_enabled() || resolve_probe()) {
        assert!(direction::enabled());
        println!("DX10 native camera args={} resolve={}", bridge::args_enabled(), resolve_probe());
    }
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
            Width: width as u64,
            Height: height as u32,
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
            let mut lay = layout(&gpu.device, &shape, depth, false).unwrap();
            let strips = fmt.0 == 34 && bridge::on();
            if strips { bridge::extend(&mut lay, &shape); }
            let n = lay.bytes;
            spare::prepare(gpu);
            let (charge, dest) = if (!strips || bridge::v3()) && std::env::var("LARP_ARC_STRIPE_POOL").as_deref() == Ok("bounded-v1") {
                spare::take(n,depth,!depth).unwrap()
            } else {
                (Reservation::take(n).unwrap(),gpu.read_back_buffer(Pool::Diagnostics, n as u64).unwrap())
            };
            let (poison, addr) = gpu.upload_buffer(Pool::Diagnostics, n as u64).unwrap();
            assert!(!addr.is_null());
            addr.cast::<u8>().write_bytes(0xa5, n);
            let sample = Plane {
                src,
                dest,
                _reserve: charge,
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
                assert_eq!(field::write(&depth_view, &mut raw).unwrap(), width * height * 4);
                assert!(raw.chunks_exact(4).all(|x| x == 0.625f32.to_le_bytes()));
                if bridge::v3() {
                    let mut rows = Vec::new();
                    assert_eq!(field::write_region(&depth_view, &mut rows, true).unwrap(), 4 * scan::Scan::WORDS);
                    assert_eq!(rows.len(), 4 * scan::Scan::WORDS);
                    assert!(rows.chunks_exact(4).all(|v| v == 0.625f32.to_le_bytes()));
                    println!("Bridge9398 B580 verified 6912 depth texels at {width}x{height}");
                }
                println!(
                    "depth plane=0 src={} stride={} format={} depth=0.625 x10",
                    fmt.0, depth_view.layout.stride, depth_view.layout.fp.Footprint.Format.0
                );
                list.release();
            } else {
                dev.CreateRenderTargetView(&sample.src, None, slot);
                list.list.ClearRenderTargetView(slot, &[0.0; 4], None);
                sample.copy(&list, false);
                let mesh_test = if sample.layout.scan.is_some() {
                    let (arguments, addr) = gpu.upload_buffer(Pool::Diagnostics, 512).unwrap();
                    assert!(!addr.is_null());
                    let counted = width == 1280;
                    addr.cast::<[u32;4]>().write_unaligned([137, 1, 1, 0]);
                    let count = counted.then_some((&arguments, 12));
                    assert_eq!(copy_mesh_record(&sample,&list,(&arguments,0),count,None),Some(counted));
                    assert!(copy_mesh_record(&sample,&list,(&arguments,2),None,None).is_none());
                    // Simulated SRV input with two 16-byte headers and a separate
                    // visibility word. Neither copy can overwrite XYZ or a texel.
                    let mut values = [0u32; 25];
                    values[0] = 9;
                    values[3] = 0x83;
                    values[7] = 0x3fff;
                    values[24] = (137 << 15) | 6;
                    // A strict subrange with a nonzero FirstElement and a 4/12 byte
                    // raw alignment shift. Keep the expected offset independent.
                    let (d, at) = if counted {
                        ([39,1,0,0,5,0,8,0,1], 20usize)
                    } else {
                        ([0,1,0,0,7,0,8,4,0], 28usize)
                    };
                    addr.cast::<u8>().add(at).cast::<[u32;25]>().write_unaligned(values);
                    let span = host::arc_args::mesh_input::staged_span;
                    let (src, n) = span(&d, (at as u64,32), (0,512)).unwrap();
                    let (word, len) = span(&[39,1,0,0,(at as u32+96)/4,0,1,0,1],
                                           (at as u64+96,4), (0,512)).unwrap();
                    assert_eq!((src,n,word,len), (at as u64,32,at as u64+96,4));
                    barriers::wait(&list, barriers::Wait::CopyBefore);
                    list.list.CopyBufferRegion(&sample.dest, PACK_OFFSET as u64, &arguments, src, n);
                    list.list.CopyBufferRegion(&sample.dest, PACK_OFFSET as u64 + 96, &arguments, word, len);
                    barriers::wait(&list, barriers::Wait::CopyAfter);
                    list.hold(Box::new(arguments));
                    Some(counted)
                } else { None };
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
                list.list.CopyTextureRegion(&to, tx, ty, 0, &from, None);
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
                    list.list.CopyTextureRegion(&to, invalid.0, invalid.1, 0, &from2, None);
                    if strips && bridge::upper() {
                        list.list.CopyTextureRegion(&to, upper.0, upper.1, 0, &from2, None);
                    }
                    list.hold(Box::new(extra));
                    if strips {
                        let (stamp, q) = gpu.upload_buffer(Pool::Diagnostics, 512).unwrap();
                        assert!(!q.is_null());
                        q.cast::<u32>().write_unaligned(0xbd4c6956);
                        let from3 = D3D12_TEXTURE_COPY_LOCATION {
                            pResource: std::mem::transmute_copy(&stamp),
                            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                                PlacedFootprint: sample.layout.fp,
                            },
                        };
                        list.list.CopyTextureRegion(&to, marker.0, marker.1, 0, &from3, None);
                        list.hold(Box::new(stamp));
                    }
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
                if let Some(counted) = mesh_test {
                    assert_eq!(read_mesh_record(&sample,counted),Some(([137,1,1],counted.then_some(0))));
                    let packet = read_pack_detail(&sample, |read|
                        host::arc_args::mesh_input::bridge_packet(0x5800_0003, Some(32), true, read));
                    assert_eq!(packet.as_deref(), Some(" bridge_pack=58000003:9:00833fff:00448006"));
                    println!("Bridge9398 B580 verified packed readback at {width}x{height} subrange={}", if counted {20} else {28});
                    println!("Bridge9398 B580 verified indirect record counted={counted} at {width}x{height}");
                }
                let a = sample.read(false).unwrap();
                let b = sample.read(true).unwrap();
                assert_eq!(a, [0; AT.len()]);
                let mut expected = [0; AT.len()];
                expected[lane] = bits;
                if strips && bridge::v3() {expected[2]=0xfe00fe00;}
                assert_eq!(b, expected);
                if strips {
                    bridge::inspect(&sample, |a, b| {
                        let size = if bridge::upper() {6912} else {6400};
                        assert_eq!((a.len(), b.len()), (size, size));
                        let at = |row:usize, x:u32| sample.layout.scan.map_or(row.min(5)*1280 + x as usize,|s|s.index(row,x));
                        if bridge::upper() { assert_eq!(b[at(6,79)], 0xfe00fe00); }
                        assert!(a.iter().all(|v| *v == 0));
                        assert_eq!(b[at(1,667)], 0xbd4c6956);
                        assert_eq!(b[at(2,687)], 0xfe00fe00);
                        assert_eq!(b[at(4,1254)], bits as u32);
                        assert_eq!(b.iter().filter(|x| **x != 0).count(), 3 + usize::from(bridge::upper()));
                        println!("Bridge9398 B580 verified {size}+{size} cells, NaN and incident");
                    }).unwrap();
                }
                if let Some(full) = whole {
                    assert_eq!(full.read(false).unwrap(), b);
                    let mut raw = Vec::new();
                    let stride = full.layout.stride;
                    assert_eq!(field::write(&full, &mut raw).unwrap(), width * height * stride);
                    for (index, t) in raw.chunks_exact(stride).enumerate() {
                        let expected: u64 = match ((index % width) as u32, (index / width) as u32) {
                            xy if xy == (tx,ty) => bits,
                            xy if xy==invalid && fmt.0 == 34 => 0xfe00fe00,
                            xy if xy==upper && strips && bridge::upper() => 0xfe00fe00,
                            xy if xy==marker && strips => 0xbd4c6956,
                            _ => 0,
                        };
                        assert_eq!(t, &expected.to_le_bytes()[..stride], "texel {index}");
                    }
                    println!("full plane={} verified {} texels", fmt.0, width * height);
                }
                println!(
                    "src={} changed = ({tx},{ty}), raw={:x}, 9 controls unchanged",
                    fmt.0, b[lane]
                );
                list.release();
            }
        }
        assert!(gpu.log_messages().is_none());
        assert_eq!(host::TEST_VALIDATION_MESSAGES.load(Relaxed), old);
    }
    spare::assert_idle();
    }
}
