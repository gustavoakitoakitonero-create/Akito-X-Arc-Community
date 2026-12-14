use super::*;
use crate::host::transition;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::Interface;

#[test]
#[ignore = "uses physical B580, synthetic surfaces only"]
fn arc_scene_b580() {
    let (_, desc) = crate::arc_adapter::hardware().into_iter().next().unwrap();
    assert_eq!((desc.VendorId, desc.DeviceId), (0x8086, 0xe20b));
    let host = crate::host::host().expect("D3D12");
    let dev = &host.device;
    // SAFETY: isolated test queue. All lists, heaps and resources remain alive
    // through the signal. Timeout terminates only this test process.
    unsafe {
        let id = dev.GetAdapterLuid();
        assert_eq!(
            (id.HighPart, id.LowPart),
            (desc.AdapterLuid.HighPart, desc.AdapterLuid.LowPart)
        );
        let queue: ID3D12CommandQueue = dev
            .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default())
            .unwrap();
        let rtvs: ID3D12DescriptorHeap = dev
            .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
                NumDescriptors: 1,
                ..Default::default()
            })
            .unwrap();
        let handle = rtvs.GetCPUDescriptorHandleForHeapStart();
        for format in [
            DXGI_FORMAT_R8G8B8A8_UNORM,
            DXGI_FORMAT_B8G8R8A8_UNORM,
            DXGI_FORMAT_R10G10B10A2_UNORM,
            DXGI_FORMAT_R16G16B16A16_FLOAT,
        ] {
            let mut surface: Option<ID3D12Resource> = None;
            dev.CreateCommittedResource(
                &D3D12_HEAP_PROPERTIES {
                    Type: D3D12_HEAP_TYPE_DEFAULT,
                    ..Default::default()
                },
                D3D12_HEAP_FLAG_NONE,
                &D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                    Format: format,
                    Width: 1920,
                    Height: 1080,
                    MipLevels: 1,
                    DepthOrArraySize: 1,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
                    ..Default::default()
                },
                D3D12_RESOURCE_STATE_RENDER_TARGET,
                None,
                &mut surface,
            )
            .unwrap();
            let surface = surface.unwrap();
            dev.CreateRenderTargetView(&surface, None, handle);
            let mut scene = Scene::default();
            let list = host.new_list().unwrap();
            let cmd = &list.list;
            for (i, color) in [
                [0., 0., 0., 1.],
                [0., 0., 0., 0.],
                [1., 0., 0., 1.],
                [1., 0., 0., 1.],
                [0., 0., 1., 1.],
            ]
            .into_iter()
            .enumerate()
            {
                cmd.ClearRenderTargetView(handle, &color, None);
                cmd.ResourceBarrier(&[transition(
                    &surface,
                    D3D12_RESOURCE_STATE_RENDER_TARGET,
                    D3D12_RESOURCE_STATE_COPY_SOURCE,
                )]);
                let sample = scene.issue(host, &list, &surface).unwrap();
                // Keep them pending behind a watermark the real host cannot reach in this test.
                scene.submitted(50 + i as u64, u64::MAX, Some(sample));
                cmd.ResourceBarrier(&[transition(
                    &surface,
                    D3D12_RESOURCE_STATE_COPY_SOURCE,
                    D3D12_RESOURCE_STATE_RENDER_TARGET,
                )]);
            }
            // Fill the pending ring, then simulate delayed completion. No stall,
            // overwriting an in-flight slot or comparison across a missing probe.
            cmd.ResourceBarrier(&[transition(
                &surface,
                D3D12_RESOURCE_STATE_RENDER_TARGET,
                D3D12_RESOURCE_STATE_COPY_SOURCE,
            )]);
            for i in 5..=MAX_PENDING {
                let probe = scene.issue(host, &list, &surface);
                assert_eq!(probe.is_some(), i < MAX_PENDING);
                scene.submitted(50 + i as u64, u64::MAX, probe);
            }
            list.close();
            let fence: ID3D12Fence = dev.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
            queue.ExecuteCommandLists(&[Some(cmd.cast().unwrap())]);
            if queue.Signal(&fence, 1).is_err() {
                std::process::exit(70);
            }
            let start = std::time::Instant::now();
            while fence.GetCompletedValue() < 1 {
                if start.elapsed().as_secs() >= 10 {
                    std::process::exit(71)
                }
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            dev.GetDeviceRemovedReason().unwrap();
            scene.collect(0);
            assert!(scene.rows.iter().all(|row| row.dark.is_none()));
            scene.collect(u64::MAX);
            assert!(scene.pending.is_empty());
            assert_eq!(scene.free.len(), MAX_PENDING);
            assert_eq!(scene.rows[MAX_PENDING].dark, None);
            if row_light() && matches!(format.0, 28 | 87) {
                for (i, level) in [0, 0, 5421, 5421, 1841].into_iter().enumerate() {
                    assert_eq!(scene.rows[i].bands.as_deref(), Some(&[level; 3 * COLUMNS]));
                    assert_eq!(scene.rows[i].light.unwrap().1, [level; REGIONS]);
                }
            } else {
                assert!(scene.rows.iter().all(|r| r.bands.is_none()));
            }
            assert!(scene.rows[MAX_PENDING].bands.is_none());
            let mut bands = Vec::new();
            scene.write_bands(scene.rows.len(), &mut bands).unwrap();
            assert!(String::from_utf8(bands).unwrap().lines().all(|l| l.split(',').count() == 77));
            list.reset();
            let reuse = scene
                .issue(host, &list, &surface)
                .expect("reuse after completion");
            assert_eq!(scene.free.len(), MAX_PENDING - 1);
            // Replay one cell's measured FP16 values from pass 87 without
            // entering a timing run. A release of a diagnostic readback is
            // never evidence of an eligible foreground interval.
            let mut aux = crate::arc_bench::Recorder::default();
            let triplet = [[167u16, 54, 24], [7, 172, 2], [164, 53, 23]];
            let replay = rgb::enabled() && format == DXGI_FORMAT_R16G16B16A16_FLOAT;
            if replay {
                let start = crate::arc_bench::scene_at().unwrap();
                for (i, cell) in triplet.iter().enumerate() {
                    let [r, g, b] = cell.map(|v| f32::from(v) / 4096.);
                    cmd.ResourceBarrier(&[transition(&surface, D3D12_RESOURCE_STATE_COPY_SOURCE,
                        D3D12_RESOURCE_STATE_RENDER_TARGET)]);
                    cmd.ClearRenderTargetView(handle, &[r, g, b, 1.], None);
                    cmd.ResourceBarrier(&[transition(&surface, D3D12_RESOURCE_STATE_RENDER_TARGET,
                        D3D12_RESOURCE_STATE_COPY_SOURCE)]);
                    let title = start + 1 + i as u64;
                    let p = aux.probe(host, &list, &surface, title).expect("diagnostic plane");
                    aux.submitted(title, u64::MAX - 2 + i as u64, Some(p));
                }
                assert!(aux.run.is_none() && !aux.pending_scene);
                assert_eq!(aux.rgb_plane.as_ref().unwrap().pending.len(), 3);
            }
            list.close();
            queue.ExecuteCommandLists(&[Some(cmd.cast().unwrap())]);
            if queue.Signal(&fence, 2).is_err() {
                std::process::exit(72)
            }
            let start = std::time::Instant::now();
            while fence.GetCompletedValue() < 2 {
                if start.elapsed().as_secs() >= 10 {
                    std::process::exit(73)
                }
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            dev.GetDeviceRemovedReason().unwrap();
            if replay {
                let plane = aux.rgb_plane.as_mut().unwrap();
                for (i, cell) in triplet.iter().enumerate() {
                    plane.collect(u64::MAX - 2 + i as u64);
                    let (_, _, pixels) = plane.last.as_ref().unwrap();
                    for pixel in pixels.iter().flatten() {
                        assert_eq!(pixel.map(|x| (crate::primitive::half_to_f32(x) * 4096.) as u16), *cell);
                    }
                }
                assert!(plane.pending.is_empty() && aux.run.is_none());
                println!("B580 FP16 pass 87 cell replay, all samples matched and no FPS run");
            }
            scene.submitted(51 + MAX_PENDING as u64, 0, Some(reuse));
            scene.finish();
            assert_eq!(scene.free.len(), MAX_PENDING);
            assert_eq!(scene.rows[MAX_PENDING + 1].dark, Some(false));
            assert_eq!(scene.rows[MAX_PENDING + 1].changed, None);
            let mut encoded = Vec::new();
            scene.write(MAX_PENDING + 2, &mut encoded).unwrap();
            let text = String::from_utf8(encoded).unwrap();
            assert_eq!(text.lines().count(), MAX_PENDING + 3);
            assert!(text.lines().all(|line| line.split(',').count() == 13));
            let result: Vec<_> = scene
                .rows
                .iter()
                .take(5)
                .map(|v| (v.changed, v.dark.unwrap()))
                .collect();
            println!("B580 format={} changes and dark={result:?}", format.0);
            assert_eq!(
                result,
                [
                    (None, true),
                    (Some(0), true),
                    (Some(5), false),
                    (Some(0), false),
                    (Some(5), false)
                ]
            );
        }
    }
}
