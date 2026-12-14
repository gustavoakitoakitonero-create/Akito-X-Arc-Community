// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once
#include <windows.h>
#include <wrl/client.h>
#include <d3d12.h>
#include <dxgi1_6.h>
#include <cstdio>
#include <cstdint>
#include <fstream>
#include <vector>
#include <array>
#include <string>
#include <chrono>
#include <cstdlib>
#include <iterator>
using Microsoft::WRL::ComPtr;
using namespace std;
using Device=ID3D12Device5;
using Res=ComPtr<ID3D12Resource>;
using List=ComPtr<ID3D12GraphicsCommandList4>;
using Queue=ComPtr<ID3D12CommandQueue>;
using Clock=chrono::steady_clock;
constexpr UINT W=128,H=80,N=9937,P=209,L=32;
static ComPtr<Device> dev;
static ComPtr<ID3D12InfoQueue> info;
[[noreturn]] void stop(const char* detail,int line,HRESULT hr=E_FAIL){
    fprintf(stderr,"FAIL line=%d %s hr=%08X reason=%08X\n",line,detail,UINT(hr),dev?UINT(dev->GetDeviceRemovedReason()):0);
    fflush(stderr);
    // Never unwind a recording or release objects on an outstanding fence.
    std::_Exit(2);
}
#define OK(x) do { HRESULT rc=(x); if(FAILED(rc))stop(#x,__LINE__,rc); } while(0)
#define REQUIRE(x) do { if(!(x))stop(#x,__LINE__); } while(0)
void clean(){
    if(!info)return;
    auto n=info->GetNumStoredMessages();
    for(UINT64 i=0;i<n;i++){
        SIZE_T len=0; OK(info->GetMessage(i,nullptr,&len));
        vector<unsigned char> mem(len);
        auto m=reinterpret_cast<D3D12_MESSAGE*>(mem.data());
        OK(info->GetMessage(i,m,&len));
        if(m->Severity<=D3D12_MESSAGE_SEVERITY_WARNING){
            fprintf(stderr,"D3D12 id=%u %s\n",m->ID,m->pDescription);
            stop("debug layer",__LINE__);
        }
    }
    info->ClearStoredMessages();
}
double ms(Clock::time_point a){return chrono::duration<double,milli>(Clock::now()-a).count();}
vector<char> shader(const char* path){
    ifstream f(path,ios::binary); REQUIRE(f);
    return vector<char>(istreambuf_iterator<char>(f),{});
}
D3D12_SHADER_BYTECODE code(const vector<char>& s){return {s.data(),s.size()};}
Res buffer(UINT64 size,D3D12_RESOURCE_STATES state,D3D12_RESOURCE_FLAGS flags=D3D12_RESOURCE_FLAG_NONE,
           D3D12_HEAP_TYPE heap=D3D12_HEAP_TYPE_DEFAULT){
    D3D12_HEAP_PROPERTIES hp{};hp.Type=heap;
    D3D12_RESOURCE_DESC d{};d.Dimension=D3D12_RESOURCE_DIMENSION_BUFFER;
    d.Width=size;d.Height=1;d.DepthOrArraySize=d.MipLevels=1;d.SampleDesc.Count=1;
    d.Layout=D3D12_TEXTURE_LAYOUT_ROW_MAJOR;d.Flags=flags;
    if(heap==D3D12_HEAP_TYPE_DEFAULT && state==D3D12_RESOURCE_STATE_UNORDERED_ACCESS) state=D3D12_RESOURCE_STATE_COMMON;
    Res r;OK(dev->CreateCommittedResource(&hp,D3D12_HEAP_FLAG_NONE,&d,state,nullptr,IID_PPV_ARGS(&r)));return r;
}
Res upload(const void* data,size_t size){
    auto r=buffer(size,D3D12_RESOURCE_STATE_GENERIC_READ,D3D12_RESOURCE_FLAG_NONE,D3D12_HEAP_TYPE_UPLOAD);
    void* mapped=nullptr; D3D12_RANGE range{};OK(r->Map(0,&range,&mapped));memcpy(mapped,data,size);r->Unmap(0,nullptr);return r;
}
void transition(List& l,ID3D12Resource* r,D3D12_RESOURCE_STATES a,D3D12_RESOURCE_STATES b){
    D3D12_RESOURCE_BARRIER bar{};bar.Type=D3D12_RESOURCE_BARRIER_TYPE_TRANSITION;
    bar.Transition={r,D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,a,b};l->ResourceBarrier(1,&bar);
}
void waitFor(ID3D12Fence* f,UINT64 value){
    auto t=Clock::now();
    while(f->GetCompletedValue()<value){
        if(ms(t)>10000)stop("fence timeout",__LINE__);
        Sleep(1);
    }
    OK(dev->GetDeviceRemovedReason()); REQUIRE(f->GetCompletedValue()!=UINT64_MAX);
}
Queue queueOf(D3D12_COMMAND_LIST_TYPE type){
    D3D12_COMMAND_QUEUE_DESC d{};d.Type=type;Queue q;
    OK(dev->CreateCommandQueue(&d,IID_PPV_ARGS(&q)));return q;
}
struct Recording{
    ComPtr<ID3D12CommandAllocator> alloc;
    List list;
    void open(D3D12_COMMAND_LIST_TYPE type){
        OK(dev->CreateCommandAllocator(type,IID_PPV_ARGS(&alloc)));
        OK(dev->CreateCommandList(0,type,alloc.Get(),nullptr,IID_PPV_ARGS(&list)));
    }
};
ComPtr<ID3D12DescriptorHeap> heapOf(D3D12_DESCRIPTOR_HEAP_TYPE type,UINT count,bool visible){
    D3D12_DESCRIPTOR_HEAP_DESC d{};d.Type=type;d.NumDescriptors=count;
    if(visible)d.Flags=D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE;
    ComPtr<ID3D12DescriptorHeap> h;OK(dev->CreateDescriptorHeap(&d,IID_PPV_ARGS(&h)));return h;
}
