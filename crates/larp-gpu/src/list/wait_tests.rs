use std::mem::transmute;
use std::ptr::null;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread::sleep;
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMMAND_LIST_TYPE_COMPUTE, D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_COMMAND_QUEUE_DESC,
    D3D12_COMPARISON_FUNC_EQUAL,
};

use super::{
    ALLOCATOR_IIDS, LIST_FUNCTIONS, LIST_IIDS, List, NEWER_LIST_FUNCTIONS, Object, PAGEABLE_IIDS,
    S_OK, This, Written, close, create_allocator, defer_write, new_list,
};
use crate::host::wait_test_support::{QueueGate, adapter_name, queue_state};
use crate::host::{Host, host, late};
use crate::queue::{Releaser, release_held};
use crate::queues::{COMPUTE, GRAPHICS, for_kind};

const DIRECT: u32 = D3D12_COMMAND_LIST_TYPE_DIRECT.0 as u32;
const COMPUTE_KIND: u32 = D3D12_COMMAND_LIST_TYPE_COMPUTE.0 as u32;
const EQUAL: u32 = D3D12_COMPARISON_FUNC_EQUAL.0 as u32;
const TIMEOUT: Duration = Duration::from_secs(5);

struct GuestObject(This);

impl GuestObject {
    fn slot(&self, index: usize) -> *const () {
        // All object pointers are live, and the test names slots in the
        // applicable guest interface table.
        unsafe { *(*self.0).table().add(index) }
    }
}

impl Drop for GuestObject {
    fn drop(&mut self) {
        let release: extern "system" fn(This) -> u32 = unsafe { transmute(self.slot(2)) };
        release(self.0);
    }
}

fn queue(kind: u32) -> GuestObject {
    let desc = D3D12_COMMAND_QUEUE_DESC {
        Type: if kind == COMPUTE_KIND {
            D3D12_COMMAND_LIST_TYPE_COMPUTE
        } else {
            D3D12_COMMAND_LIST_TYPE_DIRECT
        },
        ..Default::default()
    };
    let mut result = null();
    assert_eq!(
        crate::queue::create(
            null(),
            (&raw const desc).cast(),
            &PAGEABLE_IIDS[0],
            &mut result,
        ),
        S_OK
    );
    GuestObject(result)
}

fn list(kind: u32, newer: bool) -> GuestObject {
    let mut allocator = null();
    assert_eq!(
        create_allocator(null(), kind, &ALLOCATOR_IIDS[0], &mut allocator),
        S_OK
    );
    let allocator = GuestObject(allocator);
    let mut result = null();
    assert_eq!(
        new_list(kind, allocator.0, null(), &LIST_IIDS[0], &mut result),
        S_OK
    );
    // A deferred front is not a List. Check before substituting its interface.
    assert!(!super::thin::is_front(result), "wait32 needs LARP_DEFER_LISTS=0");
    // Select the guest interface independently of the global title profile.
    // The test owns the only reference and restores its count below.
    unsafe {
        (*result.cast_mut().cast::<List>()).object = Object::new(if newer {
            &NEWER_LIST_FUNCTIONS
        } else {
            &LIST_FUNCTIONS
        });
    }
    crate::object::add_ref(result);
    assert!(super::host_list(result).is_some());
    GuestObject(result)
}

fn submit(queue: &GuestObject, list: &GuestObject) {
    assert_eq!(close(list.0), S_OK);
    let execute: extern "system" fn(This, u32, *const This) = unsafe { transmute(queue.slot(10)) };
    execute(queue.0, 1, &list.0);
}

struct GuestWords {
    word: AtomicU64,
    count: AtomicU64,
}

impl GuestWords {
    const fn new(word: u64) -> Self {
        Self {
            word: AtomicU64::new(word),
            count: AtomicU64::new(0),
        }
    }

    fn address(&self) -> u64 {
        self.word.as_ptr() as u64
    }

    fn count(&self) -> u64 {
        self.count.load(Ordering::Acquire)
    }

    fn increment_after(&'static self, list: &GuestObject) {
        static ONE: u64 = 1;
        defer_write(
            list.0,
            self.count.as_ptr() as u64,
            Written::Add((&raw const ONE) as usize),
            8,
        );
    }
}

