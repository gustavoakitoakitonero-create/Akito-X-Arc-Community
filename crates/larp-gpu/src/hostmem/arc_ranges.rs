//! Opt-in B580 removal diagnostics. Records only address metadata on the
//! existing private data tags. A tag release is not proof of GPU use or
//! residency. No inference about textures or unobserved allocations.
use super::{ID3D12Resource, Pool};
use std::collections::VecDeque;
use std::io::{self, Write};
use std::num::NonZeroU64;
use std::sync::{Mutex, OnceLock};

mod related;
pub(crate) use related::{generation_mark, report_related};

const LIVE: usize = 32768;
// PID 12096 had already retired 70,843 buffers at removal. Keep a
// bounded metadata-only history, never a reference to a heap or resource.
const HISTORY: usize = 98304;
static WATCH: OnceLock<Mutex<Book>> = OnceLock::new();
#[cfg(test)]
static BYPASS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub(crate) fn enable() {
    WATCH.get_or_init(|| Mutex::new(Book::new(LIVE, HISTORY)));
    tracing::info!(
        live_cap = LIVE,
        history_cap = HISTORY,
        "Arc VA watch active"
    );
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Kind {
    Committed,
    Placed,
    BackingHeap,
    // A reservation says nothing about mapped tiles. Alias ranges intentionally
    // overlap a backing allocation and have an independent object lifetime.
    Reserved,
    Alias,
}
#[derive(Debug, Clone, Copy)]
struct Entry {
    id: u64,
    first: u64,
    last: u64,
    base: u64,
    width: u64,
    pool: Pool,
    kind: Kind,
    // Opaque same-session identity only. Heap pointers can be recycled.
    heap: usize,
    offset: u64,
    born: u64,
    born_frame: u64,
    released: Option<(u64, u64)>,
}
impl Entry {
    fn relation(&self, va: u64) -> Option<&'static str> {
        if va == 0 {
            return None;
        }
        let offset = va.checked_sub(self.base);
        if offset.is_some_and(|d| d < self.width) {
            return Some("byte");
        }
        // Diagnostic 4 KiB window only. Do not count alignment padding as payload.
        let end = self.base.checked_add(self.width.checked_sub(1)?)?;
        if (self.base >> 12..=end >> 12).contains(&(va >> 12)) {
            return Some("window4k");
        }
        if (va >> 12).checked_add(1) == Some(self.base >> 12) {
            return Some("before4k");
        }
        if (end >> 12).checked_add(1) == Some(va >> 12) {
            return Some("after4k");
        }
        None
    }
}

struct Book {
    cap: usize,
    history: usize,
    clock: u64,
    next: u64,
    missed: u64,
    evicted: u64,
    live: Vec<Option<Entry>>,
    free: Vec<u16>,
    recent: VecDeque<Entry>,
}
impl Book {
    fn new(cap: usize, history: usize) -> Self {
        assert!(cap <= 65536 && history > 0);
        Self {
            cap,
            history,
            clock: 0,
            next: 0,
            missed: 0,
            evicted: 0,
            live: vec![None; cap],
            free: (0..cap).rev().map(|n| n as u16).collect(),
            recent: VecDeque::with_capacity(history),
        }
    }
    fn add(&mut self, base: u64, width: u64, pool: Pool, kind: Kind) -> Option<NonZeroU64> {
        if base == 0
            || width == 0
            || base.checked_add(width - 1).is_none()
            || self.free.is_empty()
            || self.next == u64::MAX >> 16
        {
            self.missed += 1;
            return None;
        }
        self.next += 1;
        self.clock += 1;
        // A recycled slot cannot be retired by an earlier generation's ticket.
        let slot = self.free.pop()?;
        let id = (self.next << 16) | u64::from(slot);
        self.live[slot as usize] = Some(Entry {
            id,
            first: self.clock,
            last: 0,
            base,
            width,
            pool,
            kind,
            heap: 0,
            offset: 0,
            born: crate::host::started(),
            born_frame: crate::frame::current(),
            released: None,
        });
        NonZeroU64::new(id)
    }
    fn take(&mut self, id: u64) -> Option<Entry> {
        let slot = id as u16;
        let item = self.live.get_mut(slot as usize)?;
        if item.as_ref()?.id != id {
            return None;
        }
        self.free.push(slot);
        item.take()
    }
    #[cfg(test)]
    fn find(&self, id: u64) -> Option<&Entry> {
        self.live
            .get(id as u16 as usize)?
            .as_ref()
            .filter(|e| e.id == id)
    }
    fn release(&mut self, id: u64) {
        if let Some(mut item) = self.take(id) {
            self.clock += 1;
            item.last = self.clock;
            item.released = Some((crate::host::started(), crate::host::finished()));
            if self.recent.len() == self.history {
                self.recent.pop_front();
                self.evicted += 1;
            }
            self.recent.push_back(item);
        }
    }
    fn counts(&self) -> [u64; 5] {
        [
            self.next,
            (self.cap - self.free.len()) as u64,
            self.recent.len() as u64,
            self.missed,
            self.evicted,
        ]
    }
}

