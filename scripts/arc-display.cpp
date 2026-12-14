// SPDX-License-Identifier: GPL-3.0-or-later
// Read-only, out of process. Intel PresentMon v2.5.1, external MIT header.
// The sample period is anchored to QPC, not to when the service is polled.
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <windows.h>
#include <PresentMonAPI.h>
#include <array>
#include <chrono>
#include <cstdio>
#include <cstring>
#include <stdexcept>
#include <string>
#include <vector>

namespace {
void check(PM_STATUS rc, const char* name) {
    if (rc != PM_STATUS_SUCCESS)
        throw std::runtime_error(std::string(name) + " status " + std::to_string(int(rc)));
}
template<class Fn> Fn symbol(HMODULE module, const char* name) {
    if(!module) throw std::runtime_error("Intel PresentMon 2.5.1 unavailable");
    auto address=GetProcAddress(module,name);
    if (!address) throw std::runtime_error(name);
    return reinterpret_cast<Fn>(address);
}

struct Session {
    HMODULE dll=LoadLibraryExW(LR"(C:\Program Files\Intel\PresentMonSharedService\PresentMonAPI2.dll)",
                               nullptr, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32);
#define METHOD(f) decltype(&f) f##Fn=symbol<decltype(&f)>(dll,#f)
    METHOD(pmGetApiVersion);
    METHOD(pmOpenSession);
    METHOD(pmRegisterFrameQuery);
    METHOD(pmStartTrackingProcess);
    METHOD(pmConsumeFrames);
    METHOD(pmFreeFrameQuery);
    METHOD(pmStopTrackingProcess);
    METHOD(pmCloseSession);
#undef METHOD
    PM_SESSION_HANDLE h{};
    PM_FRAME_QUERY_HANDLE query{};
    DWORD pid{};
    ~Session() {
        if(pid) pmStopTrackingProcessFn(h,pid);
        if(query) pmFreeFrameQueryFn(query);
        if(h) pmCloseSessionFn(h);
        if(dll) FreeLibrary(dll);
    }
};
uint64_t qpc() {
    LARGE_INTEGER q{};
    QueryPerformanceCounter(&q);
    return q.QuadPart;
}
void anchor(FILE* out, char const* tag) {
    LARGE_INTEGER hz{};
    QueryPerformanceFrequency(&hz);
    FILETIME stamp;
    auto before=qpc();
    GetSystemTimePreciseAsFileTime(&stamp);
    auto after=qpc();
    uint64_t ticks=(uint64_t(stamp.dwHighDateTime)<<32)|stamp.dwLowDateTime;
    fprintf(out,"# %s,%llu,%llu,%llu,%llu\n",tag,before,after,ticks-116444736000000000ULL,
            uint64_t(hz.QuadPart));
}
template<class T> T read(const uint8_t* src,const PM_QUERY_ELEMENT& q) {
    if (q.dataSize!=sizeof(T)) throw std::runtime_error("unexpected metric size");
    T x;
    memcpy(&x,src+q.dataOffset,sizeof x);
    return x;
}

void collect(FILE* out,DWORD target,int seconds,HANDLE process) {
    Session s;
    PM_VERSION ver{};
    check(s.pmGetApiVersionFn(&ver),"api");
    fprintf(stderr,"PM API %u.%u.%u\n",ver.major,ver.minor,ver.patch);
    if(ver.major!=PM_API_VERSION_MAJOR || ver.minor!=PM_API_VERSION_MINOR)
        throw std::runtime_error("different PM API version");
    check(s.pmOpenSessionFn(&s.h),"open");
    PM_QUERY_ELEMENT e[]={
        {PM_METRIC_SWAP_CHAIN_ADDRESS,PM_STAT_NONE},
        {PM_METRIC_PRESENT_START_QPC,PM_STAT_NONE},
        {PM_METRIC_FRAME_TYPE,PM_STAT_NONE},
        {PM_METRIC_DISPLAYED_TIME,PM_STAT_NONE},
        {PM_METRIC_UNTIL_DISPLAYED,PM_STAT_NONE},
        {PM_METRIC_GPU_BUSY,PM_STAT_NONE},
        {PM_METRIC_BETWEEN_PRESENTS,PM_STAT_NONE},
        {PM_METRIC_DROPPED_FRAMES,PM_STAT_NONE}
    };
    uint32_t size{};
    check(s.pmRegisterFrameQueryFn(s.h,&s.query,e,std::size(e),&size),"register");
    if(!size || size>4096) throw std::runtime_error("blob size");
    for(auto& f:e) {
        fprintf(stderr,"metric=%d offset=%llu size=%llu\n",int(f.metric),f.dataOffset,f.dataSize);
        if(!f.dataSize || f.dataSize>size || f.dataOffset>size-f.dataSize)
            throw std::runtime_error("field bounds");
    }
    if(!target) return;
    check(s.pmStartTrackingProcessFn(s.h,target),"start");
    s.pid=target;
    // A full successful consume is not proof of loss. Drain before sleeping
    // again. The offline reader still verifies event continuity against QPC.
#ifdef ARC_PM_TEST_SMALL_BATCH
    constexpr uint32_t cap=1;
#else
    constexpr uint32_t cap=128;
#endif
    std::vector<uint8_t> buffer(size*cap);
    fprintf(out,"# pid,%lu\n",target);
    anchor(out,"begin");
    fprintf(out,"chain,qpc,frame_type,display_ms,until_display_ms,gpu_busy_ms,between_ms,dropped\n");
    const auto until=std::chrono::steady_clock::now()+std::chrono::seconds(seconds);
    uint64_t total=0,full=0;
    unsigned consecutive=0;
    while(std::chrono::steady_clock::now()<until) {
        auto state=WaitForSingleObject(process,consecutive?0:50);
        if(state==WAIT_OBJECT_0) break;
        if(state!=WAIT_TIMEOUT) throw std::runtime_error("process wait");
        uint32_t count=cap;
        check(s.pmConsumeFramesFn(s.query,target,buffer.data(),&count),"consume");
        if(count>cap) throw std::runtime_error("invalid frame count");
        if(count==cap){
            ++full;
            if(++consecutive>8192/cap) throw std::runtime_error("persistent backlog");
        } else {
            consecutive=0;
        }
        for(uint32_t i=0;i<count;i++){
            auto b=buffer.data()+i*size;
            fprintf(out,"%llu,%llu,%u,%.7f,%.7f,%.7f,%.7f,%u\n",
                read<uint64_t>(b,e[0]),read<uint64_t>(b,e[1]),read<uint32_t>(b,e[2]),
                read<double>(b,e[3]),read<double>(b,e[4]),read<double>(b,e[5]),
                read<double>(b,e[6]),unsigned(read<uint8_t>(b,e[7])));
        }
        if(fflush(out)) throw std::runtime_error("write");
        total+=count;
    }
    anchor(out,"end");
    fprintf(stderr,"frame events=%llu full batches=%llu\n",total,full);
    if(!total) throw std::runtime_error("no frame events");
}
}

