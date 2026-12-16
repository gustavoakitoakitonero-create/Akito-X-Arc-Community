//! Local QA input. The benchmark walk uses only sticks. The separate,
//! opt-in story path can issue one bounded virtual-pad pulse per observation.
use super::{KeyState, PadState, f10_open, host};
use std::{
    path::PathBuf,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

// Opt-in offline story QA, using only the title's virtual pad. Test cases are
// issued one at a time, following a review of a rendered frame. Never replay a
// stale step or defer a blocked confirmation until the scene has changed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Step {
    Advance,
    Walk,
    Cancel,
    Pulse(PadState, u16),
}

fn pulse(name: &str) -> Option<Step> {
    let mut p = PadState::default();
    let ms = match name {
        "forward" => {
            p.left_y = 0.84;
            1650
        }
        "jog" => {
            p.left_y = 1.;
            p.buttons = super::A;
            1800
        }
        "backward" => {
            p.left_y = -0.76;
            1050
        }
        "left" => {
            p.left_x = -0.88;
            1100
        }
        "right" => {
            p.left_x = 0.88;
            1100
        }
        "look-left" => {
            p.right_x = -0.60;
            525
        }
        "look-right" => {
            p.right_x = 0.60;
            525
        }
        "look-up" => {
            p.right_y = 0.42;
            295
        }
        "look-down" => {
            p.right_y = -0.42;
            295
        }
        "vehicle" => {
            p.buttons = super::Y;
            280
        }
        "drive" => {
            p.right_trigger = 0.53;
            1200
        }
        "steer-left" | "steer-right" => {
            p.left_x = if name == "steer-left" { -0.48 } else { 0.48 };
            p.right_trigger = 0.35;
            700
        }
        "brake" => {
            p.left_trigger = 0.5;
            545
        }
        "pause" => {
            p.buttons = super::MENU;
            140
        }
        "back" => {
            p.buttons = super::B;
            155
        }
        "up" => {
            p.buttons = super::UP;
            150
        }
        "down" => {
            p.buttons = super::DOWN;
            150
        }
        _ => return None,
    };
    Some(Step::Pulse(p, ms))
}

pub(super) struct Story {
    directory: PathBuf,
    next: u8,
    poll: Instant,
    release: Option<(Instant, PadState)>,
    guided: bool,
    suspended: bool,
}

impl Story {
    fn open() -> Option<Mutex<Self>> {
        if std::env::var("LARP_ARC_STORY_TEST").as_deref() != Ok("1")
            || std::env::var_os("LARP_INPUT_SCRIPT").is_some()
        {
            return None;
        }
        Self::local().map(Mutex::new)
    }

    pub(super) fn local() -> Option<Self> {
        let directory = PathBuf::from(std::env::var_os("LARP_CAPTURE")?);
        if !directory.is_absolute() || !directory.is_dir() {
            return None;
        }
        tracing::info!(pid = std::process::id(), "Arc story: offline test ready");
        Some(Self {
            directory,
            next: 1,
            poll: Instant::now(),
            release: None,
            guided: std::env::var("LARP_ARC_GUIDED_QA").as_deref() == Ok("1"),
            suspended: false,
        })
    }

    pub(super) fn take(&mut self, now: Instant) -> Option<Step> {
        if self.suspended || self.next > (if self.guided { 240 } else { 24 }) || now < self.poll {
            return None;
        }
        self.poll = now + Duration::from_millis(200);
        let path = self.directory.join(format!(
            "story-{}-{:02}.step",
            std::process::id(),
            self.next
        ));
        let meta = std::fs::symlink_metadata(&path).ok()?;
        self.next += 1;
        if !meta.is_file()
            || meta.len() > 16
            || meta.modified().ok()?.elapsed().ok()? > Duration::from_secs(2)
        {
            tracing::warn!("Arc story: rejected stale or invalid step");
            return None;
        }
        match std::fs::read_to_string(path).ok()?.trim() {
            "advance" => Some(Step::Advance),
            "walk" if !self.guided => Some(Step::Walk),
            "cancel" => Some(Step::Cancel),
            name if self.guided => pulse(name),
            _ => None,
        }
    }
}

fn story(mut pad: PadState, keys: &[KeyState]) -> PadState {
    static STORY: OnceLock<Option<Mutex<Story>>> = OnceLock::new();
    let Some(session) = STORY.get_or_init(Story::open) else {
        return pad;
    };
    let mut state = session.lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();
    if state.suspended {
        return pad;
    }
    if state.guided && (pad.pressed() || !keys.is_empty() || f10_open()) {
        state.suspended = true;
        state.release = None;
        tracing::info!("Arc story: manual input, guided QA suspended");
        return pad;
    }
    if state.release.is_some_and(|(end, _)| now >= end) {
        state.release = None;
    }
    let step = state.take(now);
    if step.is_none() && state.release.is_none() {
        return pad;
    }
    let focus = host::focused();
    let holding = larp_gpu::pipeline::holding_input();
    let busy = pad.pressed() || !keys.is_empty() || f10_open();
    if step == Some(Step::Cancel) || !focus || holding || busy {
        state.release = None;
        if step == Some(Step::Cancel) {
            larp_gpu::arc_bench::cancel_route();
        }
        tracing::info!(?step, focus, holding, busy, "Arc story: step cancelled");
        return pad;
    }
    if let Some(step) = step {
        if state.release.is_some() || (state.guided && larp_gpu::arc_bench::route_time().is_some())
        {
            state.release = None;
            tracing::warn!("Arc story: rejected overlapping pulse");
            return pad;
        }
        tracing::info!(
            ?step,
            frame = larp_gpu::frame::current(),
            "Arc story: virtual pad test"
        );
        match step {
            Step::Advance if larp_gpu::arc_bench::route_time().is_none() => {
                state.release = Some((
                    now + Duration::from_millis(150),
                    PadState {
                        buttons: super::A,
                        ..Default::default()
                    },
                ));
            }
            Step::Pulse(value, ms) if state.guided => {
                state.release = Some((now + Duration::from_millis(ms.into()), value))
            }
            Step::Walk if state.release.is_none() => larp_gpu::arc_bench::toggle(true, false),
            _ => {}
        }
    }
    if let Some((_, pulse)) = state.release {
        if state.guided {
            return pulse;
        }
        pad.buttons |= pulse.buttons;
    }
    pad
}

