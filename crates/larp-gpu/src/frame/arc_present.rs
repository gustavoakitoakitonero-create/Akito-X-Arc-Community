// SPDX-License-Identifier: GPL-3.0-or-later
//! Opt-in host timing fixture. No title imports, graphics workload or display FPS claim.
use super::*;
use windows::Win32::{
    Graphics::{
        Direct3D::D3D_FEATURE_LEVEL_12_0,
        Direct3D12::*,
        Dxgi::{Common::*, *},
    },
    UI::WindowsAndMessaging::*,
};
use windows::core::w;

#[test]
#[ignore = "isolated B580 desktop, LARP_PRESENT_PACING=1"]
fn b580_present_schedule() -> windows::core::Result<()> {
    let (adapter, desc) = crate::arc_adapter::hardware()
        .into_iter()
        .find(|(_, d)| {
            d.VendorId == 0x8086 && String::from_utf16_lossy(&d.Description).contains("B580")
        })
        .expect("B580 required");
    let (mut pacer, mut stamps) = (Pacer::default(), Vec::with_capacity(96));
    set_clock_interval(SIXTIETH);
    // SAFETY: all COM references live through the bounded queue drain. Own HWND on this thread.
    unsafe {
        let factory: IDXGIFactory2 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0))?;
        let mut device: Option<ID3D12Device> = None;
        D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_0, &mut device)?;
        let device = device.unwrap();
        let queue: ID3D12CommandQueue =
            device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default())?;
        let hwnd = CreateWindowExW(
            WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
            w!("STATIC"),
            w!("Arc DX12 timing"),
            WS_OVERLAPPEDWINDOW,
            50,
            50,
            360,
            240,
            None,
            None,
            None,
            None,
        )?;
        let chain = factory.CreateSwapChainForHwnd(
            &queue,
            hwnd,
            &DXGI_SWAP_CHAIN_DESC1 {
                Width: 1920,
                Height: 1080,
                Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                ..Default::default()
            },
            None,
            None,
        )?;
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        for i in 0..96 {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, Some(hwnd), 0, 0, PM_REMOVE).as_bool() {
                let _ = DispatchMessageW(&msg);
            }
            if i == 48 {
                std::thread::sleep(Duration::from_millis(42));
            }
            pacer.before_present();
            stamps.push(Instant::now());
            assert_eq!(chain.Present(0, DXGI_PRESENT(0)).0, 0);
        }
        let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?;
        queue.Signal(&fence, 1)?;
        let deadline = Instant::now() + Duration::from_secs(4);
        while fence.GetCompletedValue() < 1 {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        device.GetDeviceRemovedReason()?;
        drop(chain);
        DestroyWindow(hwnd)?;
    }
    let mut ms: Vec<_> = stamps
        .windows(2)
        .map(|t| (t[1] - t[0]).as_secs_f64() * 1000.0)
        .collect();
    let (stall, recovery) = (ms[47], ms[48]);
    ms.sort_by(f64::total_cmp);
    println!(
        "device={:04x} presents={} p50={:.3} p95={:.3} late={stall:.3} next={recovery:.3} ms",
        desc.DeviceId,
        stamps.len(),
        ms[47],
        ms[90]
    );
    if std::env::var("LARP_PRESENT_PACING").as_deref() == Ok("1") {
        assert!(pacer.last.is_some() && recovery >= 16.0 && ms[47] >= 14.6);
    } else {
        assert!(pacer.last.is_none());
    }
    Ok(())
}

#[test]
#[ignore = "isolated process with LARP_EVEN_PACING=1"]
fn blocking_flip_schedule_preserves_polls() {
    let call = |kind, timeout| {
        wait(
            std::ptr::null(),
            kind,
            timeout,
            std::ptr::null(),
            0,
            std::ptr::null_mut(),
        )
    };
    set_clock_interval(SIXTIETH);
    assert_eq!(call(2, 100), S_OK);
    let anchor = || EVENT_PACERS[2].lock().unwrap().last.unwrap().0;
    let first = anchor();
    let _ = call(2, 0);
    assert_eq!(anchor(), first);
    assert_eq!(call(1, 100), S_OK);
    assert!(EVENT_PACERS[1].lock().unwrap().last.is_some());
    assert_eq!(anchor(), first);
    assert_eq!(call(2, 100), S_OK);
    assert!(anchor() >= first + SIXTIETH);
    assert!(EVENT_PACERS[0].lock().unwrap().last.is_none());
}