fn submit_wait32(queue: &GuestObject, newer: bool, words: &'static GuestWords, mask: u32) {
    let list = list(DIRECT, newer);
    let wait: extern "system" fn(This, u64, u32, u32, u32, u32) =
        unsafe { transmute(list.slot(if newer { 73 } else { 71 })) };
    wait(list.0, words.address(), EQUAL, 1, mask, 0);
    words.increment_after(&list);
    submit(queue, &list);
}

fn pump() {
    release_held(false, Releaser::Queue);
}

fn check_runs_once(host: &Host, words: &GuestWords, case: &str) {
    let deadline = Instant::now() + TIMEOUT;
    while words.count() == 0 && Instant::now() < deadline {
        pump();
        sleep(Duration::from_millis(1));
    }
    assert_eq!(words.count(), 1, "{case}");
    let signalled = queue_state(host, GRAPHICS).signalled;
    pump();
    assert_eq!(
        queue_state(host, GRAPHICS).signalled,
        signalled,
        "{case}: repeat poll"
    );
    assert_eq!(words.count(), 1, "{case}: repeat poll");
    println!("{case}: guest counter 1 after the command and after a repeat poll");
}

fn check_held(host: &Host, words: &GuestWords, signalled: u64, case: &str) {
    pump();
    assert_eq!(words.count(), 0, "{case}");
    assert_eq!(
        queue_state(host, GRAPHICS).signalled,
        signalled,
        "{case}: consumer submitted"
    );
    println!("{case}: guest counter 0 after processing ready work");
}

fn check_gpu_producer(host: &Host, consumer: &GuestObject) {
    // The relay can retain these addresses until completion, including
    // when an assertion fails on the test thread.
    static WORDS: GuestWords = GuestWords::new(0x0001_0000);

    let producer = queue(COMPUTE_KIND);
    let producer_list = list(COMPUTE_KIND, false);
    let graphics_before = queue_state(host, GRAPHICS).signalled;
    submit_wait32(consumer, false, &WORDS, 0xffff);
    check_held(
        host,
        &WORDS,
        graphics_before,
        "cross-queue wait before the producer",
    );

    let write: extern "system" fn(This, u64, u32, u32, u32) =
        unsafe { transmute(producer_list.slot(69)) };
    write(producer_list.0, WORDS.address(), 0x1234_0001, 0, 0);

    let compute_before = queue_state(host, COMPUTE).signalled;
    let gate = QueueGate::new(host, COMPUTE, TIMEOUT);
    submit(&producer, &producer_list);

    let compute = queue_state(host, COMPUTE);
    let graphics = queue_state(host, GRAPHICS);
    assert!(
        compute.signalled > compute_before,
        "producer was not submitted"
    );
    assert!(
        graphics.signalled > graphics_before,
        "pending masked write did not release the consumer"
    );
    assert!(
        compute_before < graphics.waited_for_other
            && graphics.waited_for_other <= compute.signalled,
        "consumer did not wait for the producer's fence: {compute:?}, {graphics:?}",
    );
    assert!(
        compute.completed < graphics.waited_for_other,
        "producer finished before the gate opened"
    );
    assert!(
        graphics.completed < graphics.signalled,
        "consumer finished while the gate was closed"
    );
    assert_eq!(WORDS.count(), 0, "consumer ran while the gate was closed");
    assert!(
        gate.is_closed(),
        "the test gate timed out during submission"
    );
    println!(
        "cross-queue wait: producer and consumer submitted, guest counter 0 with producer held"
    );

    drop(gate);
    check_runs_once(host, &WORDS, "cross-queue wait after producer completion");
}

