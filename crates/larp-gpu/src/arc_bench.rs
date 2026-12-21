//! Akito X Arc. Explicitly marked sample of title Present intervals.
//! Captures the producer's cadence, not the monitor's scanout.
use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

mod passive;
mod scene;
pub(crate) use scene::rgb;
pub(crate) use scene::Probe;

const WARM_US: u64 = 10_000_000;
const WINDOW_US: u64 = 120_000_000;
const LIMIT: usize = 100_000;
const MANUAL: u8 = 1;
const PASSIVE: u8 = 4;
const WALK: u8 = 2;
const WALK_BASELINE: u8 = 3;
static TOGGLE: AtomicU8 = AtomicU8::new(0);
static XESS_INPUT: AtomicU64 = AtomicU64::new(0);
pub(crate) fn xess_input(size: [u32; 2]) {
    XESS_INPUT.store(
        (u64::from(size[0]) << 32) | u64::from(size[1]),
        Ordering::Release,
    );
}

struct MemorySample {
    time: u64,
    dxgi: Option<[[u64; 4]; 2]>,
    output: u64,
    xess: u64,
}
static MENU: AtomicBool = AtomicBool::new(false);

// Only the title input adapter reads this. No OS-wide input events.
static AUTO: AtomicBool = AtomicBool::new(false);
static CANCELLED: AtomicBool = AtomicBool::new(false);
static ROUTE_US: AtomicU64 = AtomicU64::new(0);
static HEARTBEAT: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);

pub fn cancel_route() {
    if AUTO.swap(false, Ordering::AcqRel) {
        CANCELLED.store(true, Ordering::Release);
    }
}

pub fn route_time() -> Option<u64> {
    if !AUTO.load(Ordering::Acquire) {
        return None;
    }
    let t = ROUTE_US.load(Ordering::Acquire);
    if t == 0 {
        return None;
    }
    let active = HEARTBEAT
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .is_some_and(|last| last.elapsed().as_millis() < 500);
    if !active {
        cancel_route();
        return None;
    }
    Some(t - 1)
}

fn end() {
    AUTO.store(false, Ordering::Release);
    ROUTE_US.store(0, Ordering::Release);
}
/// Ctrl+Shift+F9 runs the same walk without scene sampling. Publish
/// the full request atomically. A second press cancels a pending start.
pub fn toggle(ctrl: bool, shift: bool) {
    let mode = match (ctrl, shift) {
        (true, true) => WALK_BASELINE,
        (true, false) => WALK,
        (false, true) => MANUAL,
        _ => return,
    };
    let _ = TOGGLE.fetch_update(Ordering::AcqRel, Ordering::Acquire, |old| {
        Some(if old == 0 { mode } else { 0 })
    });
}

pub fn settings_open(open: bool) {
    MENU.store(open, Ordering::Relaxed);
}

#[derive(Default)]
pub(crate) struct Recorder {
    run: Option<Run>,
    requests: passive::Requests,
    pending_scene: bool,
    // Diagnostic only. Never used to compute an FPS window or drive input.
    rgb_plane: Option<Box<scene::Scene>>,
}

// Diagnostic sampling on a scripted path must never take over the pad.
// Same warmup, visibility and generation checks as Shift+F9.
// The first cold cache may render thousands of menu frames while input
// is held. The input clock counts waits, the scene clock counts Presents.
// Publish a Present origin only after the scripted route is accepted.
static STORY_ORIGIN: AtomicU64 = AtomicU64::new(u64::MAX);

fn relative_clock() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var("LARP_ARC_ROUTE_CLOCK").as_deref() == Ok("1")
        && std::env::var("LARP_ARC_ROUTE_READY").as_deref() == Ok("1"))
}

pub fn story_capture_start() {
    if relative_clock() {
        let origin = crate::queue::presented();
        STORY_ORIGIN.store(origin, Ordering::Release);
        tracing::info!(origin, "Arc: route capture origin in title Presents");
    }
}

