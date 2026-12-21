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
pub(crate) const EXTRA: usize = HEADER + 4;
pub(super) fn budget() -> bool {
    crate::host::optional_copy_budget(crate::pipeline::avail_memory_headroom()) >= (32 << 20)
}
const INLINE: u32 = larp_shader::emit::BYTES_IN_HEAP;
type Entry = (u64, u32); // title descriptor handle, word actually supplied to t252

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Mode {
    Off,
    Bounds,
    Stripe9332,
}

fn resolve_mode(scene: visibility::ProbeScene, name: Option<&str>) -> Mode {
    match (scene, name) {
        (visibility::ProbeScene::Distance14376, Some("bounds-v1")) => Mode::Bounds,
        (visibility::ProbeScene::Distance14376, Some("stripe-9332")) => Mode::Stripe9332,
        _ => Mode::Off,
    }
}

fn mode() -> Mode {
    static MODE: OnceLock<Mode> = OnceLock::new();
    *MODE.get_or_init(|| {
        resolve_mode(
            visibility::probe_scene(),
            std::env::var("LARP_ARC_MESH_INPUT").ok().as_deref(),
        )
    })
}

pub(crate) fn enabled() -> bool {
    mode() != Mode::Off
}

pub(crate) fn stripe_9332() -> bool {
    mode() == Mode::Stripe9332
}

#[test]
fn arc_stripe_profile_requires_distance_scene() {
    use visibility::ProbeScene::*;
    assert_eq!(resolve_mode(Distance14376, Some("bounds-v1")), Mode::Bounds);
    assert_eq!(resolve_mode(Distance14376, Some("stripe-9332")), Mode::Stripe9332);
    for scene in [Original, Motion3540] {
        assert_eq!(resolve_mode(scene, Some("stripe-9332")), Mode::Off);
    }
    for name in [None, Some(""), Some("stripe-9332x")] {
        assert_eq!(resolve_mode(Distance14376, name), Mode::Off);
    }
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
    address: u64,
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

// make_resolved returns the view's readable interval after applying FirstElement
// and clipping to its backing. The separate change stamp covers the resource.
// Reconcile them without rebasing on the clipped interval or resolving again.
pub(crate) fn staged_span(
    d: &[u32],
    (first, bytes): (u64, u64),
    (start, end): (u64, u64),
) -> Option<(u64, u64)> {
    if d.len() < 9 || d[1] != 1 || bytes == 0 || !first.is_multiple_of(4) {
        return None;
    }
    // Only descriptors converted to raw windows by buffer_srv_on_attempt.
    let element = match (d[0], d[7], d[8]) {
        (39, 0, 1) => 4,
        (0, stride, 0) if stride > 0 => u64::from(stride),
        _ => return None,
    };
    let index = u64::from(d[4]) | (u64::from(d[5]) << 32);
    let declared = u64::from(d[6]).checked_mul(element)?;
    let address = start.checked_add(index.checked_mul(element)?)?;
    address.checked_add(declared)?;
    if first != address || bytes > declared || !declared.is_multiple_of(4)
        || first.checked_add(bytes)? > end
    {
        return None;
    }
    Some((first, bytes))
}

#[test]
fn vk04_mesh_staged_span_keeps_only_the_installed_read() {
    let base = 0x1_0000_0020u64;
    for (fmt, stride, flags, unit) in [(39, 0, 1, 4), (0, 4, 0, 4), (0, 12, 0, 12), (0, 16, 0, 16)] {
        for index in 0..16u32 {
            let d = [fmt, 1, 0, 0, index, 0, 32, stride, flags];
            let first = base + u64::from(index) * unit;
            let stamp = (base, base + 1024);
            for bytes in [4, 15, 16, 31, 32, 95, 96, unit * 32] {
                let view = (first, bytes);
                assert_eq!(staged_span(&d, view, stamp), Some(view));
                let sample = region(first, bytes, base, 1024, 0, true);
                assert_eq!(sample, (bytes >= 16).then_some((first, (bytes.min(96)/16*16) as usize)));
                assert!(staged_span(&d, view, (base, first + bytes - 1)).is_none());
                assert!(staged_span(&d, (first + 4, bytes), stamp).is_none());
            }
            assert!(staged_span(&d, (first, 32 * unit + 4), stamp).is_none());
        }
    }
    let d = [39, 1, 0, 0, 5, 0, 8, 0, 1];
    assert_eq!(staged_span(&d, (20, 32), (0, 512)), Some((20, 32)));
    for (i, v) in [(0,42), (1,4), (5,u32::MAX), (6,0), (7,4), (8,0)] {
        let mut bad = d;
        bad[i] = v;
        assert!(staged_span(&bad, (20,32), (0,512)).is_none());
    }
    assert!(staged_span(&d, (20, 0), (0,512)).is_none());
    assert!(staged_span(&d, (20, 32), (u64::MAX - 3,u64::MAX)).is_none());
    assert!(staged_span(&d[..8], (20, 32), (0,512)).is_none());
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
        let ((s, read, bytes), _, stamp) = t.answer()?;
        let (first, len) = staged_span(d, (read, bytes), stamp)?;
        if delta.checked_add(15)? > 0x7fff_ffc0 {
            return None;
        }
        (s.clone(), first, len, stamp.0, stamp.1.checked_sub(stamp.0)?)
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
        address: at,
        offset,
        size,
        view: len,
    })
}

