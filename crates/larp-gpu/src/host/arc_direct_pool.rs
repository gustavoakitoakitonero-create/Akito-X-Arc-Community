// SPDX-License-Identifier: GPL-3.0-or-later
//! B580 experiment inspired by CNF-Larp ed0a635e and LarpCity #2246.
//! The normal idle pool still gets first choice. Save *only* closed native
//! DIRECT interfaces from wrappers that would otherwise be destroyed.
//! No guest references, uploads, descriptors, heap or allocator leases here.
use super::*;

#[derive(Default)]
struct Pool {
    free: Vec<ID3D12GraphicsCommandList>,
    stored: u64,
    reused: u64,
    full: u64,
    open: u64,
}

static POOL: OnceLock<Mutex<Pool>> = OnceLock::new();
const CAP: usize = 128;

fn pool() -> Option<&'static Mutex<Pool>> {
    static ON: OnceLock<bool> = OnceLock::new();
    if ON.get().is_none() {
        let xe2 = initialized_arc_b580()?;
        ON.get_or_init(|| {
            let enabled = xe2 && std::env::var("LARP_ARC_DIRECT_REUSE").as_deref() == Ok("1");
            if enabled {
                tracing::info!(limit = CAP, "B580: reuse retired DIRECT interfaces");
            }
            enabled
        });
    }
    (*ON.get()?).then(|| POOL.get_or_init(Mutex::default))
}

pub(super) fn take() -> Option<ID3D12GraphicsCommandList> {
    let mut p = pool()?.lock().unwrap_or_else(|e| e.into_inner());
    let list = p.free.pop()?;
    p.reused += 1;
    let reused = p.reused;
    let counts = (p.stored, p.free.len(), p.full, p.open);
    drop(p);
    if reused.is_power_of_two() {
        tracing::info!(
            reused,
            stored = counts.0,
            ready = counts.1,
            full = counts.2,
            open = counts.3,
            "B580: retired DIRECT reuse"
        );
    }
    Some(list)
}

pub(super) fn retire(list: &mut HostList) {
    let Some(pool) = pool() else { return };
    // At final wrapper drop the flight no longer owns this recording.
    // Do not close, submit or recycle a list abandoned during recording.
    let leases = list.leases.get_mut().unwrap_or_else(|e| e.into_inner());
    let mut keep = |side: usize, raw: &ID3D12GraphicsCommandList| {
        if leases[side]
            .as_ref()
            .is_some_and(crate::allocators::Lease::recording)
        {
            pool.lock().unwrap_or_else(|e| e.into_inner()).open += 1;
            return;
        }
        // COM calls and dropping old leases must stay outside the pool lock.
        let owned = raw.clone();
        let lease = leases[side].take();
        drop(lease);
        let mut p = pool.lock().unwrap_or_else(|e| e.into_inner());
        if p.free.len() < CAP {
            p.free.push(owned);
            p.stored += 1;
        } else {
            p.full += 1;
        }
    };
    keep(LEASE_LIST, &list.list);
    if let Some(Some(raw)) = list.behind.get() {
        keep(LEASE_BEHIND, raw);
    }
}

#[cfg(test)]
pub(crate) fn direct_reuse_count() -> Option<u64> {
    Some(pool()?.lock().unwrap().reused)
}

#[test]
#[ignore = "requires a fresh B580 process with debug layer and DIRECT reuse enabled"]
fn arc_closed_direct_reuse() {
    let gpu = host().unwrap();
    assert!(gpu.is_arc_b580());
    let cache = pool().unwrap();
    let snapshot = || {
        let p = cache.lock().unwrap();
        (p.free.len(), p.reused, p.full, p.open)
    };
    let start = snapshot();
    assert_eq!(start.0, 0);
    let abandoned = gpu.new_list().unwrap();
    drop(abandoned);
    assert_eq!(snapshot().3, start.3 + 1);
    let mut owned = Vec::new();
    for _ in 0..CAP + 2 {
        let list = gpu.new_list().unwrap();
        list.close();
        owned.push(list);
    }
    let original: std::collections::HashSet<_> = owned.iter().map(|r| r.list.as_raw()).collect();
    assert_eq!(original.len(), CAP + 2);
    owned.clear();
    assert_eq!(snapshot(), (CAP, start.1, start.2 + 2, start.3 + 1));
    let placeholder = gpu.new_closed_list().unwrap();
    assert!(
        !cache
            .lock()
            .unwrap()
            .free
            .iter()
            .any(|x| x.as_raw() == placeholder.list.as_raw())
    );
    assert!(placeholder.released());
    assert_eq!(snapshot().0, CAP);
    let mut seen = std::collections::HashSet::new();
    for _ in 0..CAP {
        let list = gpu.new_list().unwrap();
        assert!(original.contains(&list.list.as_raw()));
        assert!(seen.insert(list.list.as_raw()));
        assert!(!list.released());
        list.close();
        owned.push(list);
    }
    assert_eq!(snapshot().0, 0);
    assert_eq!(snapshot().1, start.1 + CAP as u64);
    drop(owned);
    drop(placeholder);
    assert_eq!(snapshot().0, CAP);
    assert_eq!(gpu.log_messages(), None);
    println!(
        "B580: {CAP} closed DIRECT interfaces reused once, overflow released, abandoned recording excluded"
    );
}
