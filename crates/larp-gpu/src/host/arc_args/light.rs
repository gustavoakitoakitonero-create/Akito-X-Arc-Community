// SPDX-License-Identifier: GPL-3.0-or-later
//! Bounded observations of the actual volume binding on translated lighting draws.
use super::{Arc, HostList, OnceLock, Pool, strips};
use crate::{
    descriptor::{self, View, stage},
    resource::HostTexture,
};
use windows::Win32::Graphics::Direct3D12::*;

pub(crate) fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("LARP_ARC_LIGHT_MASK").as_deref() == Ok("1"))
}
pub(crate) fn selected(ps: &str) -> bool {
    matches!(
        ps,
        "48e74d16cbfa45e3" | "a944b2f732760372" | "21e71a8255a23fba" | "1cd9bc634417a981"
    )
}
pub(crate) fn producer(cs: &str) -> bool {
    matches!(cs, "11eeb27c2d15980d" | "307e048e4cdd99d4")
}
fn owner(src: &Arc<HostTexture>) -> usize {
    static IDS: std::sync::Mutex<Vec<std::sync::Weak<HostTexture>>> =
        std::sync::Mutex::new(Vec::new());
    strips::identity(&mut IDS.lock().unwrap_or_else(|e| e.into_inner()), src)
}
// Only observe live staged records. Never resolve a guest pointer or make a view.
pub(crate) fn observe(
    list: &HostList,
    cs: &str,
    user: u32,
    offset: usize,
    handle: u64,
    word: u32,
    live: &stage::Live,
) {
    let Some(r) = descriptor::staged_record(handle) else {
        return;
    };
    let Some(t) = stage::find(&r, live) else {
        return;
    };
    if t.index() != word {
        return;
    }
    let v = t.view();
    let (uav, d): (bool, &[u32]) = match v {
        View::Shader(_, Some(d)) => (false, d),
        View::Unordered(_, _, Some(d)) => (true, d),
        View::Placed(u, _, d) => (*u, d),
        _ => return,
    };
    let (fmt, dim) = (d[0], d[1]);
    if dim == 1 && super::writers::enabled()
        && (uav || (cs == "11eeb27c2d15980d" && user == 4 && matches!(offset, 24 | 35)))
    {
        super::writers::observe(list, cs, user, offset, word, &t, fmt, uav);
    }
    if !producer(cs) {
        return;
    }
    if cs == "11eeb27c2d15980d" && !uav {
        super::uav::input(list, |i| i.capture(&t, user, offset, fmt, dim));
    }
    if dim == 1 {
        let elements = if uav { d[4] } else { d[6] };
        tracing::info!(
            list = list.id(),
            cs,
            user,
            offset,
            word,
            fmt,
            dim,
            uav,
            elements,
            "Arc cluster buffer"
        );
    } else if let Some(src) = t.texture().and_then(|t| t.side.copy.clone()) {
        // SAFETY: Arc retains the texture throughout the query.
        let desc = unsafe { src.texture.GetDesc() };
        tracing::info!(
            list = list.id(),
            cs,
            user,
            offset,
            word,
            fmt,
            dim,
            uav,
            id = owner(&src),
            width = desc.Width,
            height = desc.Height,
            depth = desc.DepthOrArraySize,
            "Arc cluster surface"
        );
    }
}
pub(crate) struct Bound {
    src: Arc<HostTexture>,
    word: u32,
    matched: bool,
    ps: String,
    view: u32,
}
pub(crate) fn resolve(
    list: &HostList,
    ps: &str,
    root: u8,
    handle: u64,
    word: u32,
    live: &stage::Live,
) -> Option<Bound> {
    let r = descriptor::staged_record(handle);
    let taken = r.as_ref().and_then(|r| stage::find(r, live));
    let index = taken.as_ref().map(|t| t.index());
    let matched = index == Some(word);
    if index.is_some() && !matched {
        tracing::warn!(
            list = list.id(),
            ps,
            root,
            word,
            ?index,
            "Arc light mask index mismatch"
        );
        return None;
    }
    let recorded;
    let view = if let Some(t) = &taken {
        t.view()
    } else {
        recorded = descriptor::view(handle)?;
        &recorded
    };
    let (view_format, dim, mip) = match view {
        View::Shader(_, Some(d)) => (d[0], d[1], d[4]),
        View::Placed(false, _, d) => (d[0], d[1], d[4]),
        View::Shader(_, None) => (0, 0, 0),
        _ => return None,
    };
    let retained = taken
        .as_ref()
        .and_then(|t| t.texture())
        .and_then(|t| t.side.copy.clone());
    let src = retained.or_else(|| match view {
        View::Shader(r, _) => crate::resource::host_copy_made(*r as _),
        _ => None,
    })?;
    // SAFETY: retained by the host texture.
    let d = unsafe { src.texture.GetDesc() };
    tracing::info!(
        list = list.id(),
        ps,
        word,
        id = owner(&src),
        "Arc cluster consumer"
    );
    tracing::info!(list=list.id(),ps,root,word,matched,view_format,dim,mip,width=d.Width,height=d.Height,depth=d.DepthOrArraySize,format=d.Format.0,dimension=d.Dimension.0,last=?list.last_use(&src),"Arc light mask binding");
    if mip != 0 || (dim != 0 && dim != 8) || !matches!(view_format, 0 | 42) {
        return None;
    }
    Some(Bound {
        src,
        word,
        matched,
        ps: ps.to_string(),
        view: view_format,
    })
}
const W: usize = 120;
const H: usize = 68;
const ROW: usize = 512;
const SLICE: usize = H * ROW;
const Z: usize = 13;

