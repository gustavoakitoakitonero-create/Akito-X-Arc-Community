// SPDX-License-Identifier: GPL-3.0-or-later
//! Bounded comparison of the first color target or bound UAVs bracketing an indirect
//! rectangle draw. No image data is logged. The batch owns all references
//! until its normal flight retires. Never enable for a performance run.
use super::{HostList, Pool};
use std::sync::{
    OnceLock,
    atomic::{AtomicUsize, Ordering},
};
use windows::Win32::Graphics::Direct3D12::*;

const ROW: usize = 256;
const HEIGHT: usize = 64;
const HALF: usize = 8;
const REGION: usize = ROW * HEIGHT;
const BYTES: usize = 4 * REGION;
const AREAS: [(u32, u32); 2] = [(256, 112), (224, 368)];
const SMALL_AREAS: [(u32, u32); 2] = [(192, 88), (192, 300)];
const HD_AREAS: [(u32, u32); 2] = [(640, 148), (920, 300)];
const FHD_AREAS: [(u32, u32); 2] = [(960, 222), (1380, 450)];
fn regions(width: u64, height: u32) -> Option<[(u32, u32); 2]> {
    // Selective visibility QA only. Span the upper flash and the right
    // quarter-row anomaly. These two placements cost the same as before.
    if crate::pipeline::arc_trace::visibility() {
        if super::mesh_input::stripe_9332()
            && let Some(areas) = stripe_regions(width, height)
        {
            static LOG: OnceLock<()> = OnceLock::new();
            LOG.get_or_init(|| tracing::info!(width, height, ?areas, "Arc stripe 9332 placement"));
            return Some(areas);
        }
        if let Some(areas) = upper_regions(width, height) {
            static LOG: OnceLock<()> = OnceLock::new();
            LOG.get_or_init(|| tracing::info!(width,height,?areas,"Arc upper strip placement"));
            return Some(areas);
        }
    }
    match (width, height) {
        (768, 432) => Some(SMALL_AREAS),
        (960, 544) => Some(AREAS),
        (1280, 720) => Some(HD_AREAS),
        (1920, 1080) => Some(FHD_AREAS),
        _ => None,
    }
}
// Nominal texel centers, same 16x64 copies as the upper strips.
// First band = control. Second band = transient region in PID 9332.
// No assumption about jitter, reconstruction or a repeated camera.
fn stripe_regions(width: u64, height: u32) -> Option<[(u32, u32); 2]> {
    match (width, height) {
        (1280, 720) => Some([(1070, 291), (1254, 287)]),
        (1920, 1080) => Some([(1605, 452), (1881, 447)]),
        _ => None,
    }
}

#[test]
fn arc_stripe_regions_preserve_pitch_and_extent() {
    assert_eq!(stripe_regions(1280, 719), None);
    assert_eq!(stripe_regions(960, 540), None);
    for (w, h, centers) in [
        (1280, 720, [(1070, 323), (1254, 319)]),
        (1920, 1080, [(1605, 484), (1881, 479)]),
    ] {
        let areas = stripe_regions(w, h).unwrap();
        for ((x, y), center) in areas.into_iter().zip(centers) {
            assert_eq!((x, y + HEIGHT as u32 / 2), center);
            assert!(x >= HALF as u32 && u64::from(x) + HALF as u64 <= w);
            assert!(y + HEIGHT as u32 <= h);
        }
        assert!(areas[0].0 + 2 * HALF as u32 <= areas[1].0);
    }
    assert_eq!(BYTES, 65536);
}

fn upper_regions(width: u64, height: u32) -> Option<[(u32, u32); 2]> {
    match (width, height) {
        (1280,720) | (1920,1080) => Some([
            (width as u32 / 2, height / 16 - HEIGHT as u32 / 2),
            (width as u32 * 7 / 8, (height - 1) / 4 - HEIGHT as u32 / 2),
        ]),
        _ => None,
    }
}
const RT: u32 = 4;
const UAV: u32 = 8;
const LIMIT: usize = 256;
static COUNT: AtomicUsize = AtomicUsize::new(0);

pub(super) fn reserve(bytes: usize) -> Option<usize> {
    let n = bytes.div_ceil(BYTES);
    COUNT
        .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |i| {
            i.checked_add(n).filter(|&end| end <= LIMIT)
        })
        .map_err(|_| {
            static FULL: std::sync::Once = std::sync::Once::new();
            FULL.call_once(|| tracing::warn!("Arc light strips limit reached"));
        })
        .ok()
}

#[derive(Default)]
struct Bands {
    changed: [[usize; 4]; 2],
    // Four sides in order: upper L/R, lower L/R. Mean of max |RGB|
    // before and after, and mean absolute RGB change. Not display nits.
    rgb: [[f64; 3]; 4],
    // Byte sums per side before, after, and absolute difference. Typeless
    // storage does not establish the shader view or color space.
    raw: [[u32; 12]; 4],
    invalid: [usize; 4],
    // RGB sums before/after in the same four sectors. An unchanged
    // nonzero value alone cannot tell us whether the shader wrote it.
    miss: [[f64; 6]; 4],
    unchanged_lit: [usize; 4],
}