pub fn story_capture_cancel() {
    if relative_clock() && STORY_ORIGIN.swap(u64::MAX, Ordering::AcqRel) != u64::MAX {
        CANCELLED.store(true, Ordering::Release);
    }
}

fn target_frame(start: u64, relative: bool, origin: u64) -> Option<u64> {
    if relative { origin.checked_add(start) } else { Some(start) }
}

pub(crate) fn story_offset(n: u64) -> Option<u64> {
    if !relative_clock() { return None; }
    n.checked_sub(STORY_ORIGIN.load(Ordering::Acquire)).filter(|&v| v != 0)
}

// Pool dimensions are process-wide. Resolve their configuration even
// before a cold start accepts input. Only the trigger depends on the origin.
fn configured_scene() -> Option<u64> {
    static START: std::sync::OnceLock<Option<u64>> = std::sync::OnceLock::new();
    *START.get_or_init(|| {
        std::env::var("LARP_ARC_SCENE_AT").ok()?.parse().ok().filter(|n| *n > 0)
    })
}

fn scene_at() -> Option<u64> {
    target_frame(configured_scene()?, relative_clock(), STORY_ORIGIN.load(Ordering::Acquire))
}

#[cfg(test)]
#[test]
#[ignore = "requires isolated process with explicit QA capture profile"]
fn arc_route_arms_rgb_before_input() {
    assert!(relative_clock());
    assert_eq!(scene_at(), None);
    assert!(scene::row_light() && rgb::enabled());
    story_capture_start();
    assert_eq!(scene_at(), Some(5190));
    assert_eq!(story_offset(5), Some(5));
    story_capture_cancel();
    assert_eq!(scene_at(), None);
    assert!(scene::row_light() && rgb::enabled());
}

#[test]
fn arc_cold_pipeline_wait_does_not_consume_the_scene_window() {
    assert_eq!(target_frame(5750, false, u64::MAX), Some(5750));
    assert_eq!(target_frame(5750, true, u64::MAX), None);
    assert_eq!(target_frame(5750, true, 16500), Some(22250));
    assert_eq!(target_frame(5750, true, u64::MAX - 1), None);
}

struct Run {
    warm: u64,
    elapsed: u64,
    frames: Vec<Frame>,
    samples: Vec<MemorySample>,
    scene: Option<scene::Scene>,
    walk: bool,
    manual_route: Option<u8>,
}

#[derive(Clone, Copy)]
pub(crate) struct Frame {
    pub dt: u32,
    pub draws: u64,
    pub timings: [u64; 10],
}

impl Run {
    fn new(mode: u8) -> Self {
        Self {
            warm: 0,
            elapsed: 0,
            frames: Vec::with_capacity(8192),
            samples: Vec::with_capacity(122),
            scene: (!matches!(mode, WALK_BASELINE | PASSIVE)).then(scene::Scene::default),
            manual_route: None,
            walk: matches!(mode, WALK | WALK_BASELINE),
        }
    }

    fn push(&mut self, frame: Frame) -> Result<bool, &'static str> {
        let dt = u64::from(frame.dt);
        if dt == 0 {
            return Err("zero frame interval");
        }
        if self.warm < WARM_US {
            self.warm += dt;
            if self.warm >= WARM_US {
                tracing::info!("Arc: warm-up finished, measuring 120 s");
            }
            return Ok(false);
        }
        if self.frames.len() >= LIMIT {
            return Err("sample limit");
        }
        self.elapsed += dt;
        self.frames.push(frame);
        Ok(self.elapsed >= WINDOW_US)
    }
}

fn reject(
    plain: bool,
    focused: bool,
    generating: bool,
    menu: bool,
    loading: bool,
) -> Option<&'static str> {
    if generating {
        Some("generated frames enabled")
    } else if !plain {
        Some("Present failed or was occluded")
    } else if !focused {
        Some("window lost focus")
    } else if menu {
        Some("settings opened")
    } else if loading {
        Some("pipeline preparation")
    } else {
        None
    }
}

