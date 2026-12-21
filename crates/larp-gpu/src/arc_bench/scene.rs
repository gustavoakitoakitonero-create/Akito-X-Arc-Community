//! Sparse pre-overlay checks. A changing plane is not proof of movement, of a
//! newly simulated frame or of scanout. Only counts leave memory, never pixels.
use crate::host::{Host, HostList};
use crate::hostmem::Pool;
use std::{
    collections::VecDeque,
    io::{self, Write},
};
use windows::Win32::Graphics::Direct3D12::*;
pub(crate) mod rgb;
#[cfg(test)]
mod stripe_test;

const REGIONS: usize = 5;
const WIDTH: usize = 32;
const STRIDE: usize = 512;
const SIZE: usize = REGIONS * STRIDE;
const SPOTS: [(u32, u32); REGIONS] = [(1, 1), (3, 1), (2, 2), (1, 3), (3, 3)];
const WIDE_STRIDE: usize = 4096 * 4;
const COLUMNS: usize = 24;
type Bands = [u16; 3 * COLUMNS];
pub(super) fn row_light() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| super::configured_scene().is_some()
        && std::env::var("LARP_ARC_ROW_LIGHT").as_deref() == Ok("1"))
}

// Leave the historical three row offsets intact. In selective QA, the fourth
// footprint covers the green band above row 137/1080 (24656, frame 23000).
fn wide_stride() -> usize {
    if rgb::enabled() { 2 * WIDE_STRIDE } else { WIDE_STRIDE }
}
fn upper_band() -> bool {
    rgb::enabled() && crate::pipeline::arc_trace::visibility()
}
fn wide_top(height: u32, i: usize) -> u32 {
    if i == 3 { height / 16 } else { ((height - 1) * (i as u32 + 1)) / 4 }
}
// Keep the pool's capacity fixed for this process, even across HDR or resolution changes.
fn capacity() -> usize {
    if row_light() { (3 + usize::from(upper_band())) * wide_stride() } else { SIZE }
}
const MAX_PENDING: usize = 8;
type Pixel = [u16; 3];
type Samples = [[Pixel; WIDTH]; REGIONS];

#[derive(Clone, Copy, PartialEq)]
struct Layout {
    width: u32,
    height: u32,
    format: i32,
}

impl Layout {
    fn wide(self) -> bool {
        row_light() && self.width <= 4096 && (matches!(self.format, 27..=29 | 87 | 90 | 91)
            || (rgb::enabled() && matches!(self.format, 9 | 10)))
    }

    fn bands(self, rows: [&[u8]; 3]) -> Option<Bands> {
        let w = self.width as usize;
        if !(WIDTH..=4096).contains(&w) || rows.iter().any(|r| r.len() != 4*w) {
            return None;
        }
        let (red, blue) = match self.format {
            27..=29 => (0, 2),
            87 | 90 | 91 => (2, 0),
            _ => return None,
        };
        Some(std::array::from_fn(|i| {
            let bytes = rows[i / COLUMNS];
            let col = i % COLUMNS;
            let x = col * w / COLUMNS;
            let end = (col + 1) * w / COLUMNS;
            let total = bytes[4*x..4*end].chunks_exact(4)
                .map(|p| 2126 * u32::from(p[red]) + 7152 * u32::from(p[1]) + 722 * u32::from(p[blue]))
                .sum::<u32>();
            (total / ((end - x) as u32 * 100)) as u16
        }))
    }

    fn pixel_bytes(self) -> Option<usize> {
        match self.format {
            27..=29 | 87 | 90 | 91 | 23 | 24 => Some(4),
            9 | 10 => Some(8),
            _ => None,
        }
    }

    fn rgb(self, p: &[u8]) -> Option<Pixel> {
        match self.format {
            23 | 24 => {
                let v = u32::from_le_bytes(p.try_into().ok()?);
                Some([0, 10, 20].map(|shift| ((v >> shift) & 1023u32) as u16))
            }
            9 | 10 => {
                let rgb = [0, 2, 4].map(|i| u16::from_le_bytes([p[i], p[i + 1]]));
                rgb.iter().all(|v| v & 0x7c00 != 0x7c00).then_some(rgb)
            }
            // Preserve channel order for comparisons. Alpha can change on a static scene.
            27..=29 | 87 | 90 | 91 => Some([p[0] as u16, p[1] as u16, p[2] as u16]),
            _ => None,
        }
    }

