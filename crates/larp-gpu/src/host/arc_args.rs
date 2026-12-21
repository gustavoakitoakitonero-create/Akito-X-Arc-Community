//! Diagnostic copies of single, unsplit ExecuteIndirect arguments only.
//! The window is the next Present at recording time, not a display timestamp.
//! Copies add barriers. Do not use these windows for performance comparisons.
use super::{HostList, Pool};
use crate::barriers::{Wait, wait};
use crate::pipeline::host::HostPipeline;
use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicUsize, Ordering},
};
use windows::Win32::Graphics::Direct3D12::{D3D12_RANGE, ID3D12Resource};

const SLOT: usize = 16; // three draw/dispatch words and an optional count
const SLOTS: usize = 512;
const LIST_LIMIT: usize = 96;
pub(super) mod chain;
mod counters;
pub(crate) mod hdr;
mod inputs;
pub(crate) mod light;
pub(crate) mod mesh_input;
mod strips;
mod tiles;
pub(crate) mod uav;
pub(crate) mod visibility;
pub(crate) mod writers;
static WINDOWS: OnceLock<Vec<u64>> = OnceLock::new();

pub(crate) fn point_windows() -> &'static [u64] {
    let _ = window();
    WINDOWS.get().map(Vec::as_slice).unwrap_or_default()
}

pub(crate) fn point_owner(tex: &Arc<crate::resource::HostTexture>) -> usize {
    strips::owner(tex)
}

pub(crate) fn window() -> Option<u64> {
    let windows = WINDOWS.get_or_init(|| {
        let Ok(raw) = std::env::var("LARP_ARC_ARG_WINDOWS") else {
            return vec![];
        };
        if super::initialized_arc_b580() == Some(true)
            && let Some(windows) = super::arc_grid::parse(&raw)
        {
            tracing::info!(
                ?windows,
                "Arc indirect argument copies active (record clock, perturbs timing)"
            );
            return windows;
        }
        tracing::warn!("Arc argument copies require B580 and 1..12 positive frame numbers");
        vec![]
    });
    if windows.is_empty() {
        return None;
    }
    let next = crate::queue::presented().saturating_add(1);
    windows.binary_search(&next).ok().map(|_| next)
}

struct Sample {
    mesh: Option<Arc<mesh_input::Probe>>,
    visibility: Option<String>,
    mask: Option<light::Probe>,
    window: u64,
    pipeline: Arc<str>,
    stage: String,
    kind: u32,
    counted: bool,
    rect: crate::pipeline::host::RectMode,
    tiles: Option<tiles::Probe>,
    first_color_bound: bool,
    uavs: Option<Arc<uav::Set>>,
    counters: Option<counters::Counters>,
    strips: Option<strips::Probe>,
}

pub(crate) struct Finish {
    uavs: Option<Arc<uav::Set>>,
    counters: Option<counters::Counters>,
    strips: Option<strips::Probe>,
}

impl Finish {
    pub(crate) fn end(self, list: &HostList) {
        if let Some(q) = self.counters {
            q.end(list);
        }
        if let Some(uavs) = self.uavs {
            uavs.copy(list, true);
        }
        if let Some(probe) = self.strips {
            probe.copy(list, true);
        }
    }
}

pub(super) struct Batch {
    slot_bytes: usize,
    dest: ID3D12Resource,
    samples: Vec<Sample>,
}

fn fits(offset: u64, bytes: u64, width: u64) -> bool {
    offset.is_multiple_of(4) && offset.checked_add(bytes).is_some_and(|end| end <= width)
}

pub(crate) fn valid((buf, at): (&ID3D12Resource, u64), size: u64) -> bool {
    // SAFETY: live buffer used by the immediately following ExecuteIndirect.
    fits(at, size, unsafe { buf.GetDesc() }.Width)
}

