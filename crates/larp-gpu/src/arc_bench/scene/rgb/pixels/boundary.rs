// SPDX-License-Identifier: GPL-3.0-or-later
//! DX11. A paired observation runs from the first live motion attachment to
//! the last safe position before the list hands resources back. A span is
//! not a draw. Orders, descriptor epochs and fences have different scopes.
use super::*;
use crate::{pipeline::host::HostPipeline, resource::HostTexture};
use std::{io::Write, sync::Arc};

mod plan;
use plan::{Plan, parse, selected};

static PLANS: [OnceLock<Option<Plan>>; surface::MAX] = [const { OnceLock::new() }; surface::MAX];
static EDGES: [AtomicUsize; surface::MAX * 3] = [const { AtomicUsize::new(0) }; surface::MAX * 3];
static DRAWS: [AtomicUsize; surface::MAX * 3] = [const { AtomicUsize::new(0) }; surface::MAX * 3];

pub(super) fn arm(slot: usize, dir: &std::path::Path) {
    if !bridge::args_enabled() || !bridge::v3() || host::on_vkd3d() {
        return;
    }
    let request = slot + 1;
    let path = dir.join(format!("arc-dx11-{request}.request"));
    let Ok(m) = std::fs::symlink_metadata(&path) else {
        return;
    };
    if slot == 0 {
        tracing::info!("Arc DX11 sweep supported");
    }
    let plan = if m.is_file() && m.len() <= 80 {
        std::fs::read_to_string(path).ok().and_then(|s| parse(&s))
    } else {
        None
    };
    if PLANS[slot].set(plan).is_ok() {
        tracing::info!(request, ?plan, "Arc DX11 armed");
    }
}

fn first(p: &HostPipeline) -> Option<u64> {
    let s = p
        .stages
        .iter()
        .find(|s| matches!(s.shader.stage, "mesh" | "vertex"))?;
    u64::from_str_radix(s.shader.hash.as_str(), 16).ok()
}
pub(crate) struct Span {
    tex: Arc<HostTexture>,
    plane: Plane,
    window: u64,
    first_seq: usize,
    last_seq: Option<usize>,
    anchor: Option<u64>,
    z: usize,
    epoch: u64,
    writes: u64,
    desc: u64,
    program: Arc<str>,
}

// Return None to retain the DX10 sampler unchanged. Some(false) selects
// edges only. Some(true) asks the existing argument observer for this draw.
pub(super) fn visit(
    list: &HostList,
    p: &HostPipeline,
    clock: u64,
    target: usize,
    depth: usize,
    n: usize,
) -> Option<bool> {
    let slot = surface::slot(clock, 1)?;
    let plan = (*PLANS[slot].get()?)?;
    if !direction::enabled() || !bridge::args_enabled() {
        return None;
    }
    let idx = 3 * slot + surface::phase(slot, clock)?;
    if n == 1 {
        let span = (|| {
            if EDGES[idx].fetch_add(1, Relaxed) >= 96 {
                return None;
            }
            let tex = crate::resource::host_copy_made(target as This)?;
            let owner = field::bound(&tex)?;
            let plane = Plane::new(
                list,
                target as This,
                Some(&tex.texture),
                Some(34),
                false,
                true,
                false,
            )?;
            if plane.owner != owner || plane.layout.scan.is_none() {
                return None;
            }
            let first_seq = SEQ.fetch_add(1, Relaxed);
            plane.copy(list, false);
            Some(Span {
                tex,
                plane,
                window: clock,
                first_seq,
                last_seq: None,
                anchor: first(p),
                z: field::depth_owner(depth).unwrap_or(0),
                epoch: list.indirect_epoch(),
                writes: list.texture_writes(),
                desc: crate::descriptor::stage::seq(),
                program: p.name.clone(),
            })
        })();
        if let Some(s) = span {
            list.dx11_set(s)
        } else {
            tracing::info!(
                list = list.id(),
                window = clock,
                "Arc DX11 entry unavailable"
            );
        }
    }
    if plan == Plan::Edges {
        return Some(false);
    }
    let choice = list
        .dx11_anchor()
        .is_some_and(|(w, a)| w == clock && selected(plan, a, n));
    Some(choice && DRAWS[idx].fetch_add(1, Relaxed) < 24)
}

fn compatible(
    owner: usize,
    current: Option<usize>,
    state: u32,
    now: Option<u32>,
    last: Option<u32>,
) -> bool {
    owner != 0 && current == Some(owner) && now == Some(state) && last == Some(4)
}

