// SPDX-License-Identifier: GPL-3.0-or-later
//! Opt-in FP16 observations in one recording window, in submission order.
//! Only bounded strips are copied. Never infer execution from a binding.
use super::{Arc, HostList, HostPipeline, OnceLock, strips, uav};

pub(crate) fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("LARP_ARC_HDR_PATH").as_deref() == Ok("1"))
}

/// Isolate the exact role found in the local shader cache. No new UAV,
/// descriptor mutation, skipped dispatch or clear. Keep HDR analysis separate.
pub(super) fn miss_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var("LARP_ARC_MISS_PROBE").as_deref() == Ok("1")
            && crate::pipeline::arc_trace::visibility() && !enabled() && !super::light::enabled()
    })
}

pub(crate) fn miss(p: &HostPipeline) -> bool {
    p.compute && miss_enabled() && p.stages.first().is_some_and(|s|
        s.shader.hash == crate::pipeline::arc_trace::REFLECTION_MISS)
}

pub(crate) struct Step {
    writes: Vec<super::writers::Pair>,
    inputs: Option<super::inputs::Read>,
    window: u64,
    kind: &'static str,
    pipeline: Arc<str>,
    probes: Vec<strips::Probe>,
    volumes: Vec<super::light::Pair>,
}

impl Step {
    pub(super) fn log(&self, list: u64, ordinal: usize) {
        for w in &self.writes {
            w.log(self.window, list, ordinal, &self.pipeline);
        }
        if let Some(i) = &self.inputs {
            i.log(self.window, list, ordinal);
        }
        for pair in &self.volumes {
            pair.log(self.window, list, ordinal, &self.pipeline);
        }
        for probe in &self.probes {
            probe.log_step(self.window, list, ordinal, self.kind, &self.pipeline);
        }
    }

    pub(crate) fn end(self, list: &HostList) {
        for w in &self.writes {
            w.end(list);
        }
        for pair in &self.volumes {
            pair.end(list);
        }
        for p in &self.probes {
            p.copy(list, true);
        }
        list.deferred()
            .arc_hdr
            .get_or_insert_with(Default::default)
            .push(self);
    }
}

/// Watch intervening graphics work on the same list. Only use the retained
/// subview of the clear. Never rely on the numerical ID as a resource handle.
pub(crate) fn bracket(list: &HostList, label: impl FnOnce() -> String) -> Option<Step> {
    if !super::writers::enabled() {
        return None;
    }
    let window = super::window()?;
    let region = {
        let batch = list.deferred();
        let ops = batch.arc_hdr.as_ref()?;
        let start = ops.iter().rposition(|s| {
            s.window == window
                && matches!(
                    &*s.pipeline,
                    "[compute a7eeed0646be1ab7]" | "[compute 7c90a988167650a1]"
                )
        })?;
        let clear = &ops[start];
        if &*clear.pipeline != "[compute a7eeed0646be1ab7]" {
            return None;
        }
        if ops.len() - start > 48 {
            static LIMIT: std::sync::Once = std::sync::Once::new();
            LIMIT.call_once(|| tracing::warn!("Arc writer bracket limit"));
            return None;
        }
        clear.writes.iter().find_map(|pair| pair.source())?
    };
    let pair = region.begin(list)?;
    Some(Step {
        inputs: None,
        window,
        kind: "watch",
        pipeline: format!("watch {}", label()).into(),
        probes: Vec::new(),
        volumes: Vec::new(),
        writes: vec![pair],
    })
}

pub(crate) fn begin(
    list: &HostList,
    pipeline: &HostPipeline,
    kind: &'static str,
    first: Option<usize>,
    bindings: Option<uav::Bindings>,
) -> Option<Step> {
    if let Some(b) = bindings.as_ref().filter(|b| b.reflection) {
        if !miss(pipeline) || b.owners.len() != 1 || b.overflow {
            tracing::info!(window=b.window, list=list.id(), views=b.owners.len(),
                "Arc miss target unverified");
            return None;
        }
        if !super::visibility::miss_strip_budget(b.window) { return None; }
        let p = strips::prepare_uav(list, b.owners[0].clone())?;
        p.copy(list, false);
        return Some(Step {
            writes: vec![], inputs: None, window: b.window, kind,
            pipeline: pipeline.name.clone(), probes: vec![p], volumes: vec![],
        });
    }
    if !enabled()
        || (!super::light::focused(pipeline)
            && !bindings.as_ref().is_some_and(|b| !b.writes.is_empty()))
    {
        return None;
    }
    let mut writes = Vec::new();
    let mut probes = Vec::new();
    let mut volumes = Vec::new();
    let mut inputs = None;
    let window = if pipeline.compute {
        let b = bindings?;
        for region in b.writes {
            if let Some(pair) = region.begin(list) {
                writes.push(pair);
            }
        }
        inputs = b.inputs.begin(list);
        if b.overflow {
            tracing::warn!(list = list.id(), "Arc HDR bound limit");
        }
        for tex in b.owners {
            if super::light::enabled() {
                if let Some(pair) = super::light::Pair::begin(list, &tex) {
                    volumes.push(pair);
                }
            } else if let Some(p) = strips::Probe::hdr(list, tex, true) {
                probes.push(p);
            }
        }
        b.window
    } else {
        let w = super::window()?;
        let target = first.filter(|&v| v != 0)?;
        let tex = crate::resource::host_copy_made(target as _)?;
        probes.push(strips::Probe::hdr(list, tex, false)?);
        w
    };
    if writes.is_empty() && probes.is_empty() && volumes.is_empty() && inputs.is_none() {
        return None;
    }
    for p in &probes {
        p.copy(list, false);
    }
    Some(Step {
        writes,
        inputs,
        window,
        kind,
        pipeline: pipeline.name.clone(),
        probes,
        volumes,
    })
}