pub(super) fn focused(p: &super::HostPipeline) -> bool {
    !enabled()
        || p.stages.iter().any(|s| {
            if p.compute {
                producer(&s.shader.hash) && !s.fallback && !s.translated().replaced
            } else {
                selected(&s.shader.hash)
            }
        })
}

fn readable(last: Option<u32>) -> bool {
    // last_use returns the host's normalized class, not the SRV bits.
    last == Some(crate::host::TEXTURE_READ)
}

#[derive(Clone)]
pub(super) struct Probe {
    src: ID3D12Resource,
    dest: ID3D12Resource,
    word: u32,
    matched: bool,
    ps: String,
    format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT,
    depth: usize,
}
impl Bound {
    pub(super) fn prepare(self, list: &HostList) -> Option<Probe> {
        // SAFETY: Arc retains the live host resource until the probe is cloned.
        let d = unsafe { self.src.texture.GetDesc() };
        let last = list.last_use(&self.src);
        if !(readable(last)
            && self.matched
            && self.src.rest().is_none()
            && d.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE3D
            && d.SampleDesc.Count == 1
            && d.Width >= W as u64
            && d.Height >= H as u32
            && matches!(d.Format.0, 39 | 42)
            && (d.Format.0 == 42 || self.view == 42)
            && d.MipLevels == 1)
        {
            tracing::warn!(
                list = list.id(),
                ?last,
                mips = d.MipLevels, matched=self.matched, rest=?self.src.rest(),
                "Arc light mask skipped"
            );
            return None;
        }
        let depth = usize::from(d.DepthOrArraySize).min(Z);
        if depth == 0 {
            return None;
        }
        strips::reserve(depth * SLICE)?;
        let dest =
            super::super::host()?.read_back_buffer(Pool::Diagnostics, (depth * SLICE) as u64)?;
        Some(Probe {
            src: self.src.texture.clone(),
            dest,
            word: self.word,
            matched: self.matched,
            ps: self.ps,
            format: d.Format,
            depth,
        })
    }
}

