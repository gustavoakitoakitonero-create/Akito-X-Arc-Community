// SPDX-License-Identifier: GPL-3.0-or-later
//! Bounded diagnostic only. The input and output are copied after a successful
//! XeSS dispatch and before subsequent writes. The recording clock is not a
//! guarantee of display order. An optional third probe observes the same
//! input before XeSS. Neither allocations nor copies in normal play.
use super::{COLUMNS, HostList, Layout, Probe};
use crate::{barriers, host, object::This};
use std::sync::{
    Mutex, OnceLock,
    atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed},
};
use windows::{Win32::Graphics::Direct3D12::*, core::Interface};
pub(crate) mod pixels;

static POOL: Mutex<Vec<ID3D12Resource>> = Mutex::new(Vec::new());
static LIVE: AtomicUsize = AtomicUsize::new(0);
const LIMIT: usize = 24;
pub(crate) fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        super::row_light() && std::env::var("LARP_ARC_RGB_STAGES").as_deref() == Ok("1")
    })
}
#[derive(Default)]
pub(crate) struct Observations {
    pub(crate) motion_draws: usize,
    pub(crate) boundary: Option<Box<pixels::boundary::Span>>,
    pub(crate) field: Vec<pixels::field::Binding>,
    pub(crate) direction: Vec<pixels::direction::Event>,
    pub(crate) points: Vec<pixels::Sample>,
    pub(crate) samples: Vec<Pending>,
    pub(crate) checks: Vec<Check>,
}

#[derive(Clone)]
pub(crate) struct Check {
    texture: std::sync::Arc<crate::resource::HostTexture>,
    pub(crate) count: usize,
    stage: &'static str,
    pair: u64,
    clock: u64,
    recorded: u32,
}

impl Check {
    pub(crate) fn stripe(&self) -> bool {
        self.stage == "before" && stripe_window(self.clock)
    }

    pub(crate) fn submitted(&self, list: &HostList) {
        let submitted = list.layout_at_prefix(&self.texture, 0, self.count);
        tracing::info!(stage = self.stage, pair = self.pair, clock = self.clock,
            list = list.id(), prefix = self.count, recorded = self.recorded,
            submitted = ?submitted, "Arc RGB order");
    }
}

pub(crate) struct Pending {
    probe: Probe,
    _source: ID3D12Resource,
    clock: u64,
    pair: u64,
    stage: &'static str,
}
impl Pending {
    pub(crate) fn landed(&self) {
        if self.probe.read(self.stage, self.clock, self.pair).is_none() {
            tracing::warn!(pair = self.pair, stage = self.stage, "Arc RGB unreadable");
        }
    }
}
impl Drop for Pending {
    fn drop(&mut self) {
        // Only the reset of the owning list recycles a buffer.
        let mut pool = POOL.lock().unwrap_or_else(|e| e.into_inner());
        if pool.len() < LIMIT {
            pool.push(self.probe.buffer.clone());
        }
        LIVE.fetch_sub(1, Relaxed);
    }
}
pub(crate) struct Ticket {
    clock: u64,
    pair: u64,
}

// Reserve a small independent quota for late visual QA. Capture numbering
// is a hint only: compare the actual before/after observations by pair id.
fn late_target(clock: u64, targets: &[u64]) -> bool {
    targets.iter().any(|n| n.abs_diff(clock) <= 1)
}

// The same bounded windows as input probes. Keep legacy RGB tags for
// the original upper band only. The title clock is not a present ID.
pub(crate) fn stripe_window(clock: u64) -> bool {
    crate::host::arc_args::mesh_input::stripe_9332()
        && enabled()
        && (late_target(clock, crate::host::arc_args::point_windows())
            || pixels::surface::includes(clock))
}

pub(super) fn stripe_row(size: [u32; 2]) -> Option<u32> {
    match size {
        [1280, 720] => Some(319),
        [1120, 624] => Some(277),
        [1920, 1080] => Some(479),
        _ => None,
    }
}