fn rgb_window(title: u64, start: Option<u64>) -> bool {
    start.is_some_and(|n| title >= n && title - n < 6000)
}

#[test]
fn bounded_rgb_window() {
    assert!(!rgb_window(5100, None));
    assert!(!rgb_window(5099, Some(5100)));
    assert!(rgb_window(5100, Some(5100)));
    assert!(rgb_window(11099, Some(5100)));
    assert!(!rgb_window(11100, Some(5100)));
}

impl Recorder {
    pub(crate) fn probe(
        &mut self,
        host: &crate::host::Host,
        copy: &crate::host::HostList,
        texture: &windows::Win32::Graphics::Direct3D12::ID3D12Resource,
        title: u64,
    ) -> Option<Probe> {
        if let Some(aux) = self.rgb_plane.as_mut() {
            if aux.drain_ready() && (self.run.is_some() || !rgb_window(title, scene_at())) {
                self.rgb_plane = None;
            }
        }
        if self.run.is_none() && rgb::enabled() && rgb_window(title, scene_at()) {
            return self.rgb_plane.get_or_insert_with(Default::default).issue(host, copy, texture);
        }
        self.run
            .as_mut()
            .filter(|r| r.warm >= WARM_US)?
            .scene
            .as_mut()?
            .issue(host, copy, texture)
    }

    pub(crate) fn submitted(&mut self, title: u64, flown: u64, probe: Option<Probe>) {
        if self.run.is_none() && scene_at() == Some(title) {
            self.pending_scene = true;
        }
        if self.run.is_none() {
            if let (Some(aux), Some(p)) = (self.rgb_plane.as_mut(), probe) {
                aux.submitted(title, flown, Some(p));
            }
            return;
        }
        if let Some(run) = self.run.as_mut() {
            let Some(scene) = &mut run.scene else { return };
            if run.warm >= WARM_US {
                scene.submitted(title, flown, probe)
            } else {
                scene.warm();
            }
        }
    }