#[test]
#[ignore = "requires enhanced barriers, two host queues and LARP_DEFER_LISTS=0"]
fn wait32_mask_on_guest_queues() {
    let host = host().expect("a D3D12 device with enhanced barriers");
    println!("D3D12 adapter: {}", adapter_name(host));
    assert!(late(), "test requires deferred submissions");
    assert_eq!(
        for_kind(COMPUTE_KIND),
        COMPUTE,
        "test requires separate host queues"
    );
    let consumer = queue(DIRECT);

    static LEGACY: GuestWords = GuestWords::new(0xabcd_0001);
    static NEWER: GuestWords = GuestWords::new(0xabcd_0001);
    submit_wait32(&consumer, false, &LEGACY, 0xffff);
    check_runs_once(host, &LEGACY, "legacy table masked EQUAL");
    submit_wait32(&consumer, true, &NEWER, 0xffff);
    check_runs_once(host, &NEWER, "newer table masked EQUAL");

    static CPU_PUBLISHED: GuestWords = GuestWords::new(0x0001_0000);
    let before = queue_state(host, GRAPHICS).signalled;
    submit_wait32(&consumer, false, &CPU_PUBLISHED, 0xffff);
    check_held(
        host,
        &CPU_PUBLISHED,
        before,
        "masked EQUAL with only high bits set",
    );
    CPU_PUBLISHED.word.store(0x1234_0001, Ordering::Release);
    check_runs_once(host, &CPU_PUBLISHED, "masked EQUAL after CPU publication");

    static WIDE: GuestWords = GuestWords::new(0x0000_0002_0000_0001);
    let wide_list = list(DIRECT, false);
    let wait: extern "system" fn(This, u64, u32, u64, u32) =
        unsafe { transmute(wide_list.slot(72)) };
    let reference = 0x0000_0001_0000_0001;
    wait(wide_list.0, WIDE.address(), EQUAL, reference, 0);
    WIDE.increment_after(&wide_list);
    let before = queue_state(host, GRAPHICS).signalled;
    submit(&consumer, &wide_list);
    check_held(host, &WIDE, before, "64-bit EQUAL with differing high bits");
    WIDE.word.store(reference, Ordering::Release);
    check_runs_once(host, &WIDE, "64-bit EQUAL after exact CPU publication");

    check_gpu_producer(host, &consumer);

    static ZERO_MASK: GuestWords = GuestWords::new(0xffff_ffff);
    let before = queue_state(host, GRAPHICS).signalled;
    submit_wait32(&consumer, false, &ZERO_MASK, 0);
    check_held(
        host,
        &ZERO_MASK,
        before,
        "zero mask with a nonzero reference",
    );
}

#[test]
fn masks_the_observed_word_only() {
    let word = 0x0000_0002_ABCD_0001_u64;
    use super::ValueWait;

    let wait = ValueWait {
        address: std::ptr::from_ref(&word) as u64,
        comparison: 3,
        reference: 1,
        mask: Some(0xffff),
    };
    assert!(wait.met());
    assert!(wait.holds_for(word));

    let unmasked_reference = ValueWait {
        reference: 0xABCD_0001,
        ..wait
    };
    assert!(!unmasked_reference.met());
    assert!(!unmasked_reference.holds_for(word));

    let zero_mask = ValueWait {
        mask: Some(0),
        ..wait
    };
    assert!(!zero_mask.holds_for(u64::MAX));
    let zero_reference = ValueWait {
        reference: 0,
        ..zero_mask
    };
    assert!(zero_reference.holds_for(u64::MAX));
}

#[test]
#[ignore = "isolated B580 DIRECT, with and without thin recording"]
fn arc_budget_parts_keep_query_and_order() {
    static WORDS: [AtomicU64; 768] = [const { AtomicU64::new(0) }; 768];
    static LATEST: AtomicU64 = AtomicU64::new(0);
    parts_and_order(&WORDS, &LATEST, false, false);
}

#[test]
#[ignore = "isolated B580 DIRECT with 8-command selective span"]
fn arc_span_query_and_order() {
    static WORDS: [AtomicU64; 97] = [const { AtomicU64::new(0) }; 97];
    static LATEST: AtomicU64 = AtomicU64::new(0);
    parts_and_order(&WORDS, &LATEST, true, false);
}

#[test]
#[ignore = "isolated B580 with 16-unit indirect charges and actual query handover"]
fn arc_indirect16_query_and_order() {
    static WORDS: [AtomicU64; 64] = [const { AtomicU64::new(0) }; 64];
    static LATEST: AtomicU64 = AtomicU64::new(0);
    parts_and_order(&WORDS, &LATEST, false, true);
}

