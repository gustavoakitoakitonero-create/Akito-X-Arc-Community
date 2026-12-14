// SPDX-License-Identifier: GPL-3.0-or-later
// Isolated B580 control. No title code or graphics assets.
#include <algorithm>
#include "arc-dx12-test-common.h"

#ifdef ARC_AGILITY
extern "C" {
__declspec(dllexport) extern const UINT D3D12SDKVersion=620;
__declspec(dllexport) const char* D3D12SDKPath=".\\D3D12\\";
}
#endif

template<D3D12_PIPELINE_STATE_SUBOBJECT_TYPE K,class T> struct alignas(void*) Sub {
    D3D12_PIPELINE_STATE_SUBOBJECT_TYPE type=K;
    T value{};
};
struct Stream {
    Sub<D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_ROOT_SIGNATURE,ID3D12RootSignature*> root;
    Sub<D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_MS,D3D12_SHADER_BYTECODE> mesh;
    Sub<D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PRIMITIVE_TOPOLOGY,D3D12_PRIMITIVE_TOPOLOGY_TYPE> prim;
};
int main(int argc,char** argv){
    REQUIRE(argc==2);
    const bool debug=string(argv[1])=="debug";
    REQUIRE(debug || string(argv[1])=="retail");
    const bool faults=true, crumbs=true;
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
    if(debug)OK(dev.As(&info));
    D3D12_FEATURE_DATA_D3D12_OPTIONS7 opts{};
    OK(dev->CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS7,&opts,sizeof opts));
    REQUIRE(opts.MeshShaderTier!=D3D12_MESH_SHADER_TIER_NOT_SUPPORTED);
    auto q=queueOf(D3D12_COMMAND_LIST_TYPE_DIRECT);
    ComPtr<ID3D12Fence> fence;OK(dev->CreateFence(0,D3D12_FENCE_FLAG_NONE,IID_PPV_ARGS(&fence)));
    D3D12_ROOT_PARAMETER params[2]{};params[0].ParameterType=D3D12_ROOT_PARAMETER_TYPE_UAV;
    D3D12_ROOT_SIGNATURE_DESC desc{1,params,0,nullptr,D3D12_ROOT_SIGNATURE_FLAG_NONE};
#ifdef ARC_INDEXED
    D3D12_FEATURE_DATA_D3D12_OPTIONS caps{};
    D3D12_FEATURE_DATA_SHADER_MODEL model{D3D_SHADER_MODEL_6_6};
    OK(dev->CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS,&caps,sizeof caps));
    OK(dev->CheckFeatureSupport(D3D12_FEATURE_SHADER_MODEL,&model,sizeof model));
    REQUIRE(caps.ResourceBindingTier>=D3D12_RESOURCE_BINDING_TIER_3 && model.HighestShaderModel>=D3D_SHADER_MODEL_6_6);
    params[1].ParameterType=D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS;
    params[1].Constants={0,0,1};
    params[1].ShaderVisibility=D3D12_SHADER_VISIBILITY_MESH;
    desc.NumParameters=2;
    desc.Flags=D3D12_ROOT_SIGNATURE_FLAG_CBV_SRV_UAV_HEAP_DIRECTLY_INDEXED;
    D3D12_DESCRIPTOR_HEAP_DESC hd{D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,16,D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,0};
    ComPtr<ID3D12DescriptorHeap> views;
    OK(dev->CreateDescriptorHeap(&hd,IID_PPV_ARGS(&views)));
    auto cpu=views->GetCPUDescriptorHandleForHeapStart();
    array<UINT,64> words{};
    for(UINT j=0;j<64;++j)words[j]=7+3*j;
    auto table=upload(words.data(),sizeof(words));
    for(UINT j=0;j<16;++j){
        D3D12_SHADER_RESOURCE_VIEW_DESC view{};
        view.Format=DXGI_FORMAT_R32_TYPELESS;
        view.ViewDimension=D3D12_SRV_DIMENSION_BUFFER;
        view.Shader4ComponentMapping=D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING;
        view.Buffer={j==15?0u:4*j,4,0,D3D12_BUFFER_SRV_FLAG_RAW};
        dev->CreateShaderResourceView(j==15?nullptr:table.Get(),&view,cpu);
        cpu.ptr+=dev->GetDescriptorHandleIncrementSize(hd.Type);
    }
    puts("SM6.6 indexed: 7 uniform raw reads, null slot 15");