#[derive(Debug, Default, PartialEq)]
struct Stats {
    // total, sentinel, zero, inverted, nonempty, in sampled Z,
    // sampled with set bits, selected bit count, ranges beyond sampled Z
    sides: [[u32; 9]; 2],
    occupied: [u16; 30],
    edges: [[u32; 4]; 4],
}
fn summarize(depth: usize, mut word: impl FnMut(usize, usize, usize) -> u32) -> Stats {
    let mut out = Stats::default();
    for x in 0..W {
        for y in 0..H {
            let first = (x / 4) * 17 + y / 4 < 128;
            let side = &mut out.sides[usize::from(!first)];
            let value = word(x, y, 0);
            let (lo, hi) = ((value & 65535) as usize, (value >> 16) as usize);
            let mut bits = 0;
            side[0] += 1;
            if value == u32::MAX {
                side[1] += 1;
            } else if lo > hi {
                side[3] += 1;
            } else {
                side[2] += u32::from(value == 0);
                side[4] += 1;
                if hi + 1 < depth {
                    side[5] += 1;
                } else {
                    side[8] += 1;
                }
                for z in lo + 1..(hi + 2).min(depth) {
                    bits += word(x, y, z).count_ones();
                }
                side[6] += u32::from(bits != 0);
                side[7] += bits;
                out.occupied[x / 4] += u16::from(bits != 0);
            }
            let which = match (x, y) {
                (31, 14..=21) => 0,
                (32, 14..=21) => 1,
                (27, 46..=53) => 2,
                (28, 46..=53) => 3,
                _ => continue,
            };
            let a = &mut out.edges[which];
            a[0] += u32::from(value == u32::MAX);
            a[1] += u32::from(value == 0);
            a[2] += u32::from(bits != 0);
            a[3] += bits;
        }
    }
    out
}
impl Probe {
    fn copy_uav(&self, list: &HostList) {
        let [read, back] = crate::barriers::read_first(&self.src, 8, false).expect("color UAV");
        crate::barriers::record_textures(&list.list, &[read]);
        self.copy(list);
        crate::barriers::record_textures(&list.list, &[back]);
    }
    pub(super) fn copy(&self, list: &HostList) {
        // SAFETY: checked single mip, GENERIC_READ or bracketed COPY_SOURCE.
        // Row pitch is aligned to 256. No aliasing with a pending UAV write.
        unsafe {
            let from = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&self.src),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    SubresourceIndex: 0,
                },
            };
            let to = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&self.dest),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                        Offset: 0,
                        Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                            Format: self.format,
                            Width: W as u32,
                            Height: H as u32,
                            Depth: self.depth as u32,
                            RowPitch: ROW as u32,
                        },
                    },
                },
            };
            let region = D3D12_BOX {
                left: 0,
                top: 0,
                front: 0,
                right: W as u32,
                bottom: H as u32,
                back: self.depth as u32,
            };
            list.list
                .CopyTextureRegion(&to, 0, 0, 0, &from, Some(&region));
        }
    }
    fn sample(&self) -> Option<Stats> {
        let mut data = std::ptr::null_mut();
        // SAFETY: after fence completion only, never dereference row padding.
        unsafe {
            self.dest
                .Map(
                    0,
                    Some(&D3D12_RANGE {
                        Begin: 0,
                        End: self.depth * SLICE,
                    }),
                    Some(&mut data),
                )
                .ok()?;
            let result = (!data.is_null()).then(|| {
                summarize(self.depth, |x, y, z| {
                    data.cast::<u8>()
                        .add(z * SLICE + y * ROW + 4 * x)
                        .cast::<u32>()
                        .read_unaligned()
                })
            });
            self.dest.Unmap(0, Some(&D3D12_RANGE::default()));
            result
        }
    }
    pub(super) fn log(&self, window: u64, list: u64, slot: usize, vertices: u32, instances: u32) {
        if let Some(stats) = self.sample() {
            tracing::info!(window,list,slot,vertices,instances,ps=%self.ps,word=self.word,matched=self.matched,depth=self.depth,sides=?stats.sides,occupied=?stats.occupied,edges=?stats.edges,"Arc light mask");
        } else {
            tracing::warn!(list, slot, "Arc light mask map failed");
        }
    }
}

pub(super) struct Pair {
    id: usize,
    taps: [Probe; 2],
}
impl Pair {
    pub(super) fn begin(list: &HostList, src: &Arc<HostTexture>) -> Option<Self> {
        // SAFETY: the active binding retains the underlying texture.
        let d = unsafe { src.texture.GetDesc() };
        if d.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE3D
            || d.Width != W as u64
            || d.Height != H as u32
            || d.DepthOrArraySize != Z as u16
            || d.MipLevels != 1
            || d.SampleDesc.Count != 1
            || d.Format.0 != 42
            || list.last_use(src) != Some(8)
            || src.rest().is_some()
        {
            return None;
        }
        strips::reserve(2 * Z * SLICE)?;
        let tap = || {
            Some(Probe {
                src: src.texture.clone(),
                dest: super::super::host()?
                    .read_back_buffer(Pool::Diagnostics, (Z * SLICE) as u64)?,
                word: 0,
                matched: false,
                ps: String::new(),
                format: d.Format,
                depth: Z,
            })
        };
        let taps = [tap()?, tap()?];
        taps[0].copy_uav(list);
        Some(Self {
            id: owner(src),
            taps,
        })
    }
    pub(super) fn end(&self, list: &HostList) {
        self.taps[1].copy_uav(list);
    }
    pub(super) fn log(&self, window: u64, list: u64, ordinal: usize, pipeline: &str) {
        for (phase, p) in self.taps.iter().enumerate() {
            if let Some(s) = p.sample() {
                tracing::info!(window,list,ordinal,pipeline,id=self.id,phase,sides=?s.sides,occupied=?s.occupied,edges=?s.edges,"Arc cluster volume");
            } else {
                tracing::warn!(window, list, ordinal, phase, "Arc cluster read failed");
            }
        }
    }
}

