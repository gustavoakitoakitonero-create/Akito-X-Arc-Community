// SPDX-License-Identifier: GPL-3.0-or-later
// Only for the standalone counter check. No rendering or allocations in the normal sampler.
#include "arc-dx12-test-common.h"

struct ArcCounterLoad {
    Queue queue;
    Res from, to;
    Recording batch;
    ComPtr<ID3D12Fence> fence;

    ArcCounterLoad(IDXGIFactory6* factory, LUID id) {
        ComPtr<IDXGIAdapter1> adapter;
        OK(factory->EnumAdapterByLuid(id, IID_PPV_ARGS(&adapter)));
        OK(D3D12CreateDevice(adapter.Get(), D3D_FEATURE_LEVEL_12_0, IID_PPV_ARGS(&dev)));
        queue = queueOf(D3D12_COMMAND_LIST_TYPE_DIRECT);
        OK(dev->CreateFence(0, D3D12_FENCE_FLAG_NONE, IID_PPV_ARGS(&fence)));
        from = buffer(8 << 20, D3D12_RESOURCE_STATE_COMMON);
        to = buffer(8 << 20, D3D12_RESOURCE_STATE_COMMON);
        batch.open(D3D12_COMMAND_LIST_TYPE_DIRECT);
        for (int i = 0; i < 64; ++i) batch.list->CopyResource(to.Get(), from.Get());
        OK(batch.list->Close());
    }

    void submit(UINT64 value) {
        ID3D12CommandList* lists[]{batch.list.Get()};
        queue->ExecuteCommandLists(1, lists);
        OK(queue->Signal(fence.Get(), value));
        waitFor(fence.Get(), value);
    }
};