#endif
    ComPtr<ID3DBlob> bin,err;
    OK(D3D12SerializeRootSignature(&desc,D3D_ROOT_SIGNATURE_VERSION_1,&bin,&err));
    ComPtr<ID3D12RootSignature> root;
    OK(dev->CreateRootSignature(0,bin->GetBufferPointer(),bin->GetBufferSize(),IID_PPV_ARGS(&root)));
    const auto cs=shader("fill.dxil");
    D3D12_COMPUTE_PIPELINE_STATE_DESC cd{};cd.CS=code(cs);cd.pRootSignature=root.Get();
    ComPtr<ID3D12PipelineState> pso;
    OK(dev->CreateComputePipelineState(&cd,IID_PPV_ARGS(&pso)));
    D3D12_INDIRECT_ARGUMENT_DESC indirect{};indirect.Type=D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH_MESH;
    D3D12_COMMAND_SIGNATURE_DESC sigDesc{12,1,&indirect,0};
    ComPtr<ID3D12CommandSignature> sig;
    OK(dev->CreateCommandSignature(&sigDesc,nullptr,IID_PPV_ARGS(&sig)));
    auto meshCode=shader("mesh.dxil");
    Stream stream{};
    stream.root.value=root.Get();
    stream.mesh.value=code(meshCode);
    stream.prim.value=D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE;
    D3D12_PIPELINE_STATE_STREAM_DESC ps{sizeof(stream),&stream};
    ComPtr<ID3D12PipelineState> mesh;
    OK(dev->CreatePipelineState(&ps,IID_PPV_ARGS(&mesh)));
    UINT64 serial=0;
#ifdef ARC_TRANSITION
    D3D12_ROOT_SIGNATURE_DESC noParams{};
    ComPtr<ID3DBlob> flat;
    OK(D3D12SerializeRootSignature(&noParams,D3D_ROOT_SIGNATURE_VERSION_1,&flat,&err));
    ComPtr<ID3D12RootSignature> emptyRoot;
    OK(dev->CreateRootSignature(0,flat->GetBufferPointer(),flat->GetBufferSize(),IID_PPV_ARGS(&emptyRoot)));
    auto vs=shader("exit.dxil");
    D3D12_GRAPHICS_PIPELINE_STATE_DESC gd{};
    gd.pRootSignature=emptyRoot.Get();
    gd.VS=code(vs);
    gd.RasterizerState.FillMode=D3D12_FILL_MODE_SOLID;
    gd.RasterizerState.CullMode=D3D12_CULL_MODE_NONE;
    gd.RasterizerState.DepthClipEnable=TRUE;
    gd.SampleMask=UINT_MAX;
    gd.SampleDesc.Count=1;
    gd.PrimitiveTopologyType=D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE;
    ComPtr<ID3D12PipelineState> vertex;
    OK(dev->CreateGraphicsPipelineState(&gd,IID_PPV_ARGS(&vertex)));
    D3D12_QUERY_HEAP_DESC qd{D3D12_QUERY_HEAP_TYPE_TIMESTAMP,2,0};
    ComPtr<ID3D12QueryHeap> times;
    OK(dev->CreateQueryHeap(&qd,IID_PPV_ARGS(&times)));
    auto ticks=buffer(16,D3D12_RESOURCE_STATE_COPY_DEST,D3D12_RESOURCE_FLAG_NONE,D3D12_HEAP_TYPE_READBACK);
    UINT64 hz=0;
    OK(q->GetTimestampFrequency(&hz));
    REQUIRE(hz!=0);
    // Rotate the order within each matched group to spread warm-up and clock changes.
    for(int round=0;round<(debug?1:10);++round)
