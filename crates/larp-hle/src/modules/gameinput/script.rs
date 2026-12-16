//! Scripted gamepad input, `LARP_INPUT_SCRIPT=<path>`: timed steps that
//! press host pad slot 0's buttons, sticks and triggers, for runs nobody
//! plays. Slot 0 is then always connected: the script's state on top of the
//! host pad there (buttons added, a stick or trigger the script sets taking
//! its value), or the script's alone with none there. The steps run in the
//! poll thread, so a reading is made per change of the merged state.
//!
//! One step a line, `#` starts a comment:
//!
//! ```text
//! <when> <what>
//! <when>: <seconds>s since the process started | f<frame> (frames begun)
//!         f<frame>+<ms>ms from the first poll at or past that frame.
//!         Use a common anchor for analog actions to hold them for the
//!         same time across different render rates.
//! <what>: press <button> [<ms>]   down, held <ms> (150), up
//!         down <button> | up <button>
//!         stick <l|r> <x> <y>     -1 to 1, up positive; held until the
//!                                 next; 0 0 hands it back to the host
//!         trigger <l|r> <v>       0 to 1; 0 hands it back to the host
//! ```
//!
//! Buttons: A, B, X, Y, MENU, VIEW, UP, DOWN, LEFT, RIGHT, LEFT_SHOULDER,
//! RIGHT_SHOULDER, LEFT_STICK, RIGHT_STICK (any case). Each step happens
//! once, at the first poll at or after its moment; steps due at the same
//! poll happen in file order. A bad line refuses the whole script.
//! In offline QA only, LARP_ARC_ROUTE_READY=1 counts from an explicit
//! fresh story advance after menu review, not from startup compilation.

use std::fmt;
use std::time::{Duration, Instant};

use super::{
    A, B, DOWN, LEFT, LEFT_SHOULDER, LEFT_STICK, MENU, PadState, RIGHT, RIGHT_SHOULDER,
    RIGHT_STICK, Source, UP, VIEW, X, Y,
};

const BUTTONS: [(&str, u32); 14] = [
    ("A", A),
    ("B", B),
    ("X", X),
    ("Y", Y),
    ("MENU", MENU),
    ("VIEW", VIEW),
    ("UP", UP),
    ("DOWN", DOWN),
    ("LEFT", LEFT),
    ("RIGHT", RIGHT),
    ("LEFT_SHOULDER", LEFT_SHOULDER),
    ("RIGHT_SHOULDER", RIGHT_SHOULDER),
    ("LEFT_STICK", LEFT_STICK),
    ("RIGHT_STICK", RIGHT_STICK),
];

const PRESS: Duration = Duration::from_millis(150);

#[derive(Clone, Copy, Debug, PartialEq)]
enum When {
    Seconds(Duration),
    Frame(u64),
    AfterFrame(u64, Duration),
}

impl When {
    fn ready(&mut self, frame: u64, elapsed: Duration) -> bool {
        match *self {
            Self::Seconds(at) => elapsed >= at,
            Self::Frame(at) => frame >= at,
            Self::AfterFrame(at, delay) if frame >= at => {
                // Resolve exactly once against the same clock as timed steps.
                *self = Self::Seconds(elapsed.saturating_add(delay));
                delay.is_zero()
            }
            Self::AfterFrame(..) => false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum What {
    Press(u32, Duration),
    Down(u32),
    Up(u32),
    /// Left (0) or right (1), x, y.
    Stick(usize, f32, f32),
    Trigger(usize, f32),
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Step {
    when: When,
    what: What,
}

fn button_name(bit: u32) -> &'static str {
    BUTTONS.iter().find(|b| b.1 == bit).map_or("?", |b| b.0)
}

fn side_name(side: usize) -> &'static str {
    if side == 0 { "l" } else { "r" }
}

impl fmt::Display for What {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            What::Press(b, held) => write!(f, "press {} {} ms", button_name(b), held.as_millis()),
            What::Down(b) => write!(f, "down {}", button_name(b)),
            What::Up(b) => write!(f, "up {}", button_name(b)),
            What::Stick(s, x, y) => write!(f, "stick {} {x} {y}", side_name(s)),
            What::Trigger(s, v) => write!(f, "trigger {} {v}", side_name(s)),
        }
    }
}

