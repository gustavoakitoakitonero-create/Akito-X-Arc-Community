// SPDX-License-Identifier: GPL-3.0-or-later
// Same DXIL, independent CPU oracle, no pixel shader, display or title data.
#include "arc-dx12-test-common.h"
#ifdef ARC_AGILITY
extern "C" {
__declspec(dllexport) extern const UINT D3D12SDKVersion=620;
__declspec(dllexport) const char* D3D12SDKPath=".\\D3D12\\";
}
#endif

int main(int argc,char** argv){
    REQUIRE(argc==2);
    const string name=argv[1];
    REQUIRE(name=="warp"||name=="b580");
    ComPtr<IDXGIFactory6> fac;
    OK(CreateDXGIFactory2(0,IID_PPV_ARGS(&fac)));
    ComPtr<IDXGIAdapter1> adapter;
    DXGI_ADAPTER_DESC1 desc{};
    if(name=="warp"){
        OK(fac->EnumWarpAdapter(IID_PPV_ARGS(&adapter)));
        OK(adapter->GetDesc1(&desc));
        REQUIRE(desc.Flags&DXGI_ADAPTER_FLAG_SOFTWARE);
    }else{
        for(UINT i=0;;i++){
            OK(fac->EnumAdapters1(i,&adapter));
            OK(adapter->GetDesc1(&desc));
            if(desc.VendorId==0x8086&&desc.DeviceId==0xe20b)break;
            adapter.Reset();
        }
    }
    OK(D3D12CreateDevice(adapter.Get(),D3D_FEATURE_LEVEL_12_0,IID_PPV_ARGS(&dev)));
    wchar_t path[1024]{};
    const auto core=GetModuleHandleW(L"D3D12Core.dll");
    REQUIRE(core && GetModuleFileNameW(core,path,1024)<1024 && path[0]);
#ifdef ARC_AGILITY
    REQUIRE(wcsstr(path,L"\\D3D12\\"));
    const char* runtime="agility620";
#else
    REQUIRE(!wcsstr(path,L"\\D3D12\\"));
    const char* runtime="system";
#endif
    auto q=queueOf(D3D12_COMMAND_LIST_TYPE_DIRECT);
    ComPtr<ID3D12Fence> fence;
    OK(dev->CreateFence(0,D3D12_FENCE_FLAG_NONE,IID_PPV_ARGS(&fence)));
    constexpr UINT words=64*160, bytes=sizeof(UINT)*words;
    const vector<UINT> sentinel(words,0xcdcdcdcdu);
    auto blank=upload(sentinel.data(),bytes);
    UINT failures=0;
    UINT64 id=0;
    for(const string mode:{"fill","lds","swap4","swapbytes","swapbytesOd","permute","swap16","swaplds","arcperm"}){
        D3D12_ROOT_PARAMETER param{};
        param.ParameterType=D3D12_ROOT_PARAMETER_TYPE_UAV;
        param.Descriptor.RegisterSpace=mode=="arcperm"?1:0;
        D3D12_ROOT_SIGNATURE_DESC rs{1,&param,0,nullptr,D3D12_ROOT_SIGNATURE_FLAG_NONE};
        ComPtr<ID3DBlob> blob,errors;
        OK(D3D12SerializeRootSignature(&rs,D3D_ROOT_SIGNATURE_VERSION_1,&blob,&errors));
        ComPtr<ID3D12RootSignature> root;
        OK(dev->CreateRootSignature(0,blob->GetBufferPointer(),blob->GetBufferSize(),IID_PPV_ARGS(&root)));
        auto shaderData=shader((mode+".dxil").c_str());
        D3D12_COMPUTE_PIPELINE_STATE_DESC cs{};
        cs.pRootSignature=root.Get();cs.CS=code(shaderData);
        ComPtr<ID3D12PipelineState> pso;
        OK(dev->CreateComputePipelineState(&cs,IID_PPV_ARGS(&pso)));
        auto result=buffer(bytes,D3D12_RESOURCE_STATE_COMMON,D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
        auto read=buffer(bytes,D3D12_RESOURCE_STATE_COPY_DEST,D3D12_RESOURCE_FLAG_NONE,D3D12_HEAP_TYPE_READBACK);
        Recording work;
        work.open(D3D12_COMMAND_LIST_TYPE_DIRECT);
        auto& l=work.list;
        transition(l,result.Get(),D3D12_RESOURCE_STATE_COMMON,D3D12_RESOURCE_STATE_COPY_DEST);
        l->CopyBufferRegion(result.Get(),0,blank.Get(),0,bytes);
        transition(l,result.Get(),D3D12_RESOURCE_STATE_COPY_DEST,D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
        l->SetComputeRootSignature(root.Get());
        l->SetPipelineState(pso.Get());
        l->SetComputeRootUnorderedAccessView(0,result->GetGPUVirtualAddress());
        l->Dispatch(words/64,1,1);
        transition(l,result.Get(),D3D12_RESOURCE_STATE_UNORDERED_ACCESS,D3D12_RESOURCE_STATE_COPY_SOURCE);
        l->CopyBufferRegion(read.Get(),0,result.Get(),0,bytes);
        OK(l->Close());
        ID3D12CommandList* lists[]={l.Get()};
        q->ExecuteCommandLists(1,lists);
        OK(q->Signal(fence.Get(),++id));
        waitFor(fence.Get(),id);
        void* mapped=nullptr;
        OK(read->Map(0,nullptr,&mapped));
        auto values=static_cast<const UINT*>(mapped);
        const bool reverse=mode=="swap4"||mode=="swapbytes"||mode=="swapbytesOd"||mode=="swap16"||mode=="arcperm";
        UINT bad=0,unwritten=0,first=UINT_MAX,want=0,got=0;
        for(UINT i=0;i<words;i++){
            UINT truth=(i+1)^0x13570000u;
            if(reverse)truth=_byteswap_ulong(truth);
            if(values[i]==sentinel[i])++unwritten;
            if(values[i]!=truth && ++bad==1){first=i;want=truth;got=values[i];}
        }
        D3D12_RANGE empty{};
        read->Unmap(0,&empty);
        printf("%s,%s,%04X:%04X,%s,%u,%u,%u,",runtime,name.c_str(),desc.VendorId,desc.DeviceId,mode.c_str(),words,bad,unwritten);
        if(bad)printf("%u,%08X,%08X",first,want,got);else printf(",,");
        printf(",%08X\n",UINT(dev->GetDeviceRemovedReason()));
        fflush(stdout);
        if(bad)++failures;
    }
    return failures?4:0;
}
