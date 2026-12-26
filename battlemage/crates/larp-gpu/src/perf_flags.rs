//! Environment-variable feature flags for GPU CPU-overhead optimizations.
//! Every optimization defaults to ON; set `<FLAG>=0` or `<FLAG>=off` to
//! disable it for A/B testing without rebuilding.

use std::sync::OnceLock;

#[inline]
pub(crate) fn env_bool(cell: &OnceLock<bool>, var: &str, label: &str) -> bool {
    *cell.get_or_init(|| {
        let on = flag_on(std::env::var_os(var).as_deref());
        tracing::info!(on, "perf: {label} ({var})");
        on
    })
}

/// Whether a flag's value leaves its optimization on: unset, or anything but
/// `0` / `off`. The value is trimmed first: `set LARP_OPT_COPY_BATCH=0 ` in a
/// `.cmd` keeps the space, and the switch must still turn the path off.
fn flag_on(value: Option<&std::ffi::OsStr>) -> bool {
    value
        .and_then(|v| v.to_str())
        .map(str::trim)
        .is_none_or(|v| v != "0" && !v.eq_ignore_ascii_case("off"))
}

/// Bitmask constants for `LARP_COPY_ENGINE`.
const COPY_ENGINE_MIPS: u8 = 1;
const COPY_ENGINE_BACK: u8 = 2;
const COPY_ENGINE_EARLY: u8 = 4;

/// Tests: 1 off, 2 all (`mips | back`), 3 early (`mips | early`), 4 mips, 5 back, 0 env.
#[cfg(test)]
pub(crate) static COPY_ENGINE_TEST: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// Parses `LARP_COPY_ENGINE` for a host that is (or is not) native Windows Intel:
/// - `0` / `off`: disabled (0)
/// - `mips` / `1` / `on`: mip handles' unused textures on the copy queue (bit 1)
/// - `back`: copies back behind the lists on a dedicated copy queue (bit 2)
/// - `all`: `mips | back` (bits 1 | 2)
/// - `early`: `mips | early` (bits 1 | 4)
/// - unset / empty / unknown: `early` (bits 1 | 4) on native Windows Intel
///   (`is_intel() && !on_wine()`), disabled (0) on NVIDIA/AMD/Wine.
fn copy_engine_bits_for(value: Option<&std::ffi::OsStr>, is_native_intel: bool) -> u8 {
    match value.and_then(|v| v.to_str()).map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        Some("0") | Some("off") => 0,
        Some("back") => COPY_ENGINE_BACK,
        Some("all") => COPY_ENGINE_MIPS | COPY_ENGINE_BACK,
        Some("early") => COPY_ENGINE_MIPS | COPY_ENGINE_EARLY,
        Some("full") => COPY_ENGINE_MIPS | COPY_ENGINE_EARLY | COPY_ENGINE_BACK,
        Some("mips") | Some("1") | Some("on") => COPY_ENGINE_MIPS,
        _ if is_native_intel => COPY_ENGINE_MIPS | COPY_ENGINE_EARLY,
        _ => 0,
    }
}

/// `LARP_COPY_ENGINE`: parses the env var once, falling back to the host's
/// native Windows Intel default when unset/empty so querying before adapter
/// discovery cannot freeze the default to 0.
fn copy_engine_bits() -> u8 {
    #[cfg(test)]
    match COPY_ENGINE_TEST.load(std::sync::atomic::Ordering::Relaxed) {
        1 => return 0,
        2 => return COPY_ENGINE_MIPS | COPY_ENGINE_BACK,
        3 => return COPY_ENGINE_MIPS | COPY_ENGINE_EARLY,
        4 => return COPY_ENGINE_MIPS,
        5 => return COPY_ENGINE_BACK,
        _ => {}
    }
    static EXPLICIT: OnceLock<Option<u8>> = OnceLock::new();
    let explicit = *EXPLICIT.get_or_init(|| {
        let raw = std::env::var_os("LARP_COPY_ENGINE")?;
        let text = raw.to_str()?.trim();
        if text.is_empty() {
            return None;
        }
        let bits = copy_engine_bits_for(Some(raw.as_os_str()), false);
        tracing::info!(
            value = text,
            mips = bits & COPY_ENGINE_MIPS != 0,
            back = bits & COPY_ENGINE_BACK != 0,
            early = bits & COPY_ENGINE_EARLY != 0,
            "perf: copy engine override (LARP_COPY_ENGINE)"
        );
        Some(bits)
    });
    if let Some(bits) = explicit {
        return bits;
    }
    let intel = crate::host::is_intel();
    let bits = copy_engine_bits_for(None, intel);
    static LOGGED_DEFAULT: OnceLock<u8> = OnceLock::new();
    if intel {
        let _ = LOGGED_DEFAULT.get_or_init(|| {
            tracing::info!(
                mips = bits & COPY_ENGINE_MIPS != 0,
                back = bits & COPY_ENGINE_BACK != 0,
                early = bits & COPY_ENGINE_EARLY != 0,
                "perf: copy engine default (LARP_COPY_ENGINE=early on native Windows Intel; 0/off disables)"
            );
            bits
        });
    }
    bits
}