fn when(word: &str) -> Result<When, String> {
    if let Some(frame) = word.strip_prefix('f') {
        if let Some((anchor, delay)) = frame.split_once('+') {
            let bad = || format!("bad anchored time `{word}`");
            let ms = delay.strip_suffix("ms").ok_or_else(bad)?;
            if !ms.bytes().all(|c| c.is_ascii_digit()) {
                return Err(bad());
            }
            return Ok(When::AfterFrame(
                anchor.parse().map_err(|_| bad())?,
                Duration::from_millis(ms.parse().map_err(|_| bad())?),
            ));
        }
        frame
            .parse()
            .map(When::Frame)
            .map_err(|_| format!("bad frame `{word}`"))
    } else if let Some(seconds) = word.strip_suffix('s') {
        seconds
            .parse::<f64>()
            .ok()
            .filter(|s| *s >= 0.0)
            .and_then(|s| Duration::try_from_secs_f64(s).ok())
            .map(When::Seconds)
            .ok_or_else(|| format!("bad time `{word}`"))
    } else {
        Err(format!("`{word}` is no time (`<seconds>s` or `f<frame>`)"))
    }
}

fn button(word: &str) -> Result<u32, String> {
    BUTTONS
        .iter()
        .find(|b| b.0.eq_ignore_ascii_case(word))
        .map(|b| b.1)
        .ok_or_else(|| format!("unknown button `{word}`"))
}

fn side(word: &str) -> Result<usize, String> {
    match word {
        "l" | "L" => Ok(0),
        "r" | "R" => Ok(1),
        _ => Err(format!("`{word}` is neither l nor r")),
    }
}

fn level(word: &str, low: f32) -> Result<f32, String> {
    word.parse::<f32>()
        .ok()
        .filter(|v| (low..=1.0).contains(v))
        .ok_or_else(|| format!("`{word}` is not a number from {low} to 1"))
}

fn what(words: &[&str]) -> Result<What, String> {
    Ok(match words {
        ["press", b] => What::Press(button(b)?, PRESS),
        ["press", b, ms] => {
            let ms = ms
                .parse::<u64>()
                .ok()
                .filter(|&ms| ms > 0)
                .ok_or_else(|| format!("`{ms}` is no hold in milliseconds"))?;
            What::Press(button(b)?, Duration::from_millis(ms))
        }
        ["down", b] => What::Down(button(b)?),
        ["up", b] => What::Up(button(b)?),
        ["stick", s, x, y] => What::Stick(side(s)?, level(x, -1.0)?, level(y, -1.0)?),
        ["trigger", s, v] => What::Trigger(side(s)?, level(v, 0.0)?),
        _ => return Err("not a step (press, down, up, stick, trigger)".into()),
    })
}

/// The steps of a script, or the first bad line (from 1) and what is wrong.
fn parse(text: &str) -> Result<Vec<Step>, (usize, String)> {
    let mut steps = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let line = line.split('#').next().unwrap_or_default();
        let words: Vec<&str> = line.split_whitespace().collect();
        let Some((first, rest)) = words.split_first() else {
            continue;
        };
        let step = when(first).and_then(|when| what(rest).map(|what| Step { when, what }));
        steps.push(step.map_err(|e| (i + 1, e))?);
    }
    Ok(steps)
}

/// The host's input with the script's pad on host slot 0.
struct Scripted {
    host: Box<dyn Source>,
    started: Instant,
    gate: Option<super::arc_route::Story>,
    origin: Option<u64>,
    focus_epoch: u64,
    /// Steps still to happen, in file order.
    pending: Vec<Step>,
    buttons: u32,
    /// A press's release: when, and the button.
    releases: Vec<(Instant, u32)>,
    sticks: [Option<(f32, f32)>; 2],
    triggers: [Option<f32>; 2],
}