#[test]
#[ignore = "isolated B580 continuation past the 64th part"]
fn arc9r_tail_query_and_order() {
    static WORDS: [AtomicU64; 1095] = [const { AtomicU64::new(0) }; 1095];
    static LATEST: AtomicU64 = AtomicU64::new(0);
    assert_eq!(std::env::var("LARP_ARC_DIRECT_TAIL").as_deref(),Ok("bounded-40"));
    parts_and_order(&WORDS,&LATEST,false,true);
}

fn parts_and_order<const N: usize>(words: &'static [AtomicU64; N], latest: &'static AtomicU64, span: bool, indirect: bool) {
    use crate::query;
    let gpu = host().unwrap();
    assert!(gpu.is_arc_b580() && late());
    let q = queue(DIRECT);
    // Start with known closed recordings. The pressure case must actually
    // submit recycled lists, not just enable the switch and allocate anew.
    let before = crate::host::direct_reuse_count().map(|_| {
        let mut batch = Vec::new();
        for _ in 0..32 {
            let list = gpu.new_list().unwrap();
            list.close();
            batch.push(list);
        }
        drop(batch);
        crate::host::direct_reuse_count().unwrap()
    });
    let heap = GuestObject(query::arc_test_heap());
    let (_keep, addresses) = query::resolved(heap.0, query::OCCLUSION, 0, 1).unwrap();
    let at = addresses[0];
    assert_eq!(query::landed(at), query::OLD);
    let mut allocator = null();
    assert_eq!(
        create_allocator(null(), DIRECT, &ALLOCATOR_IIDS[0], &mut allocator),
        S_OK
    );
    let allocator = GuestObject(allocator);
    let mut raw = null();
    assert_eq!(
        new_list(DIRECT, allocator.0, null(), &LIST_IIDS[0], &mut raw),
        S_OK
    );
    let front = GuestObject(raw);
    let thin = super::thin::is_front(raw);
    let table = if thin {
        super::thin::table(false)
    } else {
        LIST_FUNCTIONS.0
    };
    // SAFETY: test-owned legacy interface, same signature in both tables.
    let barrier: extern "system" fn(This, u32, *const super::Barrier) -> u32 =
        unsafe { transmute(table[26]) };
    let begin: extern "system" fn(This, This, u32, u32) = unsafe { transmute(table[28]) };
    let end: extern "system" fn(This, This, u32, u32) = unsafe { transmute(table[29]) };
    let write: extern "system" fn(This, u64, u32, u32, u32) = unsafe { transmute(table[69]) };
    let finish: extern "system" fn(This) -> i32 = unsafe { transmute(table[9]) };
    let execute: extern "system" fn(This, u32, *const This) = unsafe { transmute(q.slot(10)) };
    if span {
        assert!(!thin, "test charges only the immediate back list");
        assert_eq!(std::env::var("LARP_ARC_DIRECT_MESH_SPAN").as_deref(), Ok("8"));
    }
    begin(raw, heap.0, query::OCCLUSION, 0);
    for (i, w) in words.iter().enumerate() {
        if indirect {
            assert!(!thin);
            assert_eq!(super::arc_part::weight(10),16);
            super::arc_part::before(raw,super::arc_part::weight(10));
        }
        if span { super::arc_part::test_mesh_charge(raw); }
        assert_eq!(barrier(raw, 1, &super::UAV_BARRIER), 0);
        write(raw, w.as_ptr() as u64, i as u32 + 1, 0, 0);
        write(raw, latest.as_ptr() as u64, i as u32 + 1, 0, 0);
    }
    end(raw, heap.0, query::OCCLUSION, 0);
    assert_eq!(finish(raw), S_OK);
    let gate = QueueGate::new(gpu, GRAPHICS, TIMEOUT);
    execute(q.0, 1, &raw);
    drop(front);
    drop(heap);
    drop(allocator);
    let deadline = Instant::now() + TIMEOUT;
    let batch = loop {
        if let Some(batch) = gpu.arc_pending().oldest[GRAPHICS].take() {
            break batch;
        }
        assert!(Instant::now() < deadline);
        sleep(Duration::from_millis(1));
    };
    assert!(gate.is_closed());
    assert!(words.iter().all(|w| w.load(Ordering::Acquire) == 0));
    assert_eq!(query::landed(at), query::OLD);
    drop(gate);
    while Instant::now() < deadline
        && (query::landed(at) != 0 || latest.load(Ordering::Acquire) != N as u64)
    {
        pump();
        sleep(Duration::from_millis(1));
    }
    assert_eq!(query::landed(at), 0);
    assert_eq!(latest.load(Ordering::Acquire), N as u64);
    for (i, w) in words.iter().enumerate() {
        assert_eq!(w.load(Ordering::Acquire), i as u64 + 1);
    }
    let limit: usize = std::env::var("LARP_ARC_LIST_BUDGET")
        .unwrap()
        .parse()
        .unwrap();
    let expected = if indirect {
        assert_eq!(limit,256);
        if N == 1095 { 68 } else { N.div_ceil(15) } // 15 pairs of 16 units plus one barrier fit in 256.
    } else if span {
        assert_eq!(limit, 384);
        N.div_ceil(8)
    } else if limit == 0 {
        1
    } else {
        (N + 1).div_ceil(limit)
    };
    assert_eq!(batch.count, expected);
    if let Some(before) = before {
        let reused = crate::host::direct_reuse_count().unwrap() - before;
        eprintln!("DIRECT native interfaces reused={reused} parts={expected}");
        // The front can begin as a closed placeholder. Every additional
        // part must reopen a native interface from the primed pool.
        // Only 32 were primed. The tail case needs more interfaces.
        assert!(reused >= if N == 1095 { 32 } else { (expected - 1) as u64 });
    }
    assert_eq!(gpu.log_messages(), None);
    eprintln!(
        "thin={thin} budget={limit} parts={} writes={} query=0",
        batch.count,
        N * 2
    );
}

