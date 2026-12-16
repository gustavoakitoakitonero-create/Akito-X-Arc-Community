// SPDX-License-Identifier: GPL-3.0-or-later
// Arc extension of the reuse test scenario by ExzoTikStyle, larpcity/larp#6285.
// Only in an isolated process. No title data, no fake completion or descriptors.
use super::*;
use crate::host::{compile, host, root_param_descriptor, root_signature_from_params};
use windows::Win32::Graphics::Direct3D12::*;
use windows::core::{Interface, s};

pub(crate) const VERTICES: u64 = 1 << 46;

// Start an isolated stream of pieces. System memory is owned by the test.
pub(crate) fn open() {
    assert_eq!(RANGE[1].load(Relaxed), 0);
    assert!(state().is_none());
    RANGE[0].store(VERTICES, Relaxed);
    RANGE[1].store(UNIT, Relaxed);
}

pub(crate) fn place(system: usize, used: usize) {
    assert!(used > 0 && used <= UNIT as usize);
    let mut state = state();
    let st = state.get_or_insert_with(State::default);
    st.next_id += 1;
    let p = Piece {
        id: st.next_id,
        upload_batch: 0,
        slot: 0,
        offset: 0,
        len: UNIT,
        system,
        used,
        object: 0,
        bind: 0,
        kind: Kind::VertexCopy,
        written: false,
        span: None,
        #[cfg(feature = "diagnostics")]
        bound: false,
    };
    assert!(st.pieces.insert(VERTICES, p).is_none());
    for block in system / REACH..=(system + used - 1) / REACH {
        st.by_system.entry(block).or_default().push(VERTICES);
    }
}

#[test]
#[ignore = "Isolated B580 with debug layer. Owns the process piece table."]
fn arc_b580_rect_reissue() {
    use crate::hostmem::Pool;
    let gpu = host().unwrap();
    assert!(gpu.is_arc_b580());
    let info: ID3D12InfoQueue = gpu.device.cast().unwrap();
    let root = root_signature_from_params(
        &gpu.device,
        &[
            root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_SRV, 0),
            root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_UAV, 0),
        ],
    )
    .unwrap();
    let cs = compile(
        r"
        ByteAddressBuffer vertices:register(t0);
        RWByteAddressBuffer echo:register(u0);
        [numthreads(6,1,1)] void main(uint3 i:SV_DispatchThreadID) {
            echo.Store4(i.x*16,vertices.Load4(i.x*16));
        }",
        s!("main"),
        s!("cs_5_0"),
    )
    .unwrap();
    let (input, bytes) = gpu.upload_buffer(Pool::Bind, 256).unwrap();
    let (result, mapped) = gpu.shared_buffer(Pool::Bind, 256).unwrap();
    let mut src = [0x11u8; 128];
    let address = src.as_ptr() as usize;
    open();
    place(address, 64);
    // SAFETY: GPU mappings and owner of the 128 CPU bytes outlive all commands.
    // The read in the 16-byte tail tests the *logical* size inside valid memory.
    unsafe {
        let pipeline: ID3D12PipelineState = gpu
            .device
            .CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&root),
                CS: D3D12_SHADER_BYTECODE {
                    pShaderBytecode: cs.as_ptr().cast(),
                    BytecodeLength: cs.len(),
                },
                ..Default::default()
            })
            .unwrap();
        info.ClearStoredMessages();
        let make = |offset| {
            let l = gpu.new_list().unwrap();
            assert!(crate::draw::rect_read::record(
                &l,
                VERTICES + offset,
                bytes,
                1,
                16,
                Arc::from([]),
                (0, 0)
            ));
            l.list.SetPipelineState(&pipeline);
            l.list.SetComputeRootSignature(&root);
            l.list
                .SetComputeRootShaderResourceView(0, input.GetGPUVirtualAddress());
            l.list
                .SetComputeRootUnorderedAccessView(1, result.GetGPUVirtualAddress());
            l.list.Dispatch(1, 1, 1);
            l.note_gpu_work();
            l.close();
            l
        };
        let send = |list: &crate::host::HostList| {
            mapped.write_bytes(0xcc, 96);
            bytes.write_bytes(0xbb, 96);
            gpu.execute(&[list]);
            mapped.cast::<[u8; 96]>().read()
        };
        let old = make(16u64);
        let tail = make(32);
        src[16..64].fill(0x37);
        let current = send(&old);
        let padding = send(&tail);
        released(address + 60, 4);
        let released_bytes = send(&old);
        src.fill(0x59);
        place(address, 64);
        let reissued = send(&old);
        let fresh = send(&make(16));
        println!(
            "B580 live={:x} padded={:x} freed={:x} reissued={:x} new={:x} messages={}",
            current[0],
            padding[16],
            released_bytes[0],
            reissued[0],
            fresh[0],
            info.GetNumStoredMessages()
        );
        assert_eq!(info.GetNumStoredMessages(), 0, "{:?}", gpu.log_messages());
        assert_eq!(current, [0x37; 96]);
        assert_eq!(fresh, [0x59; 96]);
        assert_eq!(
            reissued, [0; 96],
            "old list must not fetch the new piece at reused addresses"
        );
        assert_eq!(released_bytes, [0; 96]);
        assert_eq!(padding, [0; 96]);
    }
}

