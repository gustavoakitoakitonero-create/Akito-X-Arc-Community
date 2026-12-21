// SPDX-License-Identifier: GPL-3.0-or-later
//! Submission-time indexed view checks. Based on LarpCity #6873, ExzoTikStyle
//! (4317541bd). All replacements wait for a submission boundary in this port.
use super::{
    HostHeap, VIEW_TAG, View, buffer_extent, buffer_range, buffer_read, buffer_srv, buffer_uav,
    replay, srv_desc, uav_desc, view_at,
};
use crate::shadow::Shadow;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};

static QUEUE: Mutex<Vec<Weak<HostHeap>>> = Mutex::new(Vec::new());
static ACTIVE: AtomicBool = AtomicBool::new(false);
static PENDING: AtomicBool = AtomicBool::new(false);

pub(crate) fn requested() -> bool {
    let enabled = std::env::var("LARP_ARC_VK_REBIND").as_deref() == Ok("1")
        && std::env::var("LARP_GRAPHICS_API").as_deref() == Ok("vulkan")
        && crate::host::on_vkd3d()
        && crate::host::initialized_arc_b580() == Some(true);
    if enabled {
        if !ACTIVE.swap(true, Ordering::AcqRel) {
            tracing::info!("Arc VK04 indexed buffer replay enabled");
        }
    }
    enabled
}

pub(crate) fn active() -> bool {
    ACTIVE.load(Ordering::Acquire)
}

pub(crate) fn drain(fresh: &mut Vec<Refresh>) {
    let queued = std::mem::take(&mut *QUEUE.lock().unwrap_or_else(|e| e.into_inner()));
    for host in queued.into_iter().filter_map(|weak| weak.upgrade()) {
        host.drain_rebinds(fresh);
    }
}

static BATCHES: AtomicU64 = AtomicU64::new(0);
static WAIT_US: AtomicU64 = AtomicU64::new(0);
static REPLACED: AtomicU64 = AtomicU64::new(0);
static NULLED: AtomicU64 = AtomicU64::new(0);
static RETRIED: AtomicU64 = AtomicU64::new(0);
static REPLAYED: AtomicU64 = AtomicU64::new(0);

pub(crate) fn handoff(settle: impl FnOnce(), fresh: &mut Vec<Refresh>) {
    replay::handoff(
        &PENDING,
        || {
            let start = std::time::Instant::now();
            settle();
            WAIT_US.fetch_add(start.elapsed().as_micros() as u64, Ordering::Relaxed);
            BATCHES.fetch_add(1, Ordering::Relaxed);
        },
        || drain(fresh),
    );
}

pub(crate) fn replayed(n: usize) {
    if n > 0 {
        REPLAYED.fetch_add(n as u64, Ordering::Relaxed);
    }
}

pub(crate) fn report() {
    if !active() {
        return;
    }
    let [batches, wait_us, replaced, nulled, retried, replay_reads] =
        [&BATCHES, &WAIT_US, &REPLACED, &NULLED, &RETRIED, &REPLAYED]
            .map(|c| c.swap(0, Ordering::Relaxed));
    if batches + replaced + nulled + retried + replay_reads != 0 {
        tracing::info!(
            batches,
            wait_us,
            replaced,
            nulled,
            retried,
            replay_reads,
            "Arc VK04 indexed buffer replay per interval"
        );
    }
}

pub(crate) type Read = replay::Read<Shadow>;
pub(crate) type Refresh = replay::Refresh<Shadow>;

#[derive(Clone, Copy)]
struct Request {
    handle: u64,
    record: u64,
    extent: (u64, u64),
    read: (u64, u64),
    words: [u32; 10],
    unordered: bool,
}

#[derive(Default)]
struct Slots {
    installed: BTreeMap<u32, Arc<Shadow>>,
    refused: BTreeMap<u32, (u64, Weak<Shadow>)>,
    pending: BTreeMap<u32, Request>,
}

#[derive(Default)]
pub(crate) struct Bindings {
    pub(crate) history: Arc<replay::Journal<Shadow>>,
    slots: Mutex<Slots>,
    retired: Mutex<bool>,
}

impl Bindings {
    // Called under the making stripe. Superseding a slot cancels both the
    // outstanding request and the old list's replay of that descriptor.
    pub(super) fn written(&self, index: u32, backing: Option<Arc<Shadow>>) {
        let mut slots = self.slots.lock().unwrap_or_else(|e| e.into_inner());
        slots.pending.remove(&index);
        slots.refused.remove(&index);
        let old = if let Some(copy) = backing {
            slots.installed.insert(index, copy)
        } else {
            slots.installed.remove(&index)
        };
        drop(slots);
        self.history.clear_slot(index);
        drop(old);
    }

    pub(crate) fn retire(&self) {
        *self.retired.lock().unwrap_or_else(|e| e.into_inner()) = true;
    }

    fn queue(&self, owner: &Weak<HostHeap>, index: u32, request: Request) {
        let mut slots = self.slots.lock().unwrap_or_else(|e| e.into_inner());
        if slots.pending.is_empty() {
            let mut queue = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
            if !queue.iter().any(|h| h.ptr_eq(owner)) {
                queue.push(owner.clone());
            }
        }
        slots.pending.insert(index, request);
        PENDING.store(true, Ordering::Release);
    }
}

