// SPDX-License-Identifier: GPL-3.0-or-later
//! Local adaptation of the crash-scoping idea in Battlemage Unified,
//! v0.6.1-test, 7fd187b, apps/larp-launcher/src-tauri/src/doctor.rs.
//! Only read compact records produced for this child. Never upload, restart,
//! switch a preset or diagnose a shader from its presence on a queue.
use std::{fs, io::Read, path::Path};

fn read(path: &Path, cap: u64) -> Option<String> {
    let m = fs::symlink_metadata(path).ok()?;
    if !m.is_file() || m.len() > cap {
        return None;
    }
    let mut data = String::new();
    fs::File::open(path)
        .ok()?
        .take(cap + 1)
        .read_to_string(&mut data)
        .ok()?;
    (data.len() as u64 <= cap && data.ends_with('\n')).then_some(data)
}

fn field<'a>(s: &'a str, k: &str) -> Option<&'a str> {
    let mut values = s.split_ascii_whitespace().filter_map(|p| p.strip_prefix(k));
    let x = values.next()?;
    (values.next().is_none()).then_some(x)
}

fn number(s: &str, k: &str) -> Option<u64> {
    field(s, k)?.parse().ok()
}

fn progress(s: &str, pid: u32, frame: u64) -> Option<(usize, usize, usize)> {
    let mut lines = s.lines();
    let head = lines.next()?;
    if !head.starts_with("list-end-v1 ")
        || number(head, "pid=")? != u64::from(pid)
        || number(head, "frame=")? != frame
    {
        return None;
    }
    let total = number(lines.next_back()?.strip_prefix("end ")?, "lists=")?;
    let mut known = 0;
    let mut missing = 0;
    let mut ids = std::collections::HashSet::new();
    for row in lines {
        let key = (number(row, "submission=")?, number(row, "order=")?);
        if !ids.insert(key) || key.1 == 0 {
            return None;
        }
        match field(row, "end=")? {
            "observed" => known += 1,
            "unconfirmed" => missing += 1,
            "untracked" | "unmarked" => {}
            _ => return None,
        }
    }
    (total > 0 && total == ids.len() as u64).then_some((known, missing, ids.len()))
}

pub(super) fn evidence(dir: &Path, pid: u32, start: u64, now: u64, reason: u32) -> Option<String> {
    if !dir.is_absolute() || pid == 0 || start == 0 || start > now {
        return None;
    }
    let prefix = format!("arc-fault-{pid}-");
    let mut record = None;
    for e in fs::read_dir(dir).ok()? {
        let e = e.ok()?;
        let name = e.file_name();
        let Some(ms) = name
            .to_str()
            .and_then(|n| n.strip_prefix(&prefix))
            .and_then(|s| s.strip_suffix(".fatal.log"))
            .and_then(|s| s.parse::<u64>().ok())
        else {
            continue;
        };
        if !(start..=now).contains(&ms) {
            continue;
        }
        if record.replace((ms, e.path())).is_some() {
            return None;
        }
    }
    let (ms, path) = record?;
    let fatal = read(&path, 1024)?;
    let frame = number(&fatal, "frame=")?;
    let code = format!("0x{reason:08X}");
    let matches = |data: &str, site: &str| {
        data.lines().count() == 1
            && field(data, "site=") == Some(site)
            && field(data, "device=") == Some(&code)
            && number(data, "frame=") == Some(frame)
            && number(data, "unix_ms=").is_some_and(|t| (ms..=now).contains(&t))
    };
    if !matches(&fatal, "fatal") {
        return None;
    }
    let related = |ext: &str, cap| read(&dir.join(format!("{prefix}{ms}.{ext}.log")), cap);
    let mut out = format!("PID {pid} · quadro {frame}");
    if let Some(data) = related("sentinel", 2048).filter(|s| matches(s, "sentinel"))
        && let (Some(groups), Some(lists)) =
            (number(&data, "submissions="), number(&data, "lists="))
    {
        out.push_str(&format!(" · fila com {groups} envios e {lists} listas"));
    }
    if let Some((seen, pending, total)) =
        related("progress", 2 * 1024 * 1024).and_then(|s| progress(&s, pid, frame))
    {
        out.push_str(&format!(
            " · {seen} finais observados, {pending} sem confirmação, {} sem marca",
            total - seen - pending
        ));
    }
    if related("xess", 1024).is_some_and(|s| matches(&s, "xess")) {
        out.push_str(" · XeSS registrou a perda no mesmo quadro");
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dx09_same_process_only() {
        let tmp = tempfile::tempdir().unwrap();
        let d = tmp.path();
        let put = |name: &str, s: &str| {
            fs::write(d.join(format!("arc-fault-9488-111.{name}.log")), s).unwrap()
        };
        let run = || evidence(d, 9488, 100, 200, 0x887A0006).unwrap();
        put(
            "fatal",
            "unix_ms=150 frame=11434 site=fatal device=0x887A0006 captured=true\n",
        );
        put(
            "sentinel",
            "unix_ms=149 frame=11434 site=sentinel device=0x887A0006 submissions=3 lists=164\n",
        );
        put(
            "xess",
            "unix_ms=149 frame=11433 site=xess device=0x887A0006\n",
        );
        assert!(run().contains("164 listas"));
        assert!(!run().contains("XeSS"));
        put(
            "xess",
            "unix_ms=149 frame=11434 site=xess device=0x887A0006\n",
        );
        assert!(run().contains("XeSS"));
        for (pid, start, code) in [(9488, 112, 6), (9489, 100, 6), (9488, 100, 7)] {
            assert!(evidence(d, pid, start, 200, 0x887A0000 + code).is_none());
        }
        let head = "list-end-v1 pid=9488 unix_ms=151 frame=11434 submissions=1\n";
        let row = "submission=23 order=1 end=observed\n";
        let row2 = "submission=23 order=2 end=unconfirmed\n";
        put("progress", &format!("{head}{row}{row2}end lists=2\n"));
        assert!(run().contains("1 finais observados, 1 sem confirmação"));
        for bad in [
            format!("{head}{row}{row}end lists=2\n"),
            format!("{head}{row}"),
            format!("{head}{row}end lists=2\n"),
        ] {
            put("progress", &bad);
            assert!(!run().contains("observados"));
        }
        fs::write(d.join("arc-fault-9488-112.fatal.log"), "").unwrap();
        assert!(evidence(d, 9488, 100, 200, 0x887A0006).is_none());
    }

    #[test]
    fn dx09_read_actual_incident_if_requested() {
        let Some(dir) = std::env::var_os("ARC_DX08_READ_ONLY_INCIDENTS") else {
            return;
        };
        let dir = Path::new(&dir);
        let g = evidence(dir, 9488, 1797795656000, 1797795879000, 0x887A0006).unwrap();
        let b = evidence(dir, 11952, 1797793611000, 1797793671000, 0x887A0006).unwrap();
        assert!(g.contains("11434") && g.contains("164 listas") && g.contains("XeSS"));
        assert!(b.contains("1857") && b.contains("XeSS") && !b.contains("listas"));
        println!("{g}\n{b}");
    }
}
