// Akito X Arc. Read-only Windows hardware sampler, external to the render loop.
// One row per interval. Blank cells mean unavailable. No global settings changed.
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <windows.h>
#include <winternl.h>
#include <dxgi1_6.h>
#include <d3dkmthk.h>
#include <pdh.h>
#include <pdhmsg.h>
#include <psapi.h>
#include <wrl/client.h>
#include <algorithm>
#include <chrono>
#include <cstdio>
#include <cstring>
#include <cstdlib>
#include <cwchar>
#include <map>
#include <optional>
#include <string>
#include <string_view>
#ifdef ARC_TELEMETRY_CHECK
#include "arc-telemetry-check.h"
#endif
#include <vector>

using Microsoft::WRL::ComPtr;
using namespace std::chrono;
using Metric = std::optional<double>;

// Optional local Intel IGCL SDK. Read-only calls, selected by the same DXGI LUID.
// Never convert the WDDM "Power" field to watts. Some drivers report unusable values.
#ifdef ARC_IGCL
#include <igcl_api.h>
#include <cmath>
struct IntelEnergy {
    HMODULE module{};
    ctl_api_handle_t api{};
    ctl_pfnClose_t close{};
    ctl_pfnPowerTelemetryGet_t telemetry{};
    ctl_device_adapter_handle_t device{};
    Metric prevTime, prevEnergy;

    template<class T> T function(const char* name) const {
        auto ptr = GetProcAddress(module, name);
        T typed{};
        static_assert(sizeof(ptr) == sizeof(typed));
        std::memcpy(&typed, &ptr, sizeof(ptr));
        return typed;
    }
    explicit IntelEnergy(LUID expected) {
        module = LoadLibraryExW(L"ControlLib.dll",nullptr,LOAD_LIBRARY_SEARCH_SYSTEM32);
        if (!module) return;
        auto init = function<ctl_pfnInit_t>("ctlInit");
        close = function<ctl_pfnClose_t>("ctlClose");
        auto devices = function<ctl_pfnEnumerateDevices_t>("ctlEnumerateDevices");
        auto properties = function<ctl_pfnGetDeviceProperties_t>("ctlGetDeviceProperties");
        telemetry = function<ctl_pfnPowerTelemetryGet_t>("ctlPowerTelemetryGet");
        if (!init || !close || !devices || !properties || !telemetry) return;
        ctl_init_args_t args{};
        args.Size = sizeof(args);
        args.AppVersion = CTL_IMPL_VERSION;
        args.flags = CTL_INIT_FLAG_USE_LEVEL_ZERO;
        if (init(&args,&api) != CTL_RESULT_SUCCESS) return;
        uint32_t count{};
        if (devices(api,&count,nullptr) != CTL_RESULT_SUCCESS || !count || count > 64) return;
        std::vector<ctl_device_adapter_handle_t> all(count);
        if (devices(api,&count,all.data()) != CTL_RESULT_SUCCESS) return;
        for (auto d : all) {
            LUID id{};
            ctl_device_adapter_properties_t p{};
            p.Size = sizeof(p);
            p.pDeviceID = &id;
            p.device_id_size = sizeof(id);
            if (d && properties(d,&p)==CTL_RESULT_SUCCESS && p.pci_vendor_id == 0x8086 &&
                p.pci_device_id == 0xe20b && id.LowPart == expected.LowPart && id.HighPart == expected.HighPart) {
                device = d;
                break;
            }
        }
    }
    ~IntelEnergy() {
        if (api && close) close(api);
        if (module) FreeLibrary(module);
    }
    Metric read() {
        if (!device) return {};
        ctl_power_telemetry_t t{};
        t.Size = sizeof(t);
        if (telemetry(device,&t) != CTL_RESULT_SUCCESS) {
            prevTime.reset(); prevEnergy.reset(); return {};
        }
        auto get = [](const ctl_oc_telemetry_item_t& v, ctl_units_t unit) -> Metric {
            if (!v.bSupported || v.units != unit) return {};
            if (v.type == CTL_DATA_TYPE_DOUBLE && std::isfinite(v.value.datadouble)) return v.value.datadouble;
            if (v.type == CTL_DATA_TYPE_UINT64) return double(v.value.datau64);
            return {};
        };
        auto t1 = get(t.timeStamp,CTL_UNITS_TIME_SECONDS);
        auto e1 = get(t.gpuEnergyCounter,CTL_UNITS_ENERGY_JOULES);
        Metric result;
        if (prevTime && prevEnergy && t1 && e1 && *t1 > *prevTime && *e1 >= *prevEnergy)
            result = (*e1-*prevEnergy)/(*t1-*prevTime);
        prevTime = t1; prevEnergy = e1;
        return result;
    }
};
#else
struct IntelEnergy {
    explicit IntelEnergy(LUID) {}
    Metric read() { return {}; }
};
#endif

