// SPDX-License-Identifier: GPL-3.0-or-later
//! Choose up to eight probes on a list. No render state or resource changes.
fn stage_id(key: &str) -> Option<u64> {
    if key.len() != 16 || !key.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u64::from_str_radix(key, 16).ok()
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Plan {
    Sweep {
        stage: u64,
    },
    Edges,
    Focus {
        stage: u64,
        start: usize,
        end: usize,
    },
}

pub(super) fn parse(s: &str) -> Option<Plan> {
    let mut words = s.split_whitespace();
    let plan = match words.next()? {
        "edges" => Plan::Edges,
        "sweep" => Plan::Sweep {
            stage: stage_id(words.next()?)?,
        },
        "focus" => {
            let stage = stage_id(words.next()?)?;
            let start = words.next()?.parse::<usize>().ok()?;
            let count = words.next()?.parse::<usize>().ok()?;
            if start == 0 || !(1..=8).contains(&count) {
                return None;
            }
            Plan::Focus {
                stage,
                start,
                end: start.checked_add(count)?,
            }
        }
        _ => return None,
    };
    words.next().is_none().then_some(plan)
}

pub(super) fn selected(plan: Plan, anchor: Option<u64>, n: usize) -> bool {
    match plan {
        Plan::Edges => false,
        Plan::Focus { stage, start, end } => anchor == Some(stage) && (start..end).contains(&n),
        // A pre/post pair every eight commands bounds a persistent transition
        // to at most seven unobserved commands in a 64-command list.
        Plan::Sweep { stage } => {
            anchor == Some(stage) && (1..=64).contains(&n) && n.is_multiple_of(8)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn same_frame_coverage() {
        let p = parse("sweep 41746154e1045330").unwrap();
        let anchor = Some(0x41746154e1045330);
        let read: Vec<_> = (0..100).filter(|&n| selected(p, anchor, n)).collect();
        assert_eq!(read, [8, 16, 24, 32, 40, 48, 56, 64]);
        for change in 1..=64 {
            let right = *read.iter().find(|&&n| n >= change).unwrap();
            let left = read
                .iter()
                .copied()
                .filter(|&n| n < change)
                .max()
                .unwrap_or(0);
            assert!(change == right || (left < change && change < right && right - left - 1 <= 7));
        }
        assert!(!selected(p, None, 8));
        assert!(!selected(p, Some(0), 8));
    }
    #[test]
    fn exact_focus_and_invalid_selectors() {
        for bad in [
            "sweep",
            "sweep f",
            "sweep +000000000000001",
            "sweep 41746154e1045330 8",
            "focus 41746154e1045330 0 4",
            "focus 41746154e1045330 1 9",
        ] {
            assert_eq!(parse(bad), None);
        }
        let p = parse("focus 41746154e1045330 49 7").unwrap();
        assert_eq!(
            (1..=64)
                .filter(|&i| selected(p, Some(0x41746154e1045330), i))
                .collect::<Vec<_>>(),
            (49..=55).collect::<Vec<_>>()
        );
        assert_eq!(parse("edges"), Some(Plan::Edges));
    }
}
