// SPDX-License-Identifier: GPL-3.0-or-later
// Reproduces the buffer-view case of aptenstudio's larpcity/larp#6652
// with GPU reads of the Arc stride table, including a record across bit 63.
use super::*;
use crate::host::{compile, host, root_param_descriptor, root_signature_from_params};
use crate::hostmem::Pool;
use windows::core::s;

#[test]
#[ignore = "process-isolated B580 with D3D12 debug layer"]
fn arc_b580_retired_heap_buffer() {
    if std::env::var_os("ARC_RETIRE_GBV").is_some() {
        // SAFETY: invoked as a single test before device initialization.
        unsafe {
            let mut debug: Option<ID3D12Debug1> = None;
            D3D12GetDebugInterface(&mut debug).unwrap();
            let debug = debug.unwrap();
            debug.EnableDebugLayer();
            debug.SetEnableGPUBasedValidation(true);
        }
    }
    let gpu = host().unwrap();
    assert!(gpu.is_arc_b580());
    let msgs = || crate::host::TEST_VALIDATION_MESSAGES.load(std::sync::atomic::Ordering::Acquire);
    let baseline = msgs();
    let heap = HostHeap::new(false, 96).unwrap();
    let root = root_signature_from_params(
        &gpu.device,
        &[root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_SRV, 0),
          root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_UAV, 0)],
    ).unwrap();
    let cs = compile(
        r"ByteAddressBuffer stride : register(t0);
          RWByteAddressBuffer result : register(u0);
          [numthreads(1,1,1)] void main() { result.Store3(0, stride.Load3(62 * 4)); }",
        s!("main"), s!("cs_5_0"),
    ).unwrap();
    let (dst, cpu) = gpu.shared_buffer(Pool::Bind, 256).unwrap();
    // SAFETY: the table has at least 96 words. Root, shader, heap and
    // destination all remain live through the synchronous execute.
    let pso: ID3D12PipelineState = unsafe {
        gpu.device.CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: std::mem::transmute_copy(&root),
            CS: D3D12_SHADER_BYTECODE { pShaderBytecode: cs.as_ptr().cast(), BytecodeLength: cs.len() },
            ..Default::default()
        }).unwrap()
    };
    let sample = || {
        let command = gpu.new_list().unwrap();
        // SAFETY: both root descriptors point into live, mapped allocations.
        // Poison the output before each dispatch. Read only after completion.
        unsafe {
            cpu.write_bytes(0xcd, 12);
            let cl = &command.list;
            cl.SetPipelineState(&pso);
            cl.SetComputeRootSignature(&root);
            cl.SetComputeRootShaderResourceView(0, heap.strides_gpu().unwrap());
            cl.SetComputeRootUnorderedAccessView(1, dst.GetGPUVirtualAddress());
            cl.Dispatch(1, 1, 1);
            command.note_gpu_work();
            command.close();
            gpu.execute(&[&command]);
            cpu.cast::<[u32; 3]>().read()
        }
    };
    let mut records = [[0u32; 8]; 3];
    let handles = records.each_mut().map(|r| r.as_mut_ptr() as u64);
    let typed = |fmt| View::Unordered(0, 0, Some([fmt, 1, 0, 0, 16, 0, 0, 0, 0, 0]));
    for (handle, slot) in handles.into_iter().zip(62..=64) {
        assert!(super::super::write_record(handle, typed(41)));
        assert!(heap.mirror_by(slot, handle, By::Draw).is_some());
    }
    let first = sample();
    eprintln!("start = {first:?}");
    assert_eq!(first, [4,4,4]);
    drop(heap.buffer_changes());
    // Release 63 and 64 while the test still has a consumer of 63.
    heap.hold_buffer_slot(63);
    assert!(heap.buffer_slot_held(63));
    assert!(!heap.buffer_slot_held(62) && !heap.buffer_slot_held(64));
    for slot in [63, 64] {
        let handle = handles[(slot-62) as usize];
        {
            let _write = super::super::writing(handle);
            // SAFETY: an owned 32-byte record, following slotfree::defer.
            unsafe { (handle as *mut u32).write_unaligned(0) };
        }
        heap.buffer_slot_freed(slot);
    }
    for by in [By::Draw, By::Drain] {
        assert!(heap.mirror_by(63, handles[1], by).is_none());
        assert!(heap.mirror_by(64, handles[2], by).is_none());
    }
    let during = sample();
    eprintln!("before return = {during:?}");
    assert_eq!(during, [4,4,0]);
    assert!(heap.buffer_slots().contains(&63));
    assert!(!heap.buffer_changes().contains(&63));
    // Now the last consumer has completed.
    assert!(heap.release_buffer_slot(63));
    assert!(!heap.release_buffer_slot(63));
    assert!(heap.buffer_changes().contains(&63));
    assert!(heap.mirror_by(63, handles[1], By::Drain).is_none());
    assert_eq!(sample(), [4,0,0]);
    assert!(!heap.buffer_slots().contains(&63));
    assert!(super::super::write_record(handles[1], typed(16)));
    assert!(heap.mirror_by(63, handles[1], By::Draw).is_some());
    let after = sample();
    eprintln!("reused = {after:?}");
    assert_eq!(after, [4,8,0]);
    assert_eq!(msgs(), baseline);
}
