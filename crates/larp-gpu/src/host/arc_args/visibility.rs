// SPDX-License-Identifier: GPL-3.0-or-later
//! Observe the descriptor records used while building a watched table.
//! No new SRV/UAV, no dereference of a GPU VA and no resource retention
//! beyond the lookup. The index in the actual bound table is authoritative.
use super::{HostList, HostPipeline, strips};
use crate::descriptor::{self, View, host::buffer_range, stage};
use crate::pipeline::arc_trace;
use std::fmt::Write;
use std::sync::atomic::{AtomicUsize, Ordering};

// The same DRED page recurred in PIDs 20708, 23384 and 26184. Only
// observe arguments of the three named mesh-only pipelines, never skip
// draws or change the selected shader, descriptor, or execution buffer.
const CASCADE: [&str; 3] = ["55157e536826fe12", "7df93cf73545c643", "9b330a4c15bc3e97"];
const EARLY: usize = 4;

pub(crate) fn shadow_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        arc_trace::visibility() && arc_trace::enabled()
            && std::env::var("LARP_ARC_SHADOW_MESH").as_deref() == Ok("observe-v1")
    })
}

pub(crate) fn pack_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| shadow_enabled()
        && std::env::var("LARP_ARC_MESH_PACKING").as_deref() == Ok("root-v1"))
}

// The only four programs where b500[0] bits 29..31 and the two count
// sources were independently identified. Do not generalize by shader name.
fn movement(hash: &str) -> bool {
    matches!(hash, "3a087a87f2a2ad3c" | "8f690b0f5dbbce02" | "f9fd1dbc92f328cf")
}

