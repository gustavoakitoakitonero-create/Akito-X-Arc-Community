// SPDX-License-Identifier: GPL-3.0-or-later
//! Match a previous XeSS input to this list by the live host owner.
//! A binding does not prove a write. Only landed bytes can do that.
use super::{AtomicUsize, HostList, OnceLock, Plane, Relaxed, Sample};
use crate::{object::This, pipeline::host::HostPipeline, resource::HostTexture};
use std::{
    io::{self, Write},
    sync::Arc,
};
use windows::{
    Win32::Graphics::Direct3D12::{D3D12_RANGE, ID3D12Resource},
    core::Interface,
};

pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var("LARP_ARC_POINTS").as_deref() == Ok("motion-v1") && super::enabled()
    })
}
pub(crate) fn collecting() -> bool {
    on() && super::window().is_some()
}

struct Previous {
    handle: AtomicUsize,
    filter: AtomicUsize,
    owner: AtomicUsize,
}

impl Previous {
    const fn empty() -> Self {
        Self {
            handle: AtomicUsize::new(0),
            filter: AtomicUsize::new(0),
            owner: AtomicUsize::new(0),
        }
    }
    fn set(&self, id: This, expected: &ID3D12Resource) {
        let owner = crate::resource::host_copy_made(id)
            .filter(|t| t.texture.as_raw() == expected.as_raw())
            .map(|t| crate::host::arc_args::point_owner(&t))
            .unwrap_or(0);
        self.owner.store(owner, Relaxed);
        self.filter.store(expected.as_raw() as usize, Relaxed);
        self.handle.store(id as usize, Relaxed);
    }
    // A matching numeric slot is insufficient after an alias change.
    // Never dereference a saved handle. Use only the caller's live binding.
    fn matches(&self, id: usize) -> Option<usize> {
        let known = self.owner.load(Relaxed);
        if id == 0 || known == 0 || self.handle.load(Relaxed) != id {
            return None;
        }
        let bound = crate::resource::host_copy_made(id as This)?;
        (crate::host::arc_args::point_owner(&bound) == known).then_some(known)
    }
}
static MV: Previous = Previous::empty();
static Z: Previous = Previous::empty();

pub(in crate::arc_bench::scene::rgb) fn remember(d: &crate::xess::Dispatch, motion: &ID3D12Resource, z: &ID3D12Resource) {
    MV.set(d.vectors, motion);
    Z.set(d.depth, z);
}

pub(crate) fn bound(tex: &Arc<HostTexture>) -> Option<usize> {
    if !on() || MV.filter.load(Relaxed) != tex.texture.as_raw() as usize {
        return None;
    }
    let owner = crate::host::arc_args::point_owner(tex);
    (owner != 0 && MV.owner.load(Relaxed) == owner).then_some(owner)
}

pub(crate) struct Binding {
    window: u64,
    seq: usize,
    kind: &'static str,
    name: Arc<str>,
    owner: usize,
    index: Option<usize>,
    count: usize,
}
// A boundary between consecutive MV bindings on one recorded DIRECT list.
// Depth records are interleaved. A coalesced current run is not its first draw.
// The order in which workers record different lists is deliberately irrelevant.
pub(crate) fn mesh_transition(values: &[Binding]) -> Option<usize> {
    const A: &str = "[mesh 3a087a87f2a2ad3c, pixel 89069e131eabee03]";
    const B: &str = "[mesh 8f690b0f5dbbce02, pixel 271a87c54ac648a5]";
    const C: &str = "[mesh f9fd1dbc92f328cf, pixel 04c03f1fbca6e95a]";
    if values.len() > 256 {
        return None;
    }
    let mut events = values.iter().rev().filter(|b| b.kind != "depth_bound");
    let now = events.next()?;
    let prior = events.next()?;
    if now.index.is_none() || now.index != prior.index || now.owner != prior.owner
        || now.owner == 0 || now.window != prior.window || now.count != 1
        || now.kind != "indirect" || prior.kind != "indirect"
    {
        return None;
    }
    match (&*prior.name, &*now.name) {
        (A, B) => Some(0),
        (B, A) => Some(1),
        (A, C) => Some(2),
        _ => None,
    }
}