// Real front-end recordings. Releasing the guest objects before the held
// queue completes must not lose the translated writes or publish them early.
#[test]
#[ignore = "B580, deferred lists and late submission, run in isolation"]
fn arc_deferred_lists_survive_front_release() {
    const N: usize = 32;
    static WORDS: [AtomicU64; N] = [const { AtomicU64::new(0) }; N];
    let host = host().expect("D3D12 device");
    assert!(adapter_name(host).contains("B580"));
    assert!(late() && super::thin::on());
    let q = queue(DIRECT);
    let mut alloc = null();
    assert_eq!(create_allocator(null(), DIRECT, &ALLOCATOR_IIDS[0], &mut alloc), S_OK);
    let alloc = GuestObject(alloc);
    let mut fronts = Vec::new();
    for (i, word) in WORDS.iter().enumerate() {
        let mut front = null();
        assert_eq!(new_list(DIRECT, alloc.0, null(), &LIST_IIDS[0], &mut front), S_OK);
        let l = GuestObject(front);
        // host_list() calls for_external(), which forces translation.
        assert!(super::thin::is_front(l.0));
        // Use the legacy guest ABI explicitly. Leave the thin recording intact.
        let table = super::thin::table(false);
        let write: extern "system" fn(This, u64, u32, u32, u32) = unsafe { transmute(table[69]) };
        let close_front: extern "system" fn(This) -> i32 = unsafe { transmute(table[9]) };
        write(l.0, word.as_ptr() as u64, i as u32 + 1, 0, 0);
        assert_eq!(close_front(l.0), S_OK);
        fronts.push(l);
    }
    let raw: Vec<_> = fronts.iter().map(|f| f.0).collect();
    let execute: extern "system" fn(This, u32, *const This) = unsafe { transmute(q.slot(10)) };
    let gate = QueueGate::new(host, GRAPHICS, TIMEOUT);
    let before = queue_state(host, GRAPHICS).signalled;
    execute(q.0, N as u32, raw.as_ptr());
    drop(fronts);
    drop(alloc);
    if crate::submitahead::on() {
        // Submission may still be on the CPU worker. Keep the GPU gate
        // closed and release the guest objects before observing publication.
        let deadline = Instant::now() + TIMEOUT;
        while queue_state(host, GRAPHICS).signalled <= before {
            assert!(gate.is_closed() && Instant::now() < deadline, "worker failed to publish");
            sleep(Duration::from_millis(1));
        }
        println!("Arc submit ahead: delayed publication observed with guest objects released");
    }
    let pending = queue_state(host, GRAPHICS);
    assert!(gate.is_closed() && pending.signalled > before && pending.completed < pending.signalled);
    assert!(WORDS.iter().all(|w| w.load(Ordering::Acquire) == 0));
    let end = Instant::now() + TIMEOUT;
    let batch = loop {
        let mut snapshot = host.arc_pending();
        if let Some(batch) = snapshot.oldest[GRAPHICS].take() {
            break batch;
        }
        assert!(Instant::now() < end, "could not observe the delayed batch");
        sleep(Duration::from_millis(1));
    };
    assert_eq!(batch.count, N);
    assert_eq!(batch.fence, pending.signalled);
    assert_eq!(batch.first_ids[N - 1], batch.last_id);
    assert!(batch.first_ids.iter().all(|&id| id != 0));
    let mut ids = batch.first_ids.to_vec();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), N);
    println!("Arc delayed batch: {} distinct native IDs, slots 15-18 {:?}", ids.len(), &batch.first_ids[15..19]);
    drop(gate);
    let end = Instant::now() + TIMEOUT;
    while Instant::now() < end && WORDS.iter().any(|w| w.load(Ordering::Acquire) == 0) {
        pump();
        sleep(Duration::from_millis(1));
    }
    for (i, w) in WORDS.iter().enumerate() {
        assert_eq!(w.load(Ordering::Acquire), i as u64 + 1);
    }
    assert!(queue_state(host, GRAPHICS).completed >= pending.signalled);
    println!("B580: {N} deferred front lists released before fence {}, all writes verified", pending.signalled);
}

