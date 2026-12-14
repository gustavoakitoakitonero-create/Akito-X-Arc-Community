# SPDX-License-Identifier: GPL-3.0-or-later
# Only for the disposable, isolated story QA child started by the caller.
# Never attach to an existing title or discover a process by name.
. "$PSScriptRoot/arc-pipeline-quiet.ps1"
if (-not ('ArcStoryMemory' -as [type])) {
 Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
using System.Threading;
public sealed class ArcStoryMemory : IDisposable {
    // Same counters as arc-telemetry.cpp. Keep the first alarm even while
    // PowerShell is waiting on a slow filesystem or reading the log.
    [StructLayout(LayoutKind.Sequential)]
    private struct Info {
        public uint size;
        public UIntPtr total, limit, peak, ram, available, cache;
        public UIntPtr kernel, paged, nonpaged, pageSize;
        public uint handles, processes, threads;
    }
    [DllImport("psapi.dll", SetLastError=true)]
    private static extern bool GetPerformanceInfo(out Info info, uint bytes);
    private readonly Timer timer;
    private string first;
    public string Alarm { get { return Volatile.Read(ref first); } }
    public ArcStoryMemory() {
        Sample(null);
        timer = new Timer(Sample, null, 50, 50);
    }
    public static string Check(ulong commitBytes, ulong availableBytes) {
        if (commitBytes >= (4UL<<30) && availableBytes >= (3UL<<30)) return null;
        return "low headroom free_commit_bytes="+commitBytes+" physical_bytes="+availableBytes;
    }
    private void Sample(object unused) {
        if (Alarm != null) return;
        Info p;
        string why;
        if (!GetPerformanceInfo(out p, (uint)Marshal.SizeOf(typeof(Info))) ||
            p.pageSize.ToUInt64()==0 || p.limit.ToUInt64()<p.total.ToUInt64()) {
            why="system memory sample unavailable";
        } else {
            ulong page=p.pageSize.ToUInt64();
            why=Check((p.limit.ToUInt64()-p.total.ToUInt64())*page,p.available.ToUInt64()*page);
        }
        if (why!=null) Interlocked.CompareExchange(ref first,why,null);
    }
    public void Dispose() { timer.Dispose(); }
}
'@
}
function Wait-ArcStoryChild {
 param([Parameter(Mandatory)][Diagnostics.Process]$Child,
       [Parameter(Mandatory)][string]$Session)
 $p=$Child
 if (!$p.StartInfo.RedirectStandardError -or !$p.StartInfo.RedirectStandardOutput -or
     $p.StartInfo.Environment['LARP_DATA_DIR'] -ne "$session\data" -or
     $p.StartInfo.Environment['LARP_HITCH_MS'] -ne '1' -or
     $p.StartInfo.Environment['LARP_CAPTURE'] -ne "$session\captures") { throw 'Requires isolated QA child and per-frame diagnostic log' }
 $timer=[Diagnostics.Stopwatch]::StartNew()
 $reason=$null
 $checkAt=0
 $pairVerified=$false
 $tgsmVerified=$false
 $quietStarted=$false
 $monitor=[ArcStoryMemory]::new()
 try {
 while(!$p.WaitForExit(50)){
    if($monitor.Alarm -or $timer.Elapsed.TotalSeconds -ge $checkAt) {
      $checkAt=$timer.Elapsed.TotalSeconds+0.35
      $p.Refresh()
      if($p.HasExited){break}
      if ($monitor.Alarm) {
        $reason=$monitor.Alarm
      } elseif ([IO.DriveInfo]::new('C').AvailableFreeSpace -lt 4GB -or $p.PrivateMemorySize64 -gt 26gb) {
        $reason="low disk space or private cap reached private_bytes=$($p.PrivateMemorySize64)"
      }
      if(!$reason){
       $signal=Get-ChildItem "$session\data\arc-removal-*.log" -ErrorAction SilentlyContinue|Select-Object -First 1
       if($signal -and $signal.Length -gt 60 -and (Select-String -LiteralPath $signal.FullName -Pattern '^end unix_ms=' -Quiet)){
        $reason='device removal notification completed'
       }
      }
      if(!$reason -and $timer.Elapsed.TotalSeconds -gt 454){$reason='end of bounded story test'}
      if(!$reason -and (Test-Path -LiteralPath "$session\captures\frame-3640.png")){
          $from=(Get-Item "$session\captures\frame-3640.png").LastWriteTimeUtc
          if(([datetime]::UtcNow - $from).TotalSeconds -gt 280){$reason='280 seconds after capture 3640'}
      }
      if(!$reason -and (Test-Path -LiteralPath "$session\captures\frame-15500.png")){$reason='secondary ceiling 15500 or 280 seconds, whichever first'}
      if(!$reason -and !$tgsmVerified -and (Test-Path -LiteralPath "$session\captures\frame-2048.png")){
        $tgsmVerified=Select-String -SimpleMatch -LiteralPath "$session\core.log" -Pattern 'B580: TGSM fences for unsplit compute LDS enabled' -Quiet
        if(!$tgsmVerified){$reason='no confirmed TGSM gate during startup'}
      }
      if(!$reason -and !$pairVerified -and (Test-Path -LiteralPath "$session\captures\frame-2048.png")){
        $state=Get-ArcGridState -Log "$session\core.log"
        if($state -eq 'invalid'){$reason='invalid grid PS binding'}
        if($state -eq 'ready'){$pairVerified=$true}
      }
      if($reason){
        $reason=Resolve-ArcTimedStop -Log "$session\core.log" -Reason $reason
        if(!$reason -and !$quietStarted){
          $quietStarted=$true
          "waiting on pipeline activity $([datetime]::UtcNow.ToString('o'))" | Out-File "$session\cooldown.log" -NoClobber
        }
      }
      if($monitor.Alarm){$reason=$monitor.Alarm}
      if($reason) {
        "guard utc=$([datetime]::UtcNow.ToString('o')) $reason" | Out-File "$session\guard.log" -NoClobber
        if(!$p.HasExited){$p.Kill(); $p.WaitForExit()}
        break
      }
    }
 }
 } finally { $monitor.Dispose() }
}