fn ticket(
    list: &HostList,
    input: &ID3D12Resource,
    output: &ID3D12Resource,
) -> Option<Ticket> {
    let clock = crate::queue::presented().saturating_add(1);
    let start = super::super::scene_at()?;
    if clock < start || list.compute || input.as_raw() == output.as_raw() {
        return None;
    }
    // v3 measures only requested bursts. Do not spend thousands of
    // readbacks while the user loads the save and places the camera.
    if pixels::burst_only() && !pixels::surface::includes(clock) {return None;}
    if clock - start >= 6000 {
        static TARGETS: OnceLock<Vec<u64>> = OnceLock::new();
        static LATE: AtomicU64 = AtomicU64::new(0);
        let targets = TARGETS.get_or_init(|| {
            std::env::var("LARP_ARC_RGB_TARGETS").unwrap_or_default().split(',')
                .filter_map(|s| s.trim().parse().ok()).take(16).collect()
        });
        if !late_target(clock, targets) && !pixels::surface::includes(clock) {
            return None;
        }
        let n = LATE.fetch_add(1, Relaxed);
        return (n < 96).then_some(Ticket { clock, pair: 6001 + n });
    }
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let pair = NEXT.fetch_add(1, Relaxed);
    (pair <= 6000).then_some(Ticket { clock, pair })
}

// Call before acquiring the XeSS state lock. A failed dispatch can thus
// have a before reading only. The reader requires two unique observations.
pub(crate) fn before(
    list: &HostList,
    d: &crate::xess::Dispatch,
    input: &ID3D12Resource,
    output: &ID3D12Resource,
    depth: &ID3D12Resource,
    motion: &ID3D12Resource,
) -> Option<Ticket> {
    static PRE: OnceLock<bool> = OnceLock::new();
    if !enabled() || !*PRE.get_or_init(|| std::env::var("LARP_ARC_RGB_BEFORE").as_deref() == Ok("1")) {
        return None;
    }
    if pixels::burst_only() && !list.compute && d.upscale == [1920,1080]
        && matches!(d.render,[1120,624]|[1280,720]) {
        // Track the live owner even in the frame immediately before a burst.
        pixels::field::remember(d,motion,depth);
    }
    let t = ticket(list, input, output)?;
    if stripe_window(t.clock) {
        let room = crate::pipeline::avail_memory_headroom();
        let bytes = host::optional_copy_budget(room);
        tracing::info!(clock=t.clock, pair=t.pair, list=list.id(), ?room, bytes,
            "Arc stripe budget before points");
    }
    pixels::input(list,d,&t,input,depth,motion);
    copy(list, d.color, input, d.render, "before", t.clock, t.pair);
    Some(t)
}

pub(crate) fn capture_pair(
    list: &HostList,
    d: &crate::xess::Dispatch,
    input: &ID3D12Resource,
    output: &ID3D12Resource,
    prior: Option<Ticket>,
) {
    let Some(Ticket { clock, pair }) = prior.or_else(|| ticket(list, input, output)) else {
        return;
    };
    let a = copy(list, d.color, input, d.render, "input", clock, pair);
    let b = copy(list, d.output, output, d.upscale, "output", clock, pair);
    if pair <= 3 || ((a.is_none() || b.is_none()) && pair.is_multiple_of(250)) {
        tracing::info!(pair,clock,list=list.id(),input=?a,output=?b,"Arc RGB bindings");
    }
}

