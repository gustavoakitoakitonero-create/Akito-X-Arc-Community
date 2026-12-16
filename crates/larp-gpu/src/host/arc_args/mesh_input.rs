// SPDX-License-Identifier: GPL-3.0-or-later
//! A small input sample beside, never in, the indirect argument buffer.
//! Only the four audited MS translations and explicit recording windows.
//! Sampling an SRV range does not establish that a lane consumed it.
use super::{HostList, HostPipeline, ID3D12Resource, visibility};
use crate::descriptor::{self, View, host::HostHeap, stage};
use crate::shadow::Shadow;
use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicUsize, Ordering},
};

const HEADER: usize = 96;
const TOTAL: usize = HEADER;
pub(super) const EXTRA: usize = HEADER + 4;
pub(super) fn budget() -> bool {
    crate::host::optional_copy_budget(crate::pipeline::avail_memory_headroom()) >= (32 << 20)
}
const INLINE: u32 = larp_shader::emit::BYTES_IN_HEAP;
type Entry = (u64, u32); // title descriptor handle, word actually supplied to t252

pub(crate) fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        visibility::probe_scene() == visibility::ProbeScene::Distance14376
            && std::env::var("LARP_ARC_MESH_INPUT").as_deref() == Ok("bounds-v1")
    })
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Plan {
    header: usize,
    selector: usize,
    total: usize,
    delta: Option<u64>,
}

fn plan(hash: &str, root: u32) -> Option<Plan> {
    if !visibility::packing_hash(hash) || root >> 29 == 0 {
        return None;
    }
    // The component selected after the four-wide table load is included.
    let (header, selector, total) = if hash == "55157e536826fe12" {
        (3, 32, 58)
    } else {
        (4, 50, 86)
    };
    let delta = (root & 0x1800_0000 == 0x1800_0000).then_some(u64::from(root & 0x07ff_ffff) * 4);
    Some(Plan {
        header,
        selector,
        total,
        delta,
    })
}

struct Source {
    shadow: Arc<Shadow>,
    offset: u64,
    size: usize,
    view: u64,
}

fn region(
    first: u64,
    bytes: u64,
    resource: u64,
    extent: u64,
    delta: u64,
    header: bool,
) -> Option<(u64, usize)> {
    if first.checked_sub(resource)?.checked_add(bytes)? > extent {
        return None;
    }
    let at = first.checked_add(delta)?;
    let left = bytes.checked_sub(delta)?;
    let size = if header {
        left.min(HEADER as u64) / 16 * 16
    } else {
        4
    };
    if !at.is_multiple_of(4) || size == 0 || size > left || at.checked_add(size).is_none() {
        return None;
    }
    Some((at, size as usize))
}

fn resolve(
    (h, word): Entry,
    host: &HostHeap,
    live: &stage::Live,
    delta: u64,
    header: bool,
) -> Option<Source> {
    let r = descriptor::staged_record(h)?;
    let (shadow, first, len, base, extent) = if word & 0xf000_0000 == INLINE {
        // Never interpret the low bits as an address or as a staged slot.
        let (at, n) = stage::carried_bytes(&r)?;
        at.checked_add(u64::from(n))?;
        let units = host.heap_view(at, n)?;
        if (INLINE | units) != word || u64::from(units) * 16 + delta > 0x7fff_ffc0 {
            return None;
        }
        let n = u64::from(n);
        (crate::heapfeed::copy_holding(at, n)?.clone(), at, n, at, n)
    } else {
        if word == 0 || word > 999_999 {
            return None;
        }
        let t = stage::find(&r, live)?;
        if t.index() != word {
            return None;
        }
        let d: &[u32] = match t.view() {
            View::Shader(_, Some(d)) => d,
            View::Placed(false, res, d) if res[0] == 1 => d,
            _ => return None,
        };
        // A raw buffer SRV only. Decode the retained descriptor, without
        // asking the title resource or looking up a shadow by address.
        if d[0] != 39 || d[1] != 1 || d[7] != 0 || d[8] & 1 == 0 {
            return None;
        }
        let ((s, base, extent), _, (start, end)) = t.answer()?;
        if start != base || base.checked_add(extent)? != end {
            return None;
        }
        let element = u64::from(d[4]) | (u64::from(d[5]) << 32);
        let first = base.checked_add(element.checked_mul(4)?)?;
        if delta + 15 > 0x7fff_ffc0 {
            return None;
        }
        (s.clone(), first, u64::from(d[6]) * 4, base, extent)
    };
    let (at, size) = region(first, len, base, extent, delta, header)?;
    if shadow.pieces_buffer() || shadow.left(first) < len {
        return None;
    }
    let local = shadow.offset_in(at)?;
    // SAFETY: retained live buffer. Include suballocation bias as in tiles.
    let gpu = unsafe { shadow.buffer.GetGPUVirtualAddress() };
    let offset = shadow.gpu(at).checked_sub(gpu)?;
    if offset < local || !super::valid((&shadow.buffer, offset), size as u64) {
        return None;
    }
    Some(Source {
        shadow,
        offset,
        size,
        view: len,
    })
}

