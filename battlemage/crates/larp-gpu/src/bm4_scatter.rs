// SPDX-License-Identifier: GPL-3.0-or-later
//! B580-only small fed-heap writes. VODKA RC.3 HeapScatter and LarpCity
//! inspired the plan. Never use a second queue for rendering. The existing
//! copy queue precedes a bounded dispatch on DIRECT and follows its signal.
//! No host fence is advanced by this transport. All other sends stay intact.
use super::*;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

const MAX: u32 = 4096;
const MIN: usize = 128;
const GROUPS: usize = 64;
const MAX_REGIONS: usize = 16384;
const MAX_TABLES: usize = 32;
const CODE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/bm4_scatter.dxil"));
static KERNEL: OnceLock<Option<Kernel>> = OnceLock::new();
static TOTAL: [AtomicU64; 12] = [const { AtomicU64::new(0) }; 12];
fn count(k: usize, n: usize) {
    TOTAL[k].fetch_add(n as u64, Relaxed);
}
fn requested() -> bool {
    static SET: OnceLock<bool> = OnceLock::new();
    *SET.get_or_init(|| std::env::var("AKITO_BM4_B580_SCATTER").as_deref() == Ok("wide32"))
}

thread_local! {static GRAPHICS_SUBMIT:std::cell::Cell<bool>=const{std::cell::Cell::new(false)};}
pub(super) struct Scope(bool);
#[inline]
pub(super) fn scope(eligible: bool) -> Option<Scope> {
    if !requested() {
        return None;
    }
    Some(Scope(GRAPHICS_SUBMIT.replace(eligible)))
}
impl Drop for Scope {
    fn drop(&mut self) {
        GRAPHICS_SUBMIT.set(self.0);
    }
}
pub(super) fn report(frames: f64) {
    if frames <= 0.0 || !requested() {
        return;
    }
    let a = TOTAL.each_ref().map(|x| x.swap(0, Relaxed) as f64 / frames);
    tracing::info!(
        "BM4 scatter frames={frames:.0} batches={:.4} regions={:.3} bytes={:.3} residual={:.4} groups={:.3} conflicts={:.4} unsupported={:.4} busy={:.4} cpu_us={:.4} fallback={:.4} linear={:.4} compact={:.4}",
        a[0],
        a[1],
        a[2],
        a[3],
        a[4],
        a[5],
        a[6],
        a[7],
        a[8],
        a[9],
        a[10],
        a[11]
    );
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C)]
struct Entry {
    src: u32,
    dst: u32,
    len: u32,
    pad: u32,
}
const _: () = assert!(std::mem::size_of::<Entry>() == 16);
fn entry(src: u64, dst: u64, len: u64) -> Option<Entry> {
    if len == 0
        || len > MAX as u64
        || ((src | dst | len) & 3) != 0
        || src.checked_add(len)? > u32::MAX as u64
        || dst.checked_add(len)? > u32::MAX as u64
    {
        return None;
    }
    Some(Entry {
        src: src as u32,
        dst: dst as u32,
        len: len as u32,
        pad: 0,
    })
}
#[derive(Clone, Copy)]
struct Row {
    source: usize,
    src: u64,
    dst: u64,
    bytes: u64,
    id: usize,
}
struct Part {
    index: usize,
    offset: usize,
    n: u32,
}
struct Plan {
    blocks: Vec<Entry>,
    parts: Vec<Part>,
    copy: Vec<usize>,
    payload: usize,
}
// Make the same plan directly from disjoint, monotonically ordered rows.
// The normal inspection still validates source and destination descriptors.
// If order is not established (including residual copies), use the full
// sorter. No GPU command or table is recorded during either pass.
fn monotone(
    n: usize,
    mut get: impl FnMut(usize) -> Result<Row, usize>,
) -> Result<Option<Plan>, usize> {
    if !(MIN..=MAX_REGIONS).contains(&n) {
        return Err(6);
    }
    let mut result = Plan {
        blocks: Vec::with_capacity(n),
        parts: Vec::with_capacity(2),
        copy: Vec::new(),
        payload: 0,
    };
    let mut end = 0;
    let (mut prev, mut raw_source, mut switches) = (None, None, 0usize);
    for i in 0..n {
        let x = get(i)?;
        if x.dst < end {
            return Ok(None);
        }
        if x.bytes == 0 || x.src.checked_add(x.bytes).is_none() {
            return Err(5);
        }
        end = x.dst.checked_add(x.bytes).ok_or(5usize)?;
        if raw_source != Some(x.source) {
            switches += 1;
            if switches > GROUPS {
                return Ok(None);
            }
            raw_source = Some(x.source);
        }
        let Some(e) = entry(x.src, x.dst, x.bytes) else {
            result.copy.push(x.id);
            continue;
        };
        if prev != Some(x.source) {
            prev = Some(x.source);
            result.parts.push(Part {
                index: x.id,
                offset: result.blocks.len(),
                n: 0,
            });
        }
        result.parts.last_mut().unwrap().n += 1;
        result.blocks.push(e);
        result.payload += e.len as usize;
    }
    if result.blocks.len() < MIN || result.blocks.len() < result.parts.len() * 16 {
        return Err(6);
    }
    // CopyRef indices arrive in source order. Keep this check for test callers.
    if !result.copy.is_sorted() {
        result.copy.sort_unstable();
    }
    Ok(Some(result))
}
fn linear_requested() -> bool {
    static MODE: OnceLock<bool> = OnceLock::new();
    *MODE.get_or_init(|| {
        matches!(
            std::env::var("AKITO_BM4_SCATTER_PLAN").as_deref(),
            Ok("linear" | "compact")
        )
    })
}