    fn dark(self, p: &Pixel) -> bool {
        match self.format {
            9 | 10 => p.iter().all(|v| v & 0x7fff <= 0x1800),
            23 | 24 => p.iter().all(|&v| v <= 8),
            _ => p.iter().all(|&v| v <= 2),
        }
    }

    // A relative signal in source code space, not calibrated luminance.
    // FP16/PQ need independent thresholds. Keep those observations absent.
    fn light(self, samples: &Samples) -> Option<[u16; REGIONS]> {
        let bgra = match self.format {
            27..=29 => false,
            87 | 90 | 91 => true,
            _ => return None,
        };
        Some(std::array::from_fn(|i| {
            let sum = samples[i].iter().map(|p| {
                let [r, g, b] = if bgra { [p[2], p[1], p[0]] } else { *p };
                2126 * u64::from(r) + 7152 * u64::from(g) + 722 * u64::from(b)
            }).sum::<u64>();
            (sum / (WIDTH as u64 * 100)) as u16
        }))
    }
}

pub(crate) struct Probe {
    buffer: ID3D12Resource,
    layout: Layout,
    upper: bool,
    // A selected XeSS row replaces only footprint 3. No extra allocation.
    stripe: Option<u32>,
}

impl Probe {
    // Called only from the primary plane's COPY_SOURCE bracket. The command
    // list retains a second reference across cancellation, missed frames and timeouts.
    fn issue(
        host: &Host,
        copy: &HostList,
        src: &ID3D12Resource,
        free: &mut Vec<ID3D12Resource>,
        active: Option<([u32; 2], u64)>,
    ) -> Option<Self> {
        // SAFETY: source is borrowed from a live, single-sample scene. Each
        // footprint fits one disjoint aligned row, including at width 4096.
        unsafe {
            let d = src.GetDesc();
            if d.Width < WIDTH as u64
                || d.Height < 5
                || d.SampleDesc.Count != 1
                || d.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D
            {
                return None;
            }
            let mut layout = Layout {
                width: d.Width.try_into().ok()?,
                height: d.Height,
                format: d.Format.0,
            };
            if let Some(([w,h], _)) = active {
                if w < WIDTH as u32 || h < 5 || w > layout.width || h > layout.height {
                    return None;
                }
                layout.width = w;
                layout.height = h;
                if !layout.wide() { return None; }
            }
            layout.pixel_bytes()?;
            let buffer = free
                .pop()
                .or_else(|| host.read_back_buffer(Pool::ReadBack, capacity() as u64))?;
            copy.hold(Box::new(buffer.clone()));
            let from = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(src),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    SubresourceIndex: 0,
                },
            };
            let wide = layout.wide();
            let span = if wide { layout.width } else { WIDTH as u32 };
            let stride = if wide { wide_stride() } else { STRIDE };
            let pitch = if wide { stride as u32 } else { 256 };
            let upper = wide && active.is_some() && upper_band();
            let stripe = active
                .filter(|(_, clock)| upper && rgb::stripe_window(*clock))
                .and_then(|(size, _)| rgb::stripe_row(size));
            for i in 0..if wide { 3 + usize::from(upper) } else { REGIONS } {
                let (left, top) = if wide {
                    let y = if i == 3 { stripe } else { None };
                    (0, y.unwrap_or_else(|| wide_top(layout.height, i)))
                } else {
                    let (x, y) = SPOTS[i];
                    ((layout.width - span) * x / 4, (layout.height - 1) * y / 4)
                };
                let area = D3D12_BOX {
                    left,
                    top,
                    front: 0,
                    right: left + span,
                    bottom: top + 1,
                    back: 1,
                };
                let to = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(&buffer),
                    Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                        PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                            Offset: (i * stride) as u64,
                            Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                                Format: d.Format,
                                Width: span,
                                Height: 1,
                                Depth: 1,
                                RowPitch: pitch,
                            },
                        },
                    },
                };
                copy.list
                    .CopyTextureRegion(&to, 0, 0, 0, &from, Some(&area));
            }
            Some(Self { buffer, layout, upper, stripe })
        }
    }

    fn read(&self, stage: &str, clock: u64, pair: u64) -> Option<(Samples, Option<Bands>)> {
        let step = self.layout.pixel_bytes()?;
        let mut p = std::ptr::null_mut();
        // SAFETY: only called after host completion. Do not read row padding.
        unsafe {
            self.buffer
                .Map(
                    0,
                    Some(&D3D12_RANGE {
                        Begin: 0,
                        End: capacity(),
                    }),
                    Some(&mut p),
                )
                .ok()?;
            let values = (|| {
                if p.is_null() {
                    return None;
                }
                let mut out = [[[0; 3]; WIDTH]; REGIONS];
                let wide = self.layout.wide();
                for (i, row) in out.iter_mut().enumerate() {
                    let offset = if wide {
                        let (x, y) = SPOTS[i];
                        (y as usize - 1) * wide_stride()
                            + ((self.layout.width as usize - WIDTH) * x as usize / 4) * step
                    } else {
                        i * STRIDE
                    };
                    let data =
                        std::slice::from_raw_parts(p.cast::<u8>().add(offset), WIDTH * step);
                    for (pixel, bytes) in row.iter_mut().zip(data.chunks_exact(step)) {
                        *pixel = self.layout.rgb(bytes)?;
                    }
                }
                let bands = if wide {
                    let rows = std::array::from_fn(|i| {
                        std::slice::from_raw_parts(
                            p.cast::<u8>().add(i * wide_stride()), self.layout.width as usize * step,
                        )
                    });
                    if rgb::enabled() {
                        rgb::record(stage, clock, pair, self.layout, rows);
                        if self.upper {
                            let upper = std::slice::from_raw_parts(
                                p.cast::<u8>().add(3 * wide_stride()), self.layout.width as usize * step,
                            );
                            if let Some(y) = self.stripe {
                                rgb::record_stripe(stage, clock, pair, self.layout, y, upper);
                            } else {
                                rgb::record(stage, clock, pair, self.layout, [upper]);
                            }
                        }
                    }
                    self.layout.bands(rows)
                } else {
                    None
                };
                Some((out, bands))
            })();
            self.buffer
                .Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
            values
        }
    }
}