// DXGI uses numeric LUIDs. PDH can spell their hexadecimal digits in
// either case. Keep the CSV spelling stable and match complete fields only.
constexpr bool sameInstance(std::wstring_view a, std::wstring_view b) {
    if (a.size() != b.size()) return false;
    auto fold = [](wchar_t c) { return c >= L'A' && c <= L'Z' ? c + (L'a' - L'A') : int(c); };
    for (size_t i = 0; i < a.size(); ++i)
        if (fold(a[i]) != fold(b[i])) return false;
    return true;
}

constexpr size_t engineOffset(std::wstring_view name, std::wstring_view prefix) {
    if (!sameInstance(name.substr(0, 4), L"pid_")) return 0;
    size_t i = 4;
    while (i < name.size() && name[i] >= L'0' && name[i] <= L'9') ++i;
    if (i == 4 || i >= name.size() || name[i++] != L'_') return 0;
    if (name.size() <= i + prefix.size() || !sameInstance(name.substr(i, prefix.size()), prefix)) return 0;
    return i + prefix.size();
}

static_assert(sameInstance(L"luid_0x00000000_0x00011C39_phys_0", L"luid_0x00000000_0x00011c39_phys_0"));
static_assert(sameInstance(L"pid_7_luid_0x00000000_0xABCDEF01_phys_0", L"pid_7_luid_0x00000000_0xabcdef01_phys_0"));
static_assert(!sameInstance(L"pid_70_luid_A", L"pid_7_luid_a"));
static_assert(!sameInstance(L"luid_1_phys_1", L"luid_1_phys_0"));
static_assert(engineOffset(L"pid_7_luid_A_eng_0", L"luid_a_eng_") == 17);
static_assert(!engineOffset(L"pid_7_luid_B_eng_0", L"luid_a_eng_"));
static_assert(!engineOffset(L"pid_7_other_luid_A_eng_0", L"luid_a_eng_"));

struct SampleQuery {
    PDH_HQUERY handle{};
    ~SampleQuery() { if (handle) PdhCloseQuery(handle); }
    PDH_HCOUNTER add(const wchar_t* path) const {
        PDH_HCOUNTER c{};
        return PdhAddEnglishCounterW(handle, path, 0, &c) == ERROR_SUCCESS ? c : nullptr;
    }
};

Metric number(PDH_HCOUNTER c) {
    PDH_FMT_COUNTERVALUE v{};
    if (c && PdhGetFormattedCounterValue(c, PDH_FMT_DOUBLE, nullptr, &v) == ERROR_SUCCESS &&
        v.CStatus <= PDH_CSTATUS_NEW_DATA) return v.doubleValue;
    return {};
}