#[test]
fn arc_mesh_boundary_is_list_local() {
    let binding = |name: &str| Binding {
        window: 7959, seq: 1, kind: "indirect", name: Arc::from(name),
        owner: 1, index: Some(4), count: 1,
    };
    let a = "[mesh 3a087a87f2a2ad3c, pixel 89069e131eabee03]";
    let b = "[mesh 8f690b0f5dbbce02, pixel 271a87c54ac648a5]";
    let c = "[mesh f9fd1dbc92f328cf, pixel 04c03f1fbca6e95a]";
    let mut v = vec![binding(a)];
    assert_eq!(mesh_transition(&v), None);
    v.push(Binding { kind: "depth_bound", index: None, ..binding(b) });
    v.push(binding(b));
    assert_eq!(mesh_transition(&v), Some(0));
    v.push(binding(a));
    assert_eq!(mesh_transition(&v), Some(1));
    v.push(binding(c));
    assert_eq!(mesh_transition(&v), Some(2));
    binding(c).append(&mut v);
    assert_eq!(mesh_transition(&v), None);
    for last in [
        Binding { window: 7960, ..binding(c) }, Binding { owner: 2, ..binding(c) },
        Binding { index: Some(2), ..binding(c) }, Binding { kind: "motion_uav", ..binding(c) },
        binding("[mesh f9fd1dbc92f328cf, pixel 271a87c54ac648a5]"),
    ] {
        assert_eq!(mesh_transition(&[binding(a), last]), None);
    }
}

impl Binding {
    pub(crate) fn log(&self, list: &HostList, order: u64) {
        tracing::info!(window=self.window,list=list.id(),cq=list.compute,order,seq=self.seq,
            owner=self.owner,slot=?self.index,count=self.count,kind=self.kind,program=%self.name,"Arc field bound");
    }
    pub(crate) fn append(self, values: &mut Vec<Binding>) {
        if let Some(prev) = values.last_mut()
            && prev.window == self.window
            && prev.owner == self.owner
            && prev.kind == self.kind
            && prev.index == self.index
            && prev.name == self.name
        {
            prev.count += 1;
            return;
        }
        if values.len() < 256 {
            values.push(self);
        } else if values.len() == 256 {
            tracing::warn!(window = self.window, "Arc field binding limit");
            values.push(self);
        }
    }
}

fn record(
    list: &HostList,
    p: &HostPipeline,
    window: u64,
    kind: &'static str,
    owner: usize,
    index: Option<usize>,
) {
    let seq = super::SEQ.fetch_add(1, Relaxed);
    list.observe_field(Binding {
        window,
        seq,
        kind,
        name: p.name.clone(),
        owner,
        index,
        count: 1,
    });
}

pub(crate) fn compute(list: &HostList, p: &HostPipeline, window: u64, owner: usize) {
    record(list, p, window, "motion_uav", owner, None);
}

// Resolve again from the live binding when a draw was actually sampled.
// Pairing also requires the same depth owner at the matching XeSS input.
pub(super) fn depth_owner(depth: usize) -> Option<usize> {
    Z.matches(depth)
}

pub(super) fn graphics(
    list: &HostList,
    p: &HostPipeline,
    window: u64,
    kind: &'static str,
    targets: &[usize],
    depth: usize,
) -> Option<usize> {
    if let Some(owner) = Z.matches(depth) {
        record(list, p, window, "depth_bound", owner, None);
    }
    for (index, &id) in targets.iter().enumerate() {
        if let Some(owner) = MV.matches(id) {
            record(list, p, window, kind, owner, Some(index));
            return Some(id);
        }
    }
    None
}

// Export only active bytes of plane 0. The old 720p layout remains unchanged.
// Reject any unexpected format or stride rather than exporting adjacent memory.
#[cfg(test)]
fn bytes(format: i32, footprint: i32, width: u32, height: u32, row: u32) -> Option<usize> {
    let stride = match (format, footprint) {
        (19, 39) | (34, 34) => 4,
        (10, 10) => 8,
        _ => return None,
    };
    (width == 1280 && height == 720 && row == 1280 * stride).then_some(720 * 1280 * stride as usize)
}
pub(super) fn write(plane: &Plane, out: &mut impl Write) -> io::Result<usize> {
    write_region(plane, out, false)
}