// A pending DMA must retain the destination *range*, not only the buffer object.
// Release it before the host starts a submission. Inspect the allocator before
// issuing any work, then check the real bytes and reuse after the fence.
#[test]
#[ignore = "Isolated B580 debug device. Owns the process piece table and address range."]
fn arc_b580_queued_piece() {
    use crate::hostmem::Pool;

    let gpu = host().unwrap();
    assert!(gpu.is_arc_b580());
    assert!(state().is_none());
    let info: ID3D12InfoQueue = gpu.device.cast().unwrap();
    // SAFETY: isolated debug device.
    unsafe { info.ClearStoredMessages() };
    super::open(VERTICES as usize, LARGE as usize);
    let source = std::array::from_fn::<_, 256, _>(|i| (i as u8) ^ 0xa7);
    let system = source.as_ptr() as usize;
    place(system, source.len());
    let (buffer, generation) = {
        let mut lock = state();
        let st = lock.as_mut().unwrap();
        let (slot, offset, span) = st.room(UNIT).unwrap();
        assert_eq!((slot, offset), (0, 0));
        let tiled = span.is_some();
        assert_eq!(tiled, std::env::var_os("LARP_RT_WHOLE").is_none());
        println!("B580 tiled={tiled}");
        let piece = st.pieces.get_mut(&VERTICES).unwrap();
        piece.span = span;
        let id = piece.id;
        (st.buffers[&slot].resource.clone(), id)
    };
    go_up(VERTICES, generation, system, 128, 0);
    go_up(VERTICES, generation, system + 128, 128, 128);
    released(system, source.len());
    {
        let mut lock = state();
        let st = lock.as_mut().unwrap();
        assert!(st.pieces.is_empty());
        st.settle();
        let first = *st.buffers[&0]
            .free
            .as_ref()
            .unwrap()
            .first_key_value()
            .unwrap()
            .0;
        println!(
            "before submit: copies={} bytes={} first_free={first}",
            st.copies.len(),
            st.bytes
        );
        assert_eq!(st.copies.len(), 2);
        assert_eq!(st.bytes, UNIT);
        assert_eq!(first, 1, "destination was returned before submission");
        assert_eq!(st.pending_units.len(), 1, "one owner for two writes");
        assert!(st.resting.is_empty());
    }
    let out = gpu.read_back_buffer(Pool::Bind, UNIT).unwrap();
    let list = gpu.new_list().unwrap();
    // SAFETY: a single live source subrange in COMMON and an exclusively owned
    // readback allocation. The host orders the queued copies ahead of this list.
    unsafe { list.list.CopyBufferRegion(&out, 0, &buffer, 0, UNIT) };
    list.note_gpu_work();
    list.close();
    gpu.execute(&[&list]);
    let (started, finished) = crate::host::submissions();
    assert!(started != 0 && started == finished);
    let mut ptr = std::ptr::null_mut();
    // SAFETY: the submission has completed. Only read the 256 copied bytes.
    unsafe {
        out.Map(0, Some(&D3D12_RANGE { Begin: 0, End: 256 }), Some(&mut ptr))
            .unwrap();
        assert!(!ptr.is_null());
        let got = ptr.cast::<[u8; 256]>().read();
        out.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
        assert_eq!(got, source);
        assert_eq!(info.GetNumStoredMessages(), 0, "{:?}", gpu.log_messages());
    }
    let mut lock = state();
    let st = lock.as_mut().unwrap();
    st.settle();
    assert_eq!(st.bytes, 0);
    assert!(st.copies.is_empty() && st.resting.is_empty() && st.pending_units.is_empty());
    assert_eq!(
        st.buffers[&0].free.as_ref().unwrap(),
        &BTreeMap::from([(0, UNITS)])
    );
    println!("B580 after fence={finished} bytes=256 first_free=0 debug messages=0");
    // Reclaim the same units. A producer that left the lock during the first
    // generation may come back late. It cannot enqueue on the new object.
    let (slot, offset, span) = st.room(UNIT).unwrap();
    assert_eq!((slot, offset), (0, 0));
    drop(lock);
    place(system, source.len());
    state()
        .as_mut()
        .unwrap()
        .pieces
        .get_mut(&VERTICES)
        .unwrap()
        .span = span;
    go_up(VERTICES, generation, system, source.len(), 0);
    released(system, source.len());
    let mut lock = state();
    let st = lock.as_mut().unwrap();
    st.settle();
    assert_eq!(st.bytes, 0);
    assert!(st.copies.is_empty() && st.resting.is_empty() && st.pending_units.is_empty());
    assert_eq!(st.protected_units, 1);
    assert_eq!(
        st.buffers[&0].free.as_ref().unwrap(),
        &BTreeMap::from([(0, UNITS)])
    );
}

#[test]
fn separate_drains_may_use_one_submission() {
    let mut st = State::default();
    for (batch, submission) in [(1, 3), (2, 3), (3, 5)] {
        st.pending_units.push(Rest::Units(0, batch, 1, None));
        st.handoff_destinations(submission);
        assert_eq!(st.drained_batch, u64::from(batch));
        assert!(st.pending_units.is_empty());
    }
    let order: Vec<_> = st.resting.iter().map(|v| v.0).collect();
    assert_eq!(order, [3, 3, 5]);
}