// Unsigned floats have the half exponent and no sign. Place their 6/6/5
// mantissa bits at the high end of a positive half, including denormals.
fn unpack_reflection(p: u32) -> [f64; 3] {
    let words = [(p & 2047) << 4, ((p >> 11) & 2047) << 4, (p >> 22) << 5];
    words.map(|q| f64::from(crate::primitive::half_to_f32(q as u16)))
}

impl Bands {
    fn reflection_row(&mut self, region: usize, a: &[u8], b: &[u8]) {
        for (x, (pixel, next)) in a.chunks_exact(4).zip(b.chunks_exact(4)).enumerate() {
            let i = 2 * region + x / HALF;
            let p = u32::from_le_bytes(pixel.try_into().unwrap());
            let q = u32::from_le_bytes(next.try_into().unwrap());
            let rgb = unpack_reflection(p);
            let new = unpack_reflection(q);
            if !rgb.iter().chain(&new).all(|c| c.is_finite()) {
                self.invalid[i] += 1;
                continue;
            }
            self.unchanged_lit[i] += usize::from(p == q && p != 0);
            for (sum, x) in self.miss[i].iter_mut().zip(rgb.into_iter().chain(new)) {
                *sum += x;
            }
        }
    }

    fn reflection_means(&self) -> [Option<[f64; 6]>; 4] {
        std::array::from_fn(|i| {
            let n = HEIGHT * HALF - self.invalid[i];
            (n != 0).then(|| self.miss[i].map(|v| v / n as f64))
        })
    }

    fn row(&mut self, region: usize, before: &[u8], after: &[u8], bpp: usize, fp16: bool) {
        let delta = row_counts(before, after, bpp);
        for (sum, n) in self.changed[region].iter_mut().zip(delta) {
            *sum += n;
        }
        if bpp == 4 {
            for (x, (a, b)) in before
                .chunks_exact(4)
                .zip(after.chunks_exact(4))
                .enumerate()
            {
                let sums = &mut self.raw[2 * region + x / HALF];
                for i in 0..4 {
                    sums[i] += u32::from(a[i]);
                    sums[i + 4] += u32::from(b[i]);
                    sums[i + 8] += u32::from(a[i].abs_diff(b[i]));
                }
            }
        }
        if !fp16 {
            return;
        }
        let rgb = |p: &[u8]| -> [f64; 3] {
            std::array::from_fn(|i| {
                f64::from(crate::primitive::half_to_f32(u16::from_le_bytes([
                    p[i * 2],
                    p[i * 2 + 1],
                ])))
            })
        };
        for (x, (a, b)) in before
            .chunks_exact(8)
            .zip(after.chunks_exact(8))
            .enumerate()
        {
            let side = 2 * region + x / HALF;
            let (a, b) = (rgb(a), rgb(b));
            if !a.iter().chain(&b).all(|v| v.is_finite()) {
                self.invalid[side] += 1;
                continue;
            }
            let top = |v: [f64; 3]| v.into_iter().map(f64::abs).fold(0., f64::max);
            self.rgb[side][0] += top(a);
            self.rgb[side][1] += top(b);
            self.rgb[side][2] += top(std::array::from_fn(|i| b[i] - a[i]));
        }
    }

    fn means(&self) -> [Option<[f64; 3]>; 4] {
        std::array::from_fn(|i| {
            let n = HEIGHT * HALF - self.invalid[i];
            (n > 0).then(|| self.rgb[i].map(|sum| sum / n as f64))
        })
    }
}

#[derive(Clone)]
pub(super) struct Probe {
    target_id: usize,
    state: u32,
    src: ID3D12Resource,
    dest: ID3D12Resource,
    desc: D3D12_RESOURCE_DESC,
    bpp: usize,
}

// A Weak retains just the allocation identity even if the host texture
// retires. Never log pointer values or hold an extra GPU resource alive.
pub(super) fn identity<T>(ids: &mut Vec<std::sync::Weak<T>>, item: &std::sync::Arc<T>) -> usize {
    let id = std::sync::Arc::downgrade(item);
    if let Some(index) = ids.iter().position(|k| k.ptr_eq(&id)) {
        return index + 1;
    }
    ids.push(id);
    ids.len()
}

#[test]
fn arc_strip_ids_track_owners_not_recycled_addresses() {
    let mut ids = Vec::new();
    let a = std::sync::Arc::new(12);
    assert_eq!(identity(&mut ids, &a), 1);
    assert_eq!(identity(&mut ids, &a.clone()), 1);
    drop(a);
    assert!(ids[0].upgrade().is_none());
    assert_eq!(identity(&mut ids, &std::sync::Arc::new(12)), 2);
}

