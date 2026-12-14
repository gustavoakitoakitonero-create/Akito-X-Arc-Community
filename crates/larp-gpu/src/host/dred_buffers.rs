// SPDX-License-Identifier: GPL-3.0-or-later
//! Failure-time evidence only. Never acquire the global shadow or heap locks:
//! removal may be reported from inside an allocation. A retained buffer is
//! neither a guarantee of residency nor proof the GPU accessed it.
use super::*;
use std::fmt::Write;

const LIMIT: usize = 256;

pub(super) fn describe(list: &HostList, fault: Option<u64>, text: &mut String) {
    let Ok(d) = list.deferred.try_lock() else {
        text.push_str(" va_map=busy");
        return;
    };
    let _ = write!(text, " list_resources textures={} kept={} shadows={} upload_bytes={}",
        d.textures.len(), d.kept.len(), d.copies_held.len(), d.upload_bytes);
    if fault.is_none() { return; }
    let mut clipped = false;
    let mut rows = Vec::new();
    // Only the logical extent of each shadow. Do not count host alignment
    // padding as bytes belonging to the title.
    for s in d.copies_held.values().take(LIMIT) {
        let (base, len) = s.span();
        rows.push(format!("held.{}@{:#x}+{len:#x}", s.id(), s.gpu(base)));
    }
    clipped |= d.copies_held.len() > LIMIT;
    // Clone only bounded, already retained references. Query COM outside
    // both list locks. Refreshes can own copies absent from copies_held.
    let kept = d.kept.iter().take(LIMIT).cloned().collect::<Vec<_>>();
    let uploads = d.uploads.iter().take(LIMIT).cloned().collect::<Vec<_>>();
    clipped |= d.kept.len() > LIMIT || d.uploads.len() > LIMIT;
    let mut steps = std::collections::BTreeSet::new();
    for step in &d.copies {
        let (s, at, bytes, why) = match step {
            Step::Refresh(s, at, n, a) | Step::Exact(s, at, n, a) => (s, *at, *n, Some(a.who())),
            Step::GpuWrite(s, at, n) => (s, *at, *n, None),
            _ => continue,
        };
        let at = at as u64;
        if s.offset_in(at).is_none() || bytes == 0 || bytes as u64 > s.left(at) {
            clipped = true;
            continue;
        }
        let key = (s.id(), s.gpu(at), bytes, why.map(|w| w as u8));
        if steps.len() >= LIMIT && !steps.contains(&key) {
            clipped = true;
            break;
        }
        if steps.insert(key) {
            let kind = why.map_or_else(|| "GpuWrite".to_owned(), |w| format!("{w:?}"));
            rows.push(format!("{kind}.{}@{:#x}+{bytes:#x}", s.id(), s.gpu(at)));
        }
    }
    drop(d);
    let scratch = match list.indirect_args.try_lock() {
        Ok(slot) => slot.as_ref().map(|(buf, _)| buf.clone()),
        Err(_) => { clipped = true; None }
    };
    let mut buffer = |name: &str, r: &ID3D12Resource| {
        // SAFETY: only live COM references, read-only resource metadata.
        // No mapping, GPU submission or dereference of GPU addresses.
        unsafe {
            let desc = r.GetDesc();
            if desc.Dimension == D3D12_RESOURCE_DIMENSION_BUFFER {
                let va = r.GetGPUVirtualAddress();
                if va == 0 || desc.Width == 0 || va.checked_add(desc.Width).is_none() {
                    clipped = true;
                } else {
                    rows.push(format!("{name}@{va:#x}+{:#x}", desc.Width));
                }
            }
        }
    };
    if let Some(r) = scratch { buffer("scratch", &r); }
    for r in uploads { buffer("upload", &r); }
    for object in kept {
        if let Ok(r) = object.cast::<ID3D12Resource>() { buffer("kept", &r); }
    }
    rows.sort_unstable();
    let _ = write!(text, " va_map={}.{}[{}]", if clipped { "partial" } else { "sample" },
        rows.len(), rows.join("|"));
}