int wmain(int argc,wchar_t** argv) {
    HANDLE h=nullptr;
    FILE* file=nullptr;
    int status=1;
    try {
        if(argc==2 && !wcscmp(argv[1],L"--probe")) {
            collect(nullptr,0,0,nullptr);
            return 0;
        }
        if(argc!=4) throw std::runtime_error("PID SECONDS NEW_CSV");
        const auto pid=std::stoul(argv[1]);
        const auto seconds=std::stoi(argv[2]);
        if(!pid || seconds<1 || seconds>480) throw std::runtime_error("bounds");
        h=OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION|SYNCHRONIZE,FALSE,pid);
        wchar_t name[MAX_PATH]{};
        DWORD chars=MAX_PATH;
        if(!h || !QueryFullProcessImageNameW(h,0,name,&chars))
            throw std::runtime_error("target unavailable");
        auto base=wcsrchr(name,L'\\');
        if(!base || (_wcsicmp(base+1,L"AkitoXArcCore.exe") && _wcsicmp(base+1,L"ArcPresentFixture.exe")))
            throw std::runtime_error("not an Arc QA target");
        if(!wcscmp(argv[3],L"-")) file=stdout; // live, out-of-process diagnostics
        else if(_wfopen_s(&file,argv[3],L"wbx")) throw std::runtime_error("output exists or unavailable");
        collect(file,pid,seconds,h);
        status=0;
    } catch(std::exception const& ex) {
        fprintf(stderr,"%s\n",ex.what());
    }
    if(file && file!=stdout && fclose(file)) status=1;
    if(h) CloseHandle(h);
    return status;
}