pub(super) fn write_region(plane: &Plane, out: &mut impl Write, depth_rows: bool) -> io::Result<usize> {
    let l = &plane.layout;
    let fp = l.fp.Footprint;
    let scan = super::scan::Scan::new(fp.Width.into(), fp.Height).ok_or(io::ErrorKind::InvalidData)?;
    let (row,n) = scan.packed(plane.format, fp.Format.0, fp.RowPitch, l.bytes)
        .filter(|_| l.whole && l.fp.Offset == 0 && fp.Depth == 1)
        .ok_or(io::ErrorKind::InvalidData)?;
    let selected = if depth_rows {
        if plane.format != 19 || fp.Format.0 != 39 || l.stride != 4 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Some(scan.depth_rows(fp.RowPitch, l.bytes).ok_or(io::ErrorKind::InvalidData)?)
    } else {
        None
    };
    // SAFETY: the owning list's fence has completed. The copy fills the
    // entire one-plane footprint, and no CPU pointer escapes the mapping.
    unsafe {
        let mut ptr = std::ptr::null_mut();
        plane
            .dest
            .Map(0, Some(&D3D12_RANGE { Begin: 0, End: n }), Some(&mut ptr))
            .map_err(|_| io::ErrorKind::Other)?;
        let r = if ptr.is_null() {
            Err(io::ErrorKind::UnexpectedEof.into())
        } else {
            // Do not form a slice over alignment bytes. The last row may
            // end exactly at the allocation boundary.
            let count = selected.as_ref().map_or(fp.Height as usize, |rows| rows.len());
            (0..count).try_for_each(|y| {
                let (offset, len) = selected.as_ref().map_or((y * fp.RowPitch as usize, row), |rows| rows[y]);
                let start = ptr.cast::<u8>().add(offset);
                out.write_all(std::slice::from_raw_parts(start, len))
            })
        };
        plane.dest.Unmap(0, Some(&D3D12_RANGE::default()));
        r.map(|_| if depth_rows { 4 * super::scan::Scan::WORDS } else { row * fp.Height as usize })
    }
}
// A reserved depth slot already contains plane 0. Keep the seven rows
// synchronized with the sparse motion input even below the full-dump gate.
// No new GPU work, upload allocation, wait or change to the lease lifetime.
pub(super) fn reserved_depth(s: &Sample, list: u64) {
    static FILES: AtomicUsize = AtomicUsize::new(0);
    let p = &s.source;
    if s.pair == 0 || p.owner == 0 || p.format != 19 || !p.layout.whole
        || !super::bridge::v3() || !super::bridge::on() {
        return;
    }
    let Some(dir) = crate::capture::folder() else { return };
    if FILES.fetch_add(1, Relaxed) >= 96 { return; }
    let fp = p.layout.fp.Footprint;
    let name = format!("bridge3-depth-{}x{}-{}-{list}-{}.bin", fp.Width, fp.Height, s.pair, p.owner);
    let result = std::fs::File::create_new(dir.join(&name))
        .and_then(|mut file| write_region(p, &mut file, true));
    match result {
        Ok(bytes) => tracing::info!(list, pair=s.pair, owner=p.owner, bytes, file=%name, "Arc bridge depth"),
        Err(e) => tracing::warn!(list, pair=s.pair, error=%e, "Arc bridge depth unavailable"),
    }
}
pub(super) fn landed(s: &Sample, list: u64) {
    static FILES: AtomicUsize = AtomicUsize::new(0);
    let pair = s.pair;
    let owner = s.source.owner;
    let format = s.source.format;
    let Some(dir) = crate::capture::folder() else {
        return;
    };
    if !s.source.layout.whole || owner == 0 || FILES.fetch_add(1, Relaxed) >= 108 {
        tracing::info!(list, pair, owner, format, "Arc field sparse");
        return;
    }
    let name = format!("field-{}-{}-{}-{}.raw", pair, list, owner, format);
    let result =
        std::fs::File::create_new(dir.join(&name)).and_then(|mut f| write(&s.source, &mut f));
    match result {
        Ok(bytes) => tracing::info!(list,pair,owner,format,bytes,file=%name,"Arc field landed"),
        Err(e) => tracing::warn!(list,pair,owner,format,error=%e,"Arc field unavailable"),
    }
}

#[test]
fn arc_field_never_exports_padding_or_unknown_formats() {
    for (fmt, fp, b) in [(19, 39, 4), (34, 34, 4), (10, 10, 8)] {
        assert_eq!(
            bytes(fmt, fp, 1280, 720, 1280 * b),
            Some(1280 * 720 * b as usize)
        );
        assert_eq!(bytes(fmt, fp, 1280, 720, 1280 * b + 256), None);
        assert_eq!(bytes(fmt, fp, 1920, 1080, 1280 * b), None);
    }
    assert_eq!(bytes(19, 19, 1280, 720, 5120), None);
    assert_eq!(bytes(33, 33, 1280, 720, 5120), None);
}
