// SPDX-License-Identifier: GPL-3.0-or-later
//! One source for both velocity and depth in PS_AlphaVelocityDepthResolve.
//! Only an exact live table match is accepted. No descriptor is recreated.
use super::*;
use crate::{
    descriptor::{self, View, stage},
    resource::HostTexture,
};
use std::sync::Arc;
const SITES: [(u32, u32); 2] = [(667, 103), (79, 26)];
pub(crate) struct Input {
    tex: Arc<HostTexture>,
    id: usize,
    generation: u64,
    word: u32,
    slot: u8,
    handle: u64,
    view_format: u32,
}
pub(crate) fn identify(slot: u8, handle: u64, word: u32, live: &stage::Live) -> Option<Input> {
    let r = descriptor::staged_record(handle)?;
    let t = stage::find(&r, live)?;
    if word == 0 || word != t.index() {
        return None;
    }
    let view_format = match t.view() {
        View::Shader(_, Some(d)) if d[4] == 0 => d[0],
        View::Placed(false, _, d) if d[4] == 0 => d[0],
        View::Shader(_, None) => 0,
        _ => return None,
    };
    let side = &t.texture()?.side;
    let tex = side.copy.as_ref()?;
    if side.cast || side.twin.is_some() || tex.rest().is_some() {
        return None;
    }
    Some(Input {
        tex: tex.clone(),
        id: crate::host::arc_args::point_owner(tex),
        generation: r.generation as u64,
        word,
        slot,
        handle,
        view_format,
    })
}
pub(super) struct Read {
    _charge: Reservation,
    _src: ID3D12Resource,
    dest: ID3D12Resource,
    owner: usize,
    packed: bool,
}
fn supported(w: u64, h: u32, fmt: i32, view: u32) -> bool {
    w == 1280 && h == 720 && matches!((fmt, view), (16, 0 | 16) | (15, 16) | (2, 0 | 2) | (1, 2))
}
impl Input {
    fn record(self, list: &HostList, seq: usize) -> Option<Read> {
        let tex = &self.tex;
        let initial = list.layout_of_now(tex, 0)?;
        let last = list.last_use(tex)?;
        // SAFETY: the exact same staged texture remains live through the recording.
        let d = unsafe { tex.texture.GetDesc() };
        tracing::info!(
            list = list.id(),
            seq,
            owner = self.id,
            slot = self.slot,
            handle = self.handle,
            index = self.word,
            generation = self.generation,
            format = d.Format.0,
            view = self.view_format,
            width = d.Width,
            height = d.Height,
            initial,
            last,
            "Arc alpha source binding"
        );
        if list.compute
            || self.id == 0
            || last != host::TEXTURE_READ
            || !barriers::holds(initial, barriers::ACCESS_SHADER_RESOURCE)
            || d.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D
            || d.SampleDesc.Count != 1
            || d.MipLevels != 1
            || d.DepthOrArraySize != 1
            || d.Flags.contains(D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL)
            || !supported(d.Width, d.Height, d.Format.0, self.view_format)
        {
            return None;
        }
        let charge = Reservation::take(65536)?;
        let dest = host::host()?.read_back_buffer(Pool::Diagnostics, 1024)?;
        let src = tex.texture.clone();
        let [before, after] = barriers::around(&src, [0; 6], initial, barriers::ACCESS_COPY_SOURCE);
        let switch = !barriers::holds(initial, barriers::ACCESS_COPY_SOURCE);
        if switch {
            barriers::record_textures(&list.list, &[before]);
        }
        // SAFETY: two in-bounds 1x1 boxes, 512-aligned placements. Both resources
        // are owned by the sample until its fence completes.
        unsafe {
            let from = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&src),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    SubresourceIndex: 0,
                },
            };
            for (i, (x, y)) in SITES.into_iter().enumerate() {
                let fp = D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                    Offset: (i * 512) as u64,
                    Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                        Format: d.Format,
                        Width: 1,
                        Height: 1,
                        Depth: 1,
                        RowPitch: 256,
                    },
                };
                let to = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(&dest),
                    Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                        PlacedFootprint: fp,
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
                list.list
                    .CopyTextureRegion(&to, 0, 0, 0, &from, Some(&rect as *const _));
            }
        }
        if switch {
            barriers::record_textures(&list.list, &[after]);
        }
        Some(Read {
            _charge: charge,
            _src: src,
            dest,
            owner: self.id,
            packed: matches!(d.Format.0, 15 | 16),
        })
    }
}
impl Sample {
    pub(crate) fn alpha_source(&mut self, list: &HostList, input: Option<Input>) {
        if self.source.format != 34 || self.source.layout.bytes != 65536 {
            return;
        }
        self.alpha = input.and_then(|v| v.record(list, self.seq));
        if self.alpha.is_none() {
            tracing::info!(
                list = list.id(),
                seq = self.seq,
                "Arc alpha source unavailable"
            );
        }
    }
}
impl Read {
    pub(super) fn landed(&self, list: u64, s: &Sample) {
        let mut ptr = std::ptr::null_mut();
        // SAFETY: called after completion. Access only the first 8 initialized
        // bytes of each placed texel, no footprint padding.
        unsafe {
            if self
                .dest
                .Map(0, Some(&D3D12_RANGE { Begin: 0, End: 520 }), Some(&mut ptr))
                .is_err()
            {
                return;
            }
            if !ptr.is_null() {
                for (i, (x, y)) in SITES.into_iter().enumerate() {
                    let q = ptr.cast::<u8>().add(i * 512).cast::<u32>();
                    let bits = q.read_unaligned();
                    let depth = q.add(1).read_unaligned();
                    tracing::info!(
                        list,
                        seq = s.seq,
                        window = s.window,
                        owner = self.owner,
                        target = s.source.owner,
                        x,
                        y,
                        bits,
                        depth,
                        rg = self.packed,
                        "Arc alpha source landed"
                    );
                }
            }
            self.dest.Unmap(0, Some(&D3D12_RANGE::default()));
        }
    }
}
#[test]
fn arc_source_contract() {
    for (x, y) in SITES {
        assert!(x < 1280 && y < 720);
    }
    assert!(supported(1280, 720, 16, 16));
    assert!(supported(1280, 720, 15, 16));
    assert!(!supported(1280, 720, 34, 34));
    assert!(!supported(1280, 720, 15, 17));
    assert!(!supported(1920, 1080, 16, 16));
}
