// SPDX-License-Identifier: GPL-3.0-or-later
//! Selected compute work, measured in pairs on one list. No queries for
//! unrelated commands, no cross-list differences, no additional queue waits.
use super::*;
use crate::pipeline::host::HostPipeline;
use std::sync::atomic::AtomicUsize;

const BASE_GROUPS: usize = 10;
const PROGRAMS: [&str; 22] = ["512416d975ace48b", "5b6eed17c131f881", "4a05640ec16718ad",
    "mesh", "indexed", "draw", "depth-only", "graphics-indirect", "xess", "compute-other",
    "depth-pyramid", "visibility", "shadows", "lighting", "reflections", "water", "postfx", "ray-program",
    "rtas-root", "rtas-heap", "rtas-both", "miss-06bb"];
const MAX_PAIRS: usize = 32;
const MAX_HEAPS: usize = 64;
static LIVE: AtomicUsize = AtomicUsize::new(0);
static SKIPPED: AtomicU64 = AtomicU64::new(0);
static IDLE: Mutex<Vec<Marks>> = Mutex::new(Vec::new());
static REUSED: AtomicU64 = AtomicU64::new(0);
static HELD_BACK: AtomicU64 = AtomicU64::new(0);
// 8: normal, 2: use only existing heaps, 0: disabled until pressure clears.
static LIMIT: AtomicUsize = AtomicUsize::new(8);
static ORDINAL: [AtomicU64; PROGRAMS.len()] = [const { AtomicU64::new(0) }; PROGRAMS.len()];

// OnList::reset is called after the last use or for an unsubmitted
// recording. Never return the queries merely because they were read.
pub(super) fn recycle(m: Marks) {
    let mut idle = IDLE.lock().unwrap_or_else(|e| e.into_inner());
    if idle.len() < LIMIT.load(Ordering::Acquire) {
        idle.push(m);
    }
}

fn pressure(limit: usize) {
    LIMIT.store(limit, Ordering::Release);
    let mut idle = IDLE.lock().unwrap_or_else(|e| e.into_inner());
    if idle.len() > limit {
        let retired = idle.split_off(limit);
        drop(idle);
        drop(retired);
    }
}

fn limit(spare: Option<u64>) -> usize {
    match spare {
        Some(n) if crate::pressure::slots(n) > 2 => 8,
        Some(n) if n >= 256 << 20 => 2,
        _ => 0,
    }
}

#[test]
fn no_new_timestamps_in_tight_budget() {
    assert_eq!(limit(None),0);
    assert_eq!(limit(Some(255 << 20)),0);
    assert_eq!(limit(Some(256 << 20)),2);
    assert_eq!(limit(Some(1536 << 20)),8);
}

pub(super) struct Lease;
impl Drop for Lease {
    fn drop(&mut self) {
        LIVE.fetch_sub(1, Ordering::Relaxed);
    }
}

#[inline]
fn rate() -> u64 {
    static ON: OnceLock<u64> = OnceLock::new();
    *ON.get_or_init(|| {
        let rate = match std::env::var("LARP_ARC_GPU_PAIRS").as_deref() {
            Ok("1") => 1,
            Ok("sample64") => 64,
            _ => return 0,
        };
        if on() {
            tracing::warn!("Arc pairs disabled during full card profiling");
            return 0;
        }
        rate
    })
}

#[inline]
pub(crate) fn enabled() -> bool {
    rate() != 0
}

// One recording opportunity per 64 for each selected shader. Vary the
// position across blocks so a recurring command order does not always
// target the same dispatch. This is not a sample of unique frames.
fn chosen(n: u64) -> bool {
    let block = n >> 6;
    let index = block.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 58;
    n & 63 == index
}

fn select(compute: bool, name: &str) -> Option<&'static str> {
    if !compute {
        return None;
    }
    let hash = name.strip_prefix("[compute ")?.strip_suffix(']')?;
    PROGRAMS.iter().copied().find(|&s| s == hash)
}

pub(crate) fn begin<'a>(list: &'a HostList, p: &HostPipeline, indirect: bool) -> Option<Pair<'a>> {
    if !enabled() {
        return None;
    }
    let program = semantic(p).or_else(|| select(p.compute, &p.name)).unwrap_or(if p.compute { "compute-other" } else if p.mesh { "mesh" } else { "graphics-indirect" });
    let mut pair = sample(list,program,indirect)?;
    // Assign one label AFTER sampling. Never increase the frequency or add
    // a timestamp. These are bindings, not counts of rays or intersections.
    if p.compute && crate::pipeline::arc_trace::visibility()
        && let Some(s) = p.stages.first()
    {
        pair.program = binding_role(program, &s.shader.hash, s.plan.structures, s.heap_structures);
    }
    Some(pair)
}