// Verified against the three TransformD DXIL signatures, not the pass name.
// Previous, current, visible IDs, projection pair and pixel scale in table 1.
// These are bound words, not evidence that a particular lane read the view.
const MOTION_SLOTS: [usize; 5] = [1, 3, 6, 9, 5];
type MotionEntries = [Option<Entry>; MOTION_SLOTS.len()];

fn motion_slots(hash: &str, bridge: bool) -> bool {
    bridge && matches!(hash, "3a087a87f2a2ad3c" | "8f690b0f5dbbce02" | "f9fd1dbc92f328cf")
}

fn motion_entry((h, word): Entry, live: &stage::Live) -> Option<(u64, u64, u64)> {
    if !(1..=999_999).contains(&word) {
        return None;
    }
    let record = descriptor::staged_record(h)?;
    let t = stage::find(&record, live)?;
    if t.index() != word {
        return None;
    }
    let d: &[u32] = match t.view() {
        View::Shader(_, Some(d)) => d,
        View::Placed(false, res, d) if res.first() == Some(&1) => d,
        _ => return None,
    };
    let ((s, first, bytes), _, stamp) = t.answer()?;
    let (at, len) = staged_span(d, (first, bytes), stamp)?;
    if s.pieces_buffer() || s.left(at) < len {
        return None;
    }
    Some((s.id(), s.offset_in(at)?, len))
}

fn motion_label(out: &mut String, entries: &MotionEntries,
                resolve: impl Fn(Entry) -> Option<(u64, u64, u64)>) {
    use std::fmt::Write;
    out.push_str(" bridge_views=v1");
    for entry in entries {
        let Some((handle, word)) = *entry else {
            out.push_str(":-");
            continue;
        };
        let _ = write!(out, ":{word:08x}");
        if (1..=999_999).contains(&word)
            && let Some((owner, offset, bytes)) = resolve((handle, word))
        {
            let _ = write!(out, ".{owner}.{offset}.{bytes}");
        }
    }
}

