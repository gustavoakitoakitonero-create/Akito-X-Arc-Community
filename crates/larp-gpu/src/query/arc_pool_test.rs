// SPDX-License-Identifier: GPL-3.0-or-later
use super::*;
use crate::hostmem::Pool;
use std::collections::HashSet;

#[test]
#[ignore = "run isolated on B580 with LARP_ARC_QUERY_POOL=0 and 1"]
fn arc_query_pool_reuse() {
    let gpu = crate::host::host().expect("hardware device");
    assert!(gpu.is_arc_b580());
    let pooled = std::env::var("LARP_ARC_QUERY_POOL").unwrap() == "1";
    assert_eq!(gpu.arc_queries.is_some(), pooled);
    let mut title = std::ptr::null();
    let desc = Desc {
        kind: HEAP_OCCLUSION,
        count: 1,
        nodes: 0,
    };
    assert_eq!(
        create(std::ptr::null(), &desc, &HEAP_IIDS[0], &mut title),
        0
    );
    assert!(!title.is_null());
    let bytes = u64::from(CHUNK) * 8;
    let (upload, mapped) = gpu.upload_buffer(Pool::Bind, bytes).unwrap();
    // SAFETY: the new mapped upload lives until after all fences below.
    unsafe { mapped.write_bytes(0xff, bytes as usize) };
    let lists: Vec<_> = (0..128).map(|_| gpu.new_closed_list().unwrap()).collect();
    let memory = || {
        let [_, local, _, shared] = gpu.video_memory().unwrap();
        (local as i64, shared as i64)
    };
    let before = memory();
    let mut seen = HashSet::new();
    for group in lists.chunks(8) {
        let mut active = HashSet::new();
        for (index, list) in group.iter().enumerate() {
            list.open();
            // The guest wrapper in list.rs marks hardware occlusion work
            // before calling begin. Otherwise submit elides this list.
            list.note_gpu_work();
            let count = if index == 0 { CHUNK + 1 } else { 1 };
            for _ in 0..count {
                begin(list, title, OCCLUSION, 0);
                end(list, title, OCCLUSION, 0);
            }
            {
                let q = list.queries().state();
                assert_eq!(q.used, count);
                for pair in &q.chunks {
                    assert!(active.insert(pair.data as usize));
                    seen.insert(pair.data as usize);
                    // SAFETY: both buffers remain live through execution.
                    // The resolve at close must overwrite the used slots only.
                    unsafe { list.list.CopyBufferRegion(&pair.back, 0, &upload, 0, bytes) };
                }
            }
            list.close();
        }
        assert_eq!(active.len(), 9);
        let batch: Vec<_> = group.iter().collect();
        gpu.execute(&batch);
        assert_eq!(gpu.log_messages(), None);
        for list in group {
            {
                let q = list.queries().state();
                for (i, pair) in q.chunks.iter().enumerate() {
                    let used = (q.used - i as u32 * CHUNK).min(CHUNK) as usize;
                    // SAFETY: execute waited for the close-time resolves.
                    let slots = unsafe { std::slice::from_raw_parts(pair.data, CHUNK as usize) };
                    assert!(slots[..used].iter().all(|&v| v == 0));
                    assert!(slots[used..].iter().all(|&v| v == u64::MAX));
                }
            }
            list.release();
        }
    }
    let after = memory();
    let pairs = lists
        .iter()
        .map(|l| l.queries().state().chunks.len())
        .sum::<usize>()
        + gpu
            .arc_queries
            .as_ref()
            .map_or(0, |pool| pool.0.lock().unwrap().len());
    eprintln!(
        "pooled={pooled} live_pairs={pairs} distinct_maps={} dxgi_local_delta={} dxgi_shared_delta={}",
        seen.len(),
        after.0 - before.0,
        after.1 - before.1
    );
    assert_eq!(pairs, if pooled { 9 } else { 144 });
    assert_eq!(seen.len(), pairs);
    if let Some(pool) = &gpu.arc_queries {
        let mut excess: Vec<_> = (0..40).map(|_| chunk().unwrap()).collect();
        assert_eq!(pool.0.lock().unwrap().len(), 0);
        pool.recycle(&mut excess);
        assert!(excess.is_empty());
        assert_eq!(pool.0.lock().unwrap().len(), IdleChunks::LIMIT);
    }
    assert_eq!(release(title), 0);
    assert_eq!(gpu.log_messages(), None);
}