fn binding_role(original: &'static str, hash: &str, root: bool, heap: bool) -> &'static str {
    match (hash, root, heap) {
        (crate::pipeline::arc_trace::REFLECTION_MISS, _, _) => "miss-06bb",
        (_, true, true) => "rtas-both",
        (_, true, false) => "rtas-root",
        (_, false, true) => "rtas-heap",
        _ => original,
    }
}

#[test]
fn arc_binding_roles_are_disjoint() {
    for (root, heap, expected) in [(false,false,"shadows"), (true,false,"rtas-root"),
        (false,true,"rtas-heap"), (true,true,"rtas-both")] {
        assert_eq!(binding_role("shadows", "other", root, heap), expected);
        assert_eq!(binding_role("shadows", crate::pipeline::arc_trace::REFLECTION_MISS, root, heap), "miss-06bb");
        assert!(PROGRAMS.contains(&expected));
    }
}

fn semantic(p: &HostPipeline) -> Option<&'static str> {
    // Prefer the pixel program on graphics, do not double-count stages.
    if !crate::pipeline::arc_trace::visibility() { return None; }
    p.stages.iter().rev().find_map(|s| s.shader.arc_role)
}

pub(crate) fn graphics<'a>(list: &'a HostList, pipeline: usize, fallback: &'static str) -> Option<Pair<'a>> {
    if !enabled() { return None; }
    let selected = if crate::pipeline::arc_trace::visibility() {
        crate::pipeline::peek_host_pipeline(pipeline as _).and_then(semantic)
    } else { None };
    sample(list, selected.unwrap_or(fallback), false)
}

pub(crate) fn sample<'a>(list: &'a HostList, program: &'static str, indirect: bool) -> Option<Pair<'a>> {
    if !enabled() { return None; }
    if crate::host::initialized_arc_b580() != Some(true) {
        return None;
    }
    if rate() == 64 && program != "xess" {
        let k = PROGRAMS.iter().position(|&s| s == program)?;
        let index = ORDINAL[k].fetch_add(1, Ordering::Relaxed);
        // Coarser sampling for common operations. Do not displace the
        // original compute probes with every small draw of a long list.
        let shift = if k < 3 || k >= BASE_GROUPS { 0 } else { 4 };
        if (index & ((1 << shift)-1)) != 0 || !chosen(index >> shift) {
            HELD_BACK.fetch_add(1, Ordering::Relaxed);
            return None;
        }
    }
    let pair = start(list, program, indirect);
    if pair.is_none() {
        SKIPPED.fetch_add(1, Ordering::Relaxed);
    }
    pair
}

// Exclusive recording, as for cardzones::mark. No lock across the draw
// code. Only end() publishes a completed pair. An abandoned begin disables
// all further starts on that recording and is never resolved.
#[must_use]
pub(crate) struct Pair<'a> {
    list: &'a HostList,
    index: usize,
    program: &'static str,
    indirect: bool,
}

fn start<'a>(list: &'a HostList, program: &'static str, indirect: bool) -> Option<Pair<'a>> {
    if !enabled() || LIMIT.load(Ordering::Acquire) == 0 {
        return None;
    }
    let mut m = list.zones.marks();
    let index = m.marks.len();
    if index >= MAX_PAIRS || m.on || m.closed != 0 {
        return None;
    }
    if m.stamps.is_none()
        && let Some(spare) = IDLE.lock().unwrap_or_else(|e| e.into_inner()).pop()
    {
        *m = spare;
        REUSED.fetch_add(1, Ordering::Relaxed);
    }
    if m.stamps.is_none() {
        if LIMIT.load(Ordering::Acquire) < 8 { return None; }
        LIVE.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
            (n < MAX_HEAPS).then_some(n + 1)
        })
        .ok()?;
        let lease = Lease;
        m.stamps = Some(stamps(2 * MAX_PAIRS as u32)?);
        m.arc = Some(lease);
    }
    let heap = &m.stamps.as_ref()?.heap;
    // SAFETY: open recording, one heap per list, two reserved positions per pair.
    unsafe {
        list.list
            .EndQuery(heap, D3D12_QUERY_TYPE_TIMESTAMP, (index * 2) as u32)
    };
    m.on = true;
    list.zones.key.store(1, Ordering::Relaxed);
    Some(Pair {
        list,
        index,
        program,
        indirect,
    })
}

impl Pair<'_> {
    pub(crate) fn end(self) {
        let mut m = self.list.zones.marks();
        if !m.on || m.closed != 0 || m.marks.len() != self.index {
            return;
        }
        let Some(s) = &m.stamps else { return };
        // SAFETY: second position reserved by start on this same list.
        unsafe {
            self.list.list.EndQuery(
                &s.heap,
                D3D12_QUERY_TYPE_TIMESTAMP,
                (self.index * 2 + 1) as u32,
            )
        };
        m.marks.push(Mark {
            scope: self.indirect.then_some("indirect"),
            name: Cow::Borrowed(self.program),
        });
        m.on = false;
    }
}

