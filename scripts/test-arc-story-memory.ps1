# SPDX-License-Identifier: GPL-3.0-or-later
# No memory pressure or live title necessary. Optional replay of the raw sampler.
param([string[]]$Replay=@())
$ErrorActionPreference='Stop'
. "$PSScriptRoot/arc-wait-story.ps1"
if([ArcStoryMemory]::Check(4GB,3GB)){throw 'inclusive margins rejected'}
foreach ($why in @([ArcStoryMemory]::Check((4GB-1),3GB),[ArcStoryMemory]::Check(4GB,(3GB-1)))) {
    if(!$why -or (Resolve-ArcTimedStop -Log 'unused' -Reason $why) -ne $why){throw 'alarm suppressed'}
}
$watch=[ArcStoryMemory]::new()
try {
    Start-Sleep -Milliseconds 220
    if($watch.Alarm -eq 'system memory sample unavailable'){throw $watch.Alarm}
    "live alarm=$($watch.Alarm)"
} finally { $watch.Dispose() }
foreach($file in $Replay) {
    $n=0
    $first=$null
    $total=0
    foreach($row in Import-Csv -LiteralPath $file) {
        if(!$row.elapsed_ms -or !$row.system_commit_headroom_bytes -or !$row.ram_available_bytes){throw 'incomplete row'}
        $total++
        $reason=[ArcStoryMemory]::Check([uint64]$row.system_commit_headroom_bytes,[uint64]$row.ram_available_bytes)
        if($reason) {
            if((Resolve-ArcTimedStop -Log 'unused' -Reason $reason) -ne $reason){throw 'alarm delayed'}
            if(!$n){$first=$row.elapsed_ms}
            $n++
        }
    }
    if(!$total){throw 'empty replay'}
    "$(Split-Path $file -Leaf) rows=$total alarms=$n first_ms=$first"
}