// CS_RayMiss on the B580 uses a half-resolution UAV (observed in PID
// 912, window 3458). Reuse the normalized light-strip positions, without
// extending general capture to small render targets. The top strip for
// 360 lines reaches the edge, so a signed or wrapping offset is unsafe.
fn probe_regions(d: &D3D12_RESOURCE_DESC, state: u32) -> Option<[(u32, u32); 2]> {
    if state == UAV
        && d.Format == windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R11G11B10_FLOAT
        && matches!((d.Width, d.Height), (640, 360) | (960, 540))
    {
        let (w, h) = (d.Width as u32, d.Height);
        return Some([
            (w / 2, (h / 16).saturating_sub(HEIGHT as u32 / 2)),
            (w * 7 / 8, (h - 1) / 4 - HEIGHT as u32 / 2),
        ]);
    }
    regions(d.Width, d.Height)
}

fn eligible(d: &D3D12_RESOURCE_DESC, state: u32) -> Option<usize> {
    let required = match state {
        RT => D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
        UAV => D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        _ => return None,
    };
    if probe_regions(d, state).is_none()
        || d.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D
        || d.DepthOrArraySize != 1
        || d.MipLevels != 1
        || d.SampleDesc.Count != 1
        || !d.Flags.contains(required)
        || d.Flags.contains(D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL)
    {
        return None;
    }
    match d.Format.0 {
        2 => Some(16),
        9..=11 => Some(8),
        23..=24 | 26..=29 | 87 | 90 | 91 => Some(4),
        _ => None,
    }
}

pub(super) fn prepare(list: &HostList, target: usize) -> Option<Probe> {
    static ON: OnceLock<bool> = OnceLock::new();
    if !*ON.get_or_init(|| std::env::var("LARP_ARC_LIGHT_STRIPS").as_deref() == Ok("1")) {
        return None;
    }
    let texture = crate::resource::host_copy_made(target as _)?;
    prepare_bound(list, texture, RT)
}

pub(super) fn prepare_uav(
    list: &HostList,
    texture: std::sync::Arc<crate::resource::HostTexture>,
) -> Option<Probe> {
    prepare_bound(list, texture, UAV)
}

fn prepare_bound(
    list: &HostList,
    texture: std::sync::Arc<crate::resource::HostTexture>,
    state: u32,
) -> Option<Probe> {
    let last = list.last_use(&texture);
    if last != Some(state) || texture.rest().is_some() {
        static SKIP: std::sync::Once = std::sync::Once::new();
        SKIP.call_once(|| {
            tracing::warn!(?last, state, "Arc light strips skipped unexpected state")
        });
        return None;
    }
    let src = &texture.texture;
    // SAFETY: the list and the local Arc both retain this bound target.
    let desc = unsafe { src.GetDesc() };
    let Some(bpp) = eligible(&desc, state) else {
        static SKIPS: AtomicUsize = AtomicUsize::new(0);
        if SKIPS.fetch_add(1, Ordering::Relaxed) < 4 {
            tracing::info!(
                width = desc.Width,
                height = desc.Height,
                mips = desc.MipLevels,
                layers = desc.DepthOrArraySize,
                format = desc.Format.0,
                "Arc light strips unsupported target"
            );
        }
        return None;
    };
    let n = reserve(BYTES)?;
    let dest = super::super::host()?.read_back_buffer(Pool::Diagnostics, BYTES as u64)?;
    if n == 0 {
        tracing::info!(
            format = desc.Format.0,
            "Arc light strips first target accepted"
        );
    }
    Some(Probe {
        state,
        target_id: owner(&texture),
        src: src.clone(),
        dest,
        desc,
        bpp,
    })
}

pub(super) fn owner(texture: &std::sync::Arc<crate::resource::HostTexture>) -> usize {
    weak_owner(std::sync::Arc::downgrade(texture))
}

pub(super) fn weak_owner(texture: std::sync::Weak<crate::resource::HostTexture>) -> usize {
    use std::collections::HashMap;
    use std::sync::{LazyLock, Mutex, Weak};
    // The Weak keeps an address unique, never the GPU backing. Zero means
    // the bounded diagnostic index was exhausted and must not be joined.
    static IDS: LazyLock<Mutex<HashMap<usize, (usize, Weak<crate::resource::HostTexture>)>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));
    let mut ids = IDS.lock().unwrap_or_else(|e| e.into_inner());
    let key = texture.as_ptr() as usize;
    if let Some((id, _)) = ids.get(&key) {
        return *id;
    }
    if ids.len() >= 4096 {
        return 0;
    }
    let id = ids.len() + 1;
    ids.insert(key, (id, texture));
    id
}