impl Request {
    fn capture(handle: u64, record: u64, view: &View) -> Option<Self> {
        let (words, unordered) = match view {
            View::Shader(_, Some(words)) => (*words, false),
            View::Unordered(_, _, Some(words)) => (*words, true),
            View::Placed(uav, resource, desc) if resource[0] == 1 => {
                (desc[..10].try_into().ok()?, *uav)
            }
            _ => return None,
        };
        let read = buffer_range(view)?;
        if read.1 == 0 {
            return None;
        }
        Some(Self {
            handle,
            record,
            extent: buffer_extent(view)?,
            read,
            words,
            unordered,
        })
    }

    fn placed(self) -> View {
        let mut res = [0; 14];
        res[0] = 1;
        res[4] = self.extent.1 as u32;
        res[5] = (self.extent.1 >> 32) as u32;
        let mut desc = [0; 16];
        desc[..10].copy_from_slice(&self.words);
        desc[10] = self.extent.0 as u32;
        desc[11] = (self.extent.0 >> 32) as u32;
        View::Placed(self.unordered, res, desc)
    }

    // Do not consult the title object on the submission thread. Only the
    // backing lookup changes, never the record's address, stride or format.
    fn clip(self, copy: Arc<Shadow>) -> Option<Refresh> {
        buffer_read::watched(
            self.read,
            Some(self.extent),
            |_, _| Some(copy),
            |s| s.span(),
        )
        .0
        .map(|(r, _)| r)
    }
}

pub(crate) struct Pick {
    pub(crate) entry: Option<u32>,
    pub(crate) watch: (u64, u64),
    pub(crate) actual: Option<Refresh>,
}

impl HostHeap {
    // Re-read under the stripe after the normal mirror. A racing new record
    // is queued by its own write. Do not build a pick from two generations.
    pub(crate) fn indexed_pick(&self, index: u32, handle: u64) -> Option<Pick> {
        let bindings = self.bindings.as_ref()?;
        if index >= self.count {
            return None;
        }
        let made = self.made.lock(index);
        let [tag, i, generation] = super::super::read_record::<3>(handle);
        let key = u64::from(generation) << 32 | u64::from(i);
        if tag != VIEW_TAG || made.get() != key || self.buffer_slot_held(index) {
            return None;
        }
        let view = view_at(i, generation)?;
        let request = Request::capture(handle, key, &view)?;
        let (base, width) = request.extent;
        let wanted = crate::shadow::found(base, width).map(|s| s.shared());
        let slots = bindings.slots.lock().unwrap_or_else(|e| e.into_inner());
        let installed = slots.installed.get(&index).cloned();
        let refused = slots.refused.get(&index).is_some_and(|(k, copy)| {
            *k == key
                && wanted
                    .as_ref()
                    .is_some_and(|a| Arc::as_ptr(a) == copy.as_ptr())
        });
        drop(slots);
        if !refused && installed.as_ref().map(Arc::as_ptr) != wanted.as_ref().map(Arc::as_ptr) {
            bindings.queue(&self.owner, index, request);
        }
        let (address, len) = request.read;
        Some(Pick {
            entry: (generation >> super::super::KIND_SHIFT == 0).then_some(i),
            watch: (
                base.min(address),
                base.saturating_add(width.max(1))
                    .max(address.saturating_add(len)),
            ),
            actual: installed.and_then(|s| request.clip(s)),
        })
    }

    // Submission lock held, older GPU users settled, title record memory
    // protected against Heap::drop. Never acquire those locks under a slot stripe.
    fn drain_rebinds(&self, fresh: &mut Vec<Refresh>) {
        let Some(bindings) = &self.bindings else {
            return;
        };
        let retired = bindings.retired.lock().unwrap_or_else(|e| e.into_inner());
        if *retired {
            return;
        }
        let batch = std::mem::take(
            &mut bindings
                .slots
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .pending,
        );
        for (index, request) in batch {
            let handle = request.handle;
            let _stripe = self.made.lock(index);
            if self.buffer_slot_held(index) || _stripe.get() != request.record {
                continue;
            }
            let [tag, i, generation] = super::super::read_record::<3>(handle);
            if tag != VIEW_TAG || (u64::from(generation) << 32 | u64::from(i)) != request.record {
                continue;
            }
            if view_at(i, generation).is_none() {
                continue;
            }
            let (base, width) = request.extent;
            let before = crate::shadow::found(base, width).map(|s| s.shared());
            let mut retry = false;
            let made = if request.unordered {
                buffer_uav(base, width, uav_desc(&request.words), self.cpu(index))
            } else {
                buffer_srv(
                    &mut retry,
                    base,
                    width,
                    srv_desc(&request.words),
                    self.cpu(index),
                )
            };
            if retry && made.is_none() {
                RETRIED.fetch_add(1, Ordering::Relaxed);
                bindings.queue(&self.owner, index, request);
                continue;
            }
            if let Some((kept, shift, Some((shadow, _, _)))) = made {
                REPLACED.fetch_add(1, Ordering::Relaxed);
                let actual = shadow.shared();
                self.set_shift(index, shift);
                self.keep(index, kept);
                bindings.written(index, Some(actual.clone()));
                if let Some(read) = request.clip(actual) {
                    bindings.history.publish(index, read.clone());
                    fresh.push(read);
                }
            } else {
                // Null the old backing only when it no longer resolves. A
                // failed placement keeps its last descriptor and is retried.
                NULLED.fetch_add(1, Ordering::Relaxed);
                self.make_null_for(index, &request.placed());
                self.keep(index, None);
                bindings.written(index, None);
                if let Some(copy) = before
                    && crate::shadow::found(base, width)
                        .is_some_and(|s| Arc::ptr_eq(&s.shared(), &copy))
                {
                    bindings
                        .slots
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .refused
                        .insert(index, (request.record, Arc::downgrade(&copy)));
                }
            }
            self.changed
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(index);
        }
    }
}
