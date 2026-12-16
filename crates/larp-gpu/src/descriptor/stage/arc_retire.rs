// SPDX-License-Identifier: GPL-3.0-or-later
// Independent GPU regression for the two retirement paths in larpcity/larp#5145.
// Never read a deleted object. The harness owns both uploads through all passes.
use super::*;
use crate::descriptor::host::{Shifts, write_shift};
use crate::host::{compile, host, root_param_descriptor, root_signature_from_params};
use crate::hostmem::Pool;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32_TYPELESS;
use windows::core::{Interface, s};

#[test]
#[ignore = "Dedicated Arc B580 process with LARP_D3D12_DEBUG=1 (uses the process staging region)"]
fn arc_b580_retired_stage_views() {
    if std::env::var_os("ARC_RETIRE_GBV").is_some() {
        // SAFETY: this isolated test runs before the host creates a device.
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
    let info: ID3D12InfoQueue = gpu.device.cast().expect("D3D12 debug layer");
    let range = D3D12_DESCRIPTOR_RANGE {
        RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
        NumDescriptors: 2,
        ..Default::default()
    };
    let table = D3D12_ROOT_PARAMETER {
        ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
        Anonymous: D3D12_ROOT_PARAMETER_0 {
            DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE {
                NumDescriptorRanges: 1,
                pDescriptorRanges: &range,
            },
        },
        ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
    };
    let root = root_signature_from_params(
        &gpu.device,
        &[
            table,
            root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_SRV, 2),
            root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_UAV, 0),
        ],
    )
    .unwrap();
    let cs = compile(
        r"
        ByteAddressBuffer kept : register(t0);
        ByteAddressBuffer frame : register(t1);
        ByteAddressBuffer shifts : register(t2);
        RWByteAddressBuffer result : register(u0);
        [numthreads(1,1,1)] void main() {
           result.Store4(0,uint4(kept.Load(0),frame.Load(0),shifts.Load(4),shifts.Load(8)));
           result.Store(16,shifts.Load(0));
        }",
        s!("main"),
        s!("cs_5_0"),
    )
    .unwrap();
    let (keys, words) = gpu.upload_buffer(Pool::Bind, 256).unwrap();
    let (a, first) = gpu.upload_buffer(Pool::Bind, 256).unwrap();
    let (b, next) = gpu.upload_buffer(Pool::Bind, 256).unwrap();
    let (readback, mapped) = gpu.shared_buffer(Pool::Bind, 256).unwrap();
    let spec = D3D12_DESCRIPTOR_HEAP_DESC {
        Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
        NumDescriptors: 3,
        Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
        ..Default::default()
    };
    // SAFETY: two valid RAW views at indices 1..=2. All reads are within
    // live 256-byte mappings, and execute waits for the dispatch before any CPU reuse.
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
        let views: ID3D12DescriptorHeap = gpu.device.CreateDescriptorHeap(&spec).unwrap();
        let cpu0 = views.GetCPUDescriptorHandleForHeapStart();
        let step = gpu.device.GetDescriptorHandleIncrementSize(spec.Type);
        let mut gpu1 = views.GetGPUDescriptorHandleForHeapStart();
        gpu1.ptr += u64::from(step);
        words.write_bytes(0, 256);
        words.cast::<u32>().write(0xabab);
        let shifts = Arc::new(Shifts::test_table(keys.clone(), words.cast(), 3));
        use_region(&views, cpu0.ptr, step, 1, 2, Some(shifts));
        assert!(region_in(&views));
        let h = heap().unwrap();
        h.next.store(2, Relaxed);
        let read = || {
            mapped.write_bytes(0xcd, 20);
            let command = gpu.new_list().unwrap();
            let cl = &command.list;
            cl.SetDescriptorHeaps(&[Some(views.clone())]);
            cl.SetPipelineState(&pipeline);
            cl.SetComputeRootSignature(&root);
            cl.SetComputeRootDescriptorTable(0, gpu1);
            cl.SetComputeRootShaderResourceView(1, keys.GetGPUVirtualAddress());
            cl.SetComputeRootUnorderedAccessView(2, readback.GetGPUVirtualAddress());
            cl.Dispatch(1, 1, 1);
            command.note_gpu_work();
            command.close();
            gpu.execute(&[&command]);
            mapped.cast::<[u32; 5]>().read()
        };
        let set_slot = |slot: u32, buffer: &ID3D12Resource, shift: u32| {
            let view = D3D12_SHADER_RESOURCE_VIEW_DESC {
                ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
                Format: DXGI_FORMAT_R32_TYPELESS,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                    Buffer: D3D12_BUFFER_SRV {
                        NumElements: 64,
                        Flags: D3D12_BUFFER_SRV_FLAG_RAW,
                        ..Default::default()
                    },
                },
            };
            gpu.device
                .CreateShaderResourceView(buffer, Some(&view), cpu(h, slot));
            write_shift(h.shifts.as_deref(), h.base + slot, shift);
            view
        };
        first.cast::<u32>().write(0x1212);
        next.cast::<u32>().write(0x3434);
        set_slot(0, &a, 4);
        set_slot(1, &b, 12);
        let mut earlier = Live::default();
        let mut later = Live::default();
        earlier.begin();
        later.begin();
        let mut desc = [0; 10];
        desc[1] = 1;
        let kept = Arc::new(Kept {
            staged: Staged {
                slot: 0,
                index: 1,
                resource: Some(a.clone()),
                #[cfg(feature = "diagnostics")]
                why: 0,
            },
            view: View::Shader(0, Some(desc)),
            key: 0,
            range: None,
            stamp: 0,
            met: AtomicBool::new(false),
            resolved: None,
            texture: None,
            is_texture: false,
            used: AtomicU64::new(0),
        });
        let mut placed = [0; 14];
        placed[0] = 1;
        let set = FrameSet::new();
        set.add(
            h,
            Framed {
                view: View::Placed(false, placed, [0; 16]),
                slot: 1,
                index: 2,
                range: (0, 256),
                stamp: 0,
                resolved: None,
                is_texture: false,
                #[cfg(feature = "diagnostics")]
                why: 0,
            },
            Some(b.clone()),
        );
        retire(Ended::Kept(kept));
        let original = earlier.observe(7, 2);
        if crate::pipeline::arc_trace::visibility() {
            assert!(original.is_some_and(|v| v.active() && v.set == set.serial));
            assert_eq!(original, later.observe(8, 2));
        }
        drop(set);
        later.end();
        assert_eq!(original, audit::current(2));
        assert!(h.free.lock().unwrap().is_empty());
        let active = read();
        assert_eq!(active, [0x1212, 0x3434, 4, 12, 0xabab]);
        earlier.end();
        if let Some(v) = original {
            let returned = audit::current(2).unwrap();
            assert_eq!(returned.serial, v.serial + 1);
            assert!(!returned.active());
        }
        let retired = read();
        let mut slots = std::mem::take(&mut *h.free.lock().unwrap());
        slots.sort_unstable();
        assert_eq!(slots, [0, 1]);
        set_slot(0, &b, 8);
        set_slot(1, &a, 4);
        let recycled = read();
        println!("active {active:x?} retired {retired:x?} recycled {recycled:x?}");
        assert_eq!(recycled, [0x3434, 0x1212, 8, 4, 0xabab]);
        // An implicit object view, with no remaining guest identity. This also
        // checks that retirement at slot zero does not touch the next generation.
        clear_retired(h, 0, &View::Shader(0, None), Some(&b));
        let implicit = read();
        println!("implicit {implicit:x?}");
        assert_eq!(implicit, [0, 0x1212, 0, 4, 0xabab]);
        // #6858. Inject only the HRESULT, without issuing an illegal D3D call.
        // The preceding owner's bytes and the adjacent descriptor stay alive.
        let desc = set_slot(0, &b, 0);
        assert_eq!(read(), [0x3434, 0x1212, 0, 4, 0xabab]);
        assert!(!crate::byteviews::finish_buffer_view(
            &gpu.device, &a, cpu(h, 0), &desc, windows::Win32::Foundation::E_INVALIDARG,
        ));
        let denied = read();
        assert_eq!(denied, [0, 0x1212, 0, 4, 0xabab]);
        assert!(crate::byteviews::srv(&gpu.device, &b, &desc, 4, cpu(h, 0)));
        let renewed = read();
        assert_eq!(renewed, [0x3434, 0x1212, 0, 4, 0xabab]);
        println!("injected refusal {denied:x?} valid after refusal {renewed:x?}");
        // A worker takes a block of two and publishes only slot 1. Force
        // both sides of the sweep / thread exit race without timing sleeps.
        for overlap in [false, true] {
            assert!(h.free.lock().unwrap().is_empty());
            h.free.lock().unwrap().extend([0, 1]);
            set_slot(1, &a, 4);
            let mut consumer = Live::default();
            consumer.begin();
            let (tx, rx) = std::sync::mpsc::sync_channel(0);
            let (release, wait) = std::sync::mpsc::sync_channel(0);
            let worker = std::thread::spawn(move || {
                with_mine(|m| {
                    assert_eq!(m.slot(h), Some(1));
                    m.set.add(h, Framed {
                        view: View::Placed(false, placed, [0; 16]),
                        slot: 1, index: 2, range: (0, 256), stamp: 0,
                        resolved: None, is_texture: false,
                        #[cfg(feature = "diagnostics")]
                        why: 0,
                    }, None);
                    m.made += 1;
                });
                tx.send(MINE.with(Arc::downgrade)).unwrap();
                wait.recv().unwrap();
            });
            let weak = rx.recv().unwrap();
            let snapshot = overlap.then(sweep_workers);
            release.send(()).unwrap();
            worker.join().unwrap();
            assert_eq!(weak.upgrade().is_some(), overlap);
            if overlap { assert!(h.free.lock().unwrap().is_empty()); }
            drop(snapshot);
            assert!(weak.upgrade().is_none());
            drop(sweep_workers());
            assert!(!MINES.lock().unwrap().iter().any(|m| m.ptr_eq(&weak)));
            assert_eq!(*h.free.lock().unwrap(), [0]);
            // Reassign only the unused slot. The older consumer must
            // still read the other view until its own retirement.
            assert_eq!(h.free.lock().unwrap().pop(), Some(0));
            set_slot(0, &b, 8);
            let before_end = read();
            assert_eq!(before_end, [0x3434, 0x1212, 8, 4, 0xabab]);
            consumer.end();
            assert_eq!(*h.free.lock().unwrap(), [1]);
            assert_eq!(h.free.lock().unwrap().pop(), Some(1));
            let after_end = read();
            assert_eq!(after_end, [0x3434, 0, 8, 0, 0xabab]);
            println!("worker retired sweep={overlap} before={before_end:x?} after={after_end:x?}");
        }
        assert_eq!(info.GetNumStoredMessages(), 0, "{:?}", gpu.log_messages());
        assert_eq!(retired, [0, 0, 0, 0, 0xabab]);
    }
}