template<class F> void instances(PDH_HCOUNTER c, F callback) {
    if (!c) return;
    DWORD bytes{}, count{};
    for (int i = 0; i < 3; ++i) {
        std::vector<PDH_FMT_COUNTERVALUE_ITEM_W> data((bytes + sizeof(PDH_FMT_COUNTERVALUE_ITEM_W) - 1)
                                                      / sizeof(PDH_FMT_COUNTERVALUE_ITEM_W));
        auto status = PdhGetFormattedCounterArrayW(c, PDH_FMT_DOUBLE, &bytes, &count, data.empty() ? nullptr : data.data());
        if (status == PDH_MORE_DATA) continue;
        if (status != ERROR_SUCCESS || count > data.size()) return;
        for (DWORD j = 0; j < count; ++j) {
            auto& v = data[j];
            if (v.szName && v.FmtValue.CStatus <= PDH_CSTATUS_NEW_DATA)
                callback(std::wstring(v.szName), v.FmtValue.doubleValue);
        }
        return;
    }
}

struct Sensors {
    D3DKMT_HANDLE handle{};
    ~Sensors() { if (handle) { D3DKMT_CLOSEADAPTER c{handle}; (void)D3DKMTCloseAdapter(&c); } }
    template<class T> bool query(KMTQUERYADAPTERINFOTYPE type, T& result) const {
        D3DKMT_QUERYADAPTERINFO request{handle, type, &result, sizeof(T)};
        return handle && D3DKMTQueryAdapterInfo(&request) == 0;
    }
};

void cell(Metric val) {
    if (val) std::printf(",%.3f", *val);
    else std::putchar(',');
}

std::optional<unsigned long long> cpuTicks(HANDLE process) {
    FILETIME a{}, b{}, kernel{}, user{};
    if (!GetProcessTimes(process, &a, &b, &kernel, &user)) return {};
    auto value = [](FILETIME t) {return (ULONGLONG(t.dwHighDateTime) << 32) | t.dwLowDateTime;};
    return value(kernel) + value(user);
}

#ifndef ARC_TELEMETRY_CHECK
static constexpr unsigned long observedSlot(unsigned long scheduled, long long elapsedMs) {
    return std::max(scheduled, static_cast<unsigned long>(elapsedMs / 100));
}
static_assert(observedSlot(965, 96490) == 965); // never rewind an early timer
static_assert(observedSlot(957, 96490) == 964); // next slot 965, no catch-up burst
static_assert(observedSlot(1, 100) == 1);
static_assert(observedSlot(1, 900) == 9);

// A separate, opt-in low-cost stream. Avoid PDH, adapter calls and sensor reads
// here. The two timestamps bound the queries, not the instant a GPU fault began.
static int sampleCommit(HANDLE process, DWORD pid, unsigned long secondsToWatch) {
    std::puts("utc_ms,end_utc_ms,elapsed_ms,pid,private_commit_bytes,system_commit_bytes,system_commit_limit_bytes,system_commit_headroom_bytes,kernel_paged_bytes,kernel_nonpaged_bytes,ram_available_bytes");
    const auto start = steady_clock::now();
    const auto utc = [] { return duration_cast<milliseconds>(system_clock::now().time_since_epoch()).count(); };
    for (unsigned long tick = 1; tick <= secondsToWatch * 10; ++tick) {
        const auto due = start + milliseconds(tick * 100);
        const auto wait = ceil<milliseconds>(due - steady_clock::now()).count();
        // Skip missed slots instead of inventing a burst of catch-up samples.
        if (wait <= -100) continue;
        const auto state = WaitForSingleObject(process, static_cast<DWORD>(std::max<long long>(wait, 0)));
        if (state != WAIT_TIMEOUT) return state == WAIT_OBJECT_0 ? 8 : 7;
        const auto ms = duration_cast<milliseconds>(steady_clock::now() - start).count();
        // WaitForSingleObject itself may return hundreds of ms late after a GPU
        // reset. Consume the actual slot so the loop cannot sample it twice.
        tick = observedSlot(tick, ms);
        const auto begin = utc();
        PROCESS_MEMORY_COUNTERS_EX pm{};
        PERFORMANCE_INFORMATION info{};
        if (!GetProcessMemoryInfo(process, reinterpret_cast<PROCESS_MEMORY_COUNTERS*>(&pm), sizeof(pm))
            || !GetPerformanceInfo(&info, sizeof(info)) || !info.PageSize || info.CommitLimit < info.CommitTotal)
            return WaitForSingleObject(process, 0) == WAIT_OBJECT_0 ? 8 : 7;
        const auto end = utc();
        if (WaitForSingleObject(process, 0) != WAIT_TIMEOUT) return 8;
        const auto page = info.PageSize;
        std::printf("%lld,%lld,%lld,%lu,%zu,%zu,%zu,%zu,%zu,%zu,%zu\n", begin, end, ms, pid,
                    pm.PrivateUsage, info.CommitTotal * page, info.CommitLimit * page,
                    (info.CommitLimit - info.CommitTotal) * page, info.KernelPaged * page,
                    info.KernelNonpaged * page, info.PhysicalAvailable * page);
        if (std::fflush(stdout) != 0) return 7;
    }
    return 0;
}
#endif