fn compact_requested() -> bool {
    static MODE: OnceLock<bool> = OnceLock::new();
    *MODE.get_or_init(|| std::env::var("AKITO_BM4_SCATTER_PLAN").as_deref() == Ok("compact"))
}

// A sort key uses the full destination byte address followed by a local index.
// Do not use Row::id here: the list may start after a non-heap prefix.
// On x86-64 this moves eight bytes per slot instead of a 40-byte Row. There
// are no GPU addresses or resources retained beyond this submission.
const INDEX_BITS: u32 = 14;
const INDEX_MASK: u64 = (1 << INDEX_BITS) - 1;
const _: () = assert!(MAX_REGIONS <= (1 << INDEX_BITS));

fn compact_order(raw: &[Row]) -> Result<Option<Vec<u64>>, usize> {
    if !(MIN..=MAX_REGIONS).contains(&raw.len()) {
        return Err(6);
    }
    let mut keys = Vec::with_capacity(raw.len());
    for (i, r) in raw.iter().enumerate() {
        if r.dst > (u64::MAX >> INDEX_BITS) {
            return Ok(None); // retain the original 64-bit sorter
        }
        keys.push((r.dst << INDEX_BITS) | i as u64);
    }
    keys.sort_unstable();
    let mut end = 0;
    let mut switches = 0;
    let mut prev = None;
    for &key in &keys {
        let x = &raw[(key & INDEX_MASK) as usize];
        // Prove non-overlap for ALL rows, even unaligned/oversized residuals.
        if x.dst < end || x.bytes == 0 || x.src.checked_add(x.bytes).is_none() {
            return Err(5);
        }
        end = x.dst.checked_add(x.bytes).ok_or(5usize)?;
        if prev != Some(x.source) {
            switches += 1;
            prev = Some(x.source);
        }
    }
    if switches > GROUPS {
        keys.sort_unstable_by_key(|&key| (raw[(key & INDEX_MASK) as usize].source, key));
    }
    Ok(Some(keys))
}

fn compact_split(raw: Vec<Row>) -> Result<Plan, usize> {
    // The 512-row clustered case regressed on the i7-10700K. Leave small
    // batches on the reference path; in-order batches already use monotone.
    if raw.len() < 2048 {
        return split(raw);
    }
    let Some(keys) = compact_order(&raw)? else {
        return split(raw);
    };
    let plan = assemble(keys.into_iter().map(|key| raw[(key & INDEX_MASK) as usize]))?;
    count(11, 1);
    Ok(plan)
}

fn split(mut raw: Vec<Row>) -> Result<Plan, usize> {
    if raw.len() < MIN || raw.len() > MAX_REGIONS {
        return Err(6);
    }
    // Include unsupported and streamed regions in the overlap proof. Even
    // one pair touching the same byte requires the original ordered plan.
    raw.sort_unstable_by_key(|r| r.dst);
    let mut end = 0;
    for x in &raw {
        if x.dst < end || x.bytes == 0 || x.src.checked_add(x.bytes).is_none() {
            return Err(5);
        }
        end = x.dst.checked_add(x.bytes).ok_or(5usize)?;
    }
    // Interleaved staging arenas can otherwise turn one source into
    // thousands of dispatches. Group only AFTER checking the complete
    // destination set. Residual COPY entries are restored to source order.
    if raw
        .windows(2)
        .filter(|w| w[0].source != w[1].source)
        .take(GROUPS)
        .count()
        == GROUPS
    {
        raw.sort_unstable_by_key(|r| (r.source, r.dst));
    }
    assemble(raw.into_iter())
}