pub(crate) struct Probe {
    window: u64,
    pub(crate) root: u32,
    layout: Plan,
    words: [Option<u32>; 3],
    header: Option<Source>,
    total: Option<Source>,
    bound: bool,
    room: bool,
}

impl Probe {
    pub(crate) fn begin(p: &HostPipeline, root: u32, list: u64) -> Option<Box<Self>> {
        if root >> 29 == 0 {
            return None;
        }
        let window = super::window().or_else(|| visibility::early_input_candidate(p, list))?;
        let s = p.stages.first()?;
        if !p.mesh || p.compute || s.fallback || s.shader.stage != "mesh" || s.translated().replaced
        {
            return None;
        }
        let layout = plan(&s.shader.hash, root)?;
        Some(Box::new(Self {
            window,
            root,
            layout,
            words: [None; 3],
            header: None,
            total: None,
            bound: false,
            room: budget(),
        }))
    }

    pub(crate) fn capture(
        &mut self,
        host: &HostHeap,
        live: &stage::Live,
        read: impl Fn(u8, usize) -> Option<Entry>,
    ) {
        let h = read(1, self.layout.header);
        let selector = self
            .layout
            .delta
            .and_then(|_| read(0, self.layout.selector));
        let t = self.layout.delta.and_then(|_| read(0, self.layout.total));
        self.words = [h, selector, t].map(|e| e.map(|(_, w)| w));
        self.bound = true;
        if !self.room {
            return;
        }
        self.header = h.and_then(|e| resolve(e, host, live, 0, true));
        self.total = t
            .zip(self.layout.delta)
            .and_then(|(e, delta)| resolve(e, host, live, delta, false));
    }

    pub(super) fn accept(&mut self, window: u64, list: u64, slot_bytes: usize) -> bool {
        static SAMPLES: [AtomicUsize; 16] = [const { AtomicUsize::new(0) }; 16];
        if !self.bound || self.window != window {
            return false;
        }
        let Some(i) = super::point_windows()
            .binary_search(&window)
            .ok()
            .or_else(|| visibility::early_input_slot(window, list).map(|j| j + 12))
        else {
            return false;
        };
        self.limit(slot_bytes, budget());
        let Some(quota) = SAMPLES.get(i) else {
            return false;
        };
        let n = quota.fetch_add(1, Ordering::Relaxed);
        if n == 32 {
            tracing::warn!(window, "Arc mesh input quota reached");
        }
        n < 32
    }

    fn limit(&mut self, slot_bytes: usize, ok: bool) {
        // Never widen a batch in place or read a field we did not copy.
        self.room &= ok && slot_bytes >= super::SLOT + EXTRA;
        if !self.room {
            self.header = None;
            self.total = None;
        }
    }

    pub(super) fn copy(&self, list: &HostList, dest: &ID3D12Resource, base: u64) {
        for (offset, source) in [(0, &self.header), (TOTAL, &self.total)] {
            if let Some(s) = source {
                // SAFETY: inside the existing CopyBefore/After interval. Each
                // region was checked on the live SRV shadow retained by Sample.
                // The 96+4 bytes are disjoint within this slot's private tail.
                unsafe {
                    list.list.CopyBufferRegion(
                        dest,
                        base + offset as u64,
                        &s.shadow.buffer,
                        s.offset,
                        s.size as u64,
                    );
                }
            }
        }
    }