pub(crate) fn record(
    list: &HostList,
    window: u64,
    p: &HostPipeline,
    (kind, stride, max): (u32, u32, u32),
    args: (&ID3D12Resource, u64),
    count: Option<(&ID3D12Resource, u64)>,
    first_target: Option<usize>,
    mut bound: Option<uav::Bindings>,
    mesh: Option<Box<mesh_input::Probe>>,
    context: impl FnOnce() -> String,
    table: impl FnOnce(u8) -> Option<u64>,
) -> Option<Finish> {
    let vis = crate::pipeline::arc_trace::visibility();
    if vis && !visibility::selected(p) || !vis && !light::focused(p) {
        return None;
    }
    if max != 1
        || (kind > 2 && !(vis && kind == 10 && stride == 12 && !p.compute && !list.compute))
        || stride < 12
        || !valid(args, 12)
        || count.is_some_and(|c| !valid(c, 4))
    {
        static SKIP: std::sync::Once = std::sync::Once::new();
        SKIP.call_once(|| {
            tracing::warn!(
                window,
                kind,
                stride,
                max,
                "Arc args excluded unsupported record"
            )
        });
        return None;
    }
    let probe = (kind == 0 && stride >= 16 && valid(args, 16))
        .then(|| tiles::prepare(p, table))
        .flatten();
    let mask = bound
        .as_mut()
        .filter(|b| b.window == window && kind == 0)
        .and_then(|b| b.mask.take())
        .and_then(|b| b.prepare(list));
    let uavs = bound
        .filter(|b| b.window == window && probe.is_some())
        .map(|b| Arc::new(b.prepare(list)));
    let strips = if (kind == 0
        && matches!(p.rects, crate::pipeline::host::RectMode::GeometryShader))
        || (kind == 10 && first_target.is_some() && visibility::strip_budget(window))
    {
        first_target.and_then(|t| strips::prepare(list, t))
    } else {
        None
    };
    let context = vis.then(context);
    let (dest, offset, copies, stats, mesh) = {
        let mut deferred = list.deferred();
        if deferred.arc_args.is_none() {
            if vis && !visibility::list_budget(window, p) {
                return None;
            }
            static LISTS: AtomicUsize = AtomicUsize::new(0);
            let n = LISTS.fetch_add(1, Ordering::Relaxed);
            if n >= LIST_LIMIT {
                if n == LIST_LIMIT {
                    tracing::warn!("Arc args list limit reached, partial capture");
                }
                return None;
            }
            let slot_bytes = SLOT + if vis && mesh_input::enabled() && mesh_input::budget() {
                mesh_input::EXTRA
            } else { 0 };
            let Some(dest) = super::host()
                .and_then(|h| h.read_back_buffer(Pool::Diagnostics, (slot_bytes * SLOTS) as u64))
            else {
                tracing::warn!(window, "Arc args readback allocation failed");
                return None;
            };
            deferred.arc_args = Some(Box::new(Batch {
                slot_bytes,
                dest,
                samples: vec![],
            }));
        }
        let batch = deferred.arc_args.as_mut()?;
        let i = batch.samples.len();
        if i == SLOTS {
            static FULL: std::sync::Once = std::sync::Once::new();
            FULL.call_once(|| {
                tracing::warn!(window, "Arc args slot limit reached, partial capture")
            });
            return None;
        }
        let copies = probe.clone();
        let stats = probe.as_ref().and_then(|_| {
            static ENABLED: OnceLock<bool> = OnceLock::new();
            if !*ENABLED.get_or_init(|| std::env::var("LARP_ARC_RECT_STATS").as_deref() == Ok("1"))
            {
                return None;
            }
            let q = counters::Counters::new();
            if q.is_none() {
                tracing::warn!(window, "Arc rect query allocation failed");
            }
            q
        });
        let mesh: Option<Arc<mesh_input::Probe>> = mesh.and_then(|mut probe| {
            (vis && kind == 10 && probe.accept(window, list.id(), batch.slot_bytes))
                .then(|| Arc::from(probe))
        });
        if vis && kind == 10 && let Some(ms) = p.stages.first() {
            chain::observe(list, &ms.shader.hash);
        }
        batch.samples.push(Sample {
            mesh: mesh.clone(),
            visibility: context,
            mask: mask.clone(),
            uavs: uavs.clone(),
            tiles: probe,
            first_color_bound: first_target.is_some_and(|t| t != 0),
            counters: stats.clone(),
            strips: strips.clone(),
            window,
            pipeline: p.name.clone(),
            stage: p
                .stages
                .first()
                .map_or_else(|| "unknown".into(), |s| s.shader.hash.to_string()),
            kind,
            counted: count.is_some(),
            rect: p.rects,
        });
        (batch.dest.clone(), (i * batch.slot_bytes) as u64, copies, stats, mesh)
    };
    wait(list, Wait::CopyBefore);
    if let Some(copies) = copies {
        copies.record(list, args);
    }
    // SAFETY: the same live COMMON/GENERIC_READ buffers as ExecuteIndirect.
    // Each checked window fits one private slot in the list's COPY_DEST.
    unsafe {
        list.list
            .CopyBufferRegion(&dest, offset, args.0, args.1, 12);
        if let Some((src, at)) = count {
            list.list.CopyBufferRegion(&dest, offset + 12, src, at, 4);
        }
    }
    if let Some(mesh) = mesh {
        mesh.copy(list, &dest, offset + SLOT as u64);
    }
    wait(list, Wait::CopyAfter);
    if let Some(mask) = mask {
        mask.copy(list);
    }
    if let Some(probe) = &strips {
        probe.copy(list, false);
    }
    if let Some(set) = &uavs {
        set.copy(list, false);
    }
    if let Some(q) = &stats {
        q.begin(list);
    }
    (stats.is_some() || strips.is_some() || uavs.is_some()).then_some(Finish {
        uavs,
        counters: stats,
        strips,
    })
}