impl Probe {
    pub(super) fn log_step(
        &self,
        window: u64,
        list: u64,
        ordinal: usize,
        kind: &'static str,
        pipeline: &str,
    ) {
        let Some(bands) = self.sample() else {
            tracing::warn!(window, list, ordinal, "Arc HDR map failed");
            return;
        };
        if self.desc.Format == windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R11G11B10_FLOAT
            && self.state == UAV {
            tracing::info!(window, list, ordinal, owner=self.target_id, kind, width=self.desc.Width,
                height=self.desc.Height, changed=?bands.changed, invalid=?bands.invalid,
                unchanged_lit=?bands.unchanged_lit, rgb_before_after=?bands.reflection_means(),
                pipeline, "Arc reflection miss GPU strips");
        } else if kind == "indirect_mesh" {
            let rgb = (self.desc.Format.0 == 10).then(|| bands.means());
            let invalid = (self.desc.Format.0 == 10).then_some(bands.invalid);
            tracing::info!(window,list,slot=ordinal,owner=self.target_id,format=self.desc.Format.0,
                width=self.desc.Width,height=self.desc.Height,changed=?bands.changed,
                ?invalid,?rgb,pipeline,"Arc visibility mesh target");
        } else {
            tracing::info!(window,list,ordinal,owner=self.target_id,kind,changed=?bands.changed,
                invalid=?bands.invalid,rgb=?bands.means(),pipeline,"Arc HDR step");
        }
    }

    pub(super) fn hdr(
        list: &HostList,
        tex: std::sync::Arc<crate::resource::HostTexture>,
        uav: bool,
    ) -> Option<Self> {
        // SAFETY: the bound texture is retained here and by the list.
        let desc = unsafe { tex.texture.GetDesc() };
        let state = if uav { UAV } else { RT };
        if desc.Format.0 != 10 || eligible(&desc, state).is_none() {
            return None;
        }
        prepare_bound(list, tex, state)
    }

    pub(super) fn copy(&self, list: &HostList, after: bool) {
        let [read, back] =
            crate::barriers::read_first(&self.src, self.state, false).expect("color layout");
        // SAFETY: DIRECT list, one color subresource in RT or UAV layout. The four
        // disjoint footprints fit BYTES, have 512-byte offsets and 256-byte
        // pitches. Copy locations borrow live COM references as in probe_cells.
        unsafe {
            let from = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&self.src),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    SubresourceIndex: 0,
                },
            };
            crate::barriers::record_textures(&list.list, &[read]);
            let areas = probe_regions(&self.desc, self.state).expect("validated at prepare");
            for (i, (x, y)) in areas.into_iter().enumerate() {
                let rect = D3D12_BOX {
                    left: x - HALF as u32,
                    right: x + HALF as u32,
                    top: y,
                    bottom: y + HEIGHT as u32,
                    front: 0,
                    back: 1,
                };
                let to = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(&self.dest),
                    Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                        PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                            Offset: ((i + usize::from(after) * 2) * REGION) as u64,
                            Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                                Format: self.desc.Format,
                                Width: 2 * HALF as u32,
                                Height: HEIGHT as u32,
                                Depth: 1,
                                RowPitch: ROW as u32,
                            },
                        },
                    },
                };
                list.list
                    .CopyTextureRegion(&to, 0, 0, 0, &from, Some(&rect));
            }
            crate::barriers::record_textures(&list.list, &[back]);
        }
    }

    fn sample(&self) -> Option<Bands> {
        let mut data = std::ptr::null_mut();
        // SAFETY: Called only after completion. Only the copied texels are
        // accessed, excluding all pitch padding and never retaining a pointer.
        unsafe {
            self.dest
                .Map(
                    0,
                    Some(&D3D12_RANGE {
                        Begin: 0,
                        End: BYTES,
                    }),
                    Some(&mut data),
                )
                .ok()?;
            let result = (!data.is_null()).then(|| {
                let p = data.cast::<u8>();
                let mut bands = Bands::default();
                for region in 0..2 {
                    for row in 0..HEIGHT {
                        let off = region * REGION + row * ROW;
                        let input = std::slice::from_raw_parts(p.add(off), 2 * HALF * self.bpp);
                        let output = std::slice::from_raw_parts(
                            p.add(off + 2 * REGION),
                            2 * HALF * self.bpp,
                        );
                        bands.row(region, input, output, self.bpp, self.desc.Format.0 == 10);
                        if self.desc.Format == windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R11G11B10_FLOAT {
                            bands.reflection_row(region, input, output);
                        }
                    }
                }
                bands
            });
            self.dest.Unmap(0, Some(&D3D12_RANGE::default()));
            result
        }
    }

    pub(super) fn log_uav(&self, window: u64, list: u64, slot: usize) {
        let Some(bands) = self.sample() else {
            tracing::warn!(window, list, slot, "Arc tile UAV map failed");
            return;
        };
        let [upper, lower] = bands.changed;
        let rgb = (self.desc.Format.0 == 10).then(|| bands.means());
        let raw = matches!(self.desc.Format.0, 27 | 28).then_some(bands.raw);
        tracing::info!(window, list, slot, owner=self.target_id, format=self.desc.Format.0,
            width=self.desc.Width, height=self.desc.Height, ?upper, ?lower, invalid=?bands.invalid,
            ?rgb, ?raw, "Arc tile UAV");
    }

    pub(super) fn log(
        &self,
        window: u64,
        list: u64,
        slot: usize,
        vertices: u32,
        instances: u32,
        stage: &str,
    ) {
        if let Some(bands) = self.sample() {
            let [upper, lower] = bands.changed;
            tracing::info!(
                window,
                list,
                slot,
                stage,
                vertices,
                instances,
                format = self.desc.Format.0,
                ?upper,
                ?lower,
                target_id = self.target_id,
                "Arc light strips"
            );
            if self.desc.Format.0 == 10 {
                tracing::info!(window,list,slot,invalid=?bands.invalid,rgb=?bands.means(),"Arc HDR bands");
            }
        } else {
            tracing::warn!(window, list, slot, "Arc light strip map failed")
        }
    }
}

