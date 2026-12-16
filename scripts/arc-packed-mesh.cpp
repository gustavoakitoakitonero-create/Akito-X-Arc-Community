// SPDX-License-Identifier: GPL-3.0-or-later
// Standalone DX12 B580. No title, translated shaders, saves or cache.
#define NOMINMAX
#include "arc-dx12-test-common.h"
#include <bit>
#include <cmath>
#ifdef ARC_AGILITY
extern "C" {
__declspec(dllexport) extern const UINT D3D12SDKVersion=620;
__declspec(dllexport) const char* D3D12SDKPath=".\\D3D12\\";
}
#endif
template<D3D12_PIPELINE_STATE_SUBOBJECT_TYPE K,class T> struct alignas(void*) Field {
    D3D12_PIPELINE_STATE_SUBOBJECT_TYPE kind=K;
    T value{};
};
struct Pipeline {
    Field<D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_ROOT_SIGNATURE,ID3D12RootSignature*> root;
    Field<D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_MS,D3D12_SHADER_BYTECODE> mesh;
    Field<D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PS,D3D12_SHADER_BYTECODE> pixel;
    Field<D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PRIMITIVE_TOPOLOGY,D3D12_PRIMITIVE_TOPOLOGY_TYPE> topology;
    Field<D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RASTERIZER,D3D12_RASTERIZER_DESC> raster;
};
// Shared byte offsets with the shader: header, vertices, primitives,
// wave representative per vertex, then coverage (32 groups maximum).
constexpr UINT coverage=204800;
#ifdef COUNT_AUDIT
constexpr UINT auditBase=coverage+W*H*4,bytes=auditBase+32*128*16;
static_assert(auditBase==245760);
void verifyCounts(const UINT* data,UINT pack,UINT scenario,ofstream& csv){
    const UINT wave=data[127];
    REQUIRE(wave==16 || wave==32);
    constexpr UINT lanes=128;
    UINT groups=(31+pack-1)/pack;
    for(UINT g=0;g<groups;++g){
        const UINT* rows=data+auditBase/4+g*lanes*4;
        const UINT* header=data+4*g;
        array<UINT,lanes> members{},differentV{},differentP{};
        // No assumption about flat indices of the leaders or lane order.
        for(UINT n=0;n<lanes;++n){
            auto* r=rows+n*4;
            UINT leader=r[0];
            REQUIRE(leader<lanes && rows[4*leader]==leader);
            members[leader]++;
            differentV[leader]+=r[1]!=rows[4*leader+1];
            differentP[leader]+=r[2]!=rows[4*leader+2];
        }
        UINT waveMismatch=0,groupMismatch=0;
        for(UINT n=0;n<lanes;++n){
            auto* r=rows+n*4;
            UINT leader=r[0];
            REQUIRE(members[leader]==wave);
            bool other=leader!=rows[0];
            UINT v=header[2]-UINT((scenario==1 && other) || (scenario==3 && leader==n));
            UINT p=header[3]-UINT(scenario==2 && other);
            REQUIRE(r[1]==v && r[2]==p);
            UINT expect=UINT(differentV[leader]>0)+2*UINT(differentP[leader]>0)
                       +4*UINT(v!=rows[1])+8*UINT(p!=rows[2]);
            REQUIRE(r[3]==expect);
            waveMismatch+=(expect&3)!=0;
            groupMismatch+=(expect&12)!=0;
            csv<<pack<<','<<scenario<<','<<g<<','<<n<<','<<wave<<','<<leader<<','
               <<v<<','<<p<<','<<rows[1]<<','<<rows[2]<<','<<expect<<'\n';
        }
        printf("audit pack=%u case=%u group=%u wave=%u waveMismatchLanes=%u groupMismatchLanes=%u\n",
            pack,scenario,g,wave,waveMismatch,groupMismatch);
        REQUIRE(waveMismatch==(scenario==3?lanes:0u));
        if(!scenario)REQUIRE(!groupMismatch);
        else if(scenario==3)REQUIRE(groupMismatch>0 && groupMismatch<lanes);
        else REQUIRE(groupMismatch==lanes-wave);
        csv.flush();REQUIRE(csv.good());
    }
}
#else
constexpr UINT bytes=coverage+W*H*4;
#endif
struct Instance {UINT x,y,shape;};
#ifdef WIDE
constexpr UINT objects=31;
constexpr auto scene=[]{
    array<Instance,objects> items{};
    UINT x=4,y=1;
    for(UINT i=0;i<objects;i++){
        items[i]={x,y,i%2};
        x+=30;
        if(x>=124){x=4;y+=10;}
    }
    return items;
}();
#else
constexpr UINT objects=5;
constexpr Instance scene[]={{8,16,0},{30,40,1},{52,16,0},{74,40,1},{96,16,0}};
#endif
constexpr UINT indices[][3]={{0,1,2},{2,1,3}};
constexpr UINT corners[][2]={{0,0},{12,0},{0,8},{12,8}};
// Construct each meshlet in sequence. Do not invert a lane number like the GPU.
void verify(const UINT* data,UINT pack,UINT fault,UINT clip,ofstream& csv,[[maybe_unused]] UINT scenario) {
    UINT wrong=0, checked=0, nvert=0,crossings=0;
    const UINT wave=data[127];
    REQUIRE(wave==16 || wave==32);
    for(UINT start=0,g=0;start<objects;start+=pack,++g){
        const auto* hdr=data+4*g;
        UINT last=min(start+pack,objects),base=0,prim=0;
        REQUIRE(hdr[0]==start && hdr[1]==last);
        for(UINT i=start;i<last;i++){
            const auto obj=scene[i];
            UINT count=obj.shape?4:3;
            const auto* leaders=data+188928/4+112*g;
            const UINT first=leaders[base];
            bool split=false;
            for(UINT k=0;k<count;k++){
                REQUIRE(leaders[base+k]<128);
                split|=leaders[base+k]!=first;
                const auto* v=data+512/4+8*(112*g+base+k);
                REQUIRE(v[0]==i && v[1]==obj.shape && v[2]==k && v[3]==base+k);
                const bool left=corners[k][0]==0;
#ifdef EYE_AUDIT
                const float w=clip>=7 ? -0.5f : !left ? 1.f : clip<5 ? -0.5f : 0.f;
                const float z=clip%2 ? w-0.5f : 0.5f;
                // Compare homogeneous coordinates before division, including W=0.
                const float sx=(obj.x+12)*w-(left?(clip<5?9.f:6.f):0.f);
                const float sy=obj.y*w+(k>=2?4.f:0.f);
                REQUIRE(fabs((bit_cast<float>(v[4])+w)*64-sx)<0.001f);
                REQUIRE(fabs((w-bit_cast<float>(v[5]))*40-sy)<0.001f);
#else
                const float w=!clip?1.f:left?0.5f:1.5f;
                const float z=!clip?0.5f:!left?0.75f:clip==1?-0.25f:0.75f;
                REQUIRE(fabs((bit_cast<float>(v[4])/w+1)*64-(obj.x+corners[k][0]))<0.001f);
                REQUIRE(fabs((1-bit_cast<float>(v[5])/w)*40-(obj.y+corners[k][1]))<0.001f);
#endif
                REQUIRE(bit_cast<float>(v[6])==z && bit_cast<float>(v[7])==w);
                ++nvert;
            }
            crossings+=split;
            for(UINT j=0;j<count-2;j++,prim++){
                const auto* r=data+115200/4+12*(48*g+prim);
                REQUIRE(r[0]==i && r[1]==obj.shape && r[2]==base && r[3]==j);
                REQUIRE(r[7]==hdr[2] && r[11]==hdr[3]);
                for(UINT k=0;k<3;k++){
                    UINT idx=r[8+k];
                    REQUIRE(r[4+k]==indices[j][k] && idx<hdr[2] && idx<112);
                    const auto* v=data+512/4+8*(112*g+idx);
                    bool bad=idx!=base+indices[j][k] || v[0]!=i || v[1]!=obj.shape;
#if defined(EYE_AUDIT) || defined(COUNT_AUDIT)
                    csv<<scenario<<',';
#endif
                    csv<<pack<<','<<fault<<','<<g<<','<<i<<','<<obj.shape<<','<<base<<','<<prim
                       <<','<<j<<','<<k<<','<<r[4+k]<<','<<idx<<','<<v[0]<<','<<v[1];
                    for(UINT w=4;w<8;w++)csv<<','<<bit_cast<float>(v[w]);
                    csv<<','<<hdr[2]<<','<<hdr[3]<<','<<bad<<','<<clip<<','<<wave<<','<<leaders[idx]<<'\n';
#ifdef EYE_AUDIT
                    REQUIRE(bad==(fault!=0 && i==fault && j==0 && k==1));
                    if(bad) REQUIRE(idx==1 && v[0]==0);
#else
                    REQUIRE(bad==(fault!=0 && i==fault && j==0 && k==0));
#endif
                    wrong+=bad;
                }
                checked++;
            }
            base+=count;
        }
        REQUIRE(hdr[2]==base && hdr[3]==prim);
    }
    // Each diagonal misses pixel centres. CPU coverage uses integer half spaces.
    UINT diff=0,lit=0;
    for(UINT y=0;y<H;y++)for(UINT x=0;x<W;x++){
        UINT expected=0;
        for(UINT i=0;i<objects;i++){
            const auto obj=scene[i];
            if(x<obj.x || y<obj.y || x>=obj.x+12 || y>=obj.y+8)continue;
#ifdef EYE_AUDIT
            // Analytic intersection at the near plane. The surviving trapezoid
            // spans x=6..12 with heights 8..4. The first triangle has heights
            // 8/3..0 or 4..0. Integer half spaces avoid division by any W.
            if(clip>=7 || x<obj.x+6)continue;
            const UINT u=2*(x-obj.x-6)+1, v=2*(y-obj.y)+1;
            bool inside=obj.shape ? 3*v+2*u<48 :
                        clip<5 ? 9*v+4*u<48 : 3*v+2*u<24;
            if(inside) expected|=1u<<i;
#else
            // Signed projected near distance changes from -1/2 to +1/2.
            if(clip && x<obj.x+6)continue;
            if(obj.shape || 8*(2*(x-obj.x)+1)+12*(2*(y-obj.y)+1)<192)expected|=1u<<i;
#endif
        }
        UINT actual=data[coverage/4+y*W+x];
        diff+=actual!=expected;
        lit+=actual!=0;
    }
    printf("wave=%u splitInstances=%u ",wave,crossings);
    printf("pack=%u injected=%u near=%u vertices=%u triangles=%u wrongCorners=%u lit=%u differingPixels=%u\n",
           pack,fault,clip,nvert,checked,wrong,lit,diff);
    csv.flush();REQUIRE(csv.good());
#ifdef WIDE
    REQUIRE(nvert==108 && checked==46 && wrong==UINT(fault!=0));
#ifdef EYE_AUDIT
    const UINT visible=clip>=7 ? 0u : clip<5 ? 668u : 732u;
    REQUIRE(fault ? diff>0 : (diff==0 && lit==visible));
#else
    REQUIRE(fault?diff>0:(diff==0 && lit==(clip?912u:2208u)));
#endif
    if(pack==32)REQUIRE(crossings>0);
#else
    REQUIRE(nvert==17 && checked==7 && wrong==UINT(fault!=0));
    REQUIRE(fault?diff>0:(diff==0 && lit==(clip?132u:336u)));
#endif
}
int main(int argc,char** argv){
    REQUIRE(argc==2);
    const bool debug=string(argv[1])=="debug";
    REQUIRE(debug || string(argv[1])=="retail");
    if(debug){ComPtr<ID3D12Debug> layer;OK(D3D12GetDebugInterface(IID_PPV_ARGS(&layer)));layer->EnableDebugLayer();}
    ComPtr<IDXGIFactory6> factory;
    OK(CreateDXGIFactory2(0,IID_PPV_ARGS(&factory)));
    ComPtr<IDXGIAdapter1> adapter;
    for(UINT i=0;;++i){
        OK(factory->EnumAdapters1(i,&adapter));
        DXGI_ADAPTER_DESC1 d{};OK(adapter->GetDesc1(&d));
        if(d.VendorId==0x8086 && d.DeviceId==0xe20b)break;
        adapter.Reset();
    }
    OK(D3D12CreateDevice(adapter.Get(),D3D_FEATURE_LEVEL_12_0,IID_PPV_ARGS(&dev)));
    if(debug)OK(dev.As(&info));
    D3D12_FEATURE_DATA_D3D12_OPTIONS7 opts{};
    OK(dev->CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS7,&opts,sizeof opts));
    REQUIRE(opts.MeshShaderTier!=D3D12_MESH_SHADER_TIER_NOT_SUPPORTED);
    wchar_t path[1024]{};
    auto core=GetModuleHandleW(L"D3D12Core.dll");
    REQUIRE(core && GetModuleFileNameW(core,path,1024)<1024 && path[0]);