    pub(crate) fn record(
        &mut self,
        hwnd: windows::Win32::Foundation::HWND,
        plain: bool,
        frame: Frame,
    ) {
        let request = TOGGLE.swap(0, Ordering::AcqRel);
        let scheduled = std::mem::take(&mut self.pending_scene);
        // Poll only when idle. An active measurement never polls the disk
        // and the existing manual and scripted commands take precedence.
        let manual_route = if !scheduled && request == 0 && self.run.is_none() {
            self.requests.poll()
        } else {
            None
        };
        let mode = if manual_route.is_some() {
            PASSIVE
        } else if scheduled && request == 0 && self.run.is_none() {
            MANUAL
        } else {
            request
        };
        let toggle = mode != 0;
        if CANCELLED.swap(false, Ordering::AcqRel) {
            end();
            self.run = None;
            tracing::info!("Arc: controls returned to player; capture cancelled");
            return;
        }
        if !toggle && self.run.is_none() {
            return;
        }
        if toggle && self.run.take().is_some() {
            end();
            tracing::info!("Arc: capture cancelled");
            return;
        }
        // SAFETY: read-only comparison against the active swap chain's window.
        let focused =
            unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() == hwnd };
        if let Some(reason) = reject(
            plain,
            focused,
            crate::xefg::presents() || crate::dlssfg::generated_each() != 0,
            MENU.load(Ordering::Relaxed),
            crate::pipeline::holding_input(),
        ) {
            self.run = None;
            end();
            tracing::warn!(reason, "Arc: invalid capture discarded");
            return;
        }
        if toggle {
            let mut run = Run::new(mode);
            run.manual_route = manual_route;
            AUTO.store(run.walk, Ordering::Release);
            tracing::info!(
                automatic_walk = run.walk,
                ?manual_route,
                scene_probe = run.scene.is_some(),
                "Arc: capture started, 10 s warm-up"
            );
            self.run = Some(run);
            return; // Do not count the partial interval before the key press.
        }
        let Some(run) = self.run.as_mut() else { return };
        if run.warm < WARM_US {
            XESS_INPUT.store(0, Ordering::Release);
        } else if run.elapsed / 1_000_000 >= run.samples.len() as u64 {
            run.samples.push(MemorySample {
                time: run.elapsed,
                dxgi: crate::host::host().and_then(|h| h.video_memory_groups()),
                output: crate::host::SWAPCHAIN_SIZE.load(Ordering::Acquire),
                xess: XESS_INPUT.swap(0, Ordering::AcqRel),
            });
        }
        match run.push(frame) {
            Ok(false) if run.walk && run.warm >= WARM_US => {
                *HEARTBEAT.lock().unwrap_or_else(|e| e.into_inner()) =
                    Some(std::time::Instant::now());
                ROUTE_US.store(run.elapsed + 1, Ordering::Release);
            }
            Ok(false) => {}
            Err(reason) => {
                self.run = None;
                end();
                tracing::warn!(reason, "Arc: capture aborted");
            }
            Ok(true) => {
                end();
                let mut completed = self.run.take().unwrap();
                // Use the capture's end, not the time when the worker writes the files.
                let Ok(end_time) = SystemTime::now().duration_since(UNIX_EPOCH) else {
                    tracing::error!("Arc: invalid system clock");
                    return;
                };
                let writer =
                    std::thread::Builder::new()
                        .name("arc-sample".into())
                        .spawn(move || {
                            if let Some(scene) = &mut completed.scene {
                                scene.finish();
                            }
                            if let Err(error) = save(&completed, end_time.as_millis()) {
                                tracing::error!(%error, "Arc: benchmark could not be saved");
                            }
                        });
                if let Err(error) = writer {
                    tracing::error!(%error, "Arc: benchmark writer unavailable");
                }
            }
        }
    }
}

#[derive(Debug)]
struct Stats {
    fps: f64,
    low: f64,
    low_tenth: f64,
    percentiles_ms: [f64; 3],
    light: usize,
}

fn stats(run: &Run) -> Option<Stats> {
    let n = run.frames.len();
    if n < 100 || run.elapsed < WINDOW_US {
        return None;
    }
    let mut dt: Vec<_> = run.frames.iter().map(|f| f.dt).collect();
    dt.sort_unstable();
    // Same slow-frame definition as overlay::perf::frame_lows, using the
    // route's existing sorted integer intervals rather than a second collection.
    let low = |divisor: usize| {
        let tail = &dt[n - n.div_ceil(divisor)..];
        tail.len() as f64 * 1e6 / tail.iter().map(|&t| f64::from(t)).sum::<f64>()
    };
    Some(Stats {
        fps: n as f64 * 1e6 / run.elapsed as f64,
        low: low(100),
        low_tenth: low(1000),
        percentiles_ms: [50, 95, 99].map(|p| f64::from(dt[(n * p).div_ceil(100) - 1]) / 1000.0),
        light: run.frames.iter().filter(|f| f.draws <= 1).count(),
    })
}

fn write_csv(run: &Run, mut out: impl Write) -> io::Result<()> {
    writeln!(
        out,
        "frame,interval_us,draws,present_us,fg_us,prep_us,pre_prep_us,gpu_wait_us,worker_wait_us,reflex_us,pacer_us,heapfeed_us,pso_wait_us"
    )?;
    for (i, f) in run.frames.iter().enumerate() {
        write!(out, "{},{},{}", i + 1, f.dt, f.draws)?;
        for time in f.timings {
            write!(out, ",{}", time)?;
        }
        writeln!(out)?;
    }
    out.flush()
}

