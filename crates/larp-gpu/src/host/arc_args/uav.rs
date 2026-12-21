// SPDX-License-Identifier: GPL-3.0-or-later
//! Observe existing texture owners at the actual bind. Never walk a guest
//! table again, infer a view from a shader hash, or request a new host copy.
use super::{Arc, HostList, HostPipeline, OnceLock, strips, tiles};
use crate::resource::HostTexture;
use crate::arc_bench::rgb::pixels::field;
use std::cell::RefCell;

const MAX_BOUND: usize = 12;

pub(crate) fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var("LARP_ARC_TILE_UAV").as_deref() == Ok("1")
            || super::hdr::enabled()
            || super::light::enabled()
            || field::on()
    })
}

pub(crate) struct Bindings {
    pub(crate) direction_family: Option<&'static str>,
    pub(crate) direction_target: Option<Arc<HostTexture>>,
    pub(crate) direction_ambiguous: bool,
    motion: Option<usize>,
    pub(crate) motion_tex: Option<Arc<HostTexture>>,
    pub(super) reflection: bool,
    pub(super) writes: Vec<super::writers::Region>,
    buffers_only: bool,
    pub(super) inputs: super::inputs::Inputs,
    pub(crate) window: u64,
    list: u64,
    pub(super) owners: Vec<Arc<HostTexture>>,
    pub(super) overflow: bool,
    pub(super) mask: Option<super::light::Bound>,
}

thread_local! {
    static BIND: RefCell<Option<Bindings>> = const { RefCell::new(None) };
}

struct Scope(Option<Bindings>);
impl Drop for Scope {
    fn drop(&mut self) {
        BIND.replace(self.0.take());
    }
}

pub(crate) fn collect(
    list: &HostList,
    p: &HostPipeline,
    bind: impl FnOnce() -> bool,
) -> (bool, Option<Bindings>) {
    let active = super::window().or_else(|| {
        if p.compute { crate::arc_bench::rgb::pixels::surface::recording() } else { None }
    }).filter(|_| {
        if p.compute && field::on() { return true; }
        if super::hdr::miss(p) {
            return true;
        }
        if super::light::enabled() {
            return super::light::focused(p) || (p.compute && super::writers::enabled());
        }
        if super::hdr::enabled() {
            return p.compute;
        }
        matches!(p.rects, crate::pipeline::host::RectMode::GeometryShader)
            && p.stages
                .first()
                .is_some_and(|s| tiles::class(&s.shader.hash).is_some())
    });
    let Some(window) = active else {
        return (bind(), None);
    };
    let _scope = Scope(BIND.replace(Some(Bindings {
        direction_family: if p.compute && !list.compute {
            crate::arc_bench::rgb::pixels::direction::extra_family(p,window)
        } else {None},
        direction_target: None,
        direction_ambiguous: false,
        motion: None,
        motion_tex: None,
        reflection: super::hdr::miss(p),
        writes: Vec::new(),
        buffers_only: !super::light::focused(p),
        inputs: Default::default(),
        window,
        list: list.id(),
        owners: Vec::new(),
        overflow: false,
        mask: None,
    })));
    let ok = bind();
    let result = BIND.take();
    if ok && p.compute && field::on() {
        crate::arc_bench::rgb::pixels::direction::record(list,p,window,"compute_bind");
    }
    if ok && p.compute && let Some(owner) = result.as_ref().and_then(|b| b.motion) {
        field::compute(list, p, window, owner);
    }
    (ok, result)
}

pub(super) fn writer(list: &HostList, region: super::writers::Region) {
    BIND.with_borrow_mut(|active| {
        if let Some(b) = active
            && b.list == list.id()
            && b.writes.len() < 4
            && !b.writes.iter().any(|r| r.same(&region))
        {
            b.writes.push(region);
        }
    });
}

pub(super) fn input(list: &HostList, observe: impl FnOnce(&mut super::inputs::Inputs)) {
    BIND.with_borrow_mut(|active| {
        if let Some(b) = active
            && b.list == list.id()
        {
            observe(&mut b.inputs);
        }
    });
}

pub(crate) fn note_mask(list: &HostList, bound: super::light::Bound) {
    BIND.with_borrow_mut(|active| {
        if let Some(bindings) = active
            && bindings.list == list.id()
        {
            bindings.mask = Some(bound);
        }
    });
}