impl Scripted {
    fn route_ready(&mut self, busy: bool) -> bool {
        use super::arc_route::Step;
        let Some(gate) = &mut self.gate else { return true };
        let now = Instant::now();
        let step = gate.take(now);
        if self.origin.is_none() && step.is_none() {
            return false;
        }
        let focus = super::host::focused();
        let holding = larp_gpu::pipeline::holding_input();
        let menu = super::f10_open();
        let epoch = super::mnk::focus_epoch();
        let lost_between_polls = self.origin.is_some() && epoch != self.focus_epoch;
        let blocked = busy || !focus || menu || holding || lost_between_polls;
        if step == Some(Step::Cancel) || (self.origin.is_some() && blocked) {
            tracing::info!(busy, focus, holding, menu, "Arc script: cancelled, no replay");
            larp_gpu::arc_bench::story_capture_cancel();
            self.gate = None;
            self.pending.clear();
            self.releases.clear();
            self.buttons = 0;
            self.sticks = [None; 2];
            self.triggers = [None; 2];
            return false;
        }
        if self.origin.is_none() && step == Some(Step::Advance) {
            if blocked {
                tracing::warn!(busy, focus, holding, menu, "Arc script: start refused while input unavailable");
            } else {
                let frame = larp_gpu::frame::current();
                self.focus_epoch = epoch;
                self.origin = Some(frame);
                larp_gpu::arc_bench::story_capture_start();
                self.started = now;
                tracing::info!(frame, "Arc script: route started");
            }
        }
        self.origin.is_some()
    }

    /// Brings the script up to now: releases first, so a press made in this
    /// poll is seen down by at least one reading.
    fn advance(&mut self) {
        let now = Instant::now();
        let buttons = &mut self.buttons;
        self.releases.retain(|&(at, bit)| {
            let due = at <= now;
            if due {
                *buttons &= !bit;
            }
            !due
        });
        if self.pending.is_empty() {
            return;
        }
        let elapsed = now.saturating_duration_since(self.started);
        let frame = larp_gpu::frame::current().saturating_sub(self.origin.unwrap_or(0));
        let mut due = Vec::new();
        self.pending.retain_mut(|step| {
            if step.when.ready(frame, elapsed) {
                due.push(*step);
                return false;
            }
            true
        });
        for step in due {
            tracing::debug!(
                "input script: frame {frame}, {:.1} s: {}",
                elapsed.as_secs_f64(),
                step.what
            );
            match step.what {
                What::Press(bit, held) => {
                    self.buttons |= bit;
                    self.releases.push((now + held, bit));
                }
                What::Down(bit) => self.buttons |= bit,
                What::Up(bit) => self.buttons &= !bit,
                What::Stick(s, x, y) => self.sticks[s] = (x != 0.0 || y != 0.0).then_some((x, y)),
                What::Trigger(s, v) => self.triggers[s] = (v != 0.0).then_some(v),
            }
        }
    }

    /// The host pad with the script's state on top.
    fn over(&self, pad: PadState) -> PadState {
        let [(left_x, left_y), (right_x, right_y)] = [
            self.sticks[0].unwrap_or((pad.left_x, pad.left_y)),
            self.sticks[1].unwrap_or((pad.right_x, pad.right_y)),
        ];
        PadState {
            buttons: pad.buttons | self.buttons,
            left_trigger: self.triggers[0].unwrap_or(pad.left_trigger),
            right_trigger: self.triggers[1].unwrap_or(pad.right_trigger),
            left_x,
            left_y,
            right_x,
            right_y,
        }
    }
}

impl Source for Scripted {
    fn pad(&mut self, slot: usize) -> Option<PadState> {
        let host = self.host.pad(slot);
        if slot != 0 {
            return host;
        }
        if !self.route_ready(host.as_ref().is_some_and(PadState::pressed)) {
            return Some(host.unwrap_or_default());
        }
        self.advance();
        Some(self.over(host.unwrap_or_default()))
    }
    fn keys(&mut self) -> Vec<super::KeyState> {
        self.host.keys()
    }
    fn rumbler(&self) -> super::Rumbler {
        self.host.rumbler()
    }
}