    // read is invoked only for words covered by a recorded copy.
    pub(super) fn landed(&self, list: u64, slot: usize, stage: &str, read: impl Fn(usize) -> u32) {
        let describe = |s: &Source| (s.shadow.id(), s.offset, s.view, s.size);
        let header = self.header.as_ref().map(describe);
        let total = self.total.as_ref().map(describe);
        let records = self.header.as_ref().map(|_| read(0) & 0x1ffff);
        let mut sizes = Vec::new();
        if let (Some(h), Some(n)) = (&self.header, records) {
            for i in 0..(h.size / 16).min(n as usize) {
                sizes.push(counts(read(4 * i + 3)));
            }
        }
        let packed = self.total.as_ref().map(|_| read(TOTAL / 4));
        let items = packed.map(|x| x >> 15);
        let block = packed.map(|x| x & 0x7fff);
        tracing::info!(window=self.window, list, slot, stage, k=self.root >> 29,
            room=self.room, flags=(self.root >> 27) & 3, layout=?self.layout, entries=?self.words,
            ?header, ?total, ?records, ?sizes, ?items, ?block, "Arc mesh inputs after fence");
    }
}

fn counts(word: u32) -> (u32, u32) {
    (1 + (word & 127), 1 + ((word >> 7) & 127))
}

#[test]
fn arc_mesh_input_pressure_keeps_only_bound_words() {
    let hash = "55157e536826fe12";
    for (begin, end, extra, expected) in [
        (true, true, EXTRA, true),
        (true, false, EXTRA, false),
        (false, true, EXTRA, false),
        (true, true, EXTRA - 1, false),
        (true, true, 0, false),
    ] {
        let mut probe = Probe {
            window: 1,
            root: u32::MAX,
            layout: plan(hash, u32::MAX).unwrap(),
            words: [Some(2), None, Some(5)],
            header: None,
            total: None,
            bound: true,
            room: begin,
        };
        probe.limit(super::SLOT + extra, end);
        assert_eq!(probe.room, expected);
        assert_eq!(probe.words, [Some(2), None, Some(5)]);
        probe.landed(1, 0, hash, |_| panic!("read without a resolved copy"));
    }
}

#[test]
fn arc_mesh_input_checked_routes() {
    let hash = "55157e536826fe12";
    assert_eq!(plan(hash, 0x1fff_ffff), None);
    assert_eq!(plan("9b330a4c15bc3e97", 0xffff_ffff), None);
    for flags in 0..4 {
        let layout = plan(hash, (3 << 29) | (flags << 27) | 7).unwrap();
        assert_eq!((layout.header, layout.selector, layout.total), (3, 32, 58));
        assert_eq!(layout.delta, (flags == 3).then_some(28));
    }
    for hash in ["8f690b0f5dbbce02", "3a087a87f2a2ad3c", "f9fd1dbc92f328cf"] {
        assert_eq!(
            plan(hash, u32::MAX),
            Some(Plan {
                header: 4,
                selector: 50,
                total: 86,
                delta: Some(0x1fff_fffc)
            })
        );
    }
}

#[test]
fn arc_mesh_input_ranges_and_counts() {
    assert_eq!(region(64, 96, 64, 96, 0, true), Some((64, 96)));
    assert_eq!(region(64, 256, 64, 256, 0, true), Some((64, HEADER)));
    assert_eq!(region(64, 15, 64, 96, 0, true), None);
    assert_eq!(region(64, 96, 64, 96, 92, false), Some((156, 4)));
    assert_eq!(region(64, 96, 64, 96, 93, false), None);
    assert_eq!(region(64, 96, 64, 95, 0, true), None);
    assert_eq!(region(64, 96, 65, 96, 0, true), None);
    assert_eq!(region(u64::MAX - 3, 16, u64::MAX - 3, 16, 0, true), None);
    assert_eq!(counts(0), (1, 1));
    assert_eq!(counts(0xFFFF_FFFF), (128, 128));
    assert_eq!(counts(3 | (1 << 7)), (4, 2));
    assert_eq!(TOTAL + 4, EXTRA);
    assert!((super::SLOT + EXTRA) * super::SLOTS <= 65536);
}