fn copy(
    list: &HostList,
    id: This,
    src: &ID3D12Resource,
    active: [u32; 2],
    stage: &'static str,
    clock: u64,
    pair: u64,
) -> Option<i32> {
    let texture = crate::resource::host_copy_made(id)?;
    if texture.texture.as_raw() != src.as_raw() || texture.rest().is_some() {
        return None;
    }
    let layout = list.layout_of_now(&texture, 0)?;
    let last = list.last_use(&texture)?;
    list.observe_rgb_layout(Check {
        texture: texture.clone(),
        count: 0,
        stage,
        pair,
        clock,
        recorded: layout,
    });
    // SAFETY: still bound, retained by the list.
    let d = unsafe { src.GetDesc() };
    if pair == 1 {
        tracing::info!(
            stage,
            layout,
            last,
            format = d.Format.0,
            mips = d.MipLevels,
            layers = d.DepthOrArraySize,
            "Arc RGB source"
        );
    }
    let expected = if matches!(stage, "input" | "before") {
        last == host::TEXTURE_READ && barriers::holds(layout, barriers::ACCESS_SHADER_RESOURCE)
    } else {
        last == 8 && layout == barriers::LAYOUT_UNORDERED_ACCESS
    };
    if !expected
        || d.MipLevels != 1
        || d.DepthOrArraySize != 1
        || !matches!(d.Format.0, 9 | 10 | 27..=29 | 87 | 90 | 91)
    {
        return None;
    }
    let host = host::host()?;
    LIVE.fetch_update(Relaxed, Relaxed, |n| (n < LIMIT).then_some(n + 1))
        .ok()?;
    let mut spare = POOL
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .pop()
        .into_iter()
        .collect();
    let bracket = (!barriers::holds(layout, barriers::ACCESS_COPY_SOURCE))
        .then(|| barriers::around(src, [0; 6], layout, barriers::ACCESS_COPY_SOURCE));
    if let Some([before, _]) = &bracket {
        barriers::record_textures(&list.list, std::slice::from_ref(before));
    }
    let p = Probe::issue(host, list, src, &mut spare, Some((active, clock)));
    if let Some([_, after]) = &bracket {
        barriers::record_textures(&list.list, std::slice::from_ref(after));
    }
    let Some(probe) = p else {
        LIVE.fetch_sub(1, Relaxed);
        return None;
    };
    list.observe_rgb(Pending {
        probe,
        _source: src.clone(),
        clock,
        pair,
        stage,
    });
    Some(d.Format.0)
}

// FP16 linear samples and SDR code values are different domains. Summaries
// use 4096 per unit (saturating at 16), intended for intra-stage changes only.
fn channels(format: i32, p: &[u8]) -> Option<[u16; 3]> {
    match format {
        9 | 10 => {
            let rgb = [0, 2, 4]
                .map(|i| crate::primitive::half_to_f32(u16::from_le_bytes([p[i], p[i + 1]])));
            rgb.iter()
                .all(|x| x.is_finite())
                .then(|| rgb.map(|x| (x * 4096.) as u16))
        }
        27..=29 | 87 | 90 | 91 => {
            let idx = if format >= 87 { [2, 1, 0] } else { [0, 1, 2] };
            Some(idx.map(|i| (u32::from(p[i]) * 4096 / 255) as u16))
        }
        _ => None,
    }
}
// Two columns of 16 input texels, or 24 output pixels. Use the same y
// for both. Report quantized means only, in the domain of each texture.
pub(super) fn stripe_means(layout: Layout, row: &[u8]) -> Option<[[u16; 3]; 2]> {
    let (centers, half) = match (layout.width, layout.height) {
        (1280, 720) => ([1070usize, 1254], 8),
        (1120, 624) => ([936usize, 1097], 7),
        (1920, 1080) => ([1605usize, 1881], 12),
        _ => return None,
    };
    let step = layout.pixel_bytes()?;
    if row.len() != step * layout.width as usize {
        return None;
    }
    let mut result = [[0; 3]; 2];
    for (v, x) in result.iter_mut().zip(centers) {
        let mut sum = [0u32; 3];
        for p in row[(x - half) * step..(x + half) * step].chunks_exact(step) {
            let c = channels(layout.format, p)?;
            for (a, b) in sum.iter_mut().zip(c) {
                *a += u32::from(b);
            }
        }
        *v = sum.map(|n| (n / (2 * half) as u32) as u16);
    }
    Some(result)
}