fn assemble(raw: impl ExactSizeIterator<Item = Row>) -> Result<Plan, usize> {
    let mut result = Plan {
        blocks: Vec::with_capacity(raw.len()),
        parts: Vec::new(),
        copy: Vec::new(),
        payload: 0,
    };
    let mut prev = None;
    for x in raw {
        let Some(e) = entry(x.src, x.dst, x.bytes) else {
            result.copy.push(x.id);
            continue;
        };
        if prev != Some(x.source) {
            if result.parts.len() == GROUPS {
                return Err(6);
            }
            prev = Some(x.source);
            result.parts.push(Part {
                index: x.id,
                offset: result.blocks.len(),
                n: 0,
            });
        }
        result.parts.last_mut().unwrap().n += 1;
        result.blocks.push(e);
        result.payload += e.len as usize;
    }
    if result.blocks.len() < MIN || result.blocks.len() < result.parts.len() * 16 {
        return Err(6);
    }
    result.copy.sort_unstable();
    Ok(result)
}

struct Table {
    buffer: ID3D12Resource,
    ptr: usize,
    until: u64,
    // Hold the immutable sources and original destination until this
    // dispatch's signal has really landed, independently of list recycling.
    held: Vec<ID3D12Resource>,
}
struct Kernel {
    pso: ID3D12PipelineState,
    root: ID3D12RootSignature,
    fence: ID3D12Fence,
    last: AtomicU64,
    tables: Mutex<Vec<Table>>,
}

impl Kernel {
    fn create(host: &Host) -> windows::core::Result<Self> {
        let root = root_signature_from_params(
            &host.device,
            &[
                root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_SRV, 0),
                root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_SRV, 1),
                root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_UAV, 0),
            ],
        )?;
        // SAFETY: the signature and embedded DXIL remain live through PSO creation.
        unsafe {
            let pso: ID3D12PipelineState =
                host.device
                    .CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                        pRootSignature: std::mem::transmute_copy(&root),
                        CS: D3D12_SHADER_BYTECODE {
                            pShaderBytecode: CODE.as_ptr().cast(),
                            BytecodeLength: CODE.len(),
                        },
                        ..Default::default()
                    })?;
            let fence: ID3D12Fence = host.device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?;
            Ok(Self {
                pso,
                root,
                fence,
                last: AtomicU64::new(0),
                tables: Mutex::new(Vec::new()),
            })
        }
    }
    // Only under host.submitted. The private signal orders table reuse.
    fn acquire(&self, host: &Host) -> Option<Table> {
        // SAFETY: reading the live private fence, never advancing it here.
        let done = unsafe { self.fence.GetCompletedValue() };
        if done == u64::MAX {
            return None;
        }
        let mut tables = self.tables.try_lock().ok()?;
        if let Some(i) = tables.iter().position(|t| t.until <= done) {
            let mut t = tables.swap_remove(i);
            drop(tables);
            t.held.clear();
            return Some(t);
        }
        if tables.len() >= MAX_TABLES {
            return None;
        }
        drop(tables);
        let (buffer, p) = host.upload_buffer(Pool::Upload, (16 * MAX_REGIONS) as u64)?;
        if p.is_null() {
            return None;
        }
        Some(Table {
            buffer,
            ptr: p as usize,
            until: 0,
            held: Vec::new(),
        })
    }
}