// D3D12 is the guest-facing interface in both modes. Record the host separately.
fn sample_backend(vkd3d: bool) -> &'static str {
    if vkd3d { "vulkan (vkd3d-proton)" } else { "dx12" }
}

#[test]
fn sample_distinguishes_host_from_api() {
    assert_eq!(sample_backend(false), "dx12");
    assert_eq!(sample_backend(true), "vulkan (vkd3d-proton)");
}

fn save(run: &Run, epoch: u128) -> io::Result<()> {
    let s = stats(run).ok_or_else(|| io::Error::other("insufficient frames"))?;
    let dir = std::env::var_os("LARP_DATA_DIR")
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or_else(|| io::Error::other("absolute data directory required"))?
        .join("benchmarks");
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(format!("arc-{epoch}-{}.csv", std::process::id()));
    let file = std::fs::File::create_new(&path)?;
    write_csv(run, io::BufWriter::new(file))?;
    let [p50, p95, p99] = s.percentiles_ms;
    let mut mem = io::BufWriter::new(std::fs::File::create_new(path.with_extension("dxgi.csv"))?);
    writeln!(
        mem,
        "elapsed_us,local_budget_bytes,local_usage_bytes,shared_budget_bytes,shared_usage_bytes,output_w,output_h,last_xess_w,last_xess_h"
    )?;
    for sample in &run.samples {
        let groups = match sample.dxgi {
            Some([local, shared]) => {
                format!("{},{},{},{}", local[0], local[1], shared[0], shared[1])
            }
            None => ",,,".to_string(),
        };
        let resolution = |size: u64| {
            if size == 0 {
                ",".to_string()
            } else {
                format!("{},{}", size >> 32, size as u32)
            }
        };
        writeln!(
            mem,
            "{},{},{},{}",
            sample.time,
            groups,
            resolution(sample.output),
            resolution(sample.xess)
        )?;
    }
    mem.flush()?;
    let probe = if let Some(scene) = &run.scene {
        scene.write(
            run.frames.len(),
            io::BufWriter::new(std::fs::File::create_new(path.with_extension("scene.csv"))?),
        )?;
        if scene_at().is_some() {
            if scene::row_light() {
                scene.write_bands(
                    run.frames.len(),
                    io::BufWriter::new(std::fs::File::create_new(path.with_extension("bands.csv"))?),
                )?;
            }
            scene.write_light(
                run.frames.len(),
                io::BufWriter::new(std::fs::File::create_new(path.with_extension("light.csv"))?),
            )?;
        }
        "5x32"
    } else {
        "off"
    };
    let backend = sample_backend(crate::host::on_vkd3d());
    let mut summary = format!(
        "Arc sample, gameplay requires independent confirmation\nscene_probe={probe}\napi=D3D12\nbackend={backend}\nframe_generation=off\nsuccessful_present_intervals={}\nautomatic_walk={}\nframes={}\nelapsed_us={}\nbase_fps={:.4}\nlow_1_percent={:.4}\nlow_0_1_percent={:.4}\nlow_0_1_frames={}\np50_ms={p50:.3}\np95_ms={p95:.3}\np99_ms={p99:.3}\nframes_with_at_most_one_draw={}\n",
        run.frames.len(),
        run.walk,
        run.frames.len(),
        run.elapsed,
        s.fps,
        s.low,
        s.low_tenth,
        run.frames.len().div_ceil(1000),
        s.light
    );
    if let Some(number) = run.manual_route {
        summary.push_str(&format!("manual_route={number}\n"));
    }
    std::fs::File::create_new(path.with_extension("txt"))?.write_all(summary.as_bytes())?;
    tracing::info!(path = %path.display(), "Arc: sample {:.2} fps, 1% low {:.2}, {} light frames; verify gameplay", s.fps, s.low, s.light);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn frame(dt: u32) -> Frame {
        Frame {
            dt,
            draws: 1000,
            timings: [0; 10],
        }
    }

    #[test]
    fn arc_baseline_keeps_walk_but_skips_scene_work() {
        for mode in [MANUAL, WALK, WALK_BASELINE] {
            let mut run = Run::new(mode);
            assert_eq!(run.walk, mode != MANUAL);
            assert_eq!(run.scene.is_some(), mode != WALK_BASELINE);
            assert!(!run.push(frame(10_000_000)).unwrap());
            assert!(run.frames.is_empty());
        }
    }

    #[test]
    fn vk04_passive_never_walks_or_reads_scene_pixels() {
        let run = Run::new(PASSIVE);
        assert!(!run.walk && run.scene.is_none());
        assert!(Run::new(MANUAL).scene.is_some());
        assert!(Run::new(WALK_BASELINE).walk);
        assert!(reject(true,true,true,false,false).is_some());
        assert!(reject(true,false,false,false,false).is_some());
        assert!(reject(true,true,false,true,false).is_some());
        assert!(reject(true,true,false,false,true).is_some());
        assert!(reject(false,true,false,false,false).is_some());
    }

    #[test]
    fn warmup_excluded_and_partial_capture_not_scored() {
        let mut run = Run::new(MANUAL);
        assert!(!run.push(frame(10_000_000)).unwrap());
        assert!(run.frames.is_empty());
        for _ in 0..2999 {
            assert!(!run.push(frame(40_000)).unwrap());
        }
        assert!(stats(&run).is_none());
        assert!(run.push(frame(40_000)).unwrap());
        let s = stats(&run).unwrap();
        assert_eq!((s.fps, s.low, s.percentiles_ms), (25., 25., [40.; 3]));
        let mut out = Vec::new();
        write_csv(&run, &mut out).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert_eq!(text.lines().count(), 3001);
        assert!(text.lines().all(|row| row.split(',').count() == 13));
    }

    #[test]
    fn arc9_route_lows_match_overlay_tail_definition() {
        let mut run = Run::new(MANUAL);
        run.warm = WARM_US;
        for _ in 0..1998 { run.push(frame(60_000)).unwrap(); }
        run.push(frame(100_000)).unwrap();
        run.push(frame(300_000)).unwrap();
        let s = stats(&run).unwrap();
        assert_eq!(s.low_tenth, 5.0);
        assert!((s.low - 20.0 / 1.48).abs() < 1e-8);
        assert_eq!(s.percentiles_ms, [60.0; 3]);
    }

    #[test]
    fn low_uses_slowest_one_percent_and_keeps_stalls() {
        let mut run = Run::new(MANUAL);
        run.warm = WARM_US;
        for _ in 0..3960 {
            run.push(frame(30_000)).unwrap();
        }
        for _ in 0..40 {
            run.push(frame(100_000)).unwrap();
        }
        let s = stats(&run).unwrap();
        assert!((s.fps - 4000.0 / 122.8).abs() < 1e-8);
        assert_eq!(s.low, 10.);
        assert_eq!(s.percentiles_ms, [30.; 3]);
    }

    #[test]
    fn require_clean_present_focus_and_no_frame_generation() {
        assert_eq!(reject(true, true, false, false, false), None);
        for args in [
            (false, true, false, false, false),
            (true, false, false, false, false),
            (true, true, true, false, false),
            (true, true, false, true, false),
            (true, true, false, false, true),
        ] {
            assert!(reject(args.0, args.1, args.2, args.3, args.4).is_some());
        }
    }
}

#[test]
fn arc_rejects_frame_generation_from_all_providers() {
    // Benchmarks must reject any run where frame generation is active, while default stays off.
    crate::dlssfg::ask_generator(None);
    assert_eq!(crate::dlssfg::ask(0), 0);
    assert_eq!(crate::dlssfg::generated_each(), 0);
    assert!(!crate::xefg::on());
    assert!(!crate::dlssfg::dlss_wanted());
    assert!(!crate::framewarp::active());
}