#[test]
#[ignore = "isolated Arc B580, both native queues with delayed completion"]
fn arc_descriptor_heaps_survive_guest_replacement() {
    use std::sync::Arc;
    let host = host().expect("D3D12 device");
    assert!(host.is_arc_b580() && late());
    for queue in [GRAPHICS, COMPUTE] {
        let mut guest = crate::descriptor::test_view_heap();
        let address = std::ptr::from_ref(guest.as_ref());
        let owner = guest.host_owner().unwrap();
        let pin = Arc::downgrade(owner);
        let list = host.new_list_for(queue == COMPUTE).unwrap();
        let initial = Arc::strong_count(owner);
        let mut state = crate::draw::State::default();
        let (first, shifts) = state.recorded_slot_for_test(&list, &guest);
        let recorded_id = list.id();
        list.keep_descriptor_heap(owner);
        assert_eq!(Arc::strong_count(owner), initial + 2);
        list.note_gpu_work();
        list.close();
        let detached = super::Detached { host: list, _uploads: Vec::new(), _state: Some(state) };
        let replacement = crate::descriptor::test_view_heap();
        let _ = replacement.host().unwrap();
        let probe = host.new_list_for(queue == COMPUTE).unwrap();
        let mut rebound = crate::draw::State::default();
        let (_, prior) = rebound.recorded_slot_for_test(&probe, &guest);
        assert_eq!(prior, shifts);
        let gate = QueueGate::new(host, queue, TIMEOUT);
        let before = queue_state(host, queue).signalled;
        host.execute_late(vec![detached], vec![0], queue, [0; 2]);
        let pending = queue_state(host, queue);
        assert!(gate.is_closed() && pending.signalled > before && pending.completed < pending.signalled);
        let end = Instant::now() + TIMEOUT;
        let snapshot = loop {
            let sample = host.arc_pending();
            if sample.line_lists.is_some() || Instant::now() >= end {
                break sample;
            }
            sleep(Duration::from_millis(1));
        };
        assert_eq!(snapshot.line_lists, Some(1));
        assert_eq!(snapshot.signalled[queue], pending.signalled);
        assert!(snapshot.completed[queue] < pending.signalled);
        let batch = snapshot.oldest[queue].as_ref().unwrap();
        assert_eq!((batch.fence, batch.count), (pending.signalled, 1));
        assert_eq!((batch.first_ids[0], batch.last_id), (recorded_id, recorded_id));
        *guest = *replacement;
        assert_eq!(address, std::ptr::from_ref(guest.as_ref()));
        let new = guest.host_owner().unwrap();
        assert_ne!(pin.as_ptr(), Arc::as_ptr(new));
        let free = new.free_for_test();
        let other = new.dynamic(8).unwrap();
        assert_eq!(first, other.first);
        let (next, fresh) = rebound.recorded_slot_for_test(&probe, &guest);
        assert_ne!(fresh, shifts, "t253 must resolve to the replacement heap");
        assert!(next >= first + 8);
        probe.close();
        probe.release();
        drop(rebound);
        assert_eq!(new.free_for_test(), free - 8);
        assert!(pin.upgrade().is_some() && gate.is_closed());
        drop(gate);
        let end = Instant::now() + TIMEOUT;
        while pin.upgrade().is_some() && Instant::now() < end {
            pump();
            sleep(Duration::from_millis(1));
        }
        assert!(pin.upgrade().is_none());
        let done = queue_state(host, queue).completed;
        assert!(done >= pending.signalled && done != u64::MAX);
        assert!(host.arc_pending().oldest[queue].is_none());
        assert_eq!(new.free_for_test(), free - 8);
        drop(other);
        assert_eq!(new.free_for_test(), free);
        assert!(host.log_messages().is_none());
        println!("Arc B580 queue {queue}: old heap retired after fence {}, t252 scratch slot and t253 replacement intact", pending.signalled);
    }
}

