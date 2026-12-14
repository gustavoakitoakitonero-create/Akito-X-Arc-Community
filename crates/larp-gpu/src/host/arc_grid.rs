//! Sample existing compute markers at queue submission, not pipeline creation.
//! The present clock is a window, not proof of scanout or GPU execution.
use super::HostList;
use std::sync::{
    OnceLock,
    atomic::{AtomicUsize, Ordering},
};

pub(super) fn parse(raw: &str) -> Option<Vec<u64>> {
    let mut windows = Vec::new();
    for item in raw.split(',') {
        let n = item.trim().parse::<u64>().ok()?;
        if n == 0 || windows.len() == 12 {
            return None;
        }
        windows.push(n);
    }
    windows.sort_unstable();
    windows.dedup();
    Some(windows)
}

fn windows() -> &'static [u64] {
    static WINDOWS: OnceLock<Vec<u64>> = OnceLock::new();
    WINDOWS.get_or_init(|| {
        let Ok(raw) = std::env::var("LARP_ARC_GRID_WINDOWS") else {
            return Vec::new();
        };
        if super::compute_trace()
            && let Some(w) = parse(&raw)
        {
            tracing::info!(
                ?w,
                "Arc dispatch windows by next present, compute markers only"
            );
            return w;
        }
        tracing::warn!(
            "Arc dispatch windows require compute DRED and 1..12 positive frame numbers"
        );
        Vec::new()
    })
}

pub(crate) fn label(
    mut text: String,
    p: &crate::pipeline::host::HostPipeline,
    threads: bool,
) -> String {
    if !windows().is_empty()
        && let Some(stage) = p.stages.first()
    {
        use std::fmt::Write;
        let shader = stage.translated();
        let dims = shader
            .threads
            .map(|[x, y, z]| format!("{x}x{y}x{z}"))
            .unwrap_or_else(|| "unknown".into());
        let _ = write!(
            text,
            " cs={} guest_group={dims} replaced={} fallback={} stores_images={} counted_in_threads={threads}",
            stage.shader.hash, shader.replaced, stage.fallback, shader.stores_images
        );
    }
    text
}

fn compute(text: &str) -> bool {
    (text.starts_with("dispatch ") && text.contains(" groups=")
        || text.starts_with("indirect ") && text.contains(" kind=2 "))
        && text.contains(" cs=")
}

pub(super) fn sent(runs: &[&HostList], number: u64, queue: usize, end_fence: u64, queued: bool) {
    let selected = windows();
    if selected.is_empty() {
        return;
    }
    let window = crate::queue::presented().saturating_add(1);
    if selected.binary_search(&window).is_err() {
        return;
    }
    static EVENTS: AtomicUsize = AtomicUsize::new(0);
    const MAX: usize = 16000;
    for (slot, list) in runs.iter().enumerate() {
        if super::arc_args::hdr::enabled() {
            tracing::info!(window, submission=number, queue, slot, list=list.id(), "Arc HDR order");
        }
        let notes = list.notes.lock().unwrap_or_else(|e| e.into_inner());
        for (ordinal, (label, _)) in notes.iter().enumerate() {
            if !compute(label) {
                continue;
            }
            let n = EVENTS.fetch_add(1, Ordering::Relaxed);
            if n == MAX {
                tracing::warn!("Arc dispatch window truncated");
            }
            if n >= MAX {
                return;
            }
            tracing::info!(
                "Arc grid submit window={window} submission={number} queue={} end_fence={end_fence} queued={queued} slot={slot} list={} marker={ordinal} {label}",
                crate::queues::name(queue),
                list.id()
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn arc_windows_are_bounded_and_exact() {
        assert_eq!(parse(" 7,3,7 "), Some(vec![3, 7]));
        for s in ["", "0", "1,-2", "3,", "1,2,3,4,5,6,7,8,9,10,11,12,13"] {
            assert!(parse(s).is_none());
        }
    }
    #[test]
    fn arc_windows_do_not_infer_indirect_dimensions() {
        assert!(compute("dispatch prog groups=35x20x1 cs=a"));
        assert!(compute("indirect prog kind=2 max=1 stride=12 cs=b"));
        for s in [
            "dispatch prog groups=1x1x1",
            "indirect prog kind=20 max=1 cs=b",
            "indirect.check tag=x cs=c",
            "indirect prog kind=10 max=1 cs=d",
        ] {
            assert!(!compute(s));
        }
    }
}
