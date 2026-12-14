// SPDX-License-Identifier: GPL-3.0-or-later
// Measures peaks of the requested Arc process only. No audio data or volume changes.
#include <windows.h>
#include <mmdeviceapi.h>
#include <audiopolicy.h>
#include <endpointvolume.h>
#include <wrl/client.h>
#include <cstdio>
#include <cwchar>
#include <vector>
using Microsoft::WRL::ComPtr;
int wmain(int argc, wchar_t** argv) {
    if (argc!=2) return 2;
    wchar_t* end{};
    const DWORD pid=std::wcstoul(argv[1],&end,10);
    if (!pid || !end || *end) return 2;
    struct Handle { HANDLE h; ~Handle(){ if(h) CloseHandle(h); } };
    Handle target{OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | SYNCHRONIZE,FALSE,pid)};
    wchar_t path[32768]; DWORD n=ARRAYSIZE(path);
    if(!target.h || !QueryFullProcessImageNameW(target.h,0,path,&n)) return 3;
    auto leaf=std::wcsrchr(path,L'\\');
    if(!leaf || _wcsicmp(leaf+1,L"AkitoXArcCore.exe")) return 3;
    if(FAILED(CoInitializeEx(nullptr,COINIT_MULTITHREADED))) return 4;
    struct Com { ~Com(){ CoUninitialize(); } } com;
    ComPtr<IMMDeviceEnumerator> devices;
    ComPtr<IMMDeviceCollection> outputs;
    std::vector<ComPtr<IAudioMeterInformation>> meters;
    UINT endpoints=0;
    if(FAILED(CoCreateInstance(__uuidof(MMDeviceEnumerator),nullptr,CLSCTX_ALL,IID_PPV_ARGS(&devices))) ||
       FAILED(devices->EnumAudioEndpoints(eRender,DEVICE_STATE_ACTIVE,&outputs)) ||
       FAILED(outputs->GetCount(&endpoints))) return 4;
    unsigned unavailable=0;
    for(UINT k=0;k<endpoints;++k) {
        ComPtr<IMMDevice> output;
        ComPtr<IAudioSessionManager2> sessions;
        ComPtr<IAudioSessionEnumerator> all;
        int count=0;
        if(FAILED(outputs->Item(k,&output)) ||
           FAILED(output->Activate(__uuidof(IAudioSessionManager2),CLSCTX_ALL,nullptr,(void**)sessions.GetAddressOf())) ||
           FAILED(sessions->GetSessionEnumerator(&all)) || FAILED(all->GetCount(&count))) {
            ++unavailable;
            continue;
        }
        for(int i=0;i<count;++i) {
            ComPtr<IAudioSessionControl> s;
            ComPtr<IAudioSessionControl2> s2;
            ComPtr<IAudioMeterInformation> meter;
            DWORD owner=0;
            AudioSessionState state{};
            if(FAILED(all->GetSession(i,&s)) || FAILED(s.As(&s2)) ||
               s2->GetProcessId(&owner)!=S_OK || owner!=pid ||
               FAILED(s->GetState(&state)) || state!=AudioSessionStateActive || FAILED(s.As(&meter))) continue;
            ComPtr<ISimpleAudioVolume> sessionVolume;
            ComPtr<IAudioEndpointVolume> outputVolume;
            BOOL muted = FALSE;
            float volume = 0;
            std::printf("output=%u ", k);
            if (SUCCEEDED(s.As(&sessionVolume)) &&
                SUCCEEDED(sessionVolume->GetMute(&muted)) &&
                SUCCEEDED(sessionVolume->GetMasterVolume(&volume))) {
                std::printf("session_mute=%d session_gain=%.3f ", int(muted != FALSE), volume);
            }
            if (SUCCEEDED(output->Activate(__uuidof(IAudioEndpointVolume), CLSCTX_ALL, nullptr,
                                         (void**)outputVolume.GetAddressOf())) &&
                SUCCEEDED(outputVolume->GetMute(&muted)) &&
                SUCCEEDED(outputVolume->GetMasterVolumeLevelScalar(&volume))) {
                std::printf("endpoint_mute=%d endpoint_level=%.3f ", int(muted != FALSE), volume);
            }
            meters.push_back(meter);
        }
    }
    std::printf("pid=%lu outputs=%u unavailable=%u active_meters=%zu ",pid,endpoints,unavailable,meters.size());
    if(meters.empty()) return 7;
    unsigned nonzero=0; float peak=0;
    for(int j=0;j<100;++j) {
        if(WaitForSingleObject(target.h,50)!=WAIT_TIMEOUT) return 5;
        float sample=0;
        for(auto& meter:meters) {
            float p=0;
            if(FAILED(meter->GetPeakValue(&p))) return 5;
            if(p>sample) sample=p;
        }
        if(sample>0) ++nonzero;
        if(sample>peak) peak=sample;
    }
    std::printf("samples=100 interval_ms=50 nonzero=%u peak=%.7f\n",nonzero,peak);
    return nonzero ? 0 : 6;
}
