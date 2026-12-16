// SPDX-License-Identifier: GPL-3.0-or-later
//! QA attribution. Events are logical bytes, never an assertion about
//! Windows commit. Do not retain GPU objects, wait on queues or call COM.
use super::{BYTES, HEAPS, IN_HEAPS, POOLS, Place};
use std::sync::{
    OnceLock,
    atomic::{AtomicU64, Ordering::Relaxed},
    mpsc::{SyncSender, sync_channel},
};
use std::time::Duration;
static ACTIVE: OnceLock<Option<SyncSender<Event>>> = OnceLock::new();
static NEXT: AtomicU64 = AtomicU64::new(1);
static LOST: AtomicU64 = AtomicU64::new(0);
#[derive(Debug)]
enum Action {
    Upload(&'static str, &'static str, u32, u64, u64, &'static str),
    Create(&'static str, Place, u64, u64),
    UploadDone,
    Release,
}
type Event = (u64, u64, u64, u32, Action);
fn send(id: u64, action: Action) {
    if let Some(Some(q)) = ACTIVE.get() {
        if q.try_send((
            id,
            crate::host::now_ms(),
            crate::frame::current(),
            crate::host::thread_id(),
            action,
        ))
        .is_err()
        {
            LOST.fetch_add(1, Relaxed);
        }
    }
}
pub(crate) fn new(pool: &'static str, place: Place, requested: u64, effective: u64) -> u64 {
    if effective < 8 << 20 || !matches!(ACTIVE.get(), Some(Some(_))) {
        return 0;
    }
    let id = NEXT.fetch_add(1, Relaxed);
    send(id, Action::Create(pool, place, requested, effective));
    id
}
pub(crate) struct Attempt(u64, u64, Option<&'static AtomicU64>);
#[track_caller]
pub(crate) fn upload(pool: super::Pool, size: u64, owner: &'static str) -> Attempt {
    if size < 8 << 20 || !matches!(ACTIVE.get(), Some(Some(_))) {
        return Attempt(0, 0, None);
    }
    static LIVE: AtomicU64 = AtomicU64::new(0);
    let bytes = LIVE.fetch_add(size, Relaxed) + size;
    let pos = std::panic::Location::caller();
    let id = NEXT.fetch_add(1, Relaxed);
    send(id, Action::Upload(pool.name(), pos.file(), pos.line(), size, bytes, owner));
    Attempt(id, size, Some(&LIVE))
}
impl Drop for Attempt {
    fn drop(&mut self) {
        if let Some(live) = self.2 {
            live.fetch_sub(self.1, Relaxed);
            send(self.0, Action::UploadDone);
        }
    }
}
pub(crate) fn end(id: u64) {
    if id != 0 {
        send(id, Action::Release)
    }
}
fn sample() {
    let private = crate::host::private_bytes();
    let pools = BYTES
        .each_ref()
        .map(|p| p.each_ref().map(|b| b.load(Relaxed)));
    let capacity = HEAPS.each_ref().map(|b| b.load(Relaxed));
    let placed = IN_HEAPS.each_ref().map(|b| b.load(Relaxed));
    let free = crate::heaps::spare_snapshot();
    let upload_stats = crate::heaps::arc_upload::counters();
    let pending = crate::pressure::pending_bytes();
    let writer = crate::pipeline::writer_bytes();
    tracing::info!(
        ms = crate::host::now_ms(),
        frame = crate::frame::current(),
        private,
        ?pools,
        ?capacity,
        ?placed,
        ?free,
        pending,
        ?writer,
        ?upload_stats,
        lost = LOST.load(Relaxed),
        "Arc allocation sample"
    );
}
pub(crate) fn start() {
    ACTIVE.get_or_init(|| {
        if std::env::var("LARP_ARC_COMMIT_TRACE").as_deref() != Ok("1") {
            return None;
        }
        let (tx, rx) = sync_channel::<Event>(2048);
        std::thread::Builder::new()
            .name("arc-memory-qa".into())
            .spawn(move || {
                tracing::info!(pools=?POOLS.map(|k|k.name()),"Arc pool order [card,pc]");
                let mut next = std::time::Instant::now();
                loop {
                    let now = std::time::Instant::now();
                    if now >= next {
                        sample();
                        next = now + Duration::from_millis(100);
                    }
                    match rx.recv_timeout(next.saturating_duration_since(now)) {
                        Ok((
                            id,
                            ms,
                            frame,
                            tid,
                            Action::Create(pool, place, requested, effective),
                        )) => tracing::info!(
                            id,
                            ms,
                            frame,
                            tid,
                            pool,
                            ?place,
                            requested,
                            effective,
                            "Arc allocation begin"
                        ),
                        Ok((id,ms,frame,tid,Action::Upload(pool,file,line,size,in_request,owner))) => {
                            tracing::info!(id,ms,frame,tid,pool,file,line,size,in_request,owner,"Arc upload request")
                        }
                        Ok((id,ms,frame,tid,Action::UploadDone)) => {
                            tracing::info!(id,ms,frame,tid,"Arc upload request returned")
                        }
                        Ok((id, ms, frame, tid, Action::Release)) => {
                            tracing::info!(id, ms, frame, tid, "Arc allocation end")
                        }
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => (),
                        Err(_) => return,
                    }
                }
            })
            .ok()
            .map(|_| tx)
    });
}