pub(super) fn record_stripe(stage: &str, clock: u64, pair: u64, layout: Layout, y: u32, row: &[u8]) {
    let means = stripe_means(layout, row);
    tracing::info!(stage,clock,pair,width=layout.width,height=layout.height,y,
        format=layout.format,?means,"Arc stripe RGB");
}

#[test]
fn arc_stripe_rejects_ambiguous_rgb() {
    let layout = Layout { width: 1280, height: 720, format: 10 };
    let mut row = vec![0u8; 1280 * 8];
    assert_eq!(stripe_row([1280, 720]), Some(319));
    assert_eq!(stripe_row([1920, 1080]), Some(479));
    assert_eq!(stripe_row([1280, 719]), None);
    assert_eq!(stripe_means(layout, &row[1..]), None);
    assert_eq!(stripe_means(layout, &row), Some([[0; 3]; 2]));
    row[1254 * 8 + 1] = 0x7e;
    assert_eq!(stripe_means(layout, &row), None);
}

pub(super) fn record<const N: usize>(stage: &str, clock: u64, pair: u64, layout: Layout, rows: [&[u8]; N]) {
    use std::fmt::Write;
    let Some(step) = layout.pixel_bytes() else {
        return;
    };
    let w = layout.width as usize;
    let mut packed = String::with_capacity(N * COLUMNS * 12);
    let mut bad = 0u32;
    let mut black = 0u32;
    let mut green = 0u32;
    let mut short = 0u32;
    for row in rows {
        let mut run = 0;
        let mut edged = false;
        let mut prev = false;
        for col in 0..COLUMNS {
            let lo = col * w / COLUMNS;
            let hi = (col + 1) * w / COLUMNS;
            let mut sum = [0u32; 3];
            for p in row[step * lo..step * hi].chunks_exact(step) {
                let Some(rgb) = channels(layout.format, p) else {
                    bad += 1;
                    run = 0;
                    prev = false;
                    continue;
                };
                for (s, v) in sum.iter_mut().zip(rgb) {
                    *s += u32::from(v);
                }
                let [r, g, b] = rgb;
                if g >= 160 && g <= 1536 && u32::from(g) > 2 * u32::from(r.max(b)) + 96 {
                    green += 1;
                }
                let peak = r.max(g).max(b);
                if peak <= 64 {
                    black += 1;
                    if run == 0 {
                        edged = prev;
                    }
                    run += 1;
                } else {
                    if edged && (3..=64).contains(&run) && peak >= 512 {
                        short += 1;
                    }
                    run = 0;
                }
                prev = peak >= 512;
            }
            for s in sum {
                let _ = write!(packed, "{:04x}", s / (hi - lo) as u32);
            }
        }
    }
    if N == 1 {
        tracing::info!(stage,clock,pair,width=w,height=layout.height,y=super::wide_top(layout.height,3),
            format=layout.format,bad,black,green,short,rgb=%packed,"Arc RGB upper");
    } else {
        tracing::info!(stage,clock,pair,width=w,height=layout.height,format=layout.format,bad,black,green,short,rgb=%packed,"Arc RGB rows");
    }
}

#[test]
fn late_rgb_only_near_target() {
    assert!(!late_target(41006, &[]));
    assert!(late_target(41005, &[41006]));
    assert!(late_target(41007, &[41006]));
    assert!(!late_target(41008, &[41006]));
    assert!(!late_target(u64::MAX, &[0]));
}

#[test]
fn stage_channels() {
    assert_eq!(
        channels(28, &[0, 255, 128, 1]),
        channels(87, &[128, 255, 0, 77])
    );
    assert_eq!(
        channels(10, &[0, 60, 0, 56, 0, 0, 0, 0]),
        Some([4096, 2048, 0])
    );
    assert_eq!(channels(10, &[0, 124, 0, 56, 0, 0, 0, 0]), None);
    assert_eq!(channels(24, &[0; 4]), None);
}