#ifdef ARC_AGILITY
    REQUIRE(wcsstr(path,L"\\D3D12\\")!=nullptr);
#endif
    printf("B580 8086:e20b %s %ls\n",argv[1],path);
    D3D12_ROOT_PARAMETER param[2]{};
    param[0].ParameterType=D3D12_ROOT_PARAMETER_TYPE_UAV;
    param[1].ParameterType=D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS;
#ifdef COUNT_AUDIT
    param[1].Constants={0,0,4};
#else
    param[1].Constants={0,0,3};
#endif
    D3D12_ROOT_SIGNATURE_DESC rd{2,param,0,nullptr,D3D12_ROOT_SIGNATURE_FLAG_NONE};
    ComPtr<ID3DBlob> bin,err;
    OK(D3D12SerializeRootSignature(&rd,D3D_ROOT_SIGNATURE_VERSION_1,&bin,&err));
    ComPtr<ID3D12RootSignature> root;
    OK(dev->CreateRootSignature(0,bin->GetBufferPointer(),bin->GetBufferSize(),IID_PPV_ARGS(&root)));
    auto m=shader("packed-ms.dxil"),p=shader("packed-ps.dxil");
    Pipeline stream{};
    stream.root.value=root.Get();stream.mesh.value=code(m);stream.pixel.value=code(p);
    stream.topology.value=D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE;
    stream.raster.value.FillMode=D3D12_FILL_MODE_SOLID;
    stream.raster.value.CullMode=D3D12_CULL_MODE_NONE;
    stream.raster.value.DepthClipEnable=TRUE;
    D3D12_PIPELINE_STATE_STREAM_DESC pd{sizeof(stream),&stream};
    ComPtr<ID3D12PipelineState> state;
    OK(dev->CreatePipelineState(&pd,IID_PPV_ARGS(&state)));
    auto queue=queueOf(D3D12_COMMAND_LIST_TYPE_DIRECT);
    ComPtr<ID3D12Fence> fence;OK(dev->CreateFence(0,D3D12_FENCE_FLAG_NONE,IID_PPV_ARGS(&fence)));
    vector<UINT> clear(bytes/4,0);
    fill(clear.begin(),clear.begin()+coverage/4,0xdeadbeefu);