// Snapshot at submission. Completed workers can overlap; these deltas must
// never be summed into the wall time of a frame.
fn counters() -> [u64; 8] {
    let (hits, misses) = crate::shader_cache::counts();
    let [made, loaded, _, _] = crate::pipeline::host_counts();
    let [compile, reload] = crate::pipeline::creation_us();
    [
        crate::draw::dispatched(),
        hits,
        misses,
        crate::shader_cache::translation_us(),
        made,
        loaded,
        compile,
        reload,
    ]
}

struct Observation {
    bands: Option<Box<Bands>>,
    work: [u64; 8],
    title: u64,
    changed: Option<usize>,
    dark: Option<bool>,
    light: Option<(Layout, [u16; REGIONS])>,
}

#[derive(Default)]
pub(super) struct Scene {
    free: Vec<ID3D12Resource>,
    pending: VecDeque<(usize, u64, Probe)>,
    last: Option<(usize, Layout, Samples)>,
    rows: Vec<Observation>,
    baseline: [u64; 8],
}

impl Scene {
    pub(super) fn drain_ready(&mut self) -> bool {
        self.collect(crate::host::finished());
        self.pending.is_empty()
    }

    pub(super) fn warm(&mut self) {
        self.baseline = counters();
    }
    pub(super) fn issue(
        &mut self,
        host: &Host,
        copy: &HostList,
        src: &ID3D12Resource,
    ) -> Option<Probe> {
        self.collect(crate::host::finished());
        if self.pending.len() >= MAX_PENDING {
            return None;
        }
        Probe::issue(host, copy, src, &mut self.free, None)
    }
    pub(super) fn submitted(&mut self, title: u64, flown: u64, probe: Option<Probe>) {
        let index = self.rows.len();
        let now = counters();
        let work = std::array::from_fn(|i| now[i].saturating_sub(self.baseline[i]));
        self.baseline = now;
        self.rows.push(Observation {
            bands: None,
            work,
            title,
            changed: None,
            dark: None,
            light: None,
        });
        if let Some(p) = probe {
            self.pending.push_back((index, flown, p))
        }
    }
    fn collect(&mut self, finished: u64) {
        // execute_own returns zero for a synchronous submission. Non-zero
        // numbers use the very same completion watermark as Presenter.ahead.
        while self.pending.front().is_some_and(|(_, n, _)| *n <= finished) {
            let (index, _, probe) = self.pending.pop_front().unwrap();
            if let Some((samples, bands)) = probe.read("scene", self.rows[index].title, 0) {
                self.observe(index, probe.layout, samples);
                self.rows[index].bands = bands.map(Box::new);
            }
            self.free.push(probe.buffer);
        }
    }
    fn observe(&mut self, index: usize, layout: Layout, samples: Samples) {
        let title = self.rows[index].title;
        let dark = samples.iter().flatten().all(|p| layout.dark(p));
        let changed = self.last.as_ref().and_then(|(prev, old, data)| {
            if *prev + 1 != index
                || *old != layout
                || self.rows[*prev].title.checked_add(1) != Some(title)
            {
                return None;
            }
            Some(data.iter().zip(&samples).filter(|(a, b)| a != b).count())
        });
        self.rows[index] = Observation {
            bands: None,
            work: self.rows[index].work,
            title,
            changed,
            dark: Some(dark),
            light: if super::scene_at().is_some() {
                layout.light(&samples).map(|levels| (layout, levels))
            } else {
                None
            },
        };
        self.last = Some((index, layout, samples));
    }
    pub(super) fn finish(&mut self) {
        // Final drain is off the presentation thread. Missing data stays missing.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while !self.pending.is_empty() {
            self.collect(crate::host::finished());
            if self.pending.is_empty() || std::time::Instant::now() >= deadline {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }
    pub(super) fn write_bands(&self, n: usize, mut out: impl Write) -> io::Result<()> {
        if self.rows.len() != n {
            return Err(io::Error::other("unmatched band sample count"));
        }
        write!(out, "frame,title_present,width,height,format")?;
        for y in 0..3 {
            for x in 0..COLUMNS { write!(out, ",r{y}c{x}")?; }
        }
        writeln!(out)?;
        for (i, row) in self.rows.iter().enumerate() {
            write!(out, "{},{}", i + 1, row.title)?;
            if let (Some((layout, _)), Some(bands)) = (row.light, row.bands.as_deref()) {
                write!(out, ",{},{},{}", layout.width, layout.height, layout.format)?;
                for value in bands { write!(out, ",{value}")?; }
            } else {
                for _ in 0..3 + 3 * COLUMNS { write!(out, ",")?; }
            }
            writeln!(out)?;
        }
        out.flush()
    }
    pub(super) fn write_light(&self, n: usize, mut out: impl Write) -> io::Result<()> {
        if self.rows.len() != n {
            return Err(io::Error::other("unmatched light sample count"));
        }
        writeln!(out, "frame,title_present,width,height,format,tl,tr,center,bl,br")?;
        for (i, row) in self.rows.iter().enumerate() {
            write!(out, "{},{}", i + 1, row.title)?;
            if let Some((layout, levels)) = row.light {
                write!(out, ",{},{},{}", layout.width, layout.height, layout.format)?;
                for level in levels {
                    write!(out, ",{level}")?;
                }
                writeln!(out)?;
            } else {
                writeln!(out, ",,,,,,,,")?;
            }
        }
        out.flush()
    }
    pub(super) fn write(&self, n: usize, mut out: impl Write) -> io::Result<()> {
        if self.rows.len() != n {
            return Err(io::Error::other("unmatched scene sample count"));
        }
        writeln!(
            out,
            "frame,title_present,readable,changed_regions,all_dark,dispatches,shader_hits,shader_misses,shader_translate_us,pso_created,pso_loaded,pso_create_us,pso_load_us"
        )?;
        for (index, row) in self.rows.iter().enumerate() {
            let diff = row.changed.map(|n| n.to_string()).unwrap_or_default();
            let dark = row
                .dark
                .map(|b| u8::from(b).to_string())
                .unwrap_or_default();
            write!(
                out,
                "{},{},{},{},{}",
                index + 1,
                row.title,
                u8::from(row.dark.is_some()),
                diff,
                dark
            )?;
            for v in row.work {
                write!(out, ",{v}")?;
            }
            writeln!(out)?;
        }
        out.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn arc_upper_probe_never_shifts_legacy_rows() {
        for (h, expected) in [(720, [179,359,539,45]), (1080, [269,539,809,67])] {
            assert_eq!(std::array::from_fn::<_, 4, _>(|i| wide_top(h, i)), expected);
            assert!(wide_top(h, 3) < h / 8);
        }
        for h in [5, 431, 544, 720, 900, 1080, 16384] {
            assert!((0..4).all(|i| wide_top(h, i) < h));
        }
    }
    #[test]
    fn row_light_odd_width_ignores_alpha_and_checks_bounds() {
        for width in [32, 37, 1920, 4096] {
            let r = [255, 0, 0, 1].repeat(width);
            let g = [0, 255, 0, 127].repeat(width);
            let b = [0, 0, 255, 255].repeat(width);
            let mut layout = Layout { width: width as u32, height: 5, format: 28 };
            let levels = layout.bands([&r, &g, &b]).unwrap();
            assert_eq!(levels, std::array::from_fn(|i| [5421,18237,1841][i/COLUMNS]));
            assert!(layout.bands([&r[1..], &g, &b]).is_none());
            layout.format = 87;
            assert_eq!(layout.bands([&b, &g, &r]), Some(levels));
            layout.format = 24;
            assert!(layout.bands([&b, &g, &r]).is_none());
        }
    }
    #[test]
    fn arc_scene_light_channel_order_and_missing_samples() {
        let mut layout = Layout { width: 1920, height: 1080, format: 28 };
        let mut samples = [[[255, 0, 0]; WIDTH]; REGIONS];
        samples[2] = [[255; 3]; WIDTH];
        assert_eq!(layout.light(&samples), Some([5421, 5421, 25500, 5421, 5421]));
        layout.format = 87;
        assert_eq!(layout.light(&samples).unwrap()[0], 1841);
        layout.format = 10;
        assert!(layout.light(&samples).is_none());
        let mut scene = Scene::default();
        scene.submitted(116, 0, None);
        let mut buf = Vec::new();
        scene.write_light(1, &mut buf).unwrap();
        assert!(String::from_utf8(buf).unwrap().ends_with("1,116,,,,,,,,\n"));
        assert!(scene.write_light(2, Vec::new()).is_err());
    }
    #[test]
    fn arc_scene_separates_alpha_and_missing_observations() {
        let mut layout = Layout {
            width: 1920,
            height: 1080,
            format: 28,
        };
        assert_eq!(layout.rgb(&[2, 4, 6, 9]), layout.rgb(&[2, 4, 6, 201]));
        let mut scene = Scene::default();
        let mut data = [[[0; 3]; WIDTH]; REGIONS];
        for (i, title) in [44, 45, 46, 47, 48, 50, 51].into_iter().enumerate() {
            scene.submitted(title, 0, None);
            if i == 2 {
                data[0][0][1] = 110;
            }
            if i == 6 {
                layout.width = 1280
            }
            if i != 3 {
                scene.observe(i, layout, data)
            }
        }
        assert_eq!(scene.rows[0].dark, Some(true));
        assert_eq!(scene.rows[1].changed, Some(0));
        assert_eq!(scene.rows[2].changed, Some(1));
        assert_eq!(scene.rows[2].dark, Some(false));
        assert!(scene.rows[3..].iter().all(|v| v.changed.is_none()));
        assert!(scene.write(6, Vec::new()).is_err());
        layout.format = 24;
        assert_eq!(layout.rgb(&u32::MAX.to_le_bytes()), Some([1023; 3]));
        layout.format = 10;
        assert_eq!(layout.rgb(&[0, 124, 0, 0, 0, 0, 0, 0]), None);
    }
}

#[cfg(test)]
mod device_test;
