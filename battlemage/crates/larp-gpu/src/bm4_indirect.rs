// SPDX-License-Identifier: GPL-3.0-or-later
//! Bounded startup preparation for the private indirect safety PSO.
//! Adapted in principle from VODKA RC.4 #4984. No vendor cache scan,
//! binary copies, input changes or additional gameplay waits.
use super::{CLAMP, Clamp};
use std::{
    sync::Once,
    time::{Duration, Instant},
};

const WAIT: Duration = Duration::from_millis(125);
const FLOOR: u64 = 2 << 30;

fn room(available: Option<u64>) -> bool {
    available.is_some_and(|n| n >= FLOOR)
}

fn publish<T>(slot: &std::sync::OnceLock<Option<T>>, new: Option<T>) -> bool {
    // Never poison a not-yet-used slot with a speculative failure.
    if new.is_some() {
        let _ = slot.set(new);
    }
    slot.get().is_some_and(Option::is_some)
}

pub(super) fn lazy() -> windows::core::Result<Clamp> {
    let start = Instant::now();
    let result = super::make();
    if std::env::var("AKITO_BM4_SUBMIT_TIMES").as_deref() == Ok("1") {
        tracing::info!(
            "BM4 indirect first_request us={} ok={}",
            start.elapsed().as_micros(),
            result.is_ok()
        );
    }
    result
}

pub(crate) fn after_queue() {
    if std::env::var("AKITO_BM4_INDIRECT_WARM").as_deref() != Ok("bounded")
        || !crate::host::is_intel()
        || crate::host::host_device_id() != 0xe20b
    {
        return;
    }
    static TRIED: Once = Once::new();
    TRIED.call_once(||{
     if let Some(p)=CLAMP.get(){
        tracing::info!("BM4 indirect warm status=already ok={}",p.is_some());
        return;
     }
     if !room(crate::host::available_physical_ram()){
        tracing::info!("BM4 indirect warm status=pressure");
        return;
     }
     let (tx,rx)=std::sync::mpsc::sync_channel(1);
     let start=Instant::now();
     let handle=std::thread::Builder::new().name("Akito indirect PSO".into()).spawn(move||{
        let ready=match CLAMP.get(){
            Some(c)=>c.is_some(),
            None=>publish(&CLAMP, super::make().map_err(|e|tracing::warn!(error=%e,"BM4 speculative indirect creation failed")).ok())
        };
        let _=tx.send(ready);
     });
     let status=if handle.is_err(){"worker_error"}else{
        match rx.recv_timeout(WAIT.saturating_sub(start.elapsed())){
          Ok(true)=>"ready",Ok(false)=>"declined",Err(std::sync::mpsc::RecvTimeoutError::Timeout)=>"timeout",
          Err(_)=>"closed"
        }
     };
     // A slow device may finish later. Do not join it on the title thread.
     tracing::info!("BM4 indirect warm status={status} us={} budget_ms={}",start.elapsed().as_micros(),WAIT.as_millis());
     if status=="ready" {
        crate::list::bm4_opening::prepare();
        crate::sharpen::bm4_sharp::after_queue();
     }
   });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bm4_indirect_failed_warm_does_not_poison() {
        let cell = std::sync::OnceLock::new();
        assert!(!room(None) && !room(Some(FLOOR - 1)) && room(Some(FLOOR)));
        assert!(!publish(&cell, None));
        assert!(cell.get().is_none());
        assert!(publish(&cell, Some(13)));
        assert!(publish(&cell, Some(31)));
        assert_eq!(cell.get(), Some(&Some(13)));
    }
    #[test]
    #[ignore = "B580 hardware"]
    fn bm4_indirect_b580_single_publication() {
        let _host = crate::host::host().unwrap();
        assert!(crate::host::is_intel() && crate::host::host_device_id() == 0xe20b);
        assert_eq!(std::env::var("AKITO_BM4_INDIRECT_WARM").unwrap(), "bounded");
        assert!(CLAMP.get().is_none());
        after_queue();
        let start = Instant::now();
        while CLAMP.get().is_none() && start.elapsed() < Duration::from_secs(8) {
            std::thread::yield_now();
        }
        let p = &CLAMP.get().unwrap().as_ref().unwrap().pso;
        assert!(std::ptr::eq(p, crate::indirect::own_pipeline().unwrap()));
        eprintln!("B580 indirect warm same_pso=true");
    }
}
