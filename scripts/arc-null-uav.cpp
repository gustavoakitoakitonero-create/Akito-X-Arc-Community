// SPDX-License-Identifier: GPL-3.0-or-later
// Isolate the raw null fallback. Exercise a typed descriptor against a raw
// consumer only under software validation, never on the user's physical GPU.
#include <algorithm>
#include "arc-dx12-test-common.h"
int main(int argc, char** argv) {
    REQUIRE(argc==3);
    const string target=argv[1], layout=argv[2];
    const bool warp=target=="warp", typed=layout=="typed";
    REQUIRE((warp||target=="b580") && (typed||layout=="raw") && (!typed||warp));
    ComPtr<ID3D12Debug1> layer;OK(D3D12GetDebugInterface(IID_PPV_ARGS(&layer)));
    layer->EnableDebugLayer();layer->SetEnableGPUBasedValidation(TRUE);
    ComPtr<IDXGIFactory6> factory;OK(CreateDXGIFactory2(0,IID_PPV_ARGS(&factory)));
    ComPtr<IDXGIAdapter1> adapter;
    if(warp){OK(factory->EnumWarpAdapter(IID_PPV_ARGS(&adapter)));}
    else for(UINT i=0;;i++){
        OK(factory->EnumAdapters1(i,&adapter));
        DXGI_ADAPTER_DESC1 desc{};OK(adapter->GetDesc1(&desc));
        if(desc.VendorId==0x8086 && desc.DeviceId==0xe20b)break;
        adapter.Reset();
    }
    OK(D3D12CreateDevice(adapter.Get(),D3D_FEATURE_LEVEL_12_0,IID_PPV_ARGS(&dev)));
    OK(dev.As(&info));
    auto queue=queueOf(D3D12_COMMAND_LIST_TYPE_DIRECT);
    ComPtr<ID3D12Fence> fence;OK(dev->CreateFence(0,D3D12_FENCE_FLAG_NONE,IID_PPV_ARGS(&fence)));
    D3D12_DESCRIPTOR_RANGE range{D3D12_DESCRIPTOR_RANGE_TYPE_UAV,1,0,0,0};
    D3D12_ROOT_PARAMETER p[2]{};
    p[0].ParameterType=D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE;p[0].DescriptorTable={1,&range};
    p[1].ParameterType=D3D12_ROOT_PARAMETER_TYPE_UAV;p[1].Descriptor.ShaderRegister=1;
    D3D12_ROOT_SIGNATURE_DESC rs{2,p,0,nullptr,D3D12_ROOT_SIGNATURE_FLAG_NONE};
    ComPtr<ID3DBlob> blob,errors;OK(D3D12SerializeRootSignature(&rs,D3D_ROOT_SIGNATURE_VERSION_1,&blob,&errors));
    ComPtr<ID3D12RootSignature> root;OK(dev->CreateRootSignature(0,blob->GetBufferPointer(),blob->GetBufferSize(),IID_PPV_ARGS(&root)));
    auto cs=shader("arc-null-uav.dxil");
    D3D12_COMPUTE_PIPELINE_STATE_DESC d{};d.pRootSignature=root.Get();d.CS=code(cs);
    ComPtr<ID3D12PipelineState> pso;OK(dev->CreateComputePipelineState(&d,IID_PPV_ARGS(&pso)));
    auto heap=heapOf(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,1,true);
    D3D12_UNORDERED_ACCESS_VIEW_DESC desc{};
    desc.ViewDimension=D3D12_UAV_DIMENSION_BUFFER;
    desc.Format=typed?DXGI_FORMAT_R32_UINT:DXGI_FORMAT_R32_TYPELESS;
    if(!typed){desc.Buffer.NumElements=1;desc.Buffer.Flags=D3D12_BUFFER_UAV_FLAG_RAW;}
    dev->CreateUnorderedAccessView(nullptr,nullptr,&desc,heap->GetCPUDescriptorHandleForHeapStart());
    clean();
    constexpr UINT bytes=256;
    auto out=buffer(bytes,D3D12_RESOURCE_STATE_COMMON,D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
    auto read=buffer(bytes,D3D12_RESOURCE_STATE_COPY_DEST,D3D12_RESOURCE_FLAG_NONE,D3D12_HEAP_TYPE_READBACK);
    array<UINT,64> poison{};poison.fill(0xccccccccu);
    auto seed=upload(poison.data(),bytes);
    Recording r;r.open(D3D12_COMMAND_LIST_TYPE_DIRECT);auto& l=r.list;
    transition(l,out.Get(),D3D12_RESOURCE_STATE_COMMON,D3D12_RESOURCE_STATE_COPY_DEST);
    l->CopyBufferRegion(out.Get(),0,seed.Get(),0,bytes);
    transition(l,out.Get(),D3D12_RESOURCE_STATE_COPY_DEST,D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
    ID3D12DescriptorHeap* heaps[]{heap.Get()};l->SetDescriptorHeaps(1,heaps);
    l->SetPipelineState(pso.Get());l->SetComputeRootSignature(root.Get());
    l->SetComputeRootDescriptorTable(0,heap->GetGPUDescriptorHandleForHeapStart());
    l->SetComputeRootUnorderedAccessView(1,out->GetGPUVirtualAddress());
    l->Dispatch(1,1,1);
    transition(l,out.Get(),D3D12_RESOURCE_STATE_UNORDERED_ACCESS,D3D12_RESOURCE_STATE_COPY_SOURCE);
    l->CopyBufferRegion(read.Get(),0,out.Get(),0,bytes);
    OK(l->Close());clean();
    ID3D12CommandList* lists[]{l.Get()};queue->ExecuteCommandLists(1,lists);
    OK(queue->Signal(fence.Get(),1));waitFor(fence.Get(),1);clean();
    void* ptr=nullptr;D3D12_RANGE src{0,bytes};OK(read->Map(0,&src,&ptr));
    auto v=static_cast<UINT*>(ptr);
    for(UINT i=0;i<32;i++){REQUIRE(v[i*2]==0xA5010000u+i);REQUIRE(v[i*2+1]==0);}
    D3D12_RANGE none{};read->Unmap(0,&none);clean();
    printf("adapter=%s layout=%s raw_consumer=1 GBV=1 verified_words=64 warnings_or_errors=0\n",argv[1],argv[2]);
}
