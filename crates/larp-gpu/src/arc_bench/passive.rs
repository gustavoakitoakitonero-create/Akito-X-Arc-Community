// SPDX-License-Identifier: GPL-3.0-or-later
//! Optional QA.9 manual routes without controller injection, screen probes
//! or a focus change. Each Play gets a new directory from the launcher.
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct Requests {
    consumed: u8,
    last: Option<Instant>,
}

impl Requests {
    pub(super) fn poll(&mut self) -> Option<u8> {
        static ROOT: OnceLock<Option<PathBuf>> = OnceLock::new();
        let dir = ROOT
            .get_or_init(|| {
                let root = PathBuf::from(std::env::var_os("LARP_ARC_BENCH_DIR")?);
                (root.is_absolute() && root.starts_with("C:/")).then_some(root)
            })
            .as_ref()?;
        self.take(dir, Instant::now())
    }

    fn take(&mut self, dir: &Path, now: Instant) -> Option<u8> {
        if self.consumed >= 3
            || self
                .last
                .is_some_and(|last| now.duration_since(last) < Duration::from_millis(500))
        {
            return None;
        }
        self.last = Some(now);
        let next = self.consumed + 1;
        let marker = dir.join(format!("arc-run-{next}.request"));
        let meta = std::fs::symlink_metadata(marker).ok()?;
        if !meta.is_file() || meta.len() != 0 {
            return None;
        }
        self.consumed = next;
        Some(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn vk04_passive_requests_are_sequential_single_use_and_bounded() {
        let mut r = Requests::default();
        let dir = std::env::temp_dir().join(format!(
            "arc-run-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&dir).unwrap();
        let start = Instant::now();
        let sec = |i| start + Duration::from_secs(i);
        let file = |n| dir.join(format!("arc-run-{n}.request"));
        std::fs::write(file(2), []).unwrap();
        assert_eq!(r.take(&dir, sec(0)), None);
        std::fs::write(file(1), [1]).unwrap();
        assert_eq!(r.take(&dir, sec(1)), None);
        std::fs::write(file(1), []).unwrap();
        assert_eq!(r.take(&dir, sec(1)), None);
        assert_eq!(r.take(&dir, sec(2)), Some(1));
        assert_eq!(r.take(&dir, sec(3)), Some(2));
        assert_eq!(r.take(&dir, sec(4)), None);
        std::fs::create_dir(file(3)).unwrap();
        assert_eq!(r.take(&dir, sec(5)), None);
        std::fs::remove_dir(file(3)).unwrap();
        std::fs::write(file(3), []).unwrap();
        std::fs::write(file(4), []).unwrap();
        assert_eq!(r.take(&dir, sec(6)), Some(3));
        assert_eq!(r.take(&dir, sec(7)), None);
        for i in 1..=4 {
            std::fs::remove_file(file(i)).unwrap();
        }
        std::fs::remove_dir(dir).unwrap();
    }
}