// Compare bytes, not interpreted colors. Each half has 512 pixels.
// Last two fields count rows with a changed pixel abutting only one side
// of the predicted edge. They do not identify the cause of the difference.
fn row_counts(before: &[u8], after: &[u8], bpp: usize) -> [usize; 4] {
    let changed = |i: usize| before[i * bpp..(i + 1) * bpp] != after[i * bpp..(i + 1) * bpp];
    let l = changed(HALF - 1);
    let r = changed(HALF);
    [
        (0..HALF).filter(|&i| changed(i)).count(),
        (HALF..2 * HALF).filter(|&i| changed(i)).count(),
        usize::from(l && !r),
        usize::from(r && !l),
    ]
}

#[test]
fn arc_unsigned_reflection_pixels() {
    assert_eq!(unpack_reflection(0), [0.; 3]);
    assert_eq!(unpack_reflection((15<<6) | (16<<17) | (17<<27)), [1.,2.,4.]);
    assert_eq!(unpack_reflection(1 | (1<<11) | (1<<22)), [2f64.powi(-20),2f64.powi(-20),2f64.powi(-19)]);
    let mut samples = Bands::default();
    let bad = (31u32<<27).to_le_bytes().repeat(2*HALF);
    for _ in 0..HEIGHT { samples.reflection_row(1, &bad, &bad); }
    assert_eq!(samples.reflection_means()[3], None);
    assert_eq!(samples.unchanged_lit[2], 0);
}

#[test]
fn compare_only_in_bounds_color_rows() {
    for bpp in [4, 8, 16] {
        let a = [0; ROW];
        let mut b = a;
        b[..HALF * bpp].fill(2);
        assert_eq!(row_counts(&a, &b, bpp), [8, 0, 1, 0]);
        b.fill(2);
        assert_eq!(row_counts(&a, &b, bpp), [8, 8, 0, 0]);
        b[..HALF * bpp].fill(0);
        assert_eq!(row_counts(&a, &b, bpp), [0, 8, 0, 1]);
    }
}

#[cfg(test)]
fn test_target(
    device: &ID3D12Device,
    props: &D3D12_HEAP_PROPERTIES,
    desc: &D3D12_RESOURCE_DESC,
    layout: D3D12_BARRIER_LAYOUT,
    color: [f32; 4],
) -> ID3D12Resource {
    use windows::core::Interface;
    let d = D3D12_RESOURCE_DESC1 {
        Dimension: desc.Dimension,
        Width: desc.Width,
        Height: desc.Height,
        Alignment: desc.Alignment,
        DepthOrArraySize: desc.DepthOrArraySize,
        MipLevels: desc.MipLevels,
        Format: desc.Format,
        SampleDesc: desc.SampleDesc,
        Layout: desc.Layout,
        Flags: desc.Flags,
        ..Default::default()
    };
    let mut src = None;
    let device: ID3D12Device10 = device.cast().unwrap();
    let clear = D3D12_CLEAR_VALUE {
        Format: d.Format,
        Anonymous: D3D12_CLEAR_VALUE_0 { Color: color },
    };
    // SAFETY: A single color subresource created directly in the enhanced
    // layout used by the probe, matching the host texture path.
    unsafe {
        device
            .CreateCommittedResource3(
                props,
                D3D12_HEAP_FLAG_NONE,
                &d,
                layout,
                (layout == D3D12_BARRIER_LAYOUT_RENDER_TARGET).then_some(&clear as *const _),
                None,
                None,
                &mut src,
            )
            .unwrap()
    };
    src.unwrap()
}

#[test]
fn arc_visibility_strip_bounds_and_pitch() {
    assert_eq!(upper_regions(1280,720),Some([(640,13),(1120,147)]));
    assert_eq!(upper_regions(1920,1080),Some([(960,35),(1680,237)]));
    assert_eq!(upper_regions(1280,719),None);
    for (w, h) in [(768, 432), (960, 544), (1280, 720), (1920, 1080)] {
        for (x, y) in regions(w, h).unwrap() {
            assert!(x >= HALF as u32 && u64::from(x) + HALF as u64 <= w);
            assert!(y + HEIGHT as u32 <= h);
        }
        assert!(regions(w, h - 1).is_none());
    }
    assert!(2 * HALF * 16 <= ROW);
}

