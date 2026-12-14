// SPDX-License-Identifier: GPL-3.0-or-later
// The observed 85..96 window is exact by D3D12 operation kind only.
// Everything outside the window is synthetic. No command is designed to hang.
#include <algorithm>
#include "arc-dx12-test-common.h"

#ifdef ARC_AGILITY
extern "C" {
__declspec(dllexport) extern const UINT D3D12SDKVersion=620;
__declspec(dllexport) const char* D3D12SDKPath=".\\D3D12\\";
}
#endif

int main(int argc,char** argv) {
    REQUIRE(argc==3||argc==4);
    const bool capture=argc==4 && string(argv[3])=="capture";
    const bool debug=argc==4 && string(argv[3])=="debug";
    REQUIRE(argc==3||capture||debug);
    const string mode=argv[1];
    const bool marks=mode=="compute", crumbs=marks||mode=="hw"||mode=="crumbs";
    const bool faults=marks||mode=="hw"||mode=="faults";
    REQUIRE(crumbs||faults||mode=="off");
    const UINT count=UINT(atoi(argv[2]));
    REQUIRE(count==197||count==198);
    if(capture)REQUIRE(mode=="hw"||mode=="compute");
    if(debug){
        ComPtr<ID3D12Debug> layer;
        OK(D3D12GetDebugInterface(IID_PPV_ARGS(&layer)));
        layer->EnableDebugLayer();
    }
    ComPtr<ID3D12DeviceRemovedExtendedDataSettings> dred;
    OK(D3D12GetDebugInterface(IID_PPV_ARGS(&dred)));
    dred->SetAutoBreadcrumbsEnablement(crumbs?D3D12_DRED_ENABLEMENT_FORCED_ON:D3D12_DRED_ENABLEMENT_FORCED_OFF);
    dred->SetPageFaultEnablement(faults?D3D12_DRED_ENABLEMENT_FORCED_ON:D3D12_DRED_ENABLEMENT_FORCED_OFF);
    ComPtr<IDXGIFactory6> factory;
    OK(CreateDXGIFactory2(0,IID_PPV_ARGS(&factory)));
    ComPtr<IDXGIAdapter1> adapter;
    for(UINT i=0;;++i) {
        OK(factory->EnumAdapters1(i,&adapter));
        DXGI_ADAPTER_DESC1 d{};OK(adapter->GetDesc1(&d));
        if(d.VendorId==0x8086&&d.DeviceId==0xe20b)break;
        adapter.Reset();
    }
    OK(D3D12CreateDevice(adapter.Get(),D3D_FEATURE_LEVEL_12_0,IID_PPV_ARGS(&dev)));
    wchar_t loaded[1024]{};
    auto core=GetModuleHandleW(L"D3D12Core.dll");
    REQUIRE(core && GetModuleFileNameW(core,loaded,1024)<1024 && loaded[0]);
#ifdef ARC_AGILITY
    REQUIRE(wcsstr(loaded,L"\\D3D12\\")!=nullptr);
#endif
    if(capture)printf("runtime=%s ",wcsstr(loaded,L"\\D3D12\\")?"agility":"system");
    if(debug)OK(dev.As(&info));
    D3D12_FEATURE_DATA_D3D12_OPTIONS12 opts{};
    OK(dev->CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS12,&opts,sizeof opts));
    REQUIRE(opts.EnhancedBarriersSupported);
    auto q=queueOf(D3D12_COMMAND_LIST_TYPE_DIRECT);
    ComPtr<ID3D12Fence> fence;OK(dev->CreateFence(0,D3D12_FENCE_FLAG_NONE,IID_PPV_ARGS(&fence)));
    D3D12_ROOT_PARAMETER param{};param.ParameterType=D3D12_ROOT_PARAMETER_TYPE_UAV;
    D3D12_ROOT_SIGNATURE_DESC desc{1,&param,0,nullptr,D3D12_ROOT_SIGNATURE_FLAG_NONE};
    ComPtr<ID3DBlob> bin,err;
    OK(D3D12SerializeRootSignature(&desc,D3D_ROOT_SIGNATURE_VERSION_1,&bin,&err));
    ComPtr<ID3D12RootSignature> root;
    OK(dev->CreateRootSignature(0,bin->GetBufferPointer(),bin->GetBufferSize(),IID_PPV_ARGS(&root)));
    const auto cs=shader("fill.dxil");
    D3D12_COMPUTE_PIPELINE_STATE_DESC cd{};cd.CS=code(cs);cd.pRootSignature=root.Get();
    ComPtr<ID3D12PipelineState> pso;
    OK(dev->CreateComputePipelineState(&cd,IID_PPV_ARGS(&pso)));
    D3D12_INDIRECT_ARGUMENT_DESC indirect{};indirect.Type=D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH;
    D3D12_COMMAND_SIGNATURE_DESC sigDesc{sizeof(D3D12_DISPATCH_ARGUMENTS),1,&indirect,0};
    ComPtr<ID3D12CommandSignature> sig;
    OK(dev->CreateCommandSignature(&sigDesc,nullptr,IID_PPV_ARGS(&sig)));
    D3D12_DISPATCH_ARGUMENTS args{1,1,1};
    auto argument=upload(&args,sizeof args);
    const UINT bytes=count*256;
    vector<UINT> blank(count*64,0xcdcdcdcdu),expected=blank;
    auto clear=upload(blank.data(),bytes);
    auto output=buffer(bytes,D3D12_RESOURCE_STATE_COMMON,D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
    auto read=buffer(bytes+32,D3D12_RESOURCE_STATE_COPY_DEST,D3D12_RESOURCE_FLAG_NONE,D3D12_HEAP_TYPE_READBACK);
    auto stamp=buffer(16,D3D12_RESOURCE_STATE_COPY_DEST,D3D12_RESOURCE_FLAG_NONE,D3D12_HEAP_TYPE_READBACK);
    ComPtr<ID3D12QueryHeap> timestamps;
    D3D12_QUERY_HEAP_DESC query{D3D12_QUERY_HEAP_TYPE_TIMESTAMP,2,0};
    OK(dev->CreateQueryHeap(&query,IID_PPV_ARGS(&timestamps)));
    UINT64 hz=0;OK(q->GetTimestampFrequency(&hz));REQUIRE(hz);
    Recording pre,body,post;
    for(auto r:{&pre,&body,&post})r->open(D3D12_COMMAND_LIST_TYPE_DIRECT);
    transition(pre.list,output.Get(),D3D12_RESOURCE_STATE_COMMON,D3D12_RESOURCE_STATE_COPY_DEST);
    pre.list->CopyBufferRegion(output.Get(),0,clear.Get(),0,bytes);
    transition(pre.list,output.Get(),D3D12_RESOURCE_STATE_COPY_DEST,D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
    pre.list->EndQuery(timestamps.Get(),D3D12_QUERY_TYPE_TIMESTAMP,0);OK(pre.list->Close());
    ComPtr<ID3D12GraphicsCommandList7> l;OK(body.list.As(&l));
    l->SetComputeRootSignature(root.Get());l->SetPipelineState(pso.Get());
    D3D12_GLOBAL_BARRIER barrier{D3D12_BARRIER_SYNC_COMPUTE_SHADING,D3D12_BARRIER_SYNC_COMPUTE_SHADING,
        D3D12_BARRIER_ACCESS_UNORDERED_ACCESS,D3D12_BARRIER_ACCESS_UNORDERED_ACCESS};
    D3D12_BARRIER_GROUP group{};group.Type=D3D12_BARRIER_TYPE_GLOBAL;group.NumBarriers=1;group.pGlobalBarriers=&barrier;
    UINT markers=0;
    auto start=Clock::now();
    for(UINT i=0;i<count;i++){
        if(i==86||i==92||i==94||i==96){l->Barrier(1,&group);continue;}
        if(i==95){l->CopyBufferRegion(read.Get(),bytes,argument.Get(),0,sizeof args);continue;}
        const bool via=i==85||i==87||i==88||i==90;
        l->SetComputeRootUnorderedAccessView(0,output->GetGPUVirtualAddress()+256*i);
        if(marks){
            const wchar_t label[]=L"arc.fill 1x1x1";
            l->SetMarker(0,label,sizeof label);++markers;
        }
        if(via)l->ExecuteIndirect(sig.Get(),1,argument.Get(),0,nullptr,0);
        else l->Dispatch(1,1,1);
        for(UINT j=0;j<64;j++)expected[64*i+j]=(j+1)^0x13570000u;
    }
    OK(l->Close());const auto recordMs=ms(start);
    post.list->EndQuery(timestamps.Get(),D3D12_QUERY_TYPE_TIMESTAMP,1);
    post.list->ResolveQueryData(timestamps.Get(),D3D12_QUERY_TYPE_TIMESTAMP,0,2,stamp.Get(),0);
    transition(post.list,output.Get(),D3D12_RESOURCE_STATE_UNORDERED_ACCESS,D3D12_RESOURCE_STATE_COPY_SOURCE);
    post.list->CopyBufferRegion(read.Get(),0,output.Get(),0,bytes);
    transition(post.list,output.Get(),D3D12_RESOURCE_STATE_COPY_SOURCE,D3D12_RESOURCE_STATE_COMMON);
    OK(post.list->Close());clean();
    ID3D12CommandList* lists[]={pre.list.Get(),body.list.Get(),post.list.Get()};
    if(capture){
        // Prove the workload is valid before removing only this process's test device.
        q->ExecuteCommandLists(3,lists);
        OK(q->Signal(fence.Get(),1));waitFor(fence.Get(),1);clean();
        void* mapped=nullptr;D3D12_RANGE empty{};
        OK(read->Map(0,nullptr,&mapped));
        REQUIRE(!memcmp(mapped,expected.data(),bytes));
        REQUIRE(!memcmp(static_cast<BYTE*>(mapped)+bytes,&args,sizeof args));
        read->Unmap(0,&empty);
        ComPtr<ID3D12DeviceRemovedExtendedData> report;
        OK(dev.As(&report));
        // The second submission stays queued. Never CPU-wait on the unsignalled gate.
        ComPtr<ID3D12Fence> gate;
        OK(dev->CreateFence(0,D3D12_FENCE_FLAG_NONE,IID_PPV_ARGS(&gate)));
        OK(q->Wait(gate.Get(),1));
        q->ExecuteCommandLists(3,lists);
        OK(q->Signal(fence.Get(),2));
        REQUIRE(fence->GetCompletedValue()==1);
        HANDLE removed=CreateEventW(nullptr,TRUE,FALSE,nullptr);
        REQUIRE(removed);
        OK(fence->SetEventOnCompletion(UINT64_MAX,removed));
        dev->RemoveDevice();
        REQUIRE(WaitForSingleObject(removed,2000)==WAIT_OBJECT_0);
        CloseHandle(removed);
        REQUIRE(fence->GetCompletedValue()==UINT64_MAX);
        const HRESULT reason=dev->GetDeviceRemovedReason();
        REQUIRE(reason==DXGI_ERROR_DEVICE_REMOVED);
        D3D12_DRED_AUTO_BREADCRUMBS_OUTPUT crumbsOut{};
        for(UINT trial=0;trial<=10;trial++){
            if(trial)Sleep(50);
            OK(report->GetAutoBreadcrumbsOutput(&crumbsOut));
            if(crumbsOut.pHeadAutoBreadcrumbNode)break;
        }
        printf("mode=%s count=%u readback=pass removed=%08X fence=removed ",mode.c_str(),count,UINT(reason));
        if(!crumbsOut.pHeadAutoBreadcrumbNode){
            ComPtr<ID3D12DeviceRemovedExtendedData1> extended;
            OK(dev.As(&extended));
            D3D12_DRED_AUTO_BREADCRUMBS_OUTPUT1 extra{};
            OK(extended->GetAutoBreadcrumbsOutput1(&extra));
            printf("history_v0=absent history_v1=%s mapping=unverified\n",extra.pHeadAutoBreadcrumbNode?"present":"absent");
            return 3;
        }
        printf("DRED history=%s\n",crumbsOut.pHeadAutoBreadcrumbNode?"present":"absent");
        for(auto n=crumbsOut.pHeadAutoBreadcrumbNode;n;n=n->pNext){
            printf("list_matches=%d queue_matches=%d length=%u done=%u\n",int(n->pCommandList==body.list.Get()),
                int(n->pCommandQueue==q.Get()),n->BreadcrumbCount,n->pLastBreadcrumbValue?*n->pLastBreadcrumbValue:UINT_MAX);
        }
        fflush(stdout);
        UINT matches=0;
        for(auto n=crumbsOut.pHeadAutoBreadcrumbNode;n;n=n->pNext){
            if(n->pCommandList!=body.list.Get())continue;
            REQUIRE(n->pCommandQueue==q.Get() && n->pCommandHistory && n->pLastBreadcrumbValue);
            UINT done=*n->pLastBreadcrumbValue;
            printf("mode=%s length=%u captured=%u completed=%u reason=%08X\n",mode.c_str(),count,n->BreadcrumbCount,done,UINT(reason));
            if(done==n->BreadcrumbCount)continue;
            REQUIRE(done==0); // Gate above prevents execution. This is not a HUNG reproduction.
            ++matches;
            UINT plain=0,seen=0;
            const UINT expectedOps[]={5,45,5,5,6,5,6,45,6,45,7,45};
            for(UINT i=0;i<n->BreadcrumbCount;i++){
                auto op=n->pCommandHistory[i];
                if(op==D3D12_AUTO_BREADCRUMB_OP_SETMARKER){++seen;continue;}
                if(plain>=85 && plain<=96)REQUIRE(UINT(op)==expectedOps[plain-85]);
                if(plain==89){
                    REQUIRE(!marks||(i && n->pCommandHistory[i-1]==D3D12_AUTO_BREADCRUMB_OP_SETMARKER));
                    printf("plain=%u raw=%u op=%u marker_count_through_dispatch=%u\n",plain,i,UINT(op),seen);
                }
                ++plain;
            }
            REQUIRE(plain==count && seen==markers);
        }
        REQUIRE(matches==1);
        return 0;
    }
    vector<double> times;
    for(UINT r=1;r<=13;r++){
        q->ExecuteCommandLists(3,lists);OK(q->Signal(fence.Get(),r));waitFor(fence.Get(),r);clean();
        void* p=nullptr;D3D12_RANGE none{};
        OK(read->Map(0,nullptr,&p));REQUIRE(!memcmp(p,expected.data(),bytes));
        REQUIRE(!memcmp(static_cast<const BYTE*>(p)+bytes,&args,sizeof args));
        read->Unmap(0,&none);
        OK(stamp->Map(0,nullptr,&p));auto ts=static_cast<const UINT64*>(p);
        REQUIRE(ts[1]>ts[0]);if(r>2)times.push_back(1000.*double(ts[1]-ts[0])/double(hz));
        stamp->Unmap(0,&none);
    }
    clean();sort(times.begin(),times.end());
    printf("%s,%u,%u,%u,13,%.4f,%.5f,%.5f,%.5f\n",mode.c_str(),count,markers,count*64,recordMs,times[0],times[5],times.back());
}