impl Span {
    pub(crate) fn finish(&mut self, list: &HostList) {
        let ok = self.tex.rest().is_none()
            && self.tex.texture.as_raw() == self.plane.src.as_raw()
            && compatible(
                self.plane.owner,
                field::bound(&self.tex),
                self.plane.initial,
                list.layout_of_now(&self.tex, 0),
                list.last_use(&self.tex),
            );
        if ok {
            self.last_seq = Some(SEQ.fetch_add(1, Relaxed));
            self.plane.copy(list, true);
        }
        tracing::info!(window=self.window,list=list.id(),owner=self.plane.owner,z_owner=self.z,first=self.first_seq,
            last=?self.last_seq,layout=self.plane.initial,restored=ok,epoch=self.epoch,end_epoch=list.indirect_epoch(),
            desc_seq=self.desc,end_desc_seq=crate::descriptor::stage::seq(),writes=self.writes,end_writes=list.texture_writes(),
            program=%self.program,"Arc DX11 recorded");
    }
    pub(crate) fn key(&self) -> (u64, Option<u64>) {
        (self.window, self.anchor)
    }
    pub(crate) fn landed(&self, list: u64, draws: usize) {
        let p = &self.plane;
        let Some(before) = p.read(false) else {
            tracing::warn!(list, "Arc DX11 unreadable");
            return;
        };
        let after = self.last_seq.and_then(|_| p.read(true));
        let Some(scan) = p.layout.scan else { return };
        tracing::info!(list,window=self.window,owner=p.owner,first=self.first_seq,last=?self.last_seq,draws,
            width=scan.width,height=scan.height,?before,?after,"Arc DX11 boundary");
        if after.is_none() {
            return;
        }
        if bridge::inspect(p, |a, b| {
            let changed = a.iter().zip(b).filter(|(x, y)| x != y).count();
            let flags = |x: &[u32]| {
                x.iter().fold([0usize; 2], |mut sums, &w| {
                    if let Some(kind) = class(w, scan.width) {
                        sums[kind] += 1;
                    }
                    sums
                })
            };
            let pre = flags(a);
            let post = flags(b);
            tracing::info!(
                list,
                owner = p.owner,
                first = self.first_seq,
                changed,
                ?pre,
                ?post,
                "Arc DX11 strips"
            );
            if pre == [0, 0] && post == [0, 0] {
                return;
            }
            let Some(dir) = crate::capture::folder() else {
                return;
            };
            let name = format!("dx11-{list}-{}-{}.bin", self.first_seq, p.owner);
            let mut bytes = Vec::with_capacity((a.len() + b.len()) * 4);
            for v in a.iter().chain(b) {
                bytes.extend_from_slice(&v.to_le_bytes());
            }
            match std::fs::File::create_new(dir.join(&name)).and_then(|mut f| f.write_all(&bytes)) {
                Ok(()) => tracing::info!(list,file=%name,bytes=bytes.len(),"Arc DX11 saved"),
                Err(e) => tracing::warn!(list,error=%e,"Arc DX11 save failed"),
            }
        })
        .is_none()
        {
            tracing::warn!(list, "Arc DX11 strips unavailable");
        }
    }
}

fn class(w: u32, width: u32) -> Option<usize> {
    let (x, y) = (w & 0x7fff, (w >> 16) & 0x7fff);
    if x >= 0x7c00 || y >= 0x7c00 {
        return Some(1);
    }
    let (u, v) = match width {
        1120 => (0x6460, 0x60e0),
        1280 => (0x6500, 0x61a0),
        _ => return None,
    };
    (w != 0xf0e2f0e2 && (x > u || y > v)).then_some(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dx11_11031_and_9567_are_distinct() {
        for w in [0x5c617bff, 0x5a3a7bff, 0x5c61fbff] {
            assert_eq!(class(w, 1120), Some(0));
        }
        for w in [0xfe00fe00, 0x7c000001, 0x7d00] {
            assert_eq!(class(w, 1120), Some(1));
        }
        for w in [0xf0e2f0e2, 0, 0x60e06460] {
            assert_eq!(class(w, 1120), None);
        }
        assert_eq!(class(0x61a06500, 1280), None);
        assert_eq!(class(0x61a16500, 1280), Some(0));
    }
    #[test]
    fn dx11_scope_is_local_and_bounded() {
        for s in [
            "",
            "focus",
            "focus -000000000000001 1 2",
            "edges all",
            "focus fd08d25a8c755b78 0 1",
            "focus fd08d25a8c755b78 1 9",
        ] {
            assert_eq!(parse(s), None);
        }
        let plan = parse("focus fd08d25a8c755b78 3 2").unwrap();
        assert!(!selected(plan, None, 3));
        assert!(!selected(plan, Some(1), 3));
        for i in 1..9 {
            assert_eq!(
                selected(plan, Some(0xfd08d25a8c755b78), i),
                i == 3 || i == 4
            );
        }
        assert!(!selected(
            parse("edges\n").unwrap(),
            Some(0xfd08d25a8c755b78),
            3
        ));
    }
    #[test]
    fn dx11_no_alias_or_missing_layout() {
        assert!(compatible(2, Some(2), 4, Some(4), Some(4)));
        for (k, s, l) in [
            (Some(3), Some(4), Some(4)),
            (None, Some(4), Some(4)),
            (Some(2), None, Some(4)),
            (Some(2), Some(5), Some(4)),
            (Some(2), Some(4), Some(8)),
        ] {
            assert!(!compatible(2, k, 4, s, l));
        }
    }
}