#[test]
fn vk04_bridge_transform_words_are_bounded_and_ordered() {
    let mut label = String::new();
    let words = [Some((100, 31)), Some((200, 32)), None, Some((300, INLINE | 4)), Some((400, 0))];
    motion_label(&mut label, &words, |entry| match entry {
        (100, 31) => Some((7, 64, 128)),
        (200, 32) => None, // cannot attribute a rebound descriptor
        _ => panic!("non-staged word resolved as a slot"),
    });
    assert_eq!(label, " bridge_views=v1:0000001f.7.64.128:00000020:-:80000004:00000000");
    assert_eq!(MOTION_SLOTS, [1, 3, 6, 9, 5]);
    for hash in ["8f690b0f5dbbce02", "3a087a87f2a2ad3c", "f9fd1dbc92f328cf"] {
        assert!(motion_slots(hash, true));
        assert!(!motion_slots(hash, false));
    }
    assert!(!motion_slots("55157e536826fe12", true));
    assert!(!motion_slots("9b330a4c15bc3e97", true));
}

pub(crate) struct Probe {
    window: u64,
    pub(crate) root: u32,
    layout: Option<Plan>,
    motion: Option<MotionEntries>,
    words: [Option<u32>; 3],
    header: Option<Source>,
    total: Option<Source>,
    bound: bool,
    room: bool,
}

impl Probe {
    pub(crate) fn begin(p: &HostPipeline, root: u32, list: u64) -> Option<Box<Self>> {
        if root >> 29 == 0 && !crate::arc_bench::rgb::pixels::burst_only() {
            return None;
        }
        let legacy = super::window().or_else(|| visibility::early_input_candidate(p, list));
        let window = legacy.or_else(crate::arc_bench::rgb::pixels::bridge_input_clock)?;
        let s = p.stages.first()?;
        if !p.mesh || p.compute || s.fallback || s.shader.stage != "mesh" || s.translated().replaced
        {
            return None;
        }
        let motion = motion_slots(&s.shader.hash, legacy.is_none());
        let layout = plan(&s.shader.hash, root);
        if layout.is_none() && !(motion && root >> 29 == 0) {
            return None;
        }
        Some(Box::new(Self {
            window,
            root,
            layout,
            motion: motion.then_some([None; MOTION_SLOTS.len()]),
            words: [None; 3],
            header: None,
            total: None,
            bound: false,
            room: budget() || (legacy.is_none() && crate::arc_bench::rgb::pixels::bridge_reserved()),
        }))
    }

    pub(crate) fn capture(
        &mut self,
        host: &HostHeap,
        live: &stage::Live,
        read: impl Fn(u8, usize) -> Option<Entry>,
    ) {
        self.bound = true;
        if let Some(entries) = self.motion.as_mut() {
            *entries = MOTION_SLOTS.map(|i| read(1, i));
        }
        let Some(layout) = self.layout else { return };
        let h = read(1, layout.header);
        let selector = layout.delta.and_then(|_| read(0, layout.selector));
        let t = layout.delta.and_then(|_| read(0, layout.total));
        self.words = [h, selector, t].map(|e| e.map(|(_, w)| w));
        if !self.room {
            return;
        }
        self.header = h.and_then(|e| resolve(e, host, live, 0, true));
        self.total = t
            .zip(layout.delta)
            .and_then(|(e, delta)| resolve(e, host, live, delta, false));
    }