pub(crate) struct Ticket(NonZeroU64);
impl Drop for Ticket {
    fn drop(&mut self) {
        if let Some(w) = WATCH.get()
            && let Ok(mut book) = w.lock()
        {
            book.release(self.0.get());
            related::PUBLISHED.store(book.clock, std::sync::atomic::Ordering::Release);
        }
    }
}

pub(crate) fn track(
    pool: Pool,
    resource: &ID3D12Resource,
    width: u64,
    kind: Kind,
) -> Option<Ticket> {
    linked(pool, resource, width, kind, 0, 0)
}

pub(crate) fn linked(
    pool: Pool,
    resource: &ID3D12Resource,
    width: u64,
    kind: Kind,
    heap: usize,
    offset: u64,
) -> Option<Ticket> {
    #[cfg(test)]
    if BYPASS.load(std::sync::atomic::Ordering::Relaxed) {
        return None;
    }
    let w = WATCH.get()?;
    // SAFETY: caller owns a live buffer. Never call the API while holding the book.
    let va = unsafe { resource.GetGPUVirtualAddress() };
    let mut book = w.lock().ok()?;
    let id = book.add(va, width, pool, kind)?;
    let entry = book.live[id.get() as u16 as usize].as_mut()?;
    entry.heap = heap;
    entry.offset = offset;
    related::PUBLISHED.store(book.clock, std::sync::atomic::Ordering::Release);
    Some(Ticket(id))
}
pub(crate) fn cancel(ticket: &Option<Ticket>) {
    if let Some(t) = ticket
        && let Some(w) = WATCH.get()
        && let Ok(mut book) = w.lock()
    {
        book.take(t.0.get());
        book.missed += 1;
    }
}

pub(crate) fn stats() {
    use std::sync::atomic::{AtomicU32, Ordering};
    static SECONDS: AtomicU32 = AtomicU32::new(0);
    let Some(w) = WATCH.get() else { return };
    if !SECONDS.fetch_add(1, Ordering::Relaxed).is_multiple_of(10) {
        return;
    }
    let Ok(book) = w.try_lock() else { return };
    let [seen, live, recent, missed, evicted] = book.counts();
    drop(book);
    tracing::info!(seen, live, recent, missed, evicted, "Arc VA coverage");
}

pub(crate) fn report(out: &mut impl Write, va: u64) -> io::Result<()> {
    let Some(w) = WATCH.get() else { return Ok(()) };
    snapshot(w, out, va)
}