#[test]
fn arc_half_resolution_reflection_regions_are_bounded_and_typed() {
    use windows::Win32::Graphics::Dxgi::Common::*;
    for (width, height, expected) in [
        (640, 360, [(320, 0), (560, 57)]),
        (960, 540, [(480, 1), (840, 102)]),
    ] {
        let d = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D, Width: width, Height: height,
            Format: DXGI_FORMAT_R11G11B10_FLOAT, MipLevels: 1, DepthOrArraySize: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS | D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
            ..Default::default()
        };
        assert_eq!(probe_regions(&d, UAV), Some(expected));
        for (x, y) in expected {
            assert!(x >= HALF as u32 && x + HALF as u32 <= width as u32);
            assert!(y + HEIGHT as u32 <= height);
        }
        assert_eq!(eligible(&d, UAV), Some(4));
        assert_eq!(eligible(&d, RT), None);
        assert_eq!(eligible(&D3D12_RESOURCE_DESC { Format: DXGI_FORMAT_R8G8B8A8_UNORM, ..d }, UAV), None);
        assert_eq!(eligible(&D3D12_RESOURCE_DESC { Height: height - 1, ..d }, UAV), None);
        assert_eq!(eligible(&D3D12_RESOURCE_DESC { MipLevels: 2, ..d }, UAV), None);
    }
}

#[test]
#[ignore = "isolated Arc B580 with debug layer, no title required"]
fn arc_b580_tile_uav_direct() {
    let start_messages = super::super::TEST_VALIDATION_MESSAGES.load(Ordering::Relaxed);
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Dxgi::Common::*;
    let gpu = super::super::host().unwrap();
    assert!(gpu.is_arc_b580());
    for (width, height) in [(960, 544), (768, 432), (1280, 720), (1920, 1080)] {
        let areas = regions(width, height).unwrap();
        let d = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: width,
            Height: height,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT_R16G16B16A16_FLOAT,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            ..Default::default()
        };
        let props = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_DEFAULT,
            ..Default::default()
        };
        assert_eq!(eligible(&d, RT), None);
        assert_eq!(eligible(&d, 0), None);
        assert_eq!(
            eligible(&D3D12_RESOURCE_DESC { MipLevels: 2, ..d }, UAV),
            None
        );
        // SAFETY: Both handles refer to identical typed views in separate
        // heaps. Both heaps, the texture and copies outlive the submission.
        unsafe {
            let probe = Probe {
                src: test_target(
                    &gpu.device,
                    &props,
                    &d,
                    D3D12_BARRIER_LAYOUT_UNORDERED_ACCESS,
                    [0.; 4],
                ),
                target_id: 1,
                state: UAV,
                desc: d,
                bpp: eligible(&d, UAV).unwrap(),
                dest: gpu
                    .read_back_buffer(Pool::Diagnostics, BYTES as u64)
                    .unwrap(),
            };
            let make = |flags| -> ID3D12DescriptorHeap {
                let heap: ID3D12DescriptorHeap = gpu
                    .device
                    .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                        Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                        NumDescriptors: 1,
                        Flags: flags,
                        NodeMask: 0,
                    })
                    .unwrap();
                gpu.device.CreateUnorderedAccessView(
                    &probe.src,
                    None,
                    None,
                    heap.GetCPUDescriptorHandleForHeapStart(),
                );
                heap
            };
            let cpu = make(D3D12_DESCRIPTOR_HEAP_FLAG_NONE);
            let visible = make(D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE);
            let h = visible.GetGPUDescriptorHandleForHeapStart();
            let c = cpu.GetCPUDescriptorHandleForHeapStart();
            let list = gpu.new_list().unwrap();
            list.note_gpu_work();
            list.list.SetDescriptorHeaps(&[Some(visible.clone())]);
            list.list
                .ClearUnorderedAccessViewFloat(h, c, &probe.src, &[0., 0., 0., 1.], &[]);
            probe.copy(&list, false);
            let [(x, y), (u, v)] = areas;
            list.list.ClearUnorderedAccessViewFloat(
                h,
                c,
                &probe.src,
                &[0., 2., 0., 1.],
                &[
                    RECT {
                        left: 0,
                        top: y as i32,
                        right: x as i32,
                        bottom: (y + 64) as i32,
                    },
                    RECT {
                        left: u as i32,
                        top: v as i32,
                        right: width as i32,
                        bottom: (v + 64) as i32,
                    },
                ],
            );
            probe.copy(&list, true);
            list.close();
            gpu.execute(&[&list]);
            let bands = probe.sample().unwrap();
            assert_eq!(bands.changed, [[512, 0, 64, 0], [0, 512, 0, 64]]);
            let green = Some([0., 2., 2.]);
            let black = Some([0., 0., 0.]);
            assert_eq!(bands.means(), [green, black, black, green]);
            assert_eq!(bands.invalid, [0; 4]);
            println!(
                "Arc UAV {width}x{height} changed={:?} rgb={:?}",
                bands.changed,
                bands.means()
            );
            list.release();
        }
        assert!(gpu.log_messages().is_none());
        assert_eq!(
            super::super::TEST_VALIDATION_MESSAGES.load(Ordering::Relaxed),
            start_messages
        );
    }
}