#ifdef ARC_TELEMETRY_CHECK
int wmain() {
    struct { HANDLE handle; } p{GetCurrentProcess()};
    const DWORD pid = GetCurrentProcessId();
    const unsigned long secondsToWatch = 4;
#else
int wmain(int argc, wchar_t** argv) {
    const bool commitOnly = argc == 4 && !std::wcscmp(argv[3], L"--commit-only");
    const bool fixture = argc == 4 && !std::wcscmp(argv[3], L"--fixture");
    if (argc != 3 && !commitOnly && !fixture) { std::fprintf(stderr, "Usage: ArcTelemetry PID seconds [--commit-only|--fixture]\n"); return 2; }
    wchar_t* end{};
    DWORD pid = std::wcstoul(argv[1], &end, 10);
    if (!pid || *end) return 2;
    auto secondsToWatch = std::wcstoul(argv[2], &end, 10);
    if (*end || !secondsToWatch || secondsToWatch > 7200) return 2;
    struct Process {
        HANDLE handle;
        ~Process() { if (handle) CloseHandle(handle); }
    } p{ OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | SYNCHRONIZE, FALSE, pid) };
    wchar_t exe[32768]{};
    DWORD len = ARRAYSIZE(exe);
    if (!p.handle || !QueryFullProcessImageNameW(p.handle, 0, exe, &len)) return 3;
    auto slash = std::wcsrchr(exe,L'\\');
    if (!slash) return 3;
    if (fixture) {
        if (_wcsicmp(slash+1,L"ArcPresentFixture.exe")) return 3;
    } else if (_wcsicmp(slash+1,L"AkitoXArcCore.exe") && _wcsicmp(slash+1,L"AkitoX-Arc.exe")) return 3;
    if (commitOnly) return sampleCommit(p.handle, pid, secondsToWatch);

#endif
    ComPtr<IDXGIFactory6> factory;
    if (FAILED(CreateDXGIFactory2(0,IID_PPV_ARGS(&factory)))) return 4;
    DXGI_ADAPTER_DESC1 desc{};
    for (UINT i=0;; ++i) {
        ComPtr<IDXGIAdapter1> adapter;
        if (FAILED(factory->EnumAdapterByGpuPreference(i, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE,
                                                       IID_PPV_ARGS(&adapter)))) return 4;
        if (SUCCEEDED(adapter->GetDesc1(&desc)) && desc.VendorId == 0x8086 && desc.DeviceId == 0xe20b) break;
    }
#ifdef ARC_TELEMETRY_CHECK
    ArcCounterLoad load(factory.Get(), desc.AdapterLuid);
#endif
    wchar_t luid[64]{};
    swprintf_s(luid, L"luid_0x%08x_0x%08x_phys_0", static_cast<UINT>(desc.AdapterLuid.HighPart), desc.AdapterLuid.LowPart);
    Sensors sensors;
    D3DKMT_OPENADAPTERFROMLUID opened{desc.AdapterLuid,0};
    if (!D3DKMTOpenAdapterFromLuid(&opened)) sensors.handle = opened.hAdapter;
    IntelEnergy energy(desc.AdapterLuid);
    (void)energy.read();
    SampleQuery q;
    if (PdhOpenQueryW(nullptr, 0, &q.handle) != ERROR_SUCCESS) return 5;
    auto engine = q.add(L"\\GPU Engine(*)\\Utilization Percentage");
    auto dedicated = q.add(L"\\GPU Process Memory(*)\\Dedicated Usage");
    auto adapter = q.add(L"\\GPU Adapter Memory(*)\\Dedicated Usage");
    auto cpu = q.add(L"\\Processor(_Total)\\% Processor Time");
    auto mhz = q.add(L"\\Processor Information(_Total)\\Processor Frequency");
    DWORD n = GetActiveProcessorCount(ALL_PROCESSOR_GROUPS);
    if (!n || n > 64) return 6; // Single processor group on the target host.
    std::vector<PDH_HCOUNTER> cores;
    for (DWORD i=0; i<n; ++i) cores.push_back(q.add((L"\\Processor("+std::to_wstring(i)+L")\\% Processor Time").c_str()));
    const std::wstring target = L"pid_"+std::to_wstring(pid)+L"_";
    const auto processInstance = target + luid;
    const auto enginePrefix = std::wstring(luid)+L"_eng_";
#ifdef ARC_OFFLOAD
    const auto pages = q.add(L"\\Memory\\Pages Input/sec");
    const PDH_HCOUNTER disks[] = {
        q.add(L"\\PhysicalDisk(*)\\Disk Read Bytes/sec"),
        q.add(L"\\PhysicalDisk(*)\\Disk Write Bytes/sec"),
        q.add(L"\\PhysicalDisk(*)\\Disk Reads/sec"),
        q.add(L"\\PhysicalDisk(*)\\Disk Writes/sec"),
        q.add(L"\\PhysicalDisk(*)\\Avg. Disk sec/Read"),
        q.add(L"\\PhysicalDisk(*)\\Avg. Disk sec/Write")
    };
#endif
    if (PdhCollectQueryData(q.handle) != ERROR_SUCCESS) return 7;
    std::printf("utc_ms,elapsed_ms,pid,adapter,cpu_total_pct,cpu_process_pct,cpu_reported_mhz,working_set_bytes,private_commit_bytes,ram_available_bytes,adapter_dedicated_bytes,process_dedicated_bytes,adapter_busiest_engine_pct,process_busiest_engine_pct,node0_mhz,memory_mhz,gpu_temp_c,igcl_gpu_chip_watts");
    for (DWORD i=0; i<n; ++i) std::printf(",logical_cpu_%lu_pct",i);
#ifdef ARC_OFFLOAD
    std::printf(",proc_faults,proc_read_bytes,proc_write_bytes,pages_in_s");
    for (auto vol : {"c","e"})
        for (auto metric : {"read_Bs","write_Bs","reads_s","writes_s","read_ms","write_ms"})
            std::printf(",disk_%s_%s",vol,metric);
#endif
    std::puts(",system_commit_bytes,system_commit_limit_bytes,system_commit_headroom_bytes");
    auto t0 = steady_clock::now(), previous = t0;
    auto before = cpuTicks(p.handle);
    for (unsigned long sample = 1; sample <= secondsToWatch; ++sample) {
#ifdef ARC_TELEMETRY_CHECK
        load.submit(sample);
#endif
        auto delay = ceil<milliseconds>(t0 + seconds(sample) - steady_clock::now()).count();
        auto state = WaitForSingleObject(p.handle, DWORD(std::max<decltype(delay)>(delay, 0)));
        if (state != WAIT_TIMEOUT) { std::fprintf(stderr, "Process ended before sample %lu\n",sample); return 8; }
        if (PdhCollectQueryData(q.handle) != ERROR_SUCCESS) return 7;
        auto now = steady_clock::now();
        auto after = cpuTicks(p.handle);
        Metric processCpu;
        if (before && after && *after >= *before)
            processCpu = double(*after-*before) * 1e-5 / (duration<double>(now-previous).count() * n);
        previous = now;
        before = after;
        std::printf("%lld,%lld,%lu,%ls",duration_cast<milliseconds>(system_clock::now().time_since_epoch()).count(),
                    duration_cast<milliseconds>(now-t0).count(),pid,luid);
        cell(number(cpu)); cell(processCpu); cell(number(mhz));
        PROCESS_MEMORY_COUNTERS_EX pm{};
        const bool haveMemory = GetProcessMemoryInfo(p.handle, reinterpret_cast<PROCESS_MEMORY_COUNTERS*>(&pm), sizeof(pm)) != 0;
        if (haveMemory)
            std::printf(",%zu,%zu",pm.WorkingSetSize,pm.PrivateUsage);
        else std::printf(",,");
        MEMORYSTATUSEX ram{sizeof(ram)};
        if (GlobalMemoryStatusEx(&ram)) std::printf(",%llu",ram.ullAvailPhys);
        else std::putchar(',');
        Metric local, proc, peak, procPeak;
        instances(adapter,[&](auto name,double val){if (sameInstance(name, luid)) local = val;});
        instances(dedicated,[&](auto name,double val){if (sameInstance(name, processInstance)) proc = val;});
        std::map<std::wstring,double> engines;
        instances(engine,[&](auto name,double val){
            const auto pos = engineOffset(name, enginePrefix);
            if (!pos) return;
            auto id = name.substr(pos);
            auto sum = engines[id] += val;
            peak = std::max(peak.value_or(0.),sum);
            if (sameInstance(std::wstring_view(name).substr(0, target.size()), target)) procPeak = std::max(procPeak.value_or(0.),val);
        });
        cell(local); cell(proc); cell(peak); cell(procPeak);
        D3DKMT_NODE_PERFDATA node{};
        D3DKMT_ADAPTER_PERFDATA perf{};
        Metric core, memory, temperature;
        if (sensors.query(KMTQAITYPE_NODEPERFDATA, node) && node.Frequency) core = double(node.Frequency)/1e6;
        if (sensors.query(KMTQAITYPE_ADAPTERPERFDATA, perf)) {
            if (perf.MemoryFrequency) memory = double(perf.MemoryFrequency)/1e6;
            if (perf.Temperature && perf.Temperature < 1500) temperature = perf.Temperature/10.;
        }
        cell(core); cell(memory); cell(temperature); cell(energy.read());
        for (auto c : cores) cell(number(c));
#ifdef ARC_OFFLOAD
        if (haveMemory) std::printf(",%lu",pm.PageFaultCount);
        else std::putchar(',');
        IO_COUNTERS io{};
        if (GetProcessIoCounters(p.handle, &io)) std::printf(",%llu,%llu",io.ReadTransferCount,io.WriteTransferCount);
        else std::printf(",,");
        cell(number(pages));
        Metric values[2][6]{};
        for (int j=0; j<6; ++j) instances(disks[j],[&](std::wstring_view name,double val){
            // Accept only a single drive letter per physical instance.
            const auto space = name.find(L' ');
            if (space==name.npos) return;
            const auto drive=name.substr(space+1);
            if (drive==L"C:" || drive==L"E:") values[drive==L"C:" ? 0 : 1][j] = j>=4 ? val*1000 : val;
        });
        for (const auto& disk : values) for (const auto& counter : disk) cell(counter);
#endif
        PERFORMANCE_INFORMATION perfInfo{};
        if (GetPerformanceInfo(&perfInfo, sizeof(perfInfo)) && perfInfo.PageSize &&
            perfInfo.CommitLimit >= perfInfo.CommitTotal) {
            const auto used = perfInfo.CommitTotal * perfInfo.PageSize;
            const auto limit = perfInfo.CommitLimit * perfInfo.PageSize;
            std::printf(",%zu,%zu,%zu",used,limit,limit-used);
        } else std::printf(",,,");
        std::puts("");
        std::fflush(stdout);
    }
}