fn segment(us: u64) -> PadState {
    let (left_x, left_y, right_x) = match us / 1_000_000 {
        0..=19 => (0.0, 0.78, 0.0),
        20..=24 => (0.35, 0.45, 0.30),
        25..=44 => (0.0, 0.80, 0.0),
        45..=49 => (-0.40, 0.40, -0.30),
        50..=69 => (0.0, 0.78, 0.0),
        70..=74 => (-0.40, 0.40, -0.30),
        75..=94 => (0.0, 0.78, 0.0),
        95..=99 => (0.35, 0.45, 0.30),
        100..=118 => (0.0, 0.78, 0.0),
        _ => return PadState::default(),
    };
    PadState {
        left_x,
        left_y,
        right_x,
        ..Default::default()
    }
}

pub(super) fn apply(pad: PadState, keys: &[KeyState]) -> PadState {
    let pad = story(pad, keys);
    let Some(us) = larp_gpu::arc_bench::route_time() else {
        return pad;
    };
    if pad.pressed() || !keys.is_empty() || f10_open() || !host::focused() {
        larp_gpu::arc_bench::cancel_route();
        return pad;
    }
    segment(us)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arc_story_steps_are_single_use_and_bounded() {
        let pid = std::process::id();
        let now = Instant::now();
        let dir = std::env::temp_dir().join(format!(
            "arc-test-{pid}-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&dir).unwrap();
        let mut s = Story {
            directory: dir.clone(),
            next: 1,
            poll: now,
            release: None,
            guided: false,
            suspended: false,
        };
        assert_eq!(s.take(now), None);
        for (n, cmd, expected) in [
            (1, "advance", Some(Step::Advance)),
            (2, "unknown", None),
            (3, "walk", Some(Step::Walk)),
            (4, "cancel", Some(Step::Cancel)),
        ] {
            let path = dir.join(format!("story-{pid}-{n:02}.step"));
            std::fs::write(&path, cmd).unwrap();
            let at = now + Duration::from_secs(n);
            assert_eq!(s.take(at), expected);
            assert_eq!(s.take(at + Duration::from_millis(250)), None);
            std::fs::remove_file(path).unwrap();
        }
        s.next = 25;
        assert_eq!(s.take(now + Duration::from_secs(30)), None);
        s.guided = true;
        let path = dir.join(format!("story-{pid}-25.step"));
        std::fs::write(&path, "forward").unwrap();
        assert_eq!(s.take(now + Duration::from_secs(31)), pulse("forward"));
        assert_eq!(s.take(now + Duration::from_secs(32)), None);
        std::fs::remove_file(path).unwrap();
        s.suspended = true;
        assert_eq!(s.take(now + Duration::from_secs(33)), None);
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn guided_steps_are_short_explicit_and_bounded() {
        for action in [
            "forward",
            "jog",
            "left",
            "right",
            "backward",
            "look-left",
            "look-right",
            "look-up",
            "look-down",
            "vehicle",
            "drive",
            "steer-left",
            "steer-right",
            "brake",
            "pause",
            "back",
            "up",
            "down",
        ] {
            let Some(Step::Pulse(p, ms)) = pulse(action) else {
                panic!("missing {action}")
            };
            assert!(ms > 0 && ms <= 1800);
            assert!(p.left_x.hypot(p.left_y) <= 1.0 && p.right_x.hypot(p.right_y) <= 1.0);
            assert!(
                (0.0..=1.0).contains(&p.right_trigger) && (0.0..=1.0).contains(&p.left_trigger)
            );
            assert!(p.pressed());
        }
        assert_eq!(pulse("walk"), None);
        assert_eq!(pulse("forward,drive"), None);
    }

    #[test]
    fn arc_route_uses_only_sticks_and_releases_them() {
        for hz in [30, 60, 144] {
            let mut turns = [false; 2];
            for tick in 0..120 * hz {
                let p = segment(tick * 1_000_000 / hz);
                assert_eq!((p.buttons, p.left_trigger, p.right_trigger), (0, 0., 0.));
                assert!(p.left_x.hypot(p.left_y) <= 1.0);
                turns[0] |= p.right_x > 0.;
                turns[1] |= p.right_x < 0.;
            }
            assert_eq!(turns, [true, true]);
        }
        assert_eq!(segment(119_000_000), PadState::default());
        assert_eq!(segment(u64::MAX), PadState::default());
    }
}