#[test]
#[ignore = "isolated Arc B580, Debug Layer"]
fn arc_b580_reflection_miss_retention() {
    // Differential experiment inspired by trustno1-coder's Darner cfc95e7
    // (GPL-3.0). No title resource, dispatch suppression or runtime clear.
    use windows::Win32::Graphics::Dxgi::Common::*;
    use windows::Win32::Foundation::RECT;
    use windows::core::Interface;
    let gpu = super::super::host().unwrap();
    assert!(gpu.is_arc_b580());
    let info: ID3D12InfoQueue = gpu.device.cast().unwrap();
    let gray = [0.25, 0.25, 0.25, 0.0];
    for (width, height) in [(640, 360), (960, 540), (1280, 720), (1920, 1080)] {
        let d = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D, Width: width, Height: height,
            Format: DXGI_FORMAT_R11G11B10_FLOAT, MipLevels: 1, DepthOrArraySize: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, ..Default::default()
        };
        let left = probe_regions(&d, UAV).unwrap().map(|(x,y)| RECT {
            left: (x - HALF as u32) as i32, top: y as i32,
            right: x as i32, bottom: (y + HEIGHT as u32) as i32,
        });
        let props = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
        let probe = Probe {
            src: test_target(&gpu.device, &props, &d, D3D12_BARRIER_LAYOUT_UNORDERED_ACCESS, [0.;4]),
            target_id: 1, state: UAV, desc: d, bpp: eligible(&d, UAV).unwrap(),
            dest: gpu.read_back_buffer(Pool::Diagnostics, BYTES as u64).unwrap(),
        };
        // SAFETY: identical single-subresource typed UAVs. Each copy brackets
        // its texture with enhanced barriers and restores its original layout.
        // All referenced objects live through synchronous GPU completion.
        unsafe {
            let make = |flags| -> ID3D12DescriptorHeap {
                let heap = gpu.device.CreateDescriptorHeap::<ID3D12DescriptorHeap>(
                    &D3D12_DESCRIPTOR_HEAP_DESC {
                        Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                        NumDescriptors: 1, Flags: flags, NodeMask: 0,
                    }).unwrap();
                gpu.device.CreateUnorderedAccessView(&probe.src, None, None,
                    heap.GetCPUDescriptorHandleForHeapStart());
                heap
            };
            let cpu = make(D3D12_DESCRIPTOR_HEAP_FLAG_NONE);
            let visible = make(D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE);
            let run = |seed: [f32;4], write: Option<[f32;4]>, part: &[RECT]| {
                let list = gpu.new_list().unwrap();
                list.note_gpu_work();
                list.list.SetDescriptorHeaps(&[Some(visible.clone())]);
                let paint = |color: &[f32;4], r: &[RECT]| {
                    list.list.ClearUnorderedAccessViewFloat(
                        visible.GetGPUDescriptorHandleForHeapStart(),
                        cpu.GetCPUDescriptorHandleForHeapStart(), &probe.src, color, r);
                };
                paint(&seed, &[]);
                probe.copy(&list, false);
                if let Some(color) = write { paint(&color, part); }
                probe.copy(&list, true);
                list.close();
                gpu.execute(&[&list]);
                let bands = probe.sample().unwrap();
                list.release();
                for k in 0..4 {
                    let measured = bands.reflection_means()[k].unwrap();
                    let out = if part.is_empty() || k % 2 == 0 { write.unwrap_or(seed) } else { seed };
                    assert_eq!(measured[..3], seed.map(f64::from)[..3]);
                    assert_eq!(measured[3..], out.map(f64::from)[..3]);
                    assert_eq!(bands.unchanged_lit[k], if seed == out { HALF * HEIGHT } else { 0 });
                }
                bands.raw
            };
            let valid = run(gray, None, &[]);
            for old in [[4.,0.,0.,0.],[0.,4.,0.,0.],[4.,4.,0.,0.]] {
                let kept = run(old, None, &[]);
                let cleared = run(old, Some([0.;4]), &[]);
                let updated = run(old, Some(gray), &left);
                for k in 0..4 {
                    assert_ne!(kept[k][0..4], [0;4]);
                    assert_eq!(kept[k][8..12], [0;4]);
                    assert_eq!(cleared[k][4..8], [0;4]);
                    assert_eq!(cleared[k][8..12], kept[k][0..4]);
                    assert_eq!(&updated[k][4..8], if k % 2 == 0 {
                        &valid[k][0..4]
                    } else { &kept[k][0..4] });
                    assert_ne!(valid[k][0..4], kept[k][0..4]);
                }
                println!("R11G11B10 {width}x{height} seed={old:?} kept={:?} cleared={:?} partial={:?}",
                    &kept[0][4..8], &cleared[0][4..8], &updated[0][4..8]);
            }
            assert_eq!(info.GetNumStoredMessages(), 0, "{:?}", gpu.log_messages());
        }
    }
}