#ifdef COUNT_AUDIT
    fill(clear.begin()+auditBase/4,clear.end(),0xdeadbeefu);
#endif
    auto init=upload(clear.data(),bytes);
    auto back=buffer(bytes,D3D12_RESOURCE_STATE_COPY_DEST,D3D12_RESOURCE_FLAG_NONE,D3D12_HEAP_TYPE_READBACK);
    ofstream csv(string("corners-")+argv[1]+".csv");
#ifdef EYE_AUDIT
    csv<<"indirect,";
#elif defined(COUNT_AUDIT)
    csv<<"scenario,";
#endif
    csv<<"pack,fault,group,instance,meshlet,base,primitive,face,corner,local,remap,actualInstance,actualMeshlet,x,y,z,w,vertices,primitives,mismatch,nearCase,waveSize,firstLane\n";
    UINT64 serial=0;
#ifdef EYE_AUDIT
    D3D12_INDIRECT_ARGUMENT_DESC op{};
    op.Type=D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH_MESH;
    D3D12_COMMAND_SIGNATURE_DESC sd{12,1,&op,0};
    ComPtr<ID3D12CommandSignature> sig;
    OK(dev->CreateCommandSignature(&sd,nullptr,IID_PPV_ARGS(&sig)));
    for(UINT indirect : {0u,1u}) for(UINT plane=3;plane<=8;plane++)
    for(UINT pack : {1u,8u,16u,32u}) for(UINT fault : {0u,19u,20u}){
        if(fault && (pack!=32 || plane>=7)) continue;
        array<UINT,3> pair{pack,fault,plane};
        printf("indirect=%u ",indirect);
#elif defined(COUNT_AUDIT)
    ofstream waves(string("counts-")+argv[1]+".csv");
    waves<<"pack,scenario,group,thread,waveSize,leader,v,p,refV,refP,flags\n";
    for(auto pair: {array<UINT,4>{32,0,0,0},{32,0,0,1},{32,0,0,2},{32,0,0,3},
                    {8,0,0,0},{8,0,0,1},{8,0,0,2},{8,0,0,3}}){
#elif defined(WIDE)
    for(auto pair: {array<UINT,3>{1,0,0},{8,0,0},{16,0,0},{32,0,0},{32,19,0},{32,20,0},
                    {16,0,1},{32,0,1},{16,0,2},{32,0,2}}){
#else
    for(auto pair: {array<UINT,3>{1,0,0},{2,0,0},{4,0,0},{2,1,0},{4,2,0},
                    {1,0,1},{2,0,1},{4,0,1},{1,0,2},{2,0,2},{4,0,2}}){
#endif
        auto trace=buffer(bytes,D3D12_RESOURCE_STATE_COMMON,D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
        Recording rec;rec.open(D3D12_COMMAND_LIST_TYPE_DIRECT);
        auto& list=rec.list;
        transition(list,trace.Get(),D3D12_RESOURCE_STATE_COMMON,D3D12_RESOURCE_STATE_COPY_DEST);
        list->CopyResource(trace.Get(),init.Get());
        transition(list,trace.Get(),D3D12_RESOURCE_STATE_COPY_DEST,D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
        D3D12_VIEWPORT vp{0,0,float(W),float(H),0,1};
        D3D12_RECT sc{0,0,W,H};
        list->RSSetViewports(1,&vp);list->RSSetScissorRects(1,&sc);
        list->SetGraphicsRootSignature(root.Get());list->SetPipelineState(state.Get());
        list->SetGraphicsRootUnorderedAccessView(0,trace->GetGPUVirtualAddress());
        list->SetGraphicsRoot32BitConstants(1,UINT(pair.size()),pair.data(),0);
        ComPtr<ID3D12GraphicsCommandList6> mesh;OK(list.As(&mesh));
        const UINT groups=(objects+pair[0]-1)/pair[0];
#ifdef EYE_AUDIT
        const array<UINT,3> dims{groups,1,1};
        Res args;
        if(indirect){
            args=upload(dims.data(),sizeof(dims));
            mesh->ExecuteIndirect(sig.Get(),1,args.Get(),0,nullptr,0);
        }else
#endif
        mesh->DispatchMesh(groups,1,1);
        transition(list,trace.Get(),D3D12_RESOURCE_STATE_UNORDERED_ACCESS,D3D12_RESOURCE_STATE_COPY_SOURCE);
        list->CopyResource(back.Get(),trace.Get());
        OK(list->Close());clean();
        ID3D12CommandList* submitted[]={list.Get()};
        queue->ExecuteCommandLists(1,submitted);
        OK(queue->Signal(fence.Get(),++serial));waitFor(fence.Get(),serial);clean();
        void* data=nullptr;D3D12_RANGE span{0,bytes};OK(back->Map(0,&span,&data));
#ifdef EYE_AUDIT
        verify(static_cast<const UINT*>(data),pair[0],pair[1],pair[2],csv,indirect);
#else
        verify(static_cast<const UINT*>(data),pair[0],pair[1],pair[2],csv,pair.back());
#endif
#ifdef COUNT_AUDIT
        verifyCounts(static_cast<const UINT*>(data),pair[0],pair[3],waves);
#endif
        D3D12_RANGE empty{};back->Unmap(0,&empty);
    }
    clean();puts("PASS");return 0;
}
