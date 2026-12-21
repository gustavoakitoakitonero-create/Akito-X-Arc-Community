// SPDX-License-Identifier: GPL-3.0-or-later
//! DX10. Keep CPU observations off the motion binding stream. In particular
//! they must never break adjacency or take a mesh boundary sample's place.
use super::*;
use crate::pipeline::host::HostPipeline;
use std::sync::Arc;

const LIMIT: usize = 128;

pub(crate) struct Event {
    window: u64,
    seq: usize,
    family: &'static str,
    kind: &'static str,
    program: Arc<str>,
    writes: u64,
    epoch: u64,
    desc: u64,
    count: u32,
}

fn family(name: &str) -> Option<&'static str> {
    let bare = name.rsplit(':').next()?;
    if bare.starts_with("CS_NearPlaneTileClassification") {
        Some("near")
    } else if bare.starts_with("CS_FillTile") {
        Some("fill")
    } else if bare.contains("SpatialFilter") {
        Some("spatial")
    } else if bare.starts_with("CS_ResolveToGBufferTiled") {
        Some("resolve")
    } else if bare.contains("HeatHaze") {
        Some("haze")
    } else if bare.contains("MotionBlur") {
        Some("blur")
    } else if bare.contains("DepthPyramid") || bare.contains("HiZ") {
        Some("depth")
    } else if bare.contains("CullMeshlet") || bare.contains("BatchCull") {
        Some("meshlet")
    } else if bare.contains("Occlusion") {
        Some("occlusion")
    } else if bare.contains("Frustum") {
        Some("frustum")
    } else if bare.contains("Imposter") || bare.contains("Impostor") {
        Some("lod")
    } else {
        None
    }
}

pub(super) fn enabled() -> bool {
    bridge::v3()
        && (bridge::args_enabled() ^ resolve_probe())
        && !host::on_vkd3d()
        && host::initialized_arc_b580() == Some(true)
}

pub(crate) fn record(list: &HostList, p: &HostPipeline, window: u64, kind: &'static str) {
    if !enabled() || !surface::includes(window) {
        return;
    }
    // The hint is not used to select pipelines, bind resources or infer ownership.
    // Skip unclassified draws, but include every compute hash for offline matching.
    let role = if p.compute {
        p.stages
            .first()
            .and_then(|s| {
                s.shader
                    .arc_point_name()
                    .and_then(family)
                    .or(s.shader.arc_role)
            })
            .unwrap_or("compute")
    } else {
        let Some(value) = p.stages.iter().find_map(|s| {
            if s.shader.arc_role == Some("postfx") {
                s.shader.arc_point_name().and_then(family)
            } else {
                None
            }
        }) else {
            return;
        };
        value
    };
    let event = Event {
        window,
        seq: SEQ.fetch_add(1, Relaxed),
        family: role,
        kind,
        program: p.name.clone(),
        writes: list.texture_writes(),
        epoch: list.indirect_epoch(),
        desc: crate::descriptor::stage::seq(),
        count: 1,
    };
    list.observe_direction(event);
}

impl Event {
    pub(crate) fn append(self, output: &mut Vec<Self>) {
        if output.len() > LIMIT {
            return;
        }
        if let Some(prev) = output.last_mut()
            && prev.window == self.window
            && prev.kind == self.kind
            && prev.program == self.program
            && prev.family == self.family
            && prev.desc == self.desc
            && prev.epoch == self.epoch
            && prev.writes == self.writes
        {
            prev.count = prev.count.saturating_add(1);
        } else {
            output.push(self);
        }
    }

    pub(crate) fn submitted(events: &[Self], list: &HostList, order: u64) {
        for e in events.iter().take(LIMIT) {
            tracing::info!(window=e.window,list=list.id(),cq=list.compute,order,seq=e.seq,
                family=e.family,kind=e.kind,count=e.count,epoch=e.epoch,desc_seq=e.desc,
                writes=e.writes,program=%e.program,"Arc direction pass");
        }
        if let Some(e) = events.get(LIMIT) {
            tracing::warn!(
                window = e.window,
                list = list.id(),
                order,
                "Arc direction coverage limit"
            );
        }
    }
}

#[test]
fn dx10_roles_are_hints_only() {
    for (name, expected) in [
        (
            "CS_NearPlaneTileClassificationSingleRender_BoundsCheck",
            "near",
        ),
        ("CS_FillTile", "fill"),
        ("lighting:CS_SpatialFilter_Std", "spatial"),
        ("CS_ResolveToGBufferTiled_7", "resolve"),
        ("CS_IndirectApplyDiffusionInScattering_HeatHaze", "haze"),
        ("PS_MotionBlurProcessNeighborhood", "blur"),
        ("CS_DepthPyramid3", "depth"),
        ("CS_BatchCullMeshlets_Prev", "meshlet"),
    ] {
        assert_eq!(family(name), Some(expected));
    }
    assert_eq!(family("VS_Unrelated"), None);
}

#[test]
fn dx10_events_are_list_local_and_bounded() {
    let event = |window, epoch| Event {
        window,
        seq: 0,
        family: "fill",
        kind: "compute",
        program: "test".into(),
        writes: 0,
        epoch,
        desc: 0,
        count: 1,
    };
    let mut v = vec![];
    event(2, 3).append(&mut v);
    event(2, 3).append(&mut v);
    event(3, 3).append(&mut v);
    event(3, 4).append(&mut v);
    assert_eq!(v.len(), 3);
    assert_eq!(v[0].count, 2);
    for epoch in 0..300 {
        event(3, epoch).append(&mut v);
    }
    assert_eq!(v.len(), LIMIT + 1);
}