#[test]
#[ignore = "isolated Arc B580, Debug Layer"]
fn arc_b580_strips_direct() {
    if std::env::var("LARP_ARC_MESH_INPUT").as_deref() == Ok("stripe-9332") {
        assert!(super::mesh_input::stripe_9332());
        for (w, h) in [(1280, 720), (1920, 1080)] {
            assert_eq!(regions(w, h), stripe_regions(w, h));
            println!("stripe-9332 {w}x{h} areas={:?}", regions(w, h));
        }
    }
    let start_messages = super::super::TEST_VALIDATION_MESSAGES.load(Ordering::Relaxed);
    use crate::barriers::{
        ACCESS_COPY_DEST, ACCESS_COPY_SOURCE, WHOLE, around, record_textures, state_layout,
    };
    use windows::Win32::Graphics::Dxgi::Common::*;
    let gpu = super::super::host().unwrap();
    assert!(gpu.is_arc_b580());
    for (w, h) in [(960, 544), (1280, 720), (1920, 1080)] {
        for format in [
            DXGI_FORMAT_R8G8B8A8_UNORM,
            DXGI_FORMAT_R11G11B10_FLOAT,
            DXGI_FORMAT_R16G16B16A16_FLOAT,
        ] {
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: w,
                Height: h,
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: format,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
                ..Default::default()
            };
            let props = D3D12_HEAP_PROPERTIES {
                Type: D3D12_HEAP_TYPE_DEFAULT,
                ..Default::default()
            };
            // SAFETY: standalone color texture with a single full-size view. All
            // owners survive synchronous execution, including both copies.
            unsafe {
                let probe = Probe {
                    target_id: 1,
                    state: RT,
                    src: test_target(
                        &gpu.device,
                        &props,
                        &desc,
                        D3D12_BARRIER_LAYOUT_RENDER_TARGET,
                        [0., 0., 0., 1.],
                    ),
                    desc,
                    bpp: eligible(&desc, RT).unwrap(),
                    dest: gpu
                        .read_back_buffer(Pool::Diagnostics, BYTES as u64)
                        .unwrap(),
                };
                let list = gpu.new_list().unwrap();
                let heap: ID3D12DescriptorHeap = gpu
                    .device
                    .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                        Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
                        NumDescriptors: 2,
                        ..Default::default()
                    })
                    .unwrap();
                let dst = heap.GetCPUDescriptorHandleForHeapStart();
                gpu.device.CreateRenderTargetView(&probe.src, None, dst);
                list.note_gpu_work();
                list.list
                    .ClearRenderTargetView(dst, &[0., 0., 0., 1.], None);
                probe.copy(&list, false);
                // Two targets, each cleared with its own optimized value. Only
                // selected regions of the second surface reach the first.
                let red = [1., 0., 0., 1.];
                let src = test_target(
                    &gpu.device,
                    &props,
                    &desc,
                    D3D12_BARRIER_LAYOUT_RENDER_TARGET,
                    red,
                );
                let mut paint = dst;
                paint.ptr += gpu
                    .device
                    .GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_RTV)
                    as usize;
                gpu.device.CreateRenderTargetView(&src, None, paint);
                list.list.ClearRenderTargetView(paint, &red, None);
                let [read, restore] = around(&src, WHOLE, state_layout(RT), ACCESS_COPY_SOURCE);
                let [write, back] = around(&probe.src, WHOLE, state_layout(RT), ACCESS_COPY_DEST);
                record_textures(&list.list, &[read, write]);
                let loc = |texture: &ID3D12Resource| D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(texture),
                    Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                        SubresourceIndex: 0,
                    },
                };
                let [(x, y), (u, v)] = regions(w, h).unwrap();
                for (left, right, top) in [(0, x, y), (u, w as u32, v)] {
                    let rect = D3D12_BOX {
                        left,
                        right,
                        top,
                        bottom: top + HEIGHT as u32,
                        front: 0,
                        back: 1,
                    };
                    list.list.CopyTextureRegion(
                        &loc(&probe.src),
                        left,
                        top,
                        0,
                        &loc(&src),
                        Some(&rect),
                    );
                }
                record_textures(&list.list, &[back, restore]);
                probe.copy(&list, true);
                list.close();
                gpu.execute(&[&list]);
                let bands = probe.sample().unwrap();
                let changed = bands.changed;
                println!("{w}x{h} format={} changed={changed:?}", format.0);
                assert_eq!(changed, [[512, 0, 64, 0], [0, 512, 0, 64]]);
                if format.0 == 28 {
                    let full = 512 * 255;
                    let red = [0, 0, 0, full, full, 0, 0, full, full, 0, 0, 0];
                    let black = [0, 0, 0, full, 0, 0, 0, full, 0, 0, 0, 0];
                    assert_eq!(bands.raw, [red, black, black, red]);
                }
                if format == DXGI_FORMAT_R16G16B16A16_FLOAT {
                    let black = Some([0., 0., 0.]);
                    let red = Some([0., 1., 1.]);
                    assert_eq!(bands.invalid, [0; 4]);
                    assert_eq!(bands.means(), [red, black, black, red]);
                }
                list.release();
            }
            assert!(gpu.log_messages().is_none());
            assert_eq!(
                super::super::TEST_VALIDATION_MESSAGES.load(Ordering::Relaxed),
                start_messages
            );
        }
    }
}