/// Any work on the copy engine ([`copy_engine_bits`]).
#[inline]
pub(crate) fn copy_engine() -> bool {
    copy_engine_bits() != 0
}

/// The mip handles' uploads into unused textures on the copy queue ([`copy_engine_bits`]).
#[inline]
pub(crate) fn copy_engine_mips() -> bool {
    copy_engine_bits() & COPY_ENGINE_MIPS != 0
}

/// The mip uploads sent at the end of the submission before the one that
/// takes them (`LARP_COPY_ENGINE=early`, [`copy_engine_bits`]).
#[inline]
pub(crate) fn copy_engine_early() -> bool {
    copy_engine_bits() & COPY_ENGINE_EARLY != 0
}

/// The copies back's texture copies through a copy queue ([`copy_engine_bits`]).
#[inline]
pub(crate) fn copy_engine_back() -> bool {
    copy_engine_bits() & COPY_ENGINE_BACK != 0
}

#[inline]
pub(crate) fn fast_heap_tables() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "LARP_FAST_HEAP_TABLES", "fast heap table cache")
}

#[inline]
pub(crate) fn opt_copy_batch() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "LARP_OPT_COPY_BATCH", "copy-upload batching & coalescing")
}

#[inline]
pub(crate) fn opt_view_mirror() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "LARP_OPT_VIEW_MIRROR", "descriptor view mirror fast path")
}

#[inline]
pub(crate) fn opt_list_reuse() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "LARP_OPT_LIST_REUSE", "command-list reset/recycle fast path")
}

#[inline]
pub(crate) fn opt_release_held() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(
        &ON,
        "LARP_OPT_RELEASE_HELD",
        "non-blocking release_held + bounded COM reaper",
    )
}

/// Whether to install the title's native fence wait detour on supported builds.
pub fn opt_fence_wait() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(&ON, "LARP_OPT_FENCE_WAIT", "title fence wait")
}

#[inline]
pub(crate) fn opt_skip_untouched_lists() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    env_bool(
        &ON,
        "LARP_OPT_SKIP_UNTOUCHED_LISTS",
        "skip submitting untouched title command lists",
    )
}

#[cfg(test)]
mod tests {
    use super::flag_on;
    use std::ffi::OsStr;

    #[test]
    fn unset_or_other_values_leave_the_optimization_on() {
        assert!(flag_on(None));
        assert!(flag_on(Some(OsStr::new("1"))));
        assert!(flag_on(Some(OsStr::new("on"))));
        assert!(flag_on(Some(OsStr::new(""))));
    }

    #[test]
    fn zero_or_off_turn_it_off_even_with_spaces() {
        for v in ["0", "off", "OFF", "Off", "0 ", " 0", "off ", "\t0\r\n"] {
            assert!(
                !flag_on(Some(OsStr::new(v))),
                "{v:?} should turn the flag off"
            );
        }
    }

    #[test]
    fn copy_engine_defaults_early_on_native_intel_and_off_elsewhere() {
        use super::{COPY_ENGINE_BACK, COPY_ENGINE_EARLY, COPY_ENGINE_MIPS, copy_engine_bits_for};
        assert_eq!(copy_engine_bits_for(None, true), COPY_ENGINE_MIPS | COPY_ENGINE_EARLY);
        assert_eq!(copy_engine_bits_for(Some(OsStr::new("")), true), COPY_ENGINE_MIPS | COPY_ENGINE_EARLY);
        assert_eq!(copy_engine_bits_for(None, false), 0);
        assert_eq!(copy_engine_bits_for(Some(OsStr::new("")), false), 0);
        for off in ["0", "off", "OFF", " 0 "] {
            assert_eq!(copy_engine_bits_for(Some(OsStr::new(off)), true), 0, "{off:?}");
            assert_eq!(copy_engine_bits_for(Some(OsStr::new(off)), false), 0, "{off:?}");
        }
        assert_eq!(copy_engine_bits_for(Some(OsStr::new("mips")), false), COPY_ENGINE_MIPS);
        assert_eq!(copy_engine_bits_for(Some(OsStr::new("1")), false), COPY_ENGINE_MIPS);
        assert_eq!(copy_engine_bits_for(Some(OsStr::new("on")), false), COPY_ENGINE_MIPS);
        assert_eq!(copy_engine_bits_for(Some(OsStr::new("back")), false), COPY_ENGINE_BACK);
        assert_eq!(
            copy_engine_bits_for(Some(OsStr::new("all")), false),
            COPY_ENGINE_MIPS | COPY_ENGINE_BACK
        );
        assert_eq!(
            copy_engine_bits_for(Some(OsStr::new("early")), false),
            COPY_ENGINE_MIPS | COPY_ENGINE_EARLY
        );
        assert_eq!(
            copy_engine_bits_for(Some(OsStr::new("full")), false),
            COPY_ENGINE_MIPS | COPY_ENGINE_EARLY | COPY_ENGINE_BACK
        );
    }
}