pub(super) fn close(list: &HostList) {
    if list.zones.key.load(Ordering::Relaxed) == 0 {
        return;
    }
    let mut m = list.zones.marks();
    let Some(s) = &m.stamps else { return };
    if m.on {
        // A begin without its end owns one extra query outside the prefix.
        SKIPPED.fetch_add(1, Ordering::Relaxed);
    }
    let n = 2 * m.marks.len();
    if n == 0 || n > s.count as usize || m.closed != 0 {
        return;
    }
    // SAFETY: contiguous prefix of completed pairs only, readback in COPY_DEST.
    unsafe {
        list.list
            .ResolveQueryData(&s.heap, D3D12_QUERY_TYPE_TIMESTAMP, 0, n as u32, &s.back, 0)
    };
    m.closed = n;
}

#[derive(Default, Copy, Clone)]
struct Total {
    ticks: u64,
    peak: u64,
    valid: u64,
    invalid: u64,
    zero: u64,
    indirect: u64,
}

impl Total {
    fn add(&mut self, a: u64, b: u64, indirect: bool) {
        if a == u64::MAX || b == u64::MAX || b < a || self.ticks.checked_add(b - a).is_none() {
            self.invalid += 1;
            return;
        }
        let ticks = b - a;
        self.ticks += ticks;
        self.peak = self.peak.max(ticks);
        self.zero += u64::from(ticks == 0);
        self.valid += 1;
        self.indirect += u64::from(indirect);
    }
}

type Data = [[Total; PROGRAMS.len()]; 2];
static DATA: Mutex<Option<Data>> = Mutex::new(None);

pub(super) fn landed(queue: usize, list: &HostList) {
    if list.zones.key.load(Ordering::Relaxed) == 0 {
        return;
    }
    let m = list.zones.marks();
    let Some(s) = &m.stamps else { return };
    if m.closed == 0 || m.closed != 2 * m.marks.len() || m.closed > s.count as usize {
        return;
    }
    // SAFETY: called from the normal flight retirement after the fence.
    // The list owns the mapped buffer and cannot reset until landing ends.
    let t = unsafe { std::slice::from_raw_parts(s.at, m.closed) };
    let mut guard = DATA.lock().unwrap_or_else(|e| e.into_inner());
    let totals = &mut guard.get_or_insert_with(Default::default)[queue];
    for (item, pair) in m.marks.iter().zip(t.chunks_exact(2)) {
        if let Some(k) = PROGRAMS.iter().position(|&s| s == item.name.as_ref()) {
            totals[k].add(pair[0], pair[1], item.scope.is_some());
        }
    }
}

pub(super) fn report() {
    if !enabled() {
        return;
    }
    let data = DATA
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
        .unwrap_or_default();
    let frames = FRAMES.swap(0, Ordering::Relaxed);
    let skipped = SKIPPED.swap(0, Ordering::Relaxed);
    let withheld = HELD_BACK.swap(0, Ordering::Relaxed);
    let recycled = REUSED.swap(0, Ordering::Relaxed);
    let rate = rate();
    // Follow the runtime's adaptive forecast instead of reintroducing
    // independent physical/commit thresholds from the original prototype.
    let budget = limit(crate::pipeline::avail_memory_headroom().map(crate::pressure::spare));
    let low = budget < 8;
    pressure(budget);
    let live = LIVE.load(Ordering::Relaxed);
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let block = NEXT.fetch_add(1, Ordering::Relaxed);
    let mask = data.iter().enumerate().fold(0usize, |m, (q, row)| {
        m | (usize::from(row.iter().any(|v| v.valid + v.invalid > 0)) << q)
    });
    let annotated = crate::pipeline::arc_trace::visibility();
    let schema = if annotated { " roles=2" } else { "" };
    tracing::info!(
        "Arc pairs block={block} frames={frames} skipped={skipped} heaps={live} mask={mask} rate={rate} withheld={withheld} recycled={recycled} pressure={} keep={budget}{schema}",
        u8::from(low)
    );
    for (queue, row) in data.iter().enumerate() {
        if !row.iter().any(|v| v.valid + v.invalid > 0) {
            continue;
        }
        let hz = crate::host::host()
            .and_then(|h| h.queue_clock(queue))
            .map_or(0, |(_, hz)| hz);
        let groups = if annotated { PROGRAMS.len() } else { BASE_GROUPS };
        for (program, v) in PROGRAMS[..groups].iter().zip(row) {
            tracing::info!(
                "Arc pair block={block} queue={queue} program={program} hz={hz} valid={} indirect={} zero={} invalid={} ticks={} peak={}",
                v.valid,
                v.indirect,
                v.zero,
                v.invalid,
                v.ticks,
                v.peak
            );
        }
    }
}