    pub(super) fn accept(&mut self, window: u64, list: u64, slot_bytes: usize) -> bool {
        static SAMPLES: [AtomicUsize; 16] = [const { AtomicUsize::new(0) }; 16];
        if self.layout.is_none() || !self.bound || self.window != window {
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

    // The normal diagnostic batch and the dedicated motion bracket are
    // mutually exclusive. Never carry a source across recording clocks.
    pub(crate) fn bridge_state(&mut self, list: &HostList, clock: u64, k: Option<u32>,
                               reserved: bool) -> &'static str {
        if self.window != clock || k != Some(self.root >> 29) { return "mismatch"; }
        if !self.bound { return "unbound"; }
        if self.layout.is_none() { return "unpacked"; }
        if !self.room { return "pressure"; }
        if self.header.is_none() && self.total.is_none() { return "unresolved"; }
        if budget() { return "live"; }
        // Under pressure do not retain new resources or extend the list's read
        // set. Only use the already charged point page and permanent holds.
        if !reserved { return "pressure"; }
        let covered = |s: &Source| {
            let key = Arc::as_ptr(&s.shadow) as usize;
            let d = list.deferred();
            d.copies_held.contains_key(&key)
                && d.held_ranges.covers_read(key, s.address, s.size as u64)
        };
        self.header = self.header.take().filter(covered);
        self.total = self.total.take().filter(covered);
        if self.header.is_none() && self.total.is_none() { "not_held" } else { "reserved" }
    }

    // Defer lookups until a bounded sample was actually recorded. This
    // records the table installed on the CPU, without retaining the resources.
    pub(crate) fn motion_detail(&self, out: &mut String, live: &stage::Live) {
        if let Some(entries) = &self.motion {
            motion_label(out, entries, |entry| motion_entry(entry, live));
        }
    }

    pub(crate) fn bridge_detail(&self, read: impl Fn(usize) -> u32) -> Option<String> {
        bridge_packet(self.root, self.header.as_ref().map(|s|s.size), self.total.is_some(), read)
    }

    pub(crate) fn copy(&self, list: &HostList, dest: &ID3D12Resource, base: u64) {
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
        let Some(layout) = self.layout else { return };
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
            room=self.room, flags=(self.root >> 27) & 3, layout=?layout, entries=?self.words,
            ?header, ?total, ?records, ?sizes, ?items, ?block, "Arc mesh inputs after fence");
    }
}

// Encode only copied words. The first header is the record count, not the
// visibility total. Keep the six independent packed size words for comparison.
pub(crate) fn bridge_packet(
    root: u32,
    header_bytes: Option<usize>,
    has_total: bool,
    read: impl Fn(usize) -> u32,
) -> Option<String> {
    use std::fmt::Write;
    if root >> 29 == 0 || (has_total && (root >> 27) & 3 != 3)
        || header_bytes.is_some_and(|n| n == 0 || n > HEADER || n % 16 != 0)
        || (header_bytes.is_none() && !has_total)
    {
        return None;
    }
    let mut text = format!(" bridge_pack={root:08x}:");
    if let Some(bytes) = header_bytes {
        let records = read(0) & 0x1ffff;
        write!(&mut text, "{records}:").ok()?;
        for i in 0..(bytes / 16).min(records as usize) {
            write!(&mut text, "{:04x}", read(i * 4 + 3) & 0x3fff).ok()?;
        }
    } else {
        text.push_str("-:");
    }
    if has_total {
        write!(&mut text, ":{:08x}", read(TOTAL / 4)).ok()?;
    } else {
        text.push_str(":-");
    }
    Some(text)
}

#[test]
fn vk04_bridge_pack_only_copied_words() {
    let root = 0x5800_0003;
    let read = |i: usize| match i {
        0 => 0xfffe_0009, 3 => 0xffff_c083, 7 => 0x3fff, 24 => (137 << 15) | 6,
        _ => panic!("read outside the copied region"),
    };
    assert_eq!(bridge_packet(root, Some(32), true, read).unwrap(),
               " bridge_pack=58000003:9:00833fff:00448006");
    assert_eq!(bridge_packet(root, None, true, read).unwrap(),
               " bridge_pack=58000003:-::00448006");
    assert_eq!(bridge_packet(root, Some(16), false, |i| {assert_eq!(i,0);0}).unwrap(),
               " bridge_pack=58000003:0::-");
    for bytes in [None, Some(0), Some(15), Some(100)] {
        assert!(bridge_packet(root, bytes, false, |_| panic!()).is_none());
    }
    assert!(bridge_packet(0x4000_0000, Some(16), true, |_| panic!()).is_none());
    assert!(bridge_packet(0, Some(16), false, |_| panic!()).is_none());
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
            layout: plan(hash, u32::MAX),
            motion: None,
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