#[test]
#[ignore = "Arc B580 with debug layer and a synthetic volume"]
fn arc_b580_mask_volume() {
    use windows::Win32::Graphics::Dxgi::Common::*;
    let gpu = super::super::host().unwrap();
    assert!(gpu.is_arc_b580());
    let len = (SLICE * Z) as u64;
    let (upload, ptr) = gpu.upload_buffer(Pool::Diagnostics, len).unwrap();
    let pattern = |x: usize, y: usize, z: usize| -> u32 {
        if z == 0 {
            if (x / 4) * 17 + y / 4 >= 128 {
                u32::MAX
            } else {
                ((Z as u32) - 2) << 16
            }
        } else {
            ((x * H + y + 1) as u32).rotate_left(z as u32)
        }
    };
    let format = DXGI_FORMAT_R32_UINT;
    // SAFETY: upload, texture and readback retained until execute completes.
    // One contiguous 3D subresource with 512-byte row pitch in both buffers.
    unsafe {
        for z in 0..Z {
            for y in 0..H {
                for x in 0..W {
                    ptr.add(z * SLICE + y * ROW + x * 4)
                        .cast::<u32>()
                        .write_unaligned(pattern(x, y, z));
                }
            }
        }
        upload.Unmap(0, None);
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE3D,
            Width: W as u64,
            Height: H as u32,
            DepthOrArraySize: Z as u16,
            Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            MipLevels: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            ..Default::default()
        };
        let mut src = None;
        gpu.device
            .CreateCommittedResource(
                &D3D12_HEAP_PROPERTIES {
                    Type: D3D12_HEAP_TYPE_DEFAULT,
                    ..Default::default()
                },
                D3D12_HEAP_FLAG_NONE,
                &desc,
                D3D12_RESOURCE_STATE_COPY_DEST,
                None,
                &mut src,
            )
            .unwrap();
        let p = Probe {
            src: src.unwrap(),
            dest: gpu.read_back_buffer(Pool::Diagnostics, len).unwrap(),
            word: 0,
            matched: true,
            ps: "QA".into(),
            format,
            depth: Z,
        };
        let list = gpu.new_list().unwrap();
        list.note_gpu_work();
        let from = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(&upload),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                    Offset: 0,
                    Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                        Format: format,
                        Width: W as u32,
                        Height: H as u32,
                        Depth: Z as u32,
                        RowPitch: ROW as u32,
                    },
                },
            },
        };
        let to = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(&p.src),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                SubresourceIndex: 0,
            },
        };
        list.list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
        list.list.ResourceBarrier(&[super::super::transition(
            &p.src,
            D3D12_RESOURCE_STATE_COPY_DEST,
            D3D12_RESOURCE_STATE_GENERIC_READ,
        )]);
        p.copy(&list);
        let q = Probe {
            dest: gpu.read_back_buffer(Pool::Diagnostics, len).unwrap(),
            ..p.clone()
        };
        list.list.ResourceBarrier(&[super::super::transition(
            &p.src,
            D3D12_RESOURCE_STATE_GENERIC_READ,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
        )]);
        q.copy_uav(&list);
        list.close();
        gpu.execute(&[&list]);
        let measured = p.sample().unwrap();
        assert_eq!(measured, summarize(Z, pattern));
        assert_eq!(q.sample().unwrap(), measured);
        println!("mask volume {measured:?}");
        list.release();
        assert!(gpu.log_messages().is_none());
    }
}

#[test]
fn mask_quarter_and_invalid_ranges() {
    assert!(readable(Some(crate::host::use_class(0xc0))));
    for state in [None, Some(0xc0), Some(4), Some(8), Some(0x10), Some(0x400)] {
        assert!(!readable(state));
    }
    let a = summarize(3, |x, y, z| {
        if x / 4 * 17 + y / 4 >= 128 {
            u32::MAX
        } else if z == 0 {
            1 << 16
        } else {
            3
        }
    });
    assert_eq!(a.sides[0], [2048, 0, 0, 0, 2048, 2048, 2048, 8192, 0]);
    assert_eq!(a.sides[1], [6112, 6112, 0, 0, 0, 0, 0, 0, 0]);
    assert_eq!(
        a.edges,
        [[0, 0, 8, 32], [8, 0, 0, 0], [0, 0, 8, 32], [8, 0, 0, 0]]
    );
    let b = summarize(1, |_, _, z| {
        assert_eq!(z, 0);
        0
    });
    assert_eq!(b.sides[0], [2048, 0, 2048, 0, 2048, 0, 0, 0, 2048]);
    let c = summarize(2, |_, _, z| {
        assert_eq!(z, 0);
        4
    });
    assert_eq!(c.sides[1][3], 6112);
}