fn snapshot(w: &Mutex<Book>, out: &mut impl Write, va: u64) -> io::Result<()> {
    // PID 23384 lost the entire VA snapshot to an unavailable registry.
    // Removal path only. Never park waiting for a thread that may itself
    // be processing device removal. A poisoned book must not be queried.
    let mut attempts = 0;
    let start = std::time::Instant::now();
    let book = loop {
        match w.try_lock() {
            Ok(b) => break b,
            Err(std::sync::TryLockError::WouldBlock)
                if attempts < 16 && start.elapsed().as_micros() < 250 =>
            {
                attempts += 1;
                std::thread::yield_now();
            }
            Err(_) => return writeln!(out, "va_watch unavailable"),
        }
    };
    let [seen, live, recent, missed, evicted] = book.counts();
    // Independent hypothesis only. Never change a VA consumed by the GPU.
    let alt = ((va << 16) as i64 >> 16) as u64;
    let mut buckets = Vec::with_capacity(8);
    for (domain, address) in [("raw", va), ("hypothesis_sign48", alt)] {
        if address == 0 || (domain != "raw" && (alt == va || va >> 48 != 0)) {
            continue;
        }
        for state in ["live", "released"] {
            let mut hits = Vec::with_capacity(8);
            let mut near = Vec::with_capacity(4);
            let (mut overlaps, mut neighbors) = (0, 0);
            let mut check = |e: &Entry| {
                if let Some(r) = e.relation(address) {
                    if matches!(r, "byte" | "window4k") {
                        overlaps += 1;
                        if hits.len() < 8 {
                            hits.push((*e, r))
                        }
                    } else {
                        neighbors += 1;
                        if near.len() < 4 {
                            near.push((*e, r))
                        }
                    }
                }
            };
            if state == "live" {
                book.live.iter().flatten().for_each(&mut check)
            } else {
                book.recent.iter().rev().for_each(&mut check)
            }
            buckets.push((domain, address, state, overlaps, neighbors, hits, near));
        }
    }
    drop(book);
    writeln!(
        out,
        "va_watch seen={seen} live={live} recent={recent} missed={missed} evicted={evicted} fault={va:#x}"
    )?;
    for (domain, address, state, overlaps, neighbors, hits, near) in buckets {
        writeln!(
            out,
            "va_query domain={domain} address={address:#x} state={state} overlaps={overlaps} neighbors={neighbors}"
        )?;
        for (e, relation) in hits.into_iter().chain(near) {
            writeln!(
                out,
                "va_candidate domain={domain} state={state} relation={relation} id={} kind={:?} pool={:?} base={:#x} width={:#x} heap_key={:#x} heap_offset={:#x} born_frame={} born_started={} release_started_finished={:?}",
                e.id, e.kind, e.pool, e.base, e.width, e.heap, e.offset, e.born_frame, e.born, e.released
            )?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reuse_wrap_and_coverage() {
        let mut b = Book::new(2, 1);
        let mut put = |addr, width| b.add(addr, width, Pool::Bind, Kind::Placed);
        assert!(put(0, 1).is_none() && put(u64::MAX, 2).is_none() && put(1, 0).is_none());
        let a = put(0x10000, 12).unwrap().get();
        let c = put(u64::MAX, 1).unwrap().get();
        assert!(put(2, 1).is_none());
        let e = b.find(a).unwrap();
        assert_eq!(e.relation(0x1000b), Some("byte"));
        assert_eq!(e.relation(0x1000c), Some("window4k"));
        assert_eq!(e.relation(0xf000), Some("before4k"));
        assert_eq!(e.relation(0x11000), Some("after4k"));
        assert_eq!(e.relation(0x12000), None);
        assert_eq!(b.find(c).unwrap().relation(u64::MAX), Some("byte"));
        b.release(a);
        let d = b
            .add(0x10000, 12, Pool::Upload, Kind::Committed)
            .unwrap()
            .get();
        b.release(a);
        assert_ne!(a, d);
        assert!(b.find(d).is_some() && b.find(a).is_none());
        b.release(c);
        assert_eq!(b.counts(), [3, 1, 1, 4, 1]);
    }
    #[test]
    fn bounded_independent_domains_and_busy() {
        let w = Mutex::new(Book::new(64, 16));
        let mut out = Vec::new();
        {
            let mut b = w.lock().unwrap();
            for _ in 0..40 {
                b.add(0xffff800000010000, 1, Pool::Copies, Kind::Placed)
                    .unwrap();
            }
            let id = b
                .add(0x800000010000, 1, Pool::Bind, Kind::Committed)
                .unwrap();
            b.release(id.get());
            snapshot(&w, &mut out, 0x800000010000).unwrap();
            assert_eq!(out, b"va_watch unavailable\n");
        }
        out.clear();
        snapshot(&w, &mut out, 0).unwrap();
        assert!(!String::from_utf8_lossy(&out).contains("va_query"));
        out.clear();
        snapshot(&w, &mut out, 0x800000010000).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("domain=raw state=released relation=byte"));
        assert!(text.contains("domain=hypothesis_sign48 state=live relation=byte"));
        assert_eq!(text.matches("va_candidate ").count(), 9);
        assert!(text.contains("overlaps=40"));
    }

    #[test]
    #[ignore = "physical Arc B580, run in its own test process"]
    fn arc_virtual_alias_b580() {
        use crate::sparse::{Class, Sparse};
        use windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_STATE_COMMON;
        let h = crate::host::host().unwrap();
        assert!(h.is_arc_b580());
        enable();
        let tile = 65536;
        let used = || super::super::BYTES[Pool::Copies as usize][super::super::Place::Card as usize]
            .load(std::sync::atomic::Ordering::Relaxed);
        let before = used();
        let a = h.owned_title_buffer_reserved(2 * tile).unwrap();
        let geom = Sparse::new(2 * tile, tile, D3D12_RESOURCE_STATE_COMMON, Class::Geometry).unwrap();
        let (first, heap) = h.uav_buffer_in_heap(Pool::Copies, 2 * tile).unwrap();
        let alias = h.owned_title_buffer(tile, Some((&heap, tile))).unwrap();
        assert_eq!(used(), before + 2 * tile);
        let id = |r: &ID3D12Resource, k, n| {
            // SAFETY: live buffers. Never dereference an unmapped reservation.
            let va = unsafe { r.GetGPUVirtualAddress() };
            let b = WATCH.get().unwrap().lock().unwrap();
            b.live.iter().flatten().find(|e| e.base == va && e.kind == k && e.width == n).unwrap().id
        };
        let reserved = id(&a, Kind::Reserved, 2 * tile);
        let sparse = id(geom.resource(), Kind::Reserved, 2 * tile);
        let backing = id(&first, Kind::BackingHeap, 2 * tile);
        let view = id(&alias, Kind::Alias, tile);
        {
            let b = WATCH.get().unwrap().lock().unwrap();
            let owner = b.find(backing).unwrap();
            let placed = b.find(view).unwrap();
            assert_ne!(owner.heap, 0);
            assert_eq!(owner.heap, placed.heap);
            assert_eq!((owner.offset, placed.offset), (0, tile));
        }
        let retained = alias.clone();
        drop((a, geom, alias));
        {
            let b = WATCH.get().unwrap().lock().unwrap();
            assert!(b.find(reserved).is_none() && b.find(sparse).is_none());
            assert!(b.find(view).is_some() && b.find(backing).is_some());
        }
        drop(retained);
        {
            let b = WATCH.get().unwrap().lock().unwrap();
            assert!(b.find(view).is_none() && b.find(backing).is_some());
        }
        drop((first, heap));
        assert_eq!(used(), before);
        assert_eq!(h.log_messages(), None);
        println!("B580: two reservations, heap and alias retire independently, physical charge 131072 -> 0");
    }

    #[test]
    #[ignore = "physical Arc B580, run in its own test process"]
    fn va_watch_b580() {
        let h = crate::host::host().expect("D3D12");
        assert!(h.is_arc_b580());
        let rounds = 1024;
        let churn = || {
            let start = std::time::Instant::now();
            for _ in 0..rounds {
                let (r, _) = h.upload_buffer(Pool::Diagnostics, 4096).unwrap();
                drop(r);
            }
            start.elapsed().as_nanos() / rounds
        };
        enable();
        let _ = churn();
        let mut off = [0; 9];
        let mut on = [0; 9];
        for i in 0..9 {
            for skip in [i % 2 == 0, i % 2 != 0] {
                BYPASS.store(skip, std::sync::atomic::Ordering::Relaxed);
                if skip {
                    off[i] = churn()
                } else {
                    on[i] = churn()
                }
            }
        }
        BYPASS.store(false, std::sync::atomic::Ordering::Relaxed);
        off.sort();
        on.sort();
        eprintln!(
            "B580 upload create+release median ns off={} on={} (9 x {rounds})",
            off[4], on[4]
        );
        let (placed, _) = h.upload_buffer(Pool::Diagnostics, 4096).unwrap();
        let committed = h.uav_buffer(Pool::Copies, 65536).unwrap();
        let (buffer, heap) = h.uav_buffer_in_heap(Pool::FedHeap, 65536).unwrap();
        let mut ids = Vec::new();
        for (r, k) in [
            (&placed, Kind::Placed),
            (&committed, Kind::Committed),
            (&buffer, Kind::BackingHeap),
        ] {
            // SAFETY: all three are live D3D12 buffers.
            let va = unsafe { r.GetGPUVirtualAddress() };
            let mut out = Vec::new();
            report(&mut out, va).unwrap();
            let text = String::from_utf8(out).unwrap();
            let line = text
                .lines()
                .find(|s| {
                    s.contains("domain=raw state=live relation=byte")
                        && s.contains(&format!("kind={k:?}"))
                })
                .expect("live");
            eprintln!("{line}");
            let b = WATCH.get().unwrap().lock().unwrap();
            ids.push(
                b.live
                    .iter()
                    .flatten()
                    .find(|e| e.base == va && e.kind == k)
                    .unwrap()
                    .id,
            );
        }
        let retained = placed.clone();
        drop((placed, committed, buffer));
        {
            let b = WATCH.get().unwrap().lock().unwrap();
            assert!(b.find(ids[0]).is_some() && b.find(ids[2]).is_some());
        }
        drop((retained, heap));
        let b = WATCH.get().unwrap().lock().unwrap();
        for id in ids {
            assert!(b.find(id).is_none());
            assert!(b.recent.iter().any(|e| e.id == id));
        }
        assert_eq!(b.missed, 0);
        drop(b);
        // SAFETY: host owns the tested device.
        unsafe { h.device.GetDeviceRemovedReason() }.unwrap();
    }
}