// Two real queues, one host-owned buffer. Record accesses through the same
// path used by views and defer execution of the compute queue with a bounded gate.
#[test]
#[ignore = "isolated Arc B580 and LARP_ASYNC_COMPUTE=1 LARP_DEFER_LISTS=0"]
fn arc_held_ranges_on_two_queues() {
    use crate::askwhy::{Ask, Who};
    let host = host().expect("DX12 host");
    assert!(adapter_name(host).contains("B580") && late());
    assert_eq!(for_kind(COMPUTE_KIND), COMPUTE);
    let producer = queue(COMPUTE_KIND);
    let consumer = queue(DIRECT);
    static DATA: [u64; 8192] = [0; 8192];
    let base = DATA.as_ptr() as u64;
    let copy = crate::shadow::arc_held_fixture(base);
    let read = |l: &GuestObject, at: u64| {
        copy.owned_use(super::host_list(l.0).unwrap(), base + at, 64, Ask::sized(Who::TableSrv, 64));
    };
    let a = list(COMPUTE_KIND, false);
    let b = list(DIRECT, false);
    let c = list(DIRECT, false);
    let writer = super::host_list(a.0).unwrap();
    copy.gpu_writes_directory(writer, base, 65536);
    copy.gpu_writes(writer, base + 256, 64);
    read(&b, 320);
    read(&c, 288);
    let before = queue_state(host, COMPUTE).signalled;
    let gate = QueueGate::new(host, COMPUTE, TIMEOUT);
    submit(&producer, &a);
    let sent = queue_state(host, COMPUTE).signalled;
    assert!(sent > before);
    submit(&consumer, &b);
    let independent = queue_state(host, GRAPHICS);
    assert!(independent.waited_for_other < sent, "disjoint span waited: {independent:?}");
    submit(&consumer, &c);
    let overlap = queue_state(host, GRAPHICS);
    assert!(gate.is_closed(), "test gate timed out");
    assert!(overlap.signalled > independent.signalled);
    assert_eq!(overlap.waited_for_other, sent, "missing overlap wait: {overlap:?}");
    assert!(overlap.completed < overlap.signalled);
    drop(gate);
    let start = Instant::now();
    while queue_state(host, GRAPHICS).completed < overlap.signalled {
        assert!(start.elapsed() < TIMEOUT);
        sleep(Duration::from_millis(1));
    }
    assert_ne!(queue_state(host, GRAPHICS).completed, u64::MAX);
    assert_ne!(queue_state(host, COMPUTE).completed, u64::MAX);
    println!("B580 compute fence={sent}, disjoint={independent:?}, overlapping={overlap:?}, completion verified");
}