pub(crate) fn packing_hash(hash: &str) -> bool {
    hash == CASCADE[0] || movement(hash)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum ProbeScene {
    Original,
    Motion3540,
    Distance14376,
}

fn resolve_scene(packed: bool, name: Option<&str>) -> ProbeScene {
    match (packed, name) {
        (true, Some("mv-3540")) => ProbeScene::Motion3540,
        (true, Some("distance-14376")) => ProbeScene::Distance14376,
        _ => ProbeScene::Original,
    }
}

pub(crate) fn probe_scene() -> ProbeScene {
    static SCENE: std::sync::OnceLock<ProbeScene> = std::sync::OnceLock::new();
    *SCENE.get_or_init(|| {
        resolve_scene(pack_enabled(), std::env::var("LARP_ARC_REPROJECTION").ok().as_deref())
    })
}

#[test]
fn arc_points_scene_is_opt_in() {
    for (key, expected) in [
        ("mv-3540", ProbeScene::Motion3540),
        ("distance-14376", ProbeScene::Distance14376),
        ("distance", ProbeScene::Original),
    ] {
        assert_eq!(resolve_scene(true, Some(key)), expected);
        assert_eq!(resolve_scene(false, Some(key)), ProbeScene::Original);
    }
    assert_eq!(resolve_scene(true, None), ProbeScene::Original);
}

// PID 2588. The first eligible motion lists only held zero-X records.
// Count CPU recordings even when the existing per-list copy quota is full.
// These are NOT argument values, evidence of execution or completed draws.
pub(crate) fn packing_record(window: u64, list: u64, epoch: u64, stage: &str, k: Option<u32>) {
    static EVENTS: Quota = Quota::new();
    if probe_scene() == ProbeScene::Original || !packing_hash(stage) {
        return;
    }
    if let Some(w) = index(window)
        && EVENTS.claim(w, 4096, "indirect mesh CPU records")
    {
        tracing::info!(window, list, epoch, stage, pack_k=?k, "Arc indirect mesh packing");
    }
}

fn cascade_index(name: &str, hash: &str, stages: usize, quad: bool) -> Option<usize> {
    // Only an optional synthetic pixel stage may follow the original mesh.
    if stages != 1 + usize::from(quad)
        || name.strip_prefix("[mesh ")?.strip_suffix(']')? != hash
    {
        return None;
    }
    CASCADE.iter().position(|&id| id == hash)
}

fn cascade(p: &HostPipeline) -> Option<usize> {
    if !p.mesh || p.compute || p.stages.first()?.shader.stage != "mesh" {
        return None;
    }
    cascade_index(&p.name, &p.stages[0].shader.hash, p.stages.len(), p.quad_stage)
}

// Only the first four eligible recording clocks per shader outside the
// configured windows. One additional list per shader per clock. Multiple
// workers may race for the same clock but cannot reserve it twice.
struct Early([std::sync::OnceLock<(u64, u64)>; EARLY]);
impl Early {
    const fn new() -> Self {
        Self([const { std::sync::OnceLock::new() }; EARLY])
    }
    fn has_clock(&self, clock: u64) -> bool {
        self.0.iter().any(|s| s.get().is_some_and(|v| v.0 == clock))
    }
    // Look ahead without consuming a boot slot. Only shadow_window reserves.
    fn possible(&self, clock: u64, list: u64) -> bool {
        if clock == 0 { return false; }
        for slot in &self.0 {
            let Some(&(seen, owner)) = slot.get() else { return true; };
            if seen == clock { return owner == list; }
        }
        false
    }

    fn reserved(&self, clock: u64, list: u64) -> Option<usize> {
        self.0.iter().position(|s| s.get() == Some(&(clock, list)))
    }
    fn admits(&self, clock: u64, list: u64, budget: impl Fn() -> bool) -> bool {
        if clock == 0 { return false; }
        for slot in &self.0 {
            if slot.get().is_none() && !budget() {
                return false;
            }
            let &(prior, owner) = slot.get_or_init(|| (clock, list));
            if prior == clock {
                return owner == list;
            }
        }
        false
    }
}
static BOOT: [Early; CASCADE.len()] = [const { Early::new() }; CASCADE.len()];

pub(super) fn early_input_candidate(p: &HostPipeline, list: u64) -> Option<u64> {
    if cascade(p)? != 0 || super::WINDOWS.get()?.is_empty() {return None;}
    let clock = crate::queue::presented().checked_add(1)?;
    BOOT[0].possible(clock, list).then_some(clock)
}

pub(super) fn early_input_slot(clock: u64, list: u64) -> Option<usize> {
    BOOT[0].reserved(clock, list)
}

pub(crate) fn shadow_window(p: &HostPipeline, list: u64) -> Option<u64> {
    if !shadow_enabled() || super::WINDOWS.get()?.is_empty() {
        return None;
    }
    let i = cascade(p)?;
    let clock = crate::queue::presented().checked_add(1)?;
    if index(clock).is_some() { return Some(clock); }
    BOOT[i].admits(clock, list, || {
        crate::host::optional_copy_budget(crate::pipeline::avail_memory_headroom()) >= (32 << 20)
    }).then_some(clock)
}

pub(crate) fn focus(hash: &str, role: Option<&str>) -> bool {
    arc_trace::watched(hash) || matches!(role, Some("depth-pyramid" | "visibility"))
        || (hash == CASCADE[0] && shadow_enabled())
}

pub(crate) fn selected(p: &HostPipeline) -> bool {
    p.stages.iter().any(|s| focus(&s.shader.hash, s.shader.arc_role))
        || (p.mesh && !p.compute && pack_enabled()
            && p.stages.first().is_some_and(|s| movement(&s.shader.hash)))
}

// Split the quota so a busy first window cannot starve later frames.
struct Quota([AtomicUsize; 12]);

impl Quota {
    const fn new() -> Self {
        Self([const { AtomicUsize::new(0) }; 12])
    }

    fn claim(&self, index: usize, limit: usize, label: &str) -> bool {
        let Some(cell) = self.0.get(index) else {
            return false;
        };
        let n = cell.fetch_add(1, Ordering::Relaxed);
        if n == limit {
            tracing::warn!(index, limit, label, "Arc visibility partial coverage");
        }
        n < limit
    }
}

fn index(window: u64) -> Option<usize> {
    super::WINDOWS.get()?.binary_search(&window).ok()
}

// CS_RayMiss came after the general list quota in PID 912. Set aside
// three lists and three targets only during reflection sampling.
const MISS_LAYERS: usize = 3;
fn capacity(total: usize, probe: bool) -> usize {
    if probe { total - MISS_LAYERS } else { total }
}

fn general_limit(miss: bool, shadows: bool) -> usize {
    let reserved = if shadows { CASCADE.len() * EARLY } else { 0 };
    let per_window = (super::LIST_LIMIT - reserved) / 12;
    capacity(per_window, miss) - if shadows { CASCADE.len() } else { 0 }
}

pub(super) fn list_budget(window: u64, p: &HostPipeline) -> bool {
    static LISTS: Quota = Quota::new();
    static REFLECTION: Quota = Quota::new();
    if super::hdr::miss(p) {
        return index(window).is_some_and(|i| REFLECTION.claim(i, MISS_LAYERS, "miss lists"));
    }
    let shadows = shadow_enabled();
    if shadows && let Some(i) = cascade(p) {
        static SHADOWS: [Quota; CASCADE.len()] = [const { Quota::new() }; CASCADE.len()];
        if let Some(w) = index(window) {
            return SHADOWS[i].claim(w, 1, "cascade mesh");
        }
        let ok = BOOT[i].has_clock(window);
        if ok {
            tracing::info!(window, hash = CASCADE[i], "Arc cascade mesh list reserved");
        }
        return ok;
    }
    let miss = super::hdr::miss_enabled();
    let packed = shadows && !miss && pack_enabled();
    if packed && p.mesh && !p.compute && p.stages.first().is_some_and(|s| movement(&s.shader.hash)) {
        static MV: Quota = Quota::new();
        return index(window).is_some_and(|w| MV.claim(w, 1, "packed motion mesh"));
    }
    let limit = general_limit(miss, shadows) - usize::from(packed);
    index(window).is_some_and(|i| LISTS.claim(i, limit, "lists"))
}

pub(super) fn strip_budget(window: u64) -> bool {
    static TARGETS: Quota = Quota::new();
    let limit = capacity(20, super::hdr::miss_enabled());
    index(window).is_some_and(|i| TARGETS.claim(i, limit, "targets"))
}

pub(super) fn miss_strip_budget(window: u64) -> bool {
    static TARGETS: Quota = Quota::new();
    index(window).is_some_and(|i| TARGETS.claim(i, MISS_LAYERS, "miss targets"))
}

pub(crate) fn table_budget(window: u64) -> bool {
    static TABLES: Quota = Quota::new();
    index(window).is_some_and(|i| TABLES.claim(i, 320, "tables"))
}

// A changed record after list construction may no longer resolve. Log
// the mismatch and do not label the old word with the new view's owner.
pub(crate) fn append(
    out: &mut String,
    list: &HostList,
    i: usize,
    h: u64,
    word: u32,
    live: &stage::Live,
    planned: Option<u64>,
) {
    let _ = write!(out, " {i}={word}");
    // An inline SRV/constant in t252 names an offset, never a staged handle.
    if let Some(offset) = inline_bytes(word) {
        let _ = write!(out, ":inline-{offset}");
        return;
    }
    let Some(r) = descriptor::staged_record(h) else {
        out.push_str(":other");
        return;
    };
    let _ = write!(out, ":{}@{:x}", r.i, r.generation);
    let bound = live.observe(list.id(), word);
    let compare = |next: Option<u32>| {
        let Some(old) = bound else { return };
        let fresh = next.and_then(stage::audit::current);
        let same = fresh.and_then(|v| old.comparable(v));
        let new = fresh.unwrap_or_default();
        tracing::info!(
            list=list.id(), epoch=list.indirect_epoch(), live=live.serial(), item=i,
            ?planned, word, generation=old.serial, active=old.active(),
            set_id=old.set, stamp=old.stamp, buffer=old.buffer, offset=old.offset, extent=old.extent,
            ?next, next_generation=new.serial, next_set=new.set, next_stamp=new.stamp,
            next_buffer=new.buffer, next_offset=new.offset, next_extent=new.extent, ?same,
            "Arc staged binding comparison"
        );
    };
    let Some(t) = stage::find(&r, live) else {
        compare(None);
        out.push_str(":unresolved");
        return;
    };
    if t.index() != word {
        compare(Some(t.index()));
        let _ = write!(out, ":different-{}", t.index());
        return;
    }
    let desc: Option<(char, &[u32])> = match t.view() {
        View::Shader(_, Some(d)) => Some(('s', d)),
        View::Unordered(_, _, Some(d)) => Some(('u', d)),
        View::Placed(u, _, d) => Some((if *u { 'u' } else { 's' }, d)),
        _ => None,
    };
    if let Some((kind, d)) = desc {
        let _ = write!(out, ":{kind}{}.{}", d[0], d[1]);
    }
    if let Some(((shadow, address, resource), _, _)) = t.answer()
        && let Some((first, bytes)) = buffer_range(t.view())
        && let (Some(base), Some(off)) = (shadow.offset_in(address), shadow.offset_in(first))
    {
        let valid = off >= base
            && bytes > 0
            && off
                .checked_add(bytes)
                .is_some_and(|end| end <= shadow.host_shape().0 && end - base <= resource)
            && shadow.left(first) >= bytes;
        let _ = write!(
            out,
            ":b{}+{off}/{bytes}@{base}/{resource}:{valid}",
            shadow.id()
        );
    } else if let Some(tex) = t.texture().and_then(|s| s.side.copy.as_ref()) {
        let _ = write!(out, ":t{}", strips::owner(tex));
        if let Some((revision, origin)) = list.observed_alias(tex) {
            let _ = write!(out, "@{revision}");
            if let Some((src, copied, current)) = origin {
                let _ = write!(out, "<t{}@{copied}/{current}", strips::weak_owner(src));
            }
        } else {
            out.push_str("@?");
        }
        super::chain::describe(out, desc, tex.shape(), planned);
    }
}

fn inline_bytes(word: u32) -> Option<u64> {
    (word & 0xf000_0000 == larp_shader::emit::BYTES_IN_HEAP)
        .then_some(u64::from(word & 0x0fff_ffff) * 16)
}

#[cfg(test)]
#[test]
fn arc_in_place_words_are_not_staged_slots() {
    assert_eq!(inline_bytes(0x8000_0000), Some(0));
    assert_eq!(inline_bytes(0x8000_1021), Some(0x10210));
    assert_eq!(inline_bytes(0x8fff_ffff), Some(0xffff_fff0));
    assert_eq!(inline_bytes(745259), None);
    assert_eq!(inline_bytes(0x9000_0000), None);
}

pub(crate) fn record_table(
    list: &HostList,
    window: u64,
    hash: &str,
    user: u32,
    base: u64,
    total: usize,
    words: &str,
) {
    super::chain::observe(list, hash);
    tracing::info!(window, list=list.id(), compute_queue=list.compute, epoch=list.indirect_epoch(),
        hash, user, base, total, inspected=total.min(48), slots=%words, "Arc bound visibility table");
}

#[test]
fn arc_miss_keeps_late_dispatches_inside_original_quota() {
    for n in [super::LIST_LIMIT / 12, 20] {
        let normal = capacity(n, false);
        let general = capacity(n, true);
        assert_eq!(general + MISS_LAYERS, normal);
        assert_eq!(normal, n);
        let lists = Quota::new();
        let misses = Quota::new();
        for i in 0..12 {
            for _ in 0..general { assert!(lists.claim(i, general, "test")); }
            assert!(!lists.claim(i, general, "test"));
            for _ in 0..3 { assert!(misses.claim(i, MISS_LAYERS, "test")); }
            assert!(!misses.claim(i, MISS_LAYERS, "test"));
        }
    }
}

#[test]
fn arc_visibility_separates_windows_and_hashes() {
    let q = Quota::new();
    assert!(q.claim(0, 1, "test"));
    assert!(!q.claim(0, 1, "test"));
    assert!(q.claim(11, 1, "test"));
    assert!(!q.claim(12, 1, "test"));
    assert!(focus("fd08d25a8c755b78", None));
    assert!(focus("another", Some("depth-pyramid")));
    assert!(!focus("another", Some("shadows")));
}

#[test]
fn arc_shadow_matches_original_mesh_only() {
    for (i, hash) in CASCADE.iter().enumerate() {
        let name = format!("[mesh {hash}]");
        assert_eq!(cascade_index(&name, hash, 1, false), Some(i));
        assert_eq!(cascade_index(&name, hash, 2, true), Some(i));
        assert_eq!(cascade_index(&name, hash, 2, false), None);
        assert_eq!(cascade_index(&name, "another", 1, false), None);
        let pair = format!("[mesh {hash}, pixel 11f05e25425baf60]");
        assert_eq!(cascade_index(&pair, hash, 2, true), None);
    }
    assert_eq!(cascade_index("[mesh unknown]", "unknown", 1, false), None);
}

#[test]
fn arc_mesh_input_does_not_reserve_a_boot_clock() {
    let claims = Early::new();
    assert!(!claims.possible(0, 4));
    for clock in 40..44 {
        assert!(claims.possible(clock, 2));
        assert_eq!(claims.reserved(clock, 2), None);
        assert!(!claims.admits(clock, 2, || false));
        assert!(claims.possible(clock, 3));
        assert!(claims.admits(clock, 3, || true));
        assert!(!claims.possible(clock, 2));
        assert_eq!(claims.reserved(clock, 2), None);
        assert_eq!(claims.reserved(clock, 3), Some((clock - 40) as usize));
    }
    assert!(!claims.possible(44, 3));
    assert!(claims.possible(40, 3));
}

#[test]
fn arc_shadow_recording_clocks_are_bounded() {
    let claims = Early::new();
    assert!(!claims.admits(0, 1, || true));
    assert!(!claims.admits(2435, 2, || false));
    assert!(!claims.has_clock(2435));
    let hits = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for list in 0..12 {
            let (claims, hits) = (&claims, &hits);
            scope.spawn(move || {
                if claims.admits(2436, list, || true) {
                    hits.fetch_add(1, Ordering::Relaxed);
                    assert!(claims.admits(2436, list, || panic!()));
                }
            });
        }
    });
    assert_eq!(hits.load(Ordering::Relaxed), 1);
    for n in [2437, 2438, 2439] {
        assert!(claims.admits(n, 1, || true));
        assert!(!claims.admits(n, 2, || panic!()));
    }
    assert!(claims.has_clock(2439));
    assert!(!claims.has_clock(2440));
    assert!(!claims.admits(2440, 2, || panic!()));
    for miss in [true, false] {
        let reserved = if miss { MISS_LAYERS } else { 0 };
        assert_eq!((general_limit(miss, false) + reserved) * 12, super::LIST_LIMIT);
        let per_window = general_limit(miss, true) + CASCADE.len() + reserved;
        assert_eq!(per_window * 12 + CASCADE.len() * EARLY, super::LIST_LIMIT);
        assert!(general_limit(miss, true) > 0);
    }
}

#[test]
fn arc_packing_subset_and_budget() {
    for hash in ["3a087a87f2a2ad3c", "8f690b0f5dbbce02", "f9fd1dbc92f328cf", CASCADE[0]] {
        assert!(packing_hash(hash));
        assert!(!packing_hash(&format!("{hash}0")));
    }
    assert!(!packing_hash(CASCADE[1]) && !packing_hash(CASCADE[2]));
    assert_eq!(general_limit(false, true) - 1, 3);
}