pub(super) fn landed(list: &HostList) {
    if WINDOWS.get().is_none_or(Vec::is_empty) {
        return;
    }
    let deferred = list.deferred();
    if let Some(steps) = &deferred.arc_hdr {
        for (ordinal, step) in steps.iter().enumerate() {
            step.log(list.id(), ordinal);
        }
    }
    let Some(batch) = deferred.arc_args.as_ref() else {
        return;
    };
    let read = D3D12_RANGE {
        Begin: 0,
        End: batch.samples.len() * batch.slot_bytes,
    };
    let mut data = std::ptr::null_mut();
    // SAFETY: called only after the submission fence. This recording retains
    // the resource. Read only the words copied, excluding unused count slots.
    unsafe {
        if batch.dest.Map(0, Some(&read), Some(&mut data)).is_err() {
            tracing::warn!("Arc args map failed");
            return;
        }
        if !data.is_null() {
            let mut coverage = tiles::Coverage::default();
            for (i, s) in batch.samples.iter().enumerate() {
                let words = data.cast::<u8>().add(i * batch.slot_bytes).cast::<u32>();
                if let Some(mesh) = &s.mesh {
                    mesh.landed(list.id(), i, &s.stage, |j| {
                        assert!(j < (batch.slot_bytes - SLOT) / 4);
                        words.add(SLOT / 4 + j).read_unaligned()
                    });
                }
                let count = s.counted.then(|| words.add(3).read_unaligned());
                let enabled = count != Some(0);
                let raw = [
                    words.read_unaligned(),
                    words.add(1).read_unaligned(),
                    words.add(2).read_unaligned(),
                ];
                let [a, b, c] = if enabled { raw } else { [0; 3] };
                if let Some(context) = &s.visibility {
                    tracing::info!(window=s.window, list=list.id(), slot=i, kind=s.kind,
                        count=?count, raw=?raw, enabled, sampled=s.strips.is_some(), context=%context,
                        "Arc visibility arguments after fence");
                    if let Some(probe) = &s.strips {
                        probe.log_step(s.window, list.id(), i, "indirect_mesh", &s.pipeline);
                    }
                }
                if let Some(mask) = &s.mask {
                    mask.log(s.window, list.id(), i, a, b);
                }
                if a != 0
                    && b != 0
                    && s.kind != 10
                    && let Some(probe) = &s.strips
                {
                    probe.log(s.window, list.id(), i, a, b, &s.stage);
                }
                if a == 3
                    && b != 0
                    && let Some(probe) = &s.tiles
                {
                    tracing::info!(
                        window = s.window,
                        list = list.id(),
                        slot = i,
                        bound = s.first_color_bound,
                        sampled = s.strips.is_some(),
                        "Arc tile color binding"
                    );
                    if let Some(q) = &s.counters {
                        q.log(s.window, list.id(), i);
                    }
                    if let Some(set) = &s.uavs {
                        set.log(s.window, list.id(), i, b);
                    }
                    probe.landed(s.window, list.id(), i, &s.stage, b, &mut coverage);
                }
                tracing::info!(
                    "Arc args landed window={} list={} slot={i} kind={} rect={:?} stage={} counted={} enabled={enabled} words={a},{b},{c} pipeline={}",
                    s.window,
                    list.id(),
                    s.kind,
                    s.rect,
                    s.stage,
                    s.counted,
                    s.pipeline
                );
            }
            coverage.report(list.id());
        } else {
            tracing::warn!("Arc args map returned no data");
        }
        batch.dest.Unmap(0, Some(&D3D12_RANGE::default()));
    }
}

#[test]
fn arc_arg_bounds_reject_partial_or_wrapped_reads() {
    assert!(fits(4, 12, 16));
    assert!(!fits(1, 12, 16));
    assert!(!fits(0, 12, 11));
    assert!(!fits(u64::MAX - 3, 4, u64::MAX));
}