#[test]
fn selective_blocks_rotate_and_never_double_pick() {
    let mut seen = 0u64;
    for block in 0..4096u64 {
        let mut picks = (0..64).filter(|&i| chosen(64 * block + i));
        seen |= 1 << picks.next().unwrap();
        assert!(picks.next().is_none());
    }
    assert_eq!(seen, u64::MAX);
}

#[test]
fn select_exact_program_and_reject_regressing_ticks() {
    let name = "[compute 512416d975ace48b]";
    assert_eq!(select(true, name), Some(PROGRAMS[0]));
    for bad in [
        "[compute 512416d975ace48]",
        "[mesh 512416d975ace48b]",
        "[compute 512416d975ace48b, pixel 1]",
    ] {
        assert!(select(true, bad).is_none());
    }
    assert!(select(false, name).is_none());
    let mut t = Total::default();
    for (a, b) in [(10, 20), (5, 5), (100, 98), (4, u64::MAX), (8, 19)] {
        t.add(a, b, a == 8);
    }
    assert_eq!(
        (t.ticks, t.peak, t.valid, t.indirect, t.invalid, t.zero),
        (21, 11, 3, 1, 2, 1)
    );
}

#[test]
#[ignore = "isolated Arc B580 process with D3D12 Debug Layer and LARP_ARC_GPU_PAIRS=1"]
fn arc_b580_timestamps_across_resets() {
    use crate::hostmem::Pool;
    let gpu = crate::host::host().unwrap();
    assert!(enabled() && gpu.is_arc_b580());
    assert!(gpu.queue_clock(0).is_some_and(|(_, hz)| hz > 0));
    let size = 256 * 1024;
    let (src, ptr) = gpu.upload_buffer(Pool::Diagnostics, size).unwrap();
    let dst = gpu.uav_buffer(Pool::Diagnostics, size).unwrap();
    // SAFETY: the whole buffer is mapped for this test and kept through all executions.
    unsafe { ptr.write_bytes(0x63, size as usize) };
    let list = gpu.new_list().unwrap();
    for (round, n) in [MAX_PAIRS, 2, 0, 1].into_iter().enumerate() {
        if round > 0 {
            list.reset();
        }
        assert_eq!(list.zones.key.load(Ordering::Relaxed), 0);
        list.note_gpu_work();
        for _ in 0..n {
            let pair = start(&list, PROGRAMS[0], false).unwrap();
            // SAFETY: independent live resources of the same size, in upload and common states.
            unsafe { list.list.CopyBufferRegion(&dst, 0, &src, 0, size) };
            pair.end();
        }
        if round == 0 {
            assert!(start(&list, PROGRAMS[0], false).is_none());
        } else if round == 1 || round == 2 {
            let _abandoned = start(&list, PROGRAMS[1], false).unwrap();
            assert!(start(&list, PROGRAMS[2], false).is_none());
        }
        list.close();
        gpu.execute(&[&list]);
        assert_eq!(list.zones.marks().closed, 2 * n);
        // execute() waits synchronously, so there is no late flight callback.
        landed(0, &list);
        let data = DATA.lock().unwrap().take().unwrap_or_default();
        let v = data[0][0];
        assert_eq!((v.valid, v.invalid, data[0][1].valid), (n as u64, 0, 0));
        assert_eq!(LIVE.load(Ordering::Relaxed), 1);
        println!(
            "round={round} resolved={n} ticks={} zero={}",
            v.ticks, v.zero
        );
        if round == 0 {
            assert!(v.ticks > 0);
        }
    }
    list.release();
    drop(list);
    assert_eq!(REUSED.load(Ordering::Relaxed), 3);
    assert_eq!(IDLE.lock().unwrap().len(), 1);
    pressure(2);
    let next = gpu.new_list().unwrap();
    next.note_gpu_work();
    start(&next, PROGRAMS[2], false).unwrap().end();
    assert_eq!(REUSED.load(Ordering::Relaxed), 4);
    pressure(0);
    assert!(start(&next, PROGRAMS[2], false).is_none());
    assert_eq!(LIVE.load(Ordering::Relaxed), 1);
    next.close();
    gpu.execute(&[&next]);
    landed(0, &next);
    assert_eq!(DATA.lock().unwrap().take().unwrap()[0][2].valid, 1);
    next.release();
    pressure(8);
    assert_eq!(LIVE.load(Ordering::Relaxed), 0);
    assert_eq!(SKIPPED.load(Ordering::Relaxed), 2);
    assert!(gpu.log_messages().is_none());
}