// Every readable or writable byte is checked before issuing either half
// of a batch. Heap uploads are a suffix built by small_and_heap_send.
// Nonheap sends must not reference the buffer transitioned to UAV.
fn inspect(copies: &[CopyRef<'_>]) -> Result<(usize, Plan), usize> {
    let first = copies
        .iter()
        .position(|c| matches!(c.class, CopyClass::Heap))
        .ok_or(6usize)?;
    let tail = &copies[first..];
    if !(MIN..=MAX_REGIONS).contains(&tail.len()) {
        return Err(6);
    }
    let target = tail[0].to;
    let dst = target.as_raw();
    if copies[..first]
        .iter()
        .any(|c| c.to.as_raw() == dst || c.from.as_raw() == dst)
    {
        return Err(5);
    }
    // SAFETY: host references pin all resources during this call.
    let desc = unsafe { target.GetDesc() };
    if desc.Dimension != D3D12_RESOURCE_DIMENSION_BUFFER
        || !desc
            .Flags
            .contains(D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS)
        || unsafe { target.GetGPUVirtualAddress() } == 0
    {
        return Err(6);
    }
    let mut last = None;
    let mut avail = 0;
    let mut get = |i: usize| -> Result<Row, usize> {
        let c = &tail[i];
        let source = c.from.as_raw() as usize;
        if !matches!(c.class, CopyClass::Heap) || c.to.as_raw() != dst || c.from.as_raw() == dst {
            return Err(5);
        }
        if last != Some(source) {
            let d = unsafe { c.from.GetDesc() };
            if d.Dimension != D3D12_RESOURCE_DIMENSION_BUFFER
                || d.Flags.contains(D3D12_RESOURCE_FLAG_DENY_SHADER_RESOURCE)
                || unsafe { c.from.GetGPUVirtualAddress() } == 0
            {
                return Err(6);
            }
            last = Some(source);
            avail = d.Width;
        }
        if c.offset.checked_add(c.len).is_none_or(|b| b > avail)
            || c.at.checked_add(c.len).is_none_or(|b| b > desc.Width)
        {
            return Err(6);
        }
        Ok(Row {
            source,
            src: c.offset,
            dst: c.at,
            bytes: c.len,
            id: first + i,
        })
    };
    if linear_requested() {
        if let Some(plan) = monotone(tail.len(), &mut get)? {
            count(10, 1);
            return Ok((first, plan));
        }
    }
    let mut raw = Vec::with_capacity(tail.len());
    for i in 0..tail.len() {
        raw.push(get(i)?);
    }
    let plan = if compact_requested() {
        compact_split(raw)?
    } else {
        split(raw)?
    };
    Ok((first, plan))
}

fn after_write(dst: &ID3D12Resource) -> D3D12_RESOURCE_BARRIER {
    // Later views may use a distinct placed resource over the same memory.
    use std::mem::ManuallyDrop;
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_ALIASING,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Aliasing: ManuallyDrop::new(D3D12_RESOURCE_ALIASING_BARRIER {
                // SAFETY: same borrowed reference representation as transition().
                pResourceBefore: unsafe { std::mem::transmute_copy(dst) },
                pResourceAfter: ManuallyDrop::new(None),
            }),
        },
    }
}
pub(super) fn send(h: &Host, number: u64, copies: &[CopyRef<'_>]) -> bool {
    if !requested() || !GRAPHICS_SUBMIT.get() || copies.len() < MIN {
        return false;
    }
    if !is_intel()
        || host_device_id() != 0xe20b
        || coalesce_sends()
        || PRE_GRAPHICS.with(|s| s.borrow().0)
        || crate::heapfeed::direct_wanted()
        || h.has_flights(crate::queues::COMPUTE, 0)
    {
        count(6, 1);
        return false;
    }
    let start = std::time::Instant::now();
    let result = try_send(h, number, copies);
    count(8, start.elapsed().as_micros() as usize);
    if let Err(reason) = result {
        count(reason, 1);
        count(9, 1);
        return false;
    }
    true
}

fn try_send(h: &Host, number: u64, copies: &[CopyRef<'_>]) -> Result<(), usize> {
    let (first, plan) = inspect(copies)?;
    let k = KERNEL
        .get_or_init(|| match Kernel::create(h) {
            Ok(k) => Some(k),
            Err(e) => {
                tracing::warn!(error=%e,"BM4 scatter kernel unavailable, staying on COPY");
                None
            }
        })
        .as_ref()
        .ok_or(6usize)?;
    let mut table = k.acquire(h).ok_or(7usize)?;
    let dst = copies[first].to;
    table.held.push(dst.clone());
    for part in &plan.parts {
        table.held.push(copies[part.index].from.clone());
    }
    let rest: Vec<_> = (0..first)
        .chain(plan.copy.iter().copied())
        .map(|i| {
            let c = &copies[i];
            CopyRef {
                class: c.class,
                to: c.to,
                from: c.from,
                offset: c.offset,
                at: c.at,
                len: c.len,
            }
        })
        .collect();
    // SAFETY: the reusable whole upload is mapped to MAX_REGIONS entries.
    // Its previous signal has completed. This submit holds the exclusive
    // host lock and remains sole owner until publication below.
    let addr = unsafe { table.buffer.GetGPUVirtualAddress() };
    if addr == 0 {
        return Err(6);
    }
    unsafe {
        std::ptr::copy_nonoverlapping(
            plan.blocks.as_ptr().cast::<u8>(),
            table.ptr as *mut u8,
            plan.blocks.len() * 16,
        );
    }
    std::sync::atomic::fence(std::sync::atomic::Ordering::SeqCst);
    let Some((lease, list)) = h.small_list() else {
        return Err(7);
    };
    crate::cardzones::layer(&list, true, "layer: Akito Xe2 small heap scatter");
    // SAFETY: no live compute consumers. The copy fence precedes this
    // dispatch; the last DIRECT read of the heap is earlier on this queue.
    // Disjoint destinations also exclude WAW between dispatches.
    let recorded: windows::core::Result<ID3D12CommandList> = unsafe {
        list.ResourceBarrier(&[transition(
            dst,
            D3D12_RESOURCE_STATE_COMMON,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
        )]);
        list.SetComputeRootSignature(&k.root);
        list.SetPipelineState(&k.pso);
        list.SetComputeRootUnorderedAccessView(2, dst.GetGPUVirtualAddress());
        for part in &plan.parts {
            list.SetComputeRootShaderResourceView(
                0,
                copies[part.index].from.GetGPUVirtualAddress(),
            );
            list.SetComputeRootShaderResourceView(1, addr + (16 * part.offset) as u64);
            list.Dispatch(part.n, 1, 1);
        }
        list.ResourceBarrier(&[
            transition(
                dst,
                D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                D3D12_RESOURCE_STATE_COMMON,
            ),
            after_write(dst),
        ]);
        crate::cardzones::layer_close(&list);
        crate::submitzones::host(|| {
            list.Close()?;
            list.cast()
        })
    };
    let command =
        recorded.unwrap_or_else(|e| fail(format_args!("scatter list could not be closed ({e})")));
    let graphics = crate::queues::GRAPHICS;
    // Commit point. A fallback may not replay even part of this batch.
    if !rest.is_empty() {
        h.copy_send_refs(number, &rest);
    }
    h.behind_copies(graphics);
    h.graphics_send(crate::queues::SEND_COPIES, |_| true);
    let next = k.last.fetch_add(1, Relaxed) + 1;
    // SAFETY: each Wait names an already enqueued signal. Future COPY
    // writes cannot overtake us, even for a fallback in the very next batch.
    // The normal sends_signal still orders subsequent compute consumers.
    let sent = crate::submitzones::host(|| unsafe {
        h.execute_or_queue_graphics(command);
        h.queues[graphics].Signal(&k.fence, next)?;
        h.copy_queue.Wait(&k.fence, next)
    });
    if let Err(e) = sent {
        fail(format_args!("scatter queues could not be ordered ({e})"));
    }
    h.card_sent(graphics);
    keep_small(number, (lease, list), Vec::new());
    table.until = next;
    k.tables
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push(table);
    count(0, 1);
    count(1, plan.blocks.len());
    count(2, plan.payload);
    count(3, plan.copy.len());
    count(4, plan.parts.len());
    Ok(())
}

// Raw byte address and fanout tests run without a device.
#[cfg(test)]
mod tests {
    use super::*;
    fn rows(n: usize) -> Vec<Row> {
        (0..n)
            .map(|i| Row {
                source: 1 + i / 128,
                src: (i * 48) as u64,
                dst: (i * 64) as u64,
                bytes: 36,
                id: i,
            })
            .collect()
    }
    #[test]
    fn bm4_scatter_compact_matches_original_and_all_fallbacks() {
        fn check(rows: Vec<Row>) {
            match (split(rows.clone()), compact_split(rows)) {
                (Ok(a), Ok(b)) => {
                    assert_eq!(a.blocks, b.blocks);
                    assert_eq!(a.payload, b.payload);
                    assert_eq!(a.copy, b.copy);
                    assert_eq!(a.parts.len(), b.parts.len());
                    for (x, y) in a.parts.iter().zip(b.parts) {
                        assert_eq!((x.index, x.offset, x.n), (y.index, y.offset, y.n));
                    }
                }
                (Err(a), Err(b)) => assert_eq!(a, b),
                _ => panic!("compact scatter disagrees with the reference"),
            }
        }

        for n in [
            0,
            MIN - 1,
            MIN,
            MIN + 1,
            769,
            4096,
            13106,
            MAX_REGIONS,
            MAX_REGIONS + 1,
        ] {
            let mut input = rows(n);
            for (i, x) in input.iter_mut().enumerate() {
                x.id += 40000;
                x.source = (i / 640) % 3;
            }
            check(input.clone());
            input.reverse();
            check(input.clone());
            for (i, x) in input.iter_mut().enumerate() {
                x.bytes = if i % 19 == 0 { 29 } else { 36 };
                x.source = i % 3;
            }
            check(input.clone());
            if n >= MIN {
                input[1].dst = input[0].dst + 1;
                check(input);
            }
        }
        // Random permutations, including interleaved staging pages and a
        // residual copy whose destination conflicts with a supported copy.
        let mut seed = 71237u64;
        for case in 0..128 {
            let mut data = rows(2048 + case * 15);
            for i in (1..data.len()).rev() {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                data.swap(i, ((seed >> 32) as usize) % (i + 1));
            }
            for (i, x) in data.iter_mut().enumerate() {
                x.id = i + 123;
                x.source = i % (1 + case % 67);
                if i % 37 == 0 {
                    x.src += 1;
                }
            }
            check(data.clone());
            data[0].dst = data[1].dst;
            check(data);
        }
        for (src, dst, bytes) in [
            (0, 1 << 55, 36),
            (0, u64::MAX - 4, 9),
            (u64::MAX, 0, 16),
            (0, 0, 0),
            (0, 0, 8192),
        ] {
            let mut data = rows(2048);
            data[0] = Row {
                source: 1,
                src,
                dst,
                bytes,
                id: 0,
            };
            check(data);
        }
    }

    #[test]
    fn bm4_scatter_sorted_and_linear_are_equal_including_residual() {
        for n in [128, 129, 256, 2030, 4096, 8192, 16384] {
            let mut rows = rows(n);
            for (i, x) in rows.iter_mut().enumerate() {
                x.source = i / 2048;
                if n > 128 && i % 503 == 7 {
                    x.bytes = 35;
                }
            }
            let p = split(rows.clone()).unwrap();
            let q = monotone(rows.len(), |i| Ok(rows[i])).unwrap().unwrap();
            assert_eq!(p.copy, q.copy);
            assert_eq!(p.payload, q.payload);
            assert_eq!(p.blocks, q.blocks);
            let groups = |a: &Plan| {
                a.parts
                    .iter()
                    .map(|s| (s.index, s.offset, s.n))
                    .collect::<Vec<_>>()
            };
            assert_eq!(groups(&p), groups(&q));
        }
        let mut input = rows(256);
        input.swap(1, 2);
        assert!(monotone(256, |i| Ok(input[i])).unwrap().is_none());
        assert!(split(input.clone()).is_ok());
        input[2].dst = input[1].dst + 3;
        assert!(monotone(256, |i| Ok(input[i])).unwrap().is_none());
        assert_eq!(split(input).err(), Some(5));
        let mut input = rows(256);
        for (i, r) in input.iter_mut().enumerate() {
            r.source = i % 2;
        }
        assert!(monotone(256, |i| Ok(input[i])).unwrap().is_none());
        assert!(split(input).is_ok());
        let mut input = rows(256);
        input[127].src = u64::MAX;
        assert_eq!(monotone(256, |i| Ok(input[i])).err(), Some(5));
        assert_eq!(
            monotone(256, |i| if i == 50 { Err(6) } else { Ok(input[i]) }).err(),
            Some(6)
        );
    }

    #[test]
    #[ignore = "Release-only CPU cost comparison"]
    fn bm4_scatter_micro_linear() {
        use std::{hint::black_box, time::Instant};
        for n in [128, 512, 1024, 4096, 8192, 16384] {
            let mut r = rows(n);
            for (i, x) in r.iter_mut().enumerate() {
                x.source = i / 2048;
            }
            let mut us = [Vec::new(), Vec::new()];
            for i in 0..14 {
                for linear in [i % 2 == 0, i % 2 != 0] {
                    let t = Instant::now();
                    for _ in 0..64 {
                        let raw = black_box(r.as_slice());
                        let v = if linear {
                            monotone(n, |ix| Ok(raw[ix])).unwrap().unwrap()
                        } else {
                            split(raw.to_vec()).unwrap()
                        };
                        black_box(v);
                    }
                    if i >= 3 {
                        us[linear as usize].push(t.elapsed().as_nanos() as f64 / 64000.0);
                    }
                }
            }
            for x in &mut us {
                x.sort_by(f64::total_cmp);
            }
            println!(
                "scatter CPU n={n} sorted_us={:.2} linear_us={:.2}",
                us[0][5], us[1][5]
            );
        }
    }
    #[test]
    fn bm4_scatter_refuses_overlap_alignment_wrap_and_excessive_fanout() {
        assert!(
            entry(3, 0, 32).is_none() && entry(0, 0, 0).is_none() && entry(0, 0, 4097).is_none()
        );
        assert!(entry(4, 8, 4096).is_some());
        assert!(entry(u32::MAX as u64 - 3, 0, 4).is_none());
        assert!(entry(0, u32::MAX as u64 - 3, 4).is_none());
        assert!(entry(0, u64::MAX - 3, 8).is_none());
        assert!(split(rows(MIN - 1)).is_err() && split(rows(MAX_REGIONS + 1)).is_err());
        let mut raw = rows(512);
        raw[0].bytes = 65; // unaligned residual also overlaps the next write
        assert_eq!(split(raw).err(), Some(5));
        let mut raw = rows(512);
        raw[300].dst = raw[434].dst;
        assert_eq!(split(raw).err(), Some(5));
        let mut raw = rows(512);
        for x in &mut raw {
            x.source = x.id;
        }
        assert_eq!(split(raw).err(), Some(6));
    }
    #[test]
    fn bm4_scatter_interleaved_sources_group_only_when_disjoint() {
        let mut raw = rows(2048);
        for row in &mut raw {
            row.source = row.id % 3;
        }
        let plan = split(raw.clone()).unwrap();
        assert_eq!(plan.parts.len(), 3);
        for part in plan.parts {
            assert!(
                plan.blocks[part.offset..part.offset + part.n as usize]
                    .iter()
                    .all(|e| e.dst as usize / 64 % 3 == part.index % 3)
            );
        }
        raw[0].bytes = 65;
        assert_eq!(split(raw).err(), Some(5));
    }
    #[test]
    fn bm4_scatter_partitions_each_byte_once_with_residual() {
        let mut raw = rows(1024);
        for x in raw.iter_mut().step_by(7) {
            x.bytes = 35;
        }
        raw.reverse();
        let p = split(raw.clone()).unwrap();
        assert_eq!(p.parts.len(), 8);
        assert_eq!(p.blocks.len() + p.copy.len(), 1024);
        let mut actual = vec![255u8; 65536];
        let mut expected = actual.clone();
        for r in raw {
            expected[r.dst as usize..(r.dst + r.bytes) as usize].fill(r.source as u8);
        }
        for part in p.parts {
            for r in &p.blocks[part.offset..part.offset + part.n as usize] {
                actual[r.dst as usize..(r.dst + r.len) as usize].fill((1 + part.index / 128) as u8);
            }
        }
        for id in p.copy {
            actual[id * 64..id * 64 + 35].fill((1 + id / 128) as u8);
        }
        assert_eq!(actual, expected);
    }
    #[test]
    #[ignore = "isolated B580 D3D12 hardware and queues"]
    fn bm4_scatter_b580_roundtrip() {
        on_failure(|message| {
            eprintln!("B580 isolated D3D12 test stopped: {message}");
            std::process::abort()
        });
        let h = host().expect("D3D12 device");
        assert!(is_intel() && host_device_id() == 0xe20b);
        assert!(requested());
        let _guard = h.submitted.lock().unwrap();
        let _state = scope(true);
        const N: usize = 8704;
        const BYTES: usize = N * 640 + 8192;
        let size = BYTES as u64;
        // Match Shadow::fed_copy including its leading space for other
        // element grids. A committed buffer cannot be aliased (D3D12 #528).
        check_feed_debug_layer(h);
        let _startup = h.log_messages();
        let (dst, _heap) = h
            .uav_buffer_in_heap(Pool::FedHeap, size.next_multiple_of(1 << 16), 2 << 16)
            .unwrap();
        let (base, p) = h.upload_buffer(Pool::FedHeap, size).unwrap();
        assert!(!p.is_null());
        // SAFETY: new private staging, mapped for BYTES and written before COPY.
        unsafe { p.write_bytes(0xcc, BYTES) };
        let mut expected = vec![0xcc; BYTES];
        let guard = unsafe {
            h.device
                .CreateFence::<ID3D12Fence>(0, D3D12_FENCE_FLAG_NONE)
                .unwrap()
        };
        eprintln!("B580 test stage initial COPY");
        h.copy_send_refs(
            1,
            &[CopyRef {
                class: CopyClass::Heap,
                to: &dst,
                from: &base,
                offset: 0,
                at: 0,
                len: size,
            }],
        );
        for version in 1..=3u64 {
            let mut sources = Vec::new();
            for j in 0..2 {
                let (src, p) = h.upload_buffer(Pool::FedHeap, size).unwrap();
                assert!(!p.is_null());
                let data: Vec<u8> = (0..BYTES)
                    .map(|i| ((i * 37 + i / 251 + version as usize * 17 + j * 89) % 251) as u8)
                    .collect();
                // SAFETY: exclusive fresh mapped source. Never modified in flight.
                unsafe {
                    std::ptr::copy_nonoverlapping(data.as_ptr(), p, BYTES);
                }
                sources.push((src, data));
            }
            let mut copies = Vec::new();
            for i in (0..N).rev() {
                let (src, data) = &sources[i / (N / 2)];
                let off = i * 608 + if i % 3 == 0 { 4 } else { 0 };
                let at = i * 640 + if i % 5 == 0 { 8 } else { 0 };
                let len = if i % 113 == 0 {
                    37
                } else {
                    [4, 32, 156, 224, 448, 512, 576][i % 7]
                };
                expected[at..at + len].copy_from_slice(&data[off..off + len]);
                copies.push(CopyRef {
                    class: CopyClass::Heap,
                    to: &dst,
                    from: src,
                    offset: off as u64,
                    at: at as u64,
                    len: len as u64,
                });
            }
            copies.push(CopyRef {
                class: CopyClass::Heap,
                to: &dst,
                from: &base,
                offset: 0,
                at: (N * 640) as u64,
                len: 8192,
            });
            eprintln!("B580 test stage mixed COPY and scatter");
            assert!(send(h, version, &copies), "scatter declined test plan");
            // Force overlapping subsequent batch to fallback. Its one COPY has
            // to see the dispatch, then a full-buffer readback on COPY sees both.
            let repeat: Vec<_> = (0..MIN)
                .map(|_| CopyRef {
                    class: CopyClass::Heap,
                    to: &dst,
                    from: &base,
                    offset: 32,
                    at: 640,
                    len: 4,
                })
                .collect();
            assert!(!send(h, version, &repeat));
            eprintln!("B580 test stage ordered fallback");
            h.copy_send_refs(version, &repeat[..1]);
            expected[640..644].fill(0xcc);
            let read = h.read_back_buffer(Pool::FedHeap, size).unwrap();
            h.copy_send_refs(
                version,
                &[CopyRef {
                    class: CopyClass::Heap,
                    to: &read,
                    from: &dst,
                    offset: 0,
                    at: 0,
                    len: size,
                }],
            );
            eprintln!("B580 test stage COPY readback");
            h.signal_copies();
            // SAFETY: all resources are retained until the COPY fence. No extra
            // waits inserted between the real scatter and the following COPY.
            unsafe {
                h.copy_queue.Signal(&guard, version).unwrap();
                let start = std::time::Instant::now();
                while guard.GetCompletedValue() < version {
                    assert!(start.elapsed().as_secs() < 12);
                    std::thread::yield_now();
                }
                assert_eq!(guard.GetCompletedValue(), version);
                let mut ptr = std::ptr::null_mut();
                read.Map(0, None, Some(&mut ptr)).unwrap();
                let got = std::slice::from_raw_parts(ptr.cast::<u8>(), BYTES);
                let diff = got.iter().zip(&expected).filter(|(a, b)| a != b).count();
                read.Unmap(0, None);
                eprintln!(
                    "B580 scatter seq={version} regions={N} bytes={BYTES} differences={diff}"
                );
                assert_eq!(diff, 0);
                h.device.GetDeviceRemovedReason().unwrap();
            }
        }
        check_feed_debug_layer(h);
        assert_eq!(TOTAL[0].load(Relaxed), 3);
        assert_eq!(TOTAL[5].load(Relaxed), 3);
        assert_eq!(
            KERNEL
                .get()
                .unwrap()
                .as_ref()
                .unwrap()
                .tables
                .lock()
                .unwrap()
                .len(),
            1
        );
    }
}