// Optional second-level experiment. An empty marker before the first burst
// chooses just one family. Never change the selector during an execution.
fn select(mut exists: impl FnMut(&str) -> bool) -> Option<&'static str> {
    let mut candidates = ["near", "fill", "spatial", "blur", "haze"]
        .into_iter()
        .filter(|f| exists(f));
    let one = candidates.next()?;
    candidates.next().is_none().then_some(one)
}

pub(crate) fn extra_family(p: &HostPipeline, window: u64) -> Option<&'static str> {
    if !resolve_probe() || !surface::includes(window) || bridge::args_enabled() {
        return None;
    }
    static EXTRA: OnceLock<Option<&'static str>> = OnceLock::new();
    let selected = (*EXTRA.get_or_init(|| {
        let dir = crate::capture::folder()?;
        let family = select(|name| {
            std::fs::symlink_metadata(dir.join(format!("arc-dx10-{name}.request")))
                .is_ok_and(|m| m.is_file() && m.len() == 0)
        });
        tracing::info!(?family, "Arc direction optional bracket");
        family
    }))?;
    p.stages
        .iter()
        .any(|s| {
            (p.compute || s.shader.stage == "pixel")
                && s.shader.arc_point_name().and_then(family) == Some(selected)
        })
        .then_some(selected)
}

fn counter(window: u64) -> Option<&'static AtomicUsize> {
    const N: usize = 3 * surface::MAX;
    static COUNT: [AtomicUsize; N] = [const { AtomicUsize::new(0) }; N];
    let slot = surface::slot(window, 1)?;
    let c = COUNT.get(3 * slot + surface::phase(slot, window)?)?;
    (c.load(Relaxed) == 0).then_some(c)
}

fn begin(
    list: &HostList,
    p: &HostPipeline,
    window: u64,
    tag: &str,
    source: Plane,
) -> Option<Sample> {
    if source.owner == 0 || source.layout.whole {
        return None;
    }
    counter(window)?
        .compare_exchange(0, 1, Relaxed, Relaxed)
        .ok()?;
    let seq = SEQ.fetch_add(1, Relaxed);
    let label = format!(
        "direction {tag} {} desc_seq={} writes={}",
        p.name,
        crate::descriptor::stage::seq(),
        list.texture_writes()
    );
    source.copy(list, false);
    Some(Sample {
        packed: None,
        mesh_counted: None,
        alpha: None,
        source,
        window,
        pair: 0,
        label,
        seq,
    })
}

// No fallback into the emergency bank, no inferred ownership, no arbitrary views.
pub(super) fn compute(
    list: &HostList,
    p: &HostPipeline,
    b: &crate::host::arc_args::uav::Bindings,
) -> Option<Sample> {
    let family = b.direction_family?;
    if list.compute || !p.compute || b.direction_ambiguous {
        return None;
    }
    counter(b.window)?;
    let tex = b.direction_target.as_ref()?;
    if tex.rest().is_some() || field::bound(tex).is_some() {
        return None;
    }
    let initial = list.layout_of_now(tex, 0)?;
    if initial != barriers::LAYOUT_UNORDERED_ACCESS || list.last_use(tex)? != 8 {
        return None;
    }
    // SAFETY: the UAV was observed at bind on this list and is still held by b.
    let d = unsafe { tex.texture.GetDesc() };
    if !d.Flags.contains(D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS)
        || !matches!(d.Format.0, 10 | 24 | 26 | 28)
    {
        return None;
    }
    let gpu = host::host()?;
    let layout = layout(&gpu.device, &d, false, false)?;
    let reserve = Reservation::take(layout.bytes)?;
    let dest = gpu.read_back_buffer(Pool::Diagnostics, layout.bytes as u64)?;
    let plane = Plane {
        src: tex.texture.clone(),
        dest,
        layout,
        initial,
        format: d.Format.0,
        owner: host::arc_args::point_owner(tex),
        _reserve: reserve,
    };
    begin(list, p, b.window, family, plane)
}

pub(super) fn pixel(
    list: &HostList,
    p: &HostPipeline,
    window: u64,
    targets: &[usize],
) -> Option<Sample> {
    let family = extra_family(p, window)?;
    let &[one] = targets else {
        return None;
    };
    counter(window)?;
    if one == 0 {
        return None;
    }
    let tex = crate::resource::host_copy_made(one as This)?;
    // SAFETY: only the exact live, single target and supported color formats.
    let fmt = unsafe { tex.texture.GetDesc() }.Format.0;
    if !matches!(fmt, 10 | 24 | 26 | 28) {
        return None;
    }
    let plane = Plane::new(
        list,
        one as This,
        Some(&tex.texture),
        Some(fmt),
        false,
        true,
        false,
    )?;
    begin(list, p, window, family, plane)
}

#[test]
fn dx10_select_exactly_one_optional_family() {
    assert_eq!(select(|_| false), None);
    assert_eq!(select(|f| f == "near"), Some("near"));
    assert_eq!(select(|f| matches!(f, "fill" | "near")), None);
    assert_eq!(select(|_| true), None);
}
