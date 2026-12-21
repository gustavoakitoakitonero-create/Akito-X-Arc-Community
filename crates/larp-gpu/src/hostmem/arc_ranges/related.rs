//! Correlation of indirect arguments and root GPU addresses with host tags.
//! Record-time ordering is a CPU watermark, not proof of GPU execution.
use super::*;
use std::sync::atomic::{AtomicU64, Ordering};
pub(super) static PUBLISHED: AtomicU64 = AtomicU64::new(0);
pub(crate) fn generation_mark() -> u64 {
    PUBLISHED.load(Ordering::Acquire)
}

#[derive(Debug, PartialEq)]
struct Probe<'a> {
    cmd: usize,
    role: &'a str,
    va: u64,
    len: u64,
    tick: u64,
}

fn probes(detail: &str, done: usize) -> Vec<Probe<'_>> {
    let mut v = Vec::new();
    for part in detail.split("; command ").skip(1) {
        let Some(cmd) = part
            .split_whitespace()
            .next()
            .and_then(|s| s.parse::<usize>().ok())
        else {
            continue;
        };
        if cmd > done || done - cmd > 4 {
            continue;
        }
        let Some(tick) = part
            .split_whitespace()
            .find_map(|s| s.strip_prefix("va_tick=")?.parse::<u64>().ok())
        else {
            continue;
        };
        for token in part.split_whitespace() {
            let Some((role, data)) = token.split_once('=') else {
                continue;
            };
            let (base, len) = if role == "mesh_args" {
                let Some((b, n)) = data.split_once('+') else {
                    continue;
                };
                let Ok(n) = u64::from_str_radix(n.trim_start_matches("0x"), 16) else {
                    continue;
                };
                (b.trim_start_matches("0x"), n)
            } else if matches!(role.as_bytes().first(), Some(b'S' | b'U' | b'C'))
                && role.len() > 1
                && role.as_bytes()[1..].iter().all(u8::is_ascii_digit)
            {
                // Root SRV, UAV or CBV start only. T is a descriptor handle.
                (data, 1)
            } else {
                continue;
            };
            let Ok(va) = u64::from_str_radix(base, 16) else {
                continue;
            };
            if va == 0 || len == 0 || va.checked_add(len - 1).is_none() {
                continue;
            }
            v.push(Probe {
                cmd,
                role,
                va,
                len,
                tick,
            });
        }
    }
    v.sort_by_key(|p| (p.role != "mesh_args", done - p.cmd));
    v.truncate(24);
    v
}

pub(crate) fn report_related(out: &mut impl Write, detail: &str, done: usize) -> io::Result<()> {
    let Some(w) = WATCH.get() else { return Ok(()) };
    correlate(w, out, detail, done)
}
fn correlate(w: &Mutex<Book>, out: &mut impl Write, detail: &str, done: usize) -> io::Result<()> {
    let probes = probes(detail, done);
    if probes.is_empty() {
        return Ok(());
    }
    let Ok(b) = w.try_lock() else {
        return writeln!(out, "va_link unavailable");
    };
    let mut results = Vec::with_capacity(probes.len());
    for p in probes {
        let mut total = 0;
        let mut at_record = 0;
        let mut hits = Vec::with_capacity(6);
        for e in b.live.iter().flatten().chain(b.recent.iter().rev()) {
            let Some(delta) = p.va.checked_sub(e.base).filter(|&n| n < e.width) else {
                continue;
            };
            total += 1;
            let phase = if e.first > p.tick {
                "after"
            } else if e.last != 0 && e.last <= p.tick {
                "before"
            } else {
                at_record += 1;
                "record"
            };
            if hits.len() < 4 || (phase == "record" && hits.len() < 6) {
                hits.push((*e, phase, delta, p.len <= e.width - delta));
            }
        }
        results.push((p, total, at_record, hits));
    }
    drop(b);
    for (p, total, at_record, hits) in results {
        writeln!(
            out,
            "va_link cmd={} {}={:#x}+{} tick={} overlaps={total} at_record={at_record} shown={}",
            p.cmd,
            p.role,
            p.va,
            p.len,
            p.tick,
            hits.len()
        )?;
        for (e, phase, delta, full) in hits {
            writeln!(
                out,
                "  generation={} phase={phase} ticks={}/{} full={full} tag={} {:?}/{:?} heap={:#x}+{:#x} size={:#x} delta={delta:#x} born={} frame={} released={:?}",
                e.id >> 16,
                e.first,
                e.last,
                e.id,
                e.pool,
                e.kind,
                e.heap,
                e.offset,
                e.width,
                e.born,
                e.born_frame,
                e.released
            )?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    const D: &str = "next unconfirmed op 5 [indirect]; command 60 (op 5): mesh_args=0x1004+0xc va_tick=1; command 64 (op 5): mesh_args=0x1000+0xc va_tick=1 S4=1000 K0=1:abcd T1=2000 C2=1004 U3=1008; command 66 (op 5): mesh_args=0x2000+0xc va_tick=4";
    #[test]
    fn evidence_omits_tables_hashes_future_and_wrapping_arguments() {
        let v = probes(D, 64);
        assert_eq!(
            v.iter().map(|p| p.role).collect::<Vec<_>>(),
            ["mesh_args", "mesh_args", "S4", "C2", "U3"]
        );
        assert_eq!(v[0].cmd, 64);
        assert!(
            probes(
                "; command 64 mesh_args=0xffffffffffffffff+0xc va_tick=6",
                64
            )
            .is_empty()
        );
        assert!(probes("; command 64 S3=3000", 64).is_empty());
    }
    #[test]
    fn independent_snapshot_separates_release_reuse_alias_and_overrun() {
        let mut b = Book::new(4, 8);
        let id = b.add(4096, 12, Pool::Copies, Kind::Placed).unwrap();
        b.release(id.get());
        b.add(4096, 32, Pool::Bind, Kind::Alias).unwrap();
        b.add(4096, 32, Pool::Bind, Kind::BackingHeap).unwrap();
        let w = Mutex::new(b);
        let mut bytes = vec![];
        correlate(&w, &mut bytes, D, 64).unwrap();
        let s = String::from_utf8(bytes).unwrap();
        assert!(s.contains("overlaps=3 at_record=1"));
        assert!(s.contains("generation=1 phase=record ticks=1/2 full=false"));
        assert!(s.contains("generation=2 phase=after"));
        assert!(s.contains("generation=3 phase=after"));
        let _guard = w.lock().unwrap();
        let mut bytes = vec![];
        correlate(&w, &mut bytes, D, 64).unwrap();
        assert_eq!(bytes, b"va_link unavailable\n");
    }
}