fn remember<T>(owners: &mut Vec<Arc<T>>, copy: &Arc<T>) -> bool {
    if owners.iter().any(|t| Arc::ptr_eq(t, copy)) {
        return true;
    }
    if owners.len() >= MAX_BOUND {
        return false;
    }
    owners.push(copy.clone());
    true
}

pub(crate) fn note(list: &HostList, copy: &Arc<HostTexture>) {
    BIND.with_borrow_mut(|active| {
        if let Some(bindings) = active
            && bindings.list == list.id()
            && bindings.direction_family.is_some()
        {
            if let Some(previous) = &bindings.direction_target {
                bindings.direction_ambiguous |= !Arc::ptr_eq(previous, copy);
            } else {
                bindings.direction_target = Some(copy.clone());
            }
        }
        if let Some(bindings) = active
            && bindings.list == list.id()
            && bindings.motion.is_none() && field::on()
        {
            bindings.motion = field::bound(copy);
            if bindings.motion.is_some() && crate::arc_bench::rgb::pixels::upper_enabled() {
                bindings.motion_tex = Some(copy.clone());
            }
        }
        if let Some(bindings) = active
            && bindings.list == list.id()
            && !bindings.reflection
            && !bindings.buffers_only
            && copy.rest().is_none()
        {
            bindings.overflow |= !remember(&mut bindings.owners, copy);
        }
    });
}

/// Check the staged word that was actually passed to this dispatch. A
/// descriptor reused since table construction is not evidence of its owner.
pub(crate) fn miss_binding(
    list: &HostList, handle: u64, word: u32, live: &crate::descriptor::stage::Live,
    layer: Option<u32>,
) {
    use crate::descriptor::{self, stage, View};
    BIND.with_borrow_mut(|active| {
        let Some(b) = active.as_mut().filter(|b| b.reflection && b.list == list.id()) else { return };
        let Some(r) = descriptor::staged_record(handle) else { return };
        let Some(t) = stage::find(&r, live) else { return };
        if word == 0 || t.index() != word ||
            !matches!(t.view(), View::Unordered(..) | View::Placed(true, ..)) {
            return;
        }
        let Some(side) = t.texture().map(|t| &t.side) else { return };
        let Some(copy) = side.copy.as_ref() else { return };
        if side.cast || side.twin.is_some() || copy.rest().is_some() { return; }
        // SAFETY: the checked staged record retains this host texture.
        let d = unsafe { copy.texture.GetDesc() };
        tracing::info!(window=b.window, list=list.id(), epoch=list.indirect_epoch(), ?layer,
            word, generation=r.generation, owner=strips::owner(copy), width=d.Width, height=d.Height,
            format=d.Format.0, "Arc miss declared u1+104");
        if d.Format == windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R11G11B10_FLOAT {
            b.overflow |= !remember(&mut b.owners, copy);
        }
    });
}

pub(super) struct Set {
    bound: usize,
    overflow: bool,
    probes: Vec<strips::Probe>,
}

impl Bindings {
    pub(super) fn prepare(self, list: &HostList) -> Set {
        let mut set = Set {
            bound: self.owners.len(),
            overflow: self.overflow,
            probes: Vec::new(),
        };
        if self.list == list.id() {
            for texture in self.owners {
                // Already bounded by MAX_BOUND and the shared strip budget.
                if let Some(probe) = strips::prepare_uav(list, texture) {
                    set.probes.push(probe);
                }
            }
        }
        set
    }
}

impl Set {
    pub(super) fn copy(&self, list: &HostList, after: bool) {
        for probe in &self.probes {
            probe.copy(list, after);
        }
    }

    pub(super) fn log(&self, window: u64, list: u64, slot: usize, instances: u32) {
        tracing::info!(
            window,
            list,
            slot,
            instances,
            bound = self.bound,
            sampled = self.probes.len(),
            overflow = self.overflow,
            "Arc tile views"
        );
        for probe in &self.probes {
            probe.log_uav(window, list, slot);
        }
    }
}

#[test]
fn arc_bindings_deduplicate_by_owner_and_bound_retention() {
    let mut held = Vec::new();
    let same = Arc::new(0);
    for _ in 0..MAX_BOUND {
        assert!(remember(&mut held, &same));
    }
    assert_eq!(held.len(), 1);
    for _ in 1..MAX_BOUND {
        assert!(remember(&mut held, &Arc::new(0)));
    }
    assert!(remember(&mut held, &same));
    assert!(!remember(&mut held, &Arc::new(1)));
    drop(held);
    assert_eq!(Arc::strong_count(&same), 1);
}
