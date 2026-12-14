// SPDX-License-Identifier: GPL-3.0-or-later
// Small flip-discard window for a bounded display timing sanity check.
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <windows.h>
#include <wrl/client.h>
#include <d3d12.h>
#include <dxgi1_6.h>
#include <cstdio>
#include <chrono>
#include <thread>
#include <stdexcept>
#pragma comment(lib,"dxgi.lib")
#pragma comment(lib,"d3d12.lib")
#pragma comment(lib,"user32.lib")
using Microsoft::WRL::ComPtr;
void ok(HRESULT h) { if(FAILED(h)) throw std::runtime_error("DX12 fixture"); }
struct Sync {
    HANDLE event=CreateEventW(nullptr,FALSE,FALSE,nullptr);
    ~Sync(){if(event) CloseHandle(event);}
};
int main() try {
    HWND w=CreateWindowExW(WS_EX_NOACTIVATE,L"STATIC",L"Akito X Arc - teste de tempo DX12",
        WS_OVERLAPPEDWINDOW,50,50,400,280,nullptr,nullptr,GetModuleHandleW(nullptr),nullptr);
    if(!w) return 2;
    ComPtr<IDXGIFactory6> f;
    ok(CreateDXGIFactory2(0,IID_PPV_ARGS(&f)));
    ComPtr<IDXGIAdapter1> a;
    for(UINT i=0;;i++) {
        ok(f->EnumAdapters1(i,a.ReleaseAndGetAddressOf()));
        DXGI_ADAPTER_DESC1 d{};
        ok(a->GetDesc1(&d));
        if(d.VendorId==0x8086 && wcsstr(d.Description,L"B580"))break;
    }
    ComPtr<ID3D12Device> device;
    ok(D3D12CreateDevice(a.Get(),D3D_FEATURE_LEVEL_12_0,IID_PPV_ARGS(&device)));
    ComPtr<ID3D12CommandQueue> queue;
    D3D12_COMMAND_QUEUE_DESC q{};
    ok(device->CreateCommandQueue(&q,IID_PPV_ARGS(&queue)));
    DXGI_SWAP_CHAIN_DESC1 sc{};
    sc.BufferCount=2;
    sc.Format=DXGI_FORMAT_R8G8B8A8_UNORM;
    sc.BufferUsage=DXGI_USAGE_RENDER_TARGET_OUTPUT;
    sc.SampleDesc.Count=1;
    sc.SwapEffect=DXGI_SWAP_EFFECT_FLIP_DISCARD;
    ComPtr<IDXGISwapChain1> base;
    ok(f->CreateSwapChainForHwnd(queue.Get(),w,&sc,nullptr,nullptr,&base));
    ComPtr<IDXGISwapChain3> swap;
    ok(base.As(&swap));
    ComPtr<ID3D12DescriptorHeap> heap;
    D3D12_DESCRIPTOR_HEAP_DESC hd{D3D12_DESCRIPTOR_HEAP_TYPE_RTV,2};
    ok(device->CreateDescriptorHeap(&hd,IID_PPV_ARGS(&heap)));
    ComPtr<ID3D12Resource> buffer[2];
    D3D12_CPU_DESCRIPTOR_HANDLE rtv[2]{};
    for(UINT i=0;i<2;i++){
        ok(swap->GetBuffer(i,IID_PPV_ARGS(&buffer[i])));
        rtv[i]=heap->GetCPUDescriptorHandleForHeapStart();
        rtv[i].ptr+=i*device->GetDescriptorHandleIncrementSize(hd.Type);
        device->CreateRenderTargetView(buffer[i].Get(),nullptr,rtv[i]);
    }
    ComPtr<ID3D12CommandAllocator> allocator;
    ok(device->CreateCommandAllocator(q.Type,IID_PPV_ARGS(&allocator)));
    ComPtr<ID3D12GraphicsCommandList> cl;
    ok(device->CreateCommandList(0,q.Type,allocator.Get(),nullptr,IID_PPV_ARGS(&cl)));
    ok(cl->Close());
    ComPtr<ID3D12Fence> fence;
    ok(device->CreateFence(0,D3D12_FENCE_FLAG_NONE,IID_PPV_ARGS(&fence)));
    Sync done;
    if(!done.event)return 3;
    ShowWindow(w,SW_SHOWNOACTIVATE);
    const auto start=std::chrono::steady_clock::now()+std::chrono::seconds(2);
    for(UINT n=0;n<210;n++){
        auto deadline=start+std::chrono::microseconds(1000000LL*n/30);
        do {
            MSG msg{};
            while(PeekMessageW(&msg,nullptr,0,0,PM_REMOVE))DispatchMessageW(&msg);
            if(!IsWindow(w))return 4;
            std::this_thread::sleep_for(std::chrono::milliseconds(2));
        }while(std::chrono::steady_clock::now()<deadline);
        const UINT j=swap->GetCurrentBackBufferIndex();
        ok(allocator->Reset());
        ok(cl->Reset(allocator.Get(),nullptr));
        D3D12_RESOURCE_BARRIER b{};
        b.Transition={buffer[j].Get(),0,D3D12_RESOURCE_STATE_PRESENT,D3D12_RESOURCE_STATE_RENDER_TARGET};
        cl->ResourceBarrier(1,&b);
        float color[]={.05f,.18f+float(n%100)/1000,.35f,1.f};
        cl->ClearRenderTargetView(rtv[j],color,0,nullptr);
        std::swap(b.Transition.StateBefore,b.Transition.StateAfter);
        cl->ResourceBarrier(1,&b);
        ok(cl->Close());
        ID3D12CommandList* lists[]={cl.Get()};
        queue->ExecuteCommandLists(1,lists);
        LARGE_INTEGER t{};
        QueryPerformanceCounter(&t);
        auto hr=swap->Present(1,0);
        ok(queue->Signal(fence.Get(),n+1));
        ok(fence->SetEventOnCompletion(n+1,done.event));
        if(WaitForSingleObject(done.event,4000)!=WAIT_OBJECT_0)return 5;
        ok(device->GetDeviceRemovedReason());
        printf("%u,%lld,%ld\n",n,t.QuadPart,hr);
        if(hr!=S_OK)return 6;
    }
    // Keep the process and swap chain alive for the service to deliver
    // buffered events. The final Present may have no resolved successor.
    for(int i=0;i<90;i++) {
        MSG msg{};
        while(PeekMessageW(&msg,nullptr,0,0,PM_REMOVE))DispatchMessageW(&msg);
        if(!IsWindow(w))break;
        std::this_thread::sleep_for(std::chrono::milliseconds(50));
    }
    DestroyWindow(w);
    return 0;
} catch(...) {return 7;}
