// SPDX-License-Identifier: GPL-3.0-or-later
// Arc HUNG-02. Isolated D3D12 validation, one process per case. No swapchain.
#include "arc-dx12-test-common.h"
struct Triangle{
    Res vertices,instances,blas,tlas,work1,work2;
    void build(List& cmd,bool empty=false){
        float v[]={-1,-1,0, 1,-1,0, 0,1,0};vertices=upload(v,sizeof v);
        D3D12_RAYTRACING_GEOMETRY_DESC g{};g.Type=D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES;
        g.Flags=D3D12_RAYTRACING_GEOMETRY_FLAG_OPAQUE;
        g.Triangles.VertexFormat=DXGI_FORMAT_R32G32B32_FLOAT;g.Triangles.VertexCount=3;
        g.Triangles.VertexBuffer={vertices->GetGPUVirtualAddress(),12};
        auto make=[&](bool top,Res& result,Res& scratch){
            D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC d{};
            d.Inputs.Type=top?D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_TOP_LEVEL:D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_BOTTOM_LEVEL;
            d.Inputs.NumDescs=1;d.Inputs.DescsLayout=D3D12_ELEMENTS_LAYOUT_ARRAY;
            if(top && empty)d.Inputs.NumDescs=0;
            else if(top)d.Inputs.InstanceDescs=instances->GetGPUVirtualAddress();
            else d.Inputs.pGeometryDescs=&g;
            D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO p{};
            dev->GetRaytracingAccelerationStructurePrebuildInfo(&d.Inputs,&p);
            REQUIRE(p.ResultDataMaxSizeInBytes);
            if(!p.ScratchDataSizeInBytes)p.ScratchDataSizeInBytes=256;
            result=buffer(p.ResultDataMaxSizeInBytes,D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE,D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
            scratch=buffer(p.ScratchDataSizeInBytes,D3D12_RESOURCE_STATE_UNORDERED_ACCESS,D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
            d.DestAccelerationStructureData=result->GetGPUVirtualAddress();
            d.ScratchAccelerationStructureData=scratch->GetGPUVirtualAddress();
            cmd->BuildRaytracingAccelerationStructure(&d,0,nullptr);
            D3D12_RESOURCE_BARRIER b{};b.Type=D3D12_RESOURCE_BARRIER_TYPE_UAV;
            b.UAV.pResource=result.Get();cmd->ResourceBarrier(1,&b);
        };
        make(false,blas,work1);
        D3D12_RAYTRACING_INSTANCE_DESC inst{};inst.Transform[0][0]=inst.Transform[1][1]=inst.Transform[2][2]=1;
        inst.InstanceMask=255;inst.AccelerationStructure=blas->GetGPUVirtualAddress();
        instances=upload(&inst,sizeof inst);make(true,tlas,work2);
    }
};

// Isolate inline queries on DIRECT followed by one dependent 32-thread dispatch.
// Both paths retain the AS, scratch, arguments and PSOs until the fence completes.
void inlineProbe(Queue& q,ID3D12RootSignature* root,bool empty,bool indirect,bool mixed,UINT tier){
    Triangle triangle;
    Recording work;work.open(D3D12_COMMAND_LIST_TYPE_DIRECT);
    auto& l=work.list;
    triangle.build(l,empty);
    auto data=buffer(128,D3D12_RESOURCE_STATE_COMMON,D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
    auto back=buffer(128,D3D12_RESOURCE_STATE_COPY_DEST,D3D12_RESOURCE_FLAG_NONE,D3D12_HEAP_TYPE_READBACK);
    D3D12_DISPATCH_ARGUMENTS args{1,1,1}; auto uploadArgs=upload(&args,sizeof args);
    D3D12_INDIRECT_ARGUMENT_DESC op{};op.Type=D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH;
    D3D12_COMMAND_SIGNATURE_DESC sd{sizeof(args),1,&op,0};
    ComPtr<ID3D12CommandSignature> sig;OK(dev->CreateCommandSignature(&sd,nullptr,IID_PPV_ARGS(&sig)));
    auto pipeline=[&](const char* path){
        auto bytes=shader(path);
        D3D12_COMPUTE_PIPELINE_STATE_DESC p{};p.pRootSignature=root;p.CS=code(bytes);
        ComPtr<ID3D12PipelineState> ps;OK(dev->CreateComputePipelineState(&p,IID_PPV_ARGS(&ps)));
        return ps;
    };
    auto trace=pipeline(mixed?"mixed8.dxil":"trace8.dxil"),consume=pipeline("consume32.dxil");
    transition(l,data.Get(),D3D12_RESOURCE_STATE_COMMON,D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
    l->SetComputeRootSignature(root);
    l->SetComputeRootUnorderedAccessView(0,data->GetGPUVirtualAddress());
    l->SetComputeRootShaderResourceView(2,triangle.tlas->GetGPUVirtualAddress());
    l->SetPipelineState(trace.Get());
    if(indirect)l->ExecuteIndirect(sig.Get(),1,uploadArgs.Get(),0,nullptr,0);
    else l->Dispatch(1,1,1);
    D3D12_RESOURCE_BARRIER b{};b.Type=D3D12_RESOURCE_BARRIER_TYPE_UAV;b.UAV.pResource=data.Get();
    l->ResourceBarrier(1,&b);
    l->SetPipelineState(consume.Get());l->Dispatch(1,1,1);
    transition(l,data.Get(),D3D12_RESOURCE_STATE_UNORDERED_ACCESS,D3D12_RESOURCE_STATE_COPY_SOURCE);
    l->CopyBufferRegion(back.Get(),0,data.Get(),0,128);
    OK(l->Close());clean();
    ComPtr<ID3D12Fence> done;OK(dev->CreateFence(0,D3D12_FENCE_FLAG_NONE,IID_PPV_ARGS(&done)));
    ID3D12CommandList* raw=l.Get();q->ExecuteCommandLists(1,&raw);
    OK(q->Signal(done.Get(),1));waitFor(done.Get(),1);clean();OK(dev->GetDeviceRemovedReason());
    void* mapped=nullptr;OK(back->Map(0,nullptr,&mapped));
    for(UINT i=0;i<32;i++){
        UINT mask=mixed?((i&1u)?0xaau:0x55u):255u;
        UINT expected=((i<<16)|(empty?0u:mask))^0xb5801234u;
        REQUIRE(static_cast<const UINT*>(mapped)[i]==expected);
    }
    back->Unmap(0,nullptr);
    printf("Arc DXR tier=%u indirect=%u empty=%u verified=32\n",tier,UINT(indirect),UINT(empty));
}

int main(int argc,char** argv){
    REQUIRE(argc==2 || (argc==3 && string(argv[2])=="debug"));
    const string mode=argv[1];
    bool debug=argc==3,dred=mode=="dred",compute=mode=="async",ray=mode=="ray",
        lazy=mode=="lazy",indirect=mode=="indirect",split=mode=="split",serial=mode=="cpuwait",
        heaps=mode=="heaps",retire=mode=="retire";
    bool mask=mode=="mask0"||mode=="mask1",depth=mode=="d16"||mode=="d32",perm=mode=="perm";
    bool swapCase=mode=="swap4"||mode=="swapbytes"||mode=="swapbytesOd"||mode=="swap16"||mode=="arcperm",lds=mode=="lds"||mode=="swaplds";
    const bool arcLds=mode=="arclds0"||mode=="arclds1";
    lds=lds||arcLds;
    bool mixed=mode=="mixed8"||mode=="mixed8empty";
    bool probe=mixed||mode=="trace8"||mode=="trace8empty"||mode=="trace8direct";
    REQUIRE(probe||lds||swapCase||mask||depth||perm||mode=="base"||dred||compute||ray||lazy||indirect||split||serial||heaps||retire);
    if(debug){
        ComPtr<ID3D12Debug> d;OK(D3D12GetDebugInterface(IID_PPV_ARGS(&d)));d->EnableDebugLayer();
    }
    if(dred){
        ComPtr<ID3D12DeviceRemovedExtendedDataSettings> d;
        OK(D3D12GetDebugInterface(IID_PPV_ARGS(&d)));
        d->SetAutoBreadcrumbsEnablement(D3D12_DRED_ENABLEMENT_FORCED_ON);
        d->SetPageFaultEnablement(D3D12_DRED_ENABLEMENT_FORCED_ON);
    }
    ComPtr<IDXGIFactory6> fac;OK(CreateDXGIFactory2(0,IID_PPV_ARGS(&fac)));
    ComPtr<IDXGIAdapter1> adapter;
    for(UINT i=0;;i++){
        OK(fac->EnumAdapters1(i,&adapter));DXGI_ADAPTER_DESC1 d{};OK(adapter->GetDesc1(&d));
        if(d.VendorId==0x8086&&d.DeviceId==0xe20b)break;
        adapter.Reset();
    }
    OK(D3D12CreateDevice(adapter.Get(),D3D_FEATURE_LEVEL_12_0,IID_PPV_ARGS(&dev)));
    if(debug)OK(dev.As(&info));
    D3D12_FEATURE_DATA_D3D12_OPTIONS5 opts{};OK(dev->CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS5,&opts,sizeof opts));
    if(ray||probe)REQUIRE(opts.RaytracingTier>=D3D12_RAYTRACING_TIER_1_1);
    auto direct=queueOf(D3D12_COMMAND_LIST_TYPE_DIRECT);
    auto type=compute?D3D12_COMMAND_LIST_TYPE_COMPUTE:D3D12_COMMAND_LIST_TYPE_DIRECT;
    Queue producer=compute?queueOf(type):direct;
    ComPtr<ID3D12Fence> ready,done;
    OK(dev->CreateFence(0,D3D12_FENCE_FLAG_NONE,IID_PPV_ARGS(&ready)));
    OK(dev->CreateFence(0,D3D12_FENCE_FLAG_NONE,IID_PPV_ARGS(&done)));
    D3D12_DESCRIPTOR_RANGE range{D3D12_DESCRIPTOR_RANGE_TYPE_SRV,1,0,0,0};
    D3D12_ROOT_PARAMETER params[3]{};
    params[0].ParameterType=D3D12_ROOT_PARAMETER_TYPE_UAV;
    if(mode=="arcperm"||arcLds)params[0].Descriptor.RegisterSpace=1;
    params[1].ParameterType=D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE;
    params[1].DescriptorTable={1,&range};params[1].ShaderVisibility=D3D12_SHADER_VISIBILITY_PIXEL;
    params[2].ParameterType=D3D12_ROOT_PARAMETER_TYPE_SRV;params[2].Descriptor.ShaderRegister=1;
    params[2].ShaderVisibility=probe?D3D12_SHADER_VISIBILITY_ALL:D3D12_SHADER_VISIBILITY_PIXEL;
    D3D12_ROOT_SIGNATURE_DESC rs{3,params,0,nullptr,D3D12_ROOT_SIGNATURE_FLAG_NONE};
    ComPtr<ID3DBlob> blob,errors;
    OK(D3D12SerializeRootSignature(&rs,D3D_ROOT_SIGNATURE_VERSION_1,&blob,&errors));
    ComPtr<ID3D12RootSignature> root;
    OK(dev->CreateRootSignature(0,blob->GetBufferPointer(),blob->GetBufferSize(),IID_PPV_ARGS(&root)));
    if(probe){
        inlineProbe(direct,root.Get(),mode=="trace8empty"||mode=="mixed8empty",mode!="trace8direct",mixed,UINT(opts.RaytracingTier));
        return 0;
    }
    auto vs=shader("tri.dxil"),ps=shader(mask?"masked.dxil":ray?"ray.dxil":"shade.dxil"),cs=shader((swapCase||lds)?(mode+".dxil").c_str():perm?"permute.dxil":"fill.dxil");
    D3D12_COMPUTE_PIPELINE_STATE_DESC cd{};cd.pRootSignature=root.Get();cd.CS=code(cs);
    ComPtr<ID3D12PipelineState> fill;OK(dev->CreateComputePipelineState(&cd,IID_PPV_ARGS(&fill)));
    auto data=buffer(W*H*4,D3D12_RESOURCE_STATE_UNORDERED_ACCESS,D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
    auto back=buffer(W*H*4,D3D12_RESOURCE_STATE_COPY_DEST,D3D12_RESOURCE_FLAG_NONE,D3D12_HEAP_TYPE_READBACK);
    D3D12_RESOURCE_DESC td{};td.Dimension=D3D12_RESOURCE_DIMENSION_TEXTURE2D;
    td.Width=W;td.Height=H;td.DepthOrArraySize=1;td.MipLevels=1;td.Format=mask?DXGI_FORMAT_R32_FLOAT:DXGI_FORMAT_R32_UINT;
    td.SampleDesc.Count=1;td.Flags=D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET;
    D3D12_HEAP_PROPERTIES hp{};hp.Type=D3D12_HEAP_TYPE_DEFAULT;
    D3D12_CLEAR_VALUE clear{};clear.Format=td.Format;
    Res image;OK(dev->CreateCommittedResource(&hp,D3D12_HEAP_FLAG_NONE,&td,D3D12_RESOURCE_STATE_RENDER_TARGET,&clear,IID_PPV_ARGS(&image)));
    auto rtv=heapOf(D3D12_DESCRIPTOR_HEAP_TYPE_RTV,1,false);auto handle=rtv->GetCPUDescriptorHandleForHeapStart();
    dev->CreateRenderTargetView(image.Get(),nullptr,handle);
    vector<ComPtr<ID3D12DescriptorHeap>> views;
    for(UINT i=0;i<(heaps?L:1);i++){
        auto h=heapOf(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,1,true);
        D3D12_SHADER_RESOURCE_VIEW_DESC s{};s.Shader4ComponentMapping=D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING;
        s.Format=DXGI_FORMAT_R32_TYPELESS;s.ViewDimension=D3D12_SRV_DIMENSION_BUFFER;
        s.Buffer.NumElements=W*H;s.Buffer.Flags=D3D12_BUFFER_SRV_FLAG_RAW;
        dev->CreateShaderResourceView(data.Get(),&s,h->GetCPUDescriptorHandleForHeapStart());
        views.push_back(h);
    }
    D3D12_GRAPHICS_PIPELINE_STATE_DESC gd{};gd.pRootSignature=root.Get();gd.VS=code(vs);gd.PS=code(ps);
    gd.RasterizerState.FillMode=D3D12_FILL_MODE_SOLID;gd.RasterizerState.CullMode=D3D12_CULL_MODE_NONE;
    gd.RasterizerState.DepthClipEnable=TRUE;
    gd.BlendState.RenderTarget[0].RenderTargetWriteMask=D3D12_COLOR_WRITE_ENABLE_ALL;
    gd.PrimitiveTopologyType=D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE;
    gd.NumRenderTargets=1;gd.RTVFormats[0]=td.Format;gd.SampleDesc.Count=1;
    if(mode=="mask0")gd.BlendState.RenderTarget[0].RenderTargetWriteMask=0;
    Res z;
    ComPtr<ID3D12DescriptorHeap> dsv;
    array<D3D12_CPU_DESCRIPTOR_HANDLE,L> slices{};
    if(depth){
        auto dz=td; dz.DepthOrArraySize=L; dz.Flags=D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL;
        dz.Format=mode=="d16"?DXGI_FORMAT_R16_TYPELESS:DXGI_FORMAT_R32_TYPELESS;
        gd.DSVFormat=mode=="d16"?DXGI_FORMAT_D16_UNORM:DXGI_FORMAT_D32_FLOAT;
        gd.DepthStencilState.DepthEnable=TRUE;
        gd.DepthStencilState.DepthFunc=D3D12_COMPARISON_FUNC_LESS;
        gd.DepthStencilState.DepthWriteMask=D3D12_DEPTH_WRITE_MASK_ZERO;
        // A fixed optimized clear with alternating viewport depth per slice.
        D3D12_CLEAR_VALUE zclear{};zclear.Format=gd.DSVFormat;zclear.DepthStencil.Depth=1.f;
        OK(dev->CreateCommittedResource(&hp,D3D12_HEAP_FLAG_NONE,&dz,D3D12_RESOURCE_STATE_DEPTH_WRITE,&zclear,IID_PPV_ARGS(&z)));
        dsv=heapOf(D3D12_DESCRIPTOR_HEAP_TYPE_DSV,L,false);
        for(UINT i=0;i<L;i++){
            auto h=dsv->GetCPUDescriptorHandleForHeapStart();
            h.ptr+=SIZE_T(i)*dev->GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_DSV);
            D3D12_DEPTH_STENCIL_VIEW_DESC vd{};
            vd.Format=gd.DSVFormat;vd.ViewDimension=D3D12_DSV_DIMENSION_TEXTURE2DARRAY;
            vd.Texture2DArray.FirstArraySlice=i;vd.Texture2DArray.ArraySize=1;
            dev->CreateDepthStencilView(z.Get(),&vd,h);slices[i]=h;
        }
    }
    array<ComPtr<ID3D12PipelineState>,P> pipelines;
    double makeMs=0;
    auto get=[&](UINT i){
        if(!pipelines[i]){
            auto start=Clock::now();
            gd.SampleMask=1u|(i<<1); // Different descriptors, same active sample for 1x.
            OK(dev->CreateGraphicsPipelineState(&gd,IID_PPV_ARGS(&pipelines[i])));
            makeMs+=ms(start);
        }
        return pipelines[i].Get();
    };
    if(!lazy)for(UINT i=0;i<P;i++)get(i);
    D3D12_INDIRECT_ARGUMENT_DESC a{};a.Type=D3D12_INDIRECT_ARGUMENT_TYPE_DRAW;
    D3D12_COMMAND_SIGNATURE_DESC sd{sizeof(D3D12_DRAW_ARGUMENTS),1,&a,0};
    ComPtr<ID3D12CommandSignature> sig;OK(dev->CreateCommandSignature(&sd,nullptr,IID_PPV_ARGS(&sig)));
    D3D12_DRAW_ARGUMENTS args{3,1,0,0}; auto arguments=upload(&args,sizeof args);
    Recording pre;pre.open(type);auto& c=pre.list;
    transition(c,data.Get(),D3D12_RESOURCE_STATE_COMMON,D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
    c->SetComputeRootSignature(root.Get());c->SetComputeRootUnorderedAccessView(0,data->GetGPUVirtualAddress());
    c->SetPipelineState(fill.Get());c->Dispatch(W*H/64,1,1);
    transition(c,data.Get(),D3D12_RESOURCE_STATE_UNORDERED_ACCESS,D3D12_RESOURCE_STATE_COMMON);
    OK(c->Close());clean();ID3D12CommandList* first=c.Get();
    producer->ExecuteCommandLists(1,&first);OK(producer->Signal(ready.Get(),1));
    if(serial||retire)waitFor(ready.Get(),1);
    if(retire){c.Reset();pre.alloc.Reset();fill.Reset();}
    if(!serial&&!retire)OK(direct->Wait(ready.Get(),1));
    Triangle triangle;
    array<Recording,L> recordings;
    array<ID3D12CommandList*,L> lists;
    ComPtr<ID3D12QueryHeap> timestamps;
    D3D12_QUERY_HEAP_DESC qd{D3D12_QUERY_HEAP_TYPE_TIMESTAMP,2,0};
    OK(dev->CreateQueryHeap(&qd,IID_PPV_ARGS(&timestamps)));
    auto timing=buffer(16,D3D12_RESOURCE_STATE_COPY_DEST,D3D12_RESOURCE_FLAG_NONE,D3D12_HEAP_TYPE_READBACK);
    UINT64 frequency=0;OK(direct->GetTimestampFrequency(&frequency));REQUIRE(frequency);
    double rtRecord=0,worstList=0; UINT worst=0;
    auto recordStart=Clock::now();
    for(UINT k=0;k<L;k++){
        auto listStart=Clock::now();
        auto& rec=recordings[k];rec.open(D3D12_COMMAND_LIST_TYPE_DIRECT);
        auto& l=rec.list;lists[k]=l.Get();
        if(!k){
            l->EndQuery(timestamps.Get(),D3D12_QUERY_TYPE_TIMESTAMP,0);
            transition(l,data.Get(),D3D12_RESOURCE_STATE_COMMON,D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE);
            float zero[4]{};l->ClearRenderTargetView(handle,zero,0,nullptr);
            if(ray){auto t=Clock::now();triangle.build(l);rtRecord=ms(t);}
        }
        l->SetGraphicsRootSignature(root.Get());
        auto h=views[heaps?k:0].Get();
        l->SetDescriptorHeaps(1,&h);l->SetGraphicsRootDescriptorTable(1,h->GetGPUDescriptorHandleForHeapStart());
        if(ray)l->SetGraphicsRootShaderResourceView(2,triangle.tlas->GetGPUVirtualAddress());
        l->IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
        D3D12_VIEWPORT vp{0,0,float(W),float(H),0,1};
        if(depth&&k%2)vp.MinDepth=1.f;
        l->RSSetViewports(1,&vp);
        if(depth)l->ClearDepthStencilView(slices[k],D3D12_CLEAR_FLAG_DEPTH,1.f,0,0,nullptr);
        l->OMSetRenderTargets(1,&handle,FALSE,depth?&slices[k]:nullptr);
        for(UINT i=k*N/L;i<(k+1)*N/L;i++){
            l->SetPipelineState(get(i%P));
            LONG x=i%W,y=i/W;D3D12_RECT rect{x,y,x+1,y+1};l->RSSetScissorRects(1,&rect);
            if(indirect)l->ExecuteIndirect(sig.Get(),1,arguments.Get(),0,nullptr,0);
            else l->DrawInstanced(3,1,0,0);
        }
        if(k==L-1){
            l->EndQuery(timestamps.Get(),D3D12_QUERY_TYPE_TIMESTAMP,1);
            l->ResolveQueryData(timestamps.Get(),D3D12_QUERY_TYPE_TIMESTAMP,0,2,timing.Get(),0);
            transition(l,image.Get(),D3D12_RESOURCE_STATE_RENDER_TARGET,D3D12_RESOURCE_STATE_COPY_SOURCE);
            D3D12_TEXTURE_COPY_LOCATION to{},from{};
            to.pResource=back.Get();to.Type=D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT;
            to.PlacedFootprint.Footprint={td.Format,W,H,1,W*4};
            from.pResource=image.Get();from.Type=D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX;
            l->CopyTextureRegion(&to,0,0,0,&from,nullptr);
        }
        OK(l->Close());
        double elapsed=ms(listStart);if(elapsed>worstList){worst=k;worstList=elapsed;}
    }
    double recordMs=ms(recordStart);clean();
    auto start=Clock::now();
    if(split){for(auto l:lists)direct->ExecuteCommandLists(1,&l);}
    else direct->ExecuteCommandLists(L,lists.data());
    OK(direct->Signal(done.Get(),1));waitFor(done.Get(),1);
    double submitMs=ms(start);clean();
    void* p=nullptr;OK(back->Map(0,nullptr,&p));
    for(UINT i=0;i<W*H;i++){
        UINT truth=i<N?((i+1)^0x13570000u):0;
        if(swapCase)truth=_byteswap_ulong(truth);
        // Reverse the exact floor(k*N/L) partition used by the command lists.
        if(depth&&i<N&&(((i+1)*L-1)/N)%2)truth=0;
        if(mask){
            float expected=mode=="mask1"&&(truth&1u)?float(truth&65535u):0.f;
            REQUIRE(static_cast<float*>(p)[i]==expected);
        }else if(static_cast<UINT*>(p)[i]!=truth){
            fprintf(stderr,"pixel %u expected %08X actual %08X\n",i,truth,static_cast<UINT*>(p)[i]);
            stop("pixel mismatch",__LINE__);
        }
    }
    D3D12_RANGE none{};back->Unmap(0,&none);clean();
    OK(timing->Map(0,nullptr,&p));auto times=static_cast<const UINT64*>(p);
    REQUIRE(times[1]>times[0]);double gpu=1000.*double(times[1]-times[0])/double(frequency);
    timing->Unmap(0,&none);clean();
    printf("%s,%u,%u,%u,%u,%d,%.3f,%.3f,%.3f,%.3f,%u,%.3f,%.3f\n",mode.c_str(),N,P,L,W*H,int(opts.RaytracingTier),makeMs,recordMs,submitMs,rtRecord,worst,worstList,gpu);
}