/// Opt-in boolean parser: only `1`/`on`/`true`/`yes` enable; unset/0/off/unknown stay off.
fn bm4_opt_in_bool(value: Option<&std::ffi::OsStr>) -> bool {
    value
        .and_then(|v| v.to_str())
        .map(larp_core::switch::unquoted)
        .is_some_and(|s| matches!(s.to_ascii_lowercase().as_str(), "1" | "on" | "true" | "yes"))
}

/// Opt-in draw/descriptor bind fast paths (`LARP_OPT_DRAW_BIND`, default off, #216).
#[inline]
pub(crate) fn opt_draw_bind() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = bm4_opt_in_bool(std::env::var_os("LARP_OPT_DRAW_BIND").as_deref());
        tracing::info!(on, "W18 perf: draw/descriptor bind fast paths (LARP_OPT_DRAW_BIND)");
        on
    })
}

/// Opt-in HIGHEST priority for title recording threads (`LARP_OPT_RECORD_PRIORITY`, default off, #6004).
pub(crate) fn opt_record_priority() -> u8 {
    static MODE: OnceLock<u8> = OnceLock::new();
    *MODE.get_or_init(|| {
        let mode = record_priority_mode(std::env::var_os("LARP_OPT_RECORD_PRIORITY").as_deref());
        tracing::info!(mode, "W18 perf: title recording threads at HIGHEST priority (LARP_OPT_RECORD_PRIORITY)");
        mode
    })
}

fn record_priority_mode(value: Option<&std::ffi::OsStr>) -> u8 {
    match larp_core::switch::word_in("LARP_OPT_RECORD_PRIORITY", value, &["0", "off", "1", "on"]) {
        Some("1" | "on") => 1,
        _ => 0,
    }
}

/// Opt-in BarrierX pure-read skip after full barrier (`AKITO_BM4_BARRIER_SKIP`, default off, #211).
#[inline]
pub(crate) fn opt_barrier_skip() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = bm4_opt_in_bool(std::env::var_os("AKITO_BM4_BARRIER_SKIP").as_deref());
        tracing::info!(on, "W18 perf: BarrierX pure-read elision after FULL (AKITO_BM4_BARRIER_SKIP)");
        on
    })
}

/// Opt-in drained heapfeed queue reuse (`AKITO_BM4_FEED_REUSE`, default off, 6cc916f88).
#[inline]
pub(crate) fn opt_feed_reuse() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = bm4_opt_in_bool(std::env::var_os("AKITO_BM4_FEED_REUSE").as_deref());
        tracing::info!(on, "W18 perf: drained heapfeed queue SPARE reuse (AKITO_BM4_FEED_REUSE)");
        on
    })
}

#[cfg(test)]
mod bm4_w18_flag_tests {
    use super::{bm4_opt_in_bool, record_priority_mode};
    use std::ffi::OsStr;

    #[test]
    fn w18_flags_default_off_and_opt_in() {
        assert!(!bm4_opt_in_bool(None));
        for off in ["", " ", "0", "off", "false", "no", "garbage", "2"] {
            assert!(!bm4_opt_in_bool(Some(OsStr::new(off))), "{off:?}");
        }
        for on in ["1", " 1 ", "on", "ON", "true", "yes", "\"1\""] {
            assert!(bm4_opt_in_bool(Some(OsStr::new(on))), "{on:?}");
        }
        assert_eq!(record_priority_mode(None), 0);
        assert_eq!(record_priority_mode(Some(OsStr::new("0"))), 0);
        assert_eq!(record_priority_mode(Some(OsStr::new("off"))), 0);
        assert_eq!(record_priority_mode(Some(OsStr::new("1"))), 1);
        assert_eq!(record_priority_mode(Some(OsStr::new(" on "))), 1);
    }
}