#endif
    // The command signature remains 12 bytes. Independent calls in story11
    // used addresses 32 bytes apart, beginning at page offset 0xd20.
    for(bool placed:{false,true}) for(UINT pitch:{12u,32u})
    for(bool rebind:{false,true}) for(bool counted:{false,true})
#ifdef ARC_TRANSITION
    for(bool direct:{false,true}) for(int order=0;order<3;++order)
#endif
    {
#ifdef ARC_TRANSITION
        if(direct && counted) continue;
        const int mode=(order+round)%3;
#endif
        constexpr UINT start=0xd20;
        array<UINT,8192/4> args{};
        args.fill(1);
        array<UINT,62> counts{};
        array<UINT,64> expected{};
        expected.fill(0xcccccccc);
        expected[0]=expected[1]=0;
        auto init=upload(expected.data(),sizeof(expected));
        for(UINT i=0;i<62;++i){
            UINT word=(start+pitch*i)/4;
            args[word]=1+i%11; args[word+1]=1+i%3; args[word+2]=1+i%2;
            counts[i]=i%5==0?0:2;
            expected[2+i]=counted&&!counts[i]?0:args[word]*args[word+1]*args[word+2];
#ifdef ARC_INDEXED
            UINT weight=1;
            for(UINT j=0;j<7;++j){
                const UINT slot=(i+5*j)%16;
                if(slot!=15)weight+=(j+1)*words[4*slot+j%4];
            }
            expected[2+i]*=weight;
#endif
        }
        expected[1]=62;
        auto input=upload(args.data(),sizeof(args)),count=upload(counts.data(),sizeof(counts));
        auto dst=buffer(sizeof(expected),D3D12_RESOURCE_STATE_COMMON,D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
        auto back=buffer(sizeof(expected),D3D12_RESOURCE_STATE_COPY_DEST,D3D12_RESOURCE_FLAG_NONE,D3D12_HEAP_TYPE_READBACK);
        Recording cmd; cmd.open(D3D12_COMMAND_LIST_TYPE_DIRECT);
        auto& l=cmd.list;
        ComPtr<ID3D12Heap> heap;
        Res arguments;
        if(placed){
            D3D12_HEAP_DESC h{};
            h.SizeInBytes=2*D3D12_DEFAULT_RESOURCE_PLACEMENT_ALIGNMENT;
            h.Properties.Type=D3D12_HEAP_TYPE_DEFAULT;
            h.Flags=D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS;
            OK(dev->CreateHeap(&h,IID_PPV_ARGS(&heap)));
            auto d=input->GetDesc();
            OK(dev->CreatePlacedResource(heap.Get(),D3D12_DEFAULT_RESOURCE_PLACEMENT_ALIGNMENT,&d,
                D3D12_RESOURCE_STATE_COMMON,nullptr,IID_PPV_ARGS(&arguments)));
            l->CopyResource(arguments.Get(),input.Get());
            transition(l,arguments.Get(),D3D12_RESOURCE_STATE_COPY_DEST,D3D12_RESOURCE_STATE_INDIRECT_ARGUMENT);
        } else {
            arguments=input;
        }
        REQUIRE((arguments->GetGPUVirtualAddress() & 4095)==0);
        l->CopyResource(dst.Get(),init.Get());
        transition(l,dst.Get(),D3D12_RESOURCE_STATE_COPY_DEST,D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
        D3D12_RESOURCE_BARRIER bar{};
        bar.Type=D3D12_RESOURCE_BARRIER_TYPE_UAV; bar.UAV.pResource=dst.Get();
#ifdef ARC_TRANSITION
        ComPtr<ID3D12GraphicsCommandList6> l6;
        OK(l.As(&l6));
        l->EndQuery(times.Get(),D3D12_QUERY_TYPE_TIMESTAMP,0);
#endif
        for(UINT i=0;i<62;++i){
            if(rebind||!i){
#ifdef ARC_INDEXED
                ID3D12DescriptorHeap* heaps[]={views.Get()};
                l->SetDescriptorHeaps(1,heaps);
#endif
                l->SetGraphicsRootSignature(root.Get());
                l->SetGraphicsRootUnorderedAccessView(0,dst->GetGPUVirtualAddress());
            }
#ifdef ARC_TRANSITION
            else if(mode==2){
                l->SetGraphicsRootSignature(root.Get());
                l->SetGraphicsRootUnorderedAccessView(0,dst->GetGPUVirtualAddress());
            }
#endif
#ifdef ARC_INDEXED
            l->SetGraphicsRoot32BitConstant(1,i,0);
#endif
            l->SetPipelineState(mesh.Get());
#ifdef ARC_TRANSITION
            if(direct){
                const auto j=(start+pitch*i)/4;
                l6->DispatchMesh(args[j],args[j+1],args[j+2]);
            } else
#endif
            l->ExecuteIndirect(sig.Get(),1,arguments.Get(),start+pitch*i,counted?count.Get():nullptr,counted?4*i:0);
#ifdef ARC_TRANSITION
#ifdef ARC_PAIRED
            if(mode==2) l->SetGraphicsRootSignature(emptyRoot.Get());
            if(mode) l->SetPipelineState(vertex.Get());
#else
            if(mode) l->SetPipelineState(vertex.Get());
            if(mode==2) l->SetGraphicsRootSignature(emptyRoot.Get());
#endif
#endif
            l->ResourceBarrier(1,&bar);
            if(rebind||!i){
                l->SetComputeRootSignature(root.Get());
                l->SetComputeRootUnorderedAccessView(0,dst->GetGPUVirtualAddress());
            }
            l->SetPipelineState(pso.Get());
            l->Dispatch(1,1,1);
            l->ResourceBarrier(1,&bar);
        }
#ifdef ARC_TRANSITION
        l->EndQuery(times.Get(),D3D12_QUERY_TYPE_TIMESTAMP,1);
        l->ResolveQueryData(times.Get(),D3D12_QUERY_TYPE_TIMESTAMP,0,2,ticks.Get(),0);
#endif
        transition(l,dst.Get(),D3D12_RESOURCE_STATE_UNORDERED_ACCESS,D3D12_RESOURCE_STATE_COPY_SOURCE);
        l->CopyResource(back.Get(),dst.Get());
        OK(l->Close());clean();
        ID3D12CommandList* lists[]={l.Get()};
        q->ExecuteCommandLists(1,lists);
        OK(q->Signal(fence.Get(),++serial)); waitFor(fence.Get(),serial);clean();
        void* data=nullptr; D3D12_RANGE range{0,sizeof(expected)};
        OK(back->Map(0,&range,&data));
        REQUIRE(!memcmp(data,expected.data(),sizeof(expected)));
        D3D12_RANGE empty{};back->Unmap(0,&empty);
#ifdef ARC_TRANSITION
        D3D12_RANGE tr{0,16};
        OK(ticks->Map(0,&tr,&data));
        const auto stamp=static_cast<const UINT64*>(data);
        REQUIRE(stamp[1]>stamp[0]);
        const double us=1.e6*double(stamp[1]-stamp[0])/double(hz);
        ticks->Unmap(0,&empty);
        printf("round=%d mode=%d direct=%d gpu_us=%.3f ",round,mode,direct,us);
#endif
        printf("B580 mesh+compute debug=%d placed=%d pitch=%u rebind=%d count=%d verified=62 fence=%llu\n",
               debug,placed,pitch,rebind,counted,serial);
    }
}
