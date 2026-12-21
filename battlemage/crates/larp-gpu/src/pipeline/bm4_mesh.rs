// SPDX-License-Identifier: GPL-3.0-or-later
//! Scoped first-use checks on previously blocking mesh PSOs. We consume only
//! local title keys. All creation, validation and lifetime rules remain in make.
use super::{Attempt, Pending};
use std::sync::OnceLock;

struct Watch {
    keys: Vec<String>,
    repair: bool,
}

fn parse(input: &str) -> Option<Watch> {
    let (mode, keys) = input.split_once(':')?;
    let repair = match mode {
        "watch" => false,
        "retain" => true,
        _ => return None,
    };
    let mut list = Vec::new();
    for k in keys.split(',') {
        if k.len() != 32
            || !k
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            || list.len() == 8
            || list.iter().any(|stored| stored == k)
        {
            return None;
        }
        list.push(k.to_owned());
    }
    Some(Watch { keys: list, repair })
}

static WATCH: OnceLock<Option<Watch>> = OnceLock::new();

pub(super) fn configure() {
    WATCH.get_or_init(|| {
        let value = std::env::var("AKITO_BM4_MESH_PSO").ok()?;
        let data = parse(&value)?;
        tracing::info!(
            count = data.keys.len(),
            repair = data.repair,
            "BM4 mesh watch"
        );
        Some(data)
    });
}

fn selected(p: &Pending) -> Option<&'static Watch> {
    let watch = WATCH.get()?.as_ref()?;
    if p.base.is_none()
        && watch.keys.iter().any(|key| key == p.key())
        && p.shaders.iter().any(|s| s.stage == "mesh")
        && crate::host::is_intel()
        && crate::host::host_device_id() == 0xe20b
    {
        return Some(watch);
    }
    None
}

fn admit(repair: bool, loading: bool, enabled: bool, low: bool, drawn: bool) -> bool {
    repair && loading && enabled && !low && !drawn
}

// This never bypasses release_if_unasked, the second headroom check,
// the opt-out for drawn pipelines or the driver's blob verification.
pub(super) fn missing_drawn(p: &Pending, drawn: bool, low: bool) -> bool {
    use std::sync::atomic::Ordering::Relaxed;
    let Some(w) = selected(p) else { return false };
    let loading = !super::PHASES_DONE.load(Relaxed);
    let repair = admit(
        w.repair,
        loading,
        super::keep_drawn_pipelines_enabled(),
        low,
        drawn,
    );
    tracing::info!(pso=%p.key(),loading,drawn,low,repair,"BM4 mesh candidate");
    repair
}

pub(super) fn published(p: &Pending) {
    if selected(p).is_none() {
        return;
    }
    use std::sync::atomic::Ordering::Relaxed;
    let (blob, cached, cold) = {
        let a: std::sync::MutexGuard<'_, Attempt> = p.attempt();
        let us = a.stages(
            a.start.unwrap_or_else(std::time::Instant::now),
            a.published.unwrap_or_else(std::time::Instant::now),
        );
        (
            a.trace.blob.unwrap_or("absent"),
            us[super::Stage::Cached as usize],
            us[super::Stage::Uncached as usize],
        )
    };
    tracing::info!(pso=%p.key(),ok=p.made.get().is_some_and(Option::is_some),loading=!super::PHASES_DONE.load(Relaxed),blob,cached_us=cached,cold_us=cold,"BM4 mesh published");
}

pub(super) fn requested(p: &Pending, frame: u64) {
    if selected(p).is_some() {
        tracing::info!(pso=%p.key(),frame,ready=p.made.get().is_some_and(Option::is_some),"BM4 mesh first draw");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bm4_mesh_bad_keys_fail_closed() {
        let valid = "0123456789abcdef".repeat(2);
        for bad in ["watch:", "retain:xyz", "unlimited:a", "retain:../../file"] {
            assert!(parse(bad).is_none());
        }
        assert!(parse(&format!("watch:{valid},{valid}")).is_none());
        assert!(!parse(&format!("watch:{valid}")).unwrap().repair);
        assert!(parse(&format!("retain:{valid}")).unwrap().repair);
        let many = (0..9).map(|i| format!("{i:032x}")).collect::<Vec<_>>();
        assert!(parse(&format!("retain:{}", many.join(","))).is_none());
    }
    #[test]
    fn bm4_mesh_admission_requires_all_guards() {
        for f in 0..32 {
            assert_eq!(
                admit(f & 1 != 0, f & 2 != 0, f & 4 != 0, f & 8 != 0, f & 16 != 0),
                f == 7
            );
        }
    }
}
