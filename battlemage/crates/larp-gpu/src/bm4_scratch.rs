// SPDX-License-Identifier: GPL-3.0-or-later
// Opt-in host-only reuse for sendprep.rs. See scripts/bm4/NOTICE.md.
// No HostList, device resource, borrowed slice, or GPU work escapes planning.
#[derive(Default)]
struct SendScratch {
    written: Vec<(usize, usize)>,
    owners: Vec<(usize, usize, usize)>,
    summaries: Vec<Summary>,
}
impl SendScratch {
    const RETAIN_LIMIT: usize = 512 * 1024;
    fn reset(&mut self) -> bool {
        let mut held = self.written.capacity() * size_of::<(usize, usize)>()
            + self.owners.capacity() * size_of::<(usize, usize, usize)>()
            + self.summaries.capacity() * size_of::<Summary>();
        self.written.clear();
        self.owners.clear();
        for s in &mut self.summaries {
            held += s.reads.capacity() * size_of::<(usize, usize, usize, u8)>()
                + s.writes.capacity() * size_of::<(usize, usize, usize)>()
                + s.title_writes.capacity() * size_of::<(usize, usize)>()
                + s.non_carded_refreshes.capacity() * size_of::<usize>();
            s.weight = 0;
            s.run = false;
            s.reads.clear();
            s.writes.clear();
            s.title_writes.clear();
            s.non_carded_refreshes.clear();
        }
        held <= Self::RETAIN_LIMIT
    }
}
fn plan_reusing(hosts: &[Vec<&super::HostList>]) -> Vec<usize> {
    std::thread_local! {
        static IDLE: std::cell::Cell<Option<SendScratch>> = const { std::cell::Cell::new(None) };
    }
    IDLE.with(|slot| {
        // A nested call gets empty storage. Unwinding drops the local buffers.
        let saved = slot.take();
        super::bm4_lab::reuse_hit(saved.is_some());
        let mut buf = saved.unwrap_or_default();
        {
            let line = super::line();
            buf.written.extend_from_slice(&line.written);
            buf.owners.extend_from_slice(&line.by_copy);
        }
        if buf.summaries.len() < hosts.len() {
            buf.summaries.resize_with(hosts.len(), Summary::default);
        }
        let active = &mut buf.summaries[..hosts.len()];
        for (group, s) in hosts.iter().zip(active.iter_mut()) {
            summarize_into(s, group, Some((&buf.written, &buf.owners)));
        }
        let bounds = plan_bounds(active);
        if buf.reset() {
            slot.set(Some(buf));
        }
        bounds
    })
}
#[cfg(test)]
mod reuse_tests {
    use super::*;
    #[test]
    fn bm4_reuse_drops_history_and_respects_shorter_submissions() {
        let mut s = SendScratch::default();
        s.written.push((1, 2));
        s.owners.push((1, 2, 3));
        s.summaries.resize_with(13, Summary::default);
        for v in &mut s.summaries {
            v.weight = 99;
            v.run = true;
            v.reads.push((2, 3, 4, K_COPY));
            v.writes.push((5, 6, 7));
            v.title_writes.push((8, 9));
            v.non_carded_refreshes.push(10);
        }
        assert!(s.reset());
        assert!(s.written.is_empty() && s.owners.is_empty());
        for u in &s.summaries {
            assert!(
                !u.run
                    && u.weight == 0
                    && u.reads.is_empty()
                    && u.writes.is_empty()
                    && u.title_writes.is_empty()
                    && u.non_carded_refreshes.is_empty()
            );
        }
        for count in [9, 3, 11, 2, 4, 8, 12, 1] {
            let old = &mut s.summaries[..count];
            for x in &mut *old {
                x.weight = 61;
            }
            let oracle: Vec<_> = (0..count)
                .map(|_| Summary {
                    weight: 61,
                    ..Default::default()
                })
                .collect();
            assert_eq!(plan_bounds(&oracle), plan_bounds(old));
            assert!(s.reset());
        }
        s.summaries[12]
            .non_carded_refreshes
            .reserve(SendScratch::RETAIN_LIMIT / size_of::<usize>() + 1);
        assert!(!s.reset());
    }
}
