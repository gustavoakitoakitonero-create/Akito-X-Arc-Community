// SPDX-License-Identifier: GPL-3.0-or-later
//! Compile the original NIS HDR bytecode early. No device objects, GPU work,
//! external shader cache, file I/O or quality selection on the worker.
use std::borrow::Cow;
use std::sync::{Once, OnceLock};
use std::time::Instant;
use windows::core::{Result, s};

static CACHE: OnceLock<Vec<u8>> = OnceLock::new();

fn build(hdr: bool) -> Result<Vec<u8>> {
    crate::host::compile(&super::source(hdr), s!("main"), s!("cs_5_1"))
}

fn publish(slot: &OnceLock<Vec<u8>>, code: Result<Vec<u8>>) -> bool {
    if let Ok(bytes) = code {
        if !bytes.is_empty() {
            let _ = slot.set(bytes);
        }
    }
    slot.get().is_some()
}

fn lookup(slot: &OnceLock<Vec<u8>>, hdr: bool) -> Option<&[u8]> {
    if hdr {
        slot.get().map(Vec::as_slice)
    } else {
        None
    }
}

// Called only by Pass::make. Never wait for the worker. If the compiler is
// busy or failed, keep the original synchronous compilation/error handling.
pub(super) fn bytecode(hdr: bool) -> Result<Cow<'static, [u8]>> {
    if let Some(code) = lookup(&CACHE, hdr) {
        tracing::info!("BM4 sharp first_use=hit hdr=true bytes={}", code.len());
        return Ok(Cow::Borrowed(code));
    }
    let start = Instant::now();
    let code = build(hdr)?;
    if std::env::var("AKITO_BM4_SUBMIT_TIMES").as_deref() == Ok("1") {
        tracing::info!(
            "BM4 sharp first_use=sync hdr={hdr} bytes={} us={}",
            code.len(),
            start.elapsed().as_micros()
        );
    }
    Ok(Cow::Owned(code))
}

pub(crate) fn after_queue() {
    if std::env::var("AKITO_BM4_SHARPEN_WARM").as_deref() != Ok("hdr")
        || std::env::var_os("LARP_PRELOAD").is_some()
        || !cfg!(windows)
        || crate::host::on_wine()
        || !crate::host::is_intel()
        || crate::host::host_device_id() != 0xe20b
        || crate::host::available_physical_ram().is_none_or(|v| v < (6u64 << 30))
        || super::GIVEN_UP.get().is_some()
        || super::strength() <= 0.0
    {
        return;
    }
    static START: Once = Once::new();
    START.call_once(|| {
        let worker = std::thread::Builder::new()
            .name("Akito NIS HDR".into())
            .spawn(|| {
                let start = Instant::now();
                let ok = publish(&CACHE, build(true));
                tracing::info!(
                    "BM4 sharp ready={ok} us={} submitted=0",
                    start.elapsed().as_micros()
                );
            });
        if let Err(err) = worker {
            tracing::warn!(%err,"BM4 sharp worker unavailable, using regular compilation");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bm4_sharp_does_not_block_or_poison() {
        let slot = OnceLock::new();
        assert!(lookup(&slot, true).is_none());
        assert!(!publish(&slot, Err(windows::core::Error::empty())));
        assert!(!publish(&slot, Ok(Vec::new())));
        assert!(lookup(&slot, true).is_none());
        assert!(publish(&slot, Ok(vec![1, 2, 3])));
        assert!(publish(&slot, Ok(vec![0, 0, 0])));
        assert_eq!(lookup(&slot, true), Some(&[1, 2, 3][..]));
        assert!(lookup(&slot, false).is_none());
    }

    #[test]
    #[ignore = "isolated native B580 only"]
    fn bm4_sharp_b580_same_bytecode_and_pipeline() {
        let host = crate::host::host().unwrap();
        assert!(crate::host::is_intel() && crate::host::host_device_id() == 0xe20b);
        assert!(CACHE.get().is_none());
        super::super::ask(0.);
        after_queue();
        assert!(CACHE.get().is_none());
        super::super::ask(0.5);
        let start = Instant::now();
        after_queue();
        after_queue();
        let launch = start.elapsed().as_micros();
        while CACHE.get().is_none() && start.elapsed().as_secs() < 8 {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        let elapsed = start.elapsed().as_micros();
        let now = Instant::now();
        let got = bytecode(true).unwrap();
        let lookup = now.elapsed().as_micros();
        assert!(matches!(got, Cow::Borrowed(_)));
        let direct =
            crate::host::compile(&super::super::source(true), s!("main"), s!("cs_5_1")).unwrap();
        assert_eq!(got.as_ref(), direct.as_slice());
        assert!(matches!(bytecode(false).unwrap(), Cow::Owned(_)));
        let p = super::super::pass(&host.device).unwrap();
        let now = Instant::now();
        let pso = p.pipeline(&host.device, true).unwrap();
        let pso_time = now.elapsed().as_micros();
        assert!(std::ptr::eq(pso, p.pipeline(&host.device, true).unwrap()));
        assert!(super::super::GIVEN_UP.get().is_none());
        eprintln!(
            "B580 NIS HDR bytes={} differences=0 launch_us={launch} total_us={elapsed} lookup_us={lookup} pso_us={pso_time} submissions=0",
            got.len()
        );
    }
}