/// When the process was created; the script's seconds count from it.
fn process_start() -> Instant {
    use std::time::{SystemTime, UNIX_EPOCH};
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
    let zero = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
    // SAFETY: our own process and four valid out pointers.
    let ok = unsafe {
        GetProcessTimes(
            GetCurrentProcess(),
            &mut created,
            &mut exited,
            &mut kernel,
            &mut user,
        )
    };
    let now = Instant::now();
    // FILETIME: 100 ns units since 1601, 11,644,473,600 s before 1970.
    let created = (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime);
    let created = Duration::from_nanos(created.saturating_mul(100));
    let since_1601 = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        + Duration::from_secs(11_644_473_600);
    let start = since_1601
        .checked_sub(created)
        .filter(|_| ok != 0 && created != Duration::ZERO)
        .and_then(|age| now.checked_sub(age));
    match start {
        Some(start) => start,
        None => {
            tracing::warn!("input script: no process start time; seconds count from now");
            now
        }
    }
}

/// The host's input, with the script `LARP_INPUT_SCRIPT` names played on
/// slot 0; the host's alone when it is unset, unreadable or has a bad line.
pub(super) fn wrap(host: Box<dyn Source>) -> Box<dyn Source> {
    let Some(path) = std::env::var_os("LARP_INPUT_SCRIPT").filter(|p| !p.is_empty()) else {
        return host;
    };
    let path = std::path::PathBuf::from(path);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) => {
            tracing::warn!(path = %path.display(), %e, "input script: not read, none is played");
            return host;
        }
    };
    match parse(&text) {
        Ok(steps) => {
            let gate = if std::env::var("LARP_ARC_ROUTE_READY").as_deref() == Ok("1") {
                let Some(gate) = super::arc_route::Story::local() else {
                    tracing::warn!("Arc script: no QA capture directory, script refused");
                    return host;
                };
                Some(gate)
            } else {
                None
            };
            let started = process_start();
            tracing::info!(
                path = %path.display(),
                steps = steps.len(),
                process_age_s = format_args!("{:.1}", started.elapsed().as_secs_f64()),
                "input script: played on pad slot 0, which is connected from now on"
            );
            Box::new(Scripted {
                host,
                started,
                gate,
                origin: None,
                focus_epoch: super::mnk::focus_epoch(),
                pending: steps,
                buttons: 0,
                releases: Vec::new(),
                sticks: [None; 2],
                triggers: [None; 2],
            })
        }
        Err((line, e)) => {
            tracing::warn!(path = %path.display(), line, "input script: refused, none is played: {e}");
            host
        }
    }
}

#[cfg(test)]
mod arc_clock_tests {
    use super::*;

    #[test]
    fn reference_walk_finishes_neutral_and_uses_one_anchor() {
        let steps = parse(include_str!("../../../../../scripts/arc-route-002.txt")).unwrap();
        assert_eq!(steps.len(), 52);
        let mut last = Duration::ZERO;
        let mut sticks = [(0.0, 0.0); 2];
        for step in &steps[2..] {
            let When::AfterFrame(3600, delay) = step.when else { panic!("unexpected clock") };
            let What::Stick(side, x, y) = step.what else { panic!("unexpected action") };
            assert!(delay >= last);
            last = delay;
            sticks[side] = (x, y);
        }
        assert!(last >= Duration::from_secs(120));
        assert_eq!(sticks, [(0.0, 0.0); 2]);
    }

    #[test]
    fn anchored_stick_duration_is_independent_of_frame_rate() {
        for fps in [12, 18, 30, 60] {
            let mut steps = parse("f3600+0ms stick l 0 -1\nf3600+1500ms stick l 0 0").unwrap();
            let at = Duration::from_secs(178);
            for s in &mut steps {
                assert!(!s.when.ready(3599, at));
            }
            assert!(steps[0].when.ready(3601, at));
            assert!(!steps[1].when.ready(3601, at));
            for ms in [100, 1499, 1500] {
                let frame = 3601 + fps * ms / 1000;
                assert_eq!(steps[1].when.ready(frame, at + Duration::from_millis(ms)), ms == 1500);
            }
        }
    }

    #[test]
    fn legacy_steps_and_invalid_anchors() {
        assert_eq!(when("f900"), Ok(When::Frame(900)));
        assert_eq!(when("1.5s"), Ok(When::Seconds(Duration::from_millis(1500))));
        for bad in ["f+5ms", "f90+-1ms", "f90+20", "f90+ms", "f90+1+2ms"] {
            assert_eq!(parse(&format!("f900 press A\n{bad} stick l 1 0")).unwrap_err().0, 2);
        }
    }
}
