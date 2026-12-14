// SPDX-License-Identifier: GPL-3.0-or-later
// QA only. Measure the Arc process tree before endpoint volume, no audio file.
// Never fall back to a system-wide stream or open an input device.
#define NOMINMAX
#include <windows.h>
#include <mmdeviceapi.h>
#include <audioclient.h>
#include <audioclientactivationparams.h>
#include <wrl.h>
#include <cstdio>
#include <cwchar>
#include <algorithm>

using namespace Microsoft::WRL;
struct Handle {
    HANDLE h;
    ~Handle(){ if(h) CloseHandle(h); }
    Handle(const Handle&)=delete;
    explicit Handle(HANDLE value):h(value){}
};
struct Ready final : RuntimeClass<RuntimeClassFlags<ClassicCom>, IActivateAudioInterfaceCompletionHandler, FtmBase> {
    Handle signal{CreateEventW(nullptr,TRUE,FALSE,nullptr)};
    HRESULT result=E_PENDING;
    ComPtr<IAudioClient> client;
    STDMETHOD(ActivateCompleted)(IActivateAudioInterfaceAsyncOperation* op) override {
        ComPtr<IUnknown> unk;
        HRESULT activated=E_PENDING;
        result=op->GetActivateResult(&activated,&unk);
        if(SUCCEEDED(result)) result=activated;
        if(SUCCEEDED(result)) result=unk ? unk.As(&client) : E_POINTER;
        SetEvent(signal.h);
        return S_OK;
    }
};
#define CHECK(call) do { const HRESULT hr=(call); if(FAILED(hr)){ \
    std::printf("error=%08lx line=%d\n",hr,__LINE__);return 4;} } while(false)

int wmain(int argc,wchar_t** argv) {
    if(argc!=2 || !*argv[1] || std::wcsspn(argv[1],L"0123456789")!=std::wcslen(argv[1])) return 2;
    const DWORD pid=std::wcstoul(argv[1],nullptr,10);
    if(!pid || pid==MAXDWORD) return 2;
    Handle target{OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION|SYNCHRONIZE,FALSE,pid)};
    wchar_t path[32768]; DWORD n=ARRAYSIZE(path);
    if(!target.h || !QueryFullProcessImageNameW(target.h,0,path,&n)) return 3;
    const auto leaf=std::wcsrchr(path,L'\\');
    if(!leaf || _wcsicmp(leaf+1,L"AkitoXArcCore.exe") || WaitForSingleObject(target.h,0)!=WAIT_TIMEOUT) return 3;
    CHECK(CoInitializeEx(nullptr,COINIT_MULTITHREADED));
    struct Com { ~Com(){CoUninitialize();} } com;
    auto ready=Make<Ready>();
    if(!ready || !ready->signal.h) return 4;
    AUDIOCLIENT_ACTIVATION_PARAMS params{};
    params.ActivationType=AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK;
    params.ProcessLoopbackParams={pid,PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE};
    PROPVARIANT prop{};
    prop.vt=VT_BLOB;
    prop.blob={sizeof(params),reinterpret_cast<BYTE*>(&params)};
    ComPtr<IActivateAudioInterfaceAsyncOperation> operation;
    CHECK(ActivateAudioInterfaceAsync(VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,__uuidof(IAudioClient),
        &prop,ready.Get(),&operation));
    if(WaitForSingleObject(ready->signal.h,5000)!=WAIT_OBJECT_0) return 5;
    CHECK(ready->result);
    auto client=ready->client;
    WAVEFORMATEX fmt{WAVE_FORMAT_PCM,2,48000,192000,4,16,0};
    CHECK(client->Initialize(AUDCLNT_SHAREMODE_SHARED,AUDCLNT_STREAMFLAGS_LOOPBACK |
        AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,1000000,0,&fmt,nullptr));
    ComPtr<IAudioCaptureClient> capture;
    CHECK(client->GetService(IID_PPV_ARGS(&capture)));
    if(WaitForSingleObject(target.h,0)!=WAIT_TIMEOUT) return 3;
    CHECK(client->Start());
    const auto start=GetTickCount64();
    unsigned frames=0,packets=0,silent=0,nonzero=0,gaps=0;
    int peak=0;
    while(GetTickCount64()-start<5000) {
        if(WaitForSingleObject(target.h,10)!=WAIT_TIMEOUT) return 3;
        for(unsigned k=0;k<32;k++){
            UINT32 next=0;
            CHECK(capture->GetNextPacketSize(&next));
            if(!next) break;
            BYTE* data=nullptr;
            UINT32 count=0; DWORD flags=0;
            const HRESULT got=capture->GetBuffer(&data,&count,&flags,nullptr,nullptr);
            if(got==AUDCLNT_S_BUFFER_EMPTY) break;
            CHECK(got);
            if(packets && (flags&AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY)) ++gaps;
            ++packets;
            frames+=count;
            if(flags&AUDCLNT_BUFFERFLAGS_SILENT) ++silent;
            else if(data){
                auto pcm=reinterpret_cast<const short*>(data);
                int top=0;
                for(UINT32 i=0;i<2*count;++i) top=std::max(top,std::abs(int(pcm[i])));
                if(top>0) ++nonzero;
                peak=std::max(peak,top);
            } else {
                capture->ReleaseBuffer(count);
                return 4;
            }
            CHECK(capture->ReleaseBuffer(count));
        }
    }
    CHECK(client->Stop());
    std::printf("pid=%lu elapsed_ms=%llu frames=%u packets=%u silent_flags=%u nonzero_packets=%u peak_i16=%d gaps=%u\n",
        pid,GetTickCount64()-start,frames,packets,silent,nonzero,peak,gaps);
    if(!packets || frames<192000) return 7;
    return nonzero ? 0 : 6;
}
