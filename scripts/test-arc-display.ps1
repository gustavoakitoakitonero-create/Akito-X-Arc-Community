#Requires -Version 7
# SPDX-License-Identifier: GPL-3.0-or-later
# Validate a middle interval against the fixture's own QPC markers. Use
# newly built binaries and unique output folders. Never edits the service.
param([Parameter(Mandatory)][string]$BinDir,[Parameter(Mandatory)][string]$NewDir)
$ErrorActionPreference='Stop'
$dir=New-Item -ItemType Directory -Path $NewDir
$bin=(Resolve-Path -LiteralPath $BinDir).Path
$fixture=Join-Path $dir.FullName 'fixture.csv'
$display=Join-Path $dir.FullName 'present.csv'
$p=Start-Process -FilePath "$bin/ArcPresentFixture.exe" -WorkingDirectory $bin -WindowStyle Hidden -RedirectStandardOutput $fixture -PassThru
& "$bin/ArcDisplay.exe" $p.Id 17 $display 2> "$dir/api.log"
$code=$LASTEXITCODE
if(!$p.WaitForExit(16000) -or $p.ExitCode -ne 0 -or $code -ne 0){throw 'Incomplete capture'}
$source=@(Import-Csv $fixture -Header n,qpc,status)
$records=Get-Content $display
if ($records[0] -ne "# pid,$($p.Id)" -or $records[-1] -notmatch '^# end,'){throw 'Wrong or incomplete session'}
$events=@($records[2..($records.Length-2)]|ConvertFrom-Csv)
if($source.Count -ne 210 -or $events.Count -lt 208){throw 'Insufficient coverage'}
$hz=[long]($records[1].Split(',')[-1])
if($hz -ne [Diagnostics.Stopwatch]::Frequency){throw 'Wrong QPC frequency'}
$index=0
$prev=-1
$max=0
foreach($e in $events) {
    $q=[long]$e.qpc
    while($index+1 -lt $source.Count -and [long]$source[$index+1].qpc -le $q){$index++}
    $dt=$q-[long]$source[$index].qpc
    if($dt -lt 0 -or $dt -ge $hz/100 -or [int]$source[$index].n -ne $index -or
       [int]$source[$index].status -ne 0 -or ($prev -ge 0 -and $index -ne $prev+1)){
        throw "Unexpected event at $index"
    }
    if($prev -lt 0 -and $index -gt 1){throw 'Initial events missing'}
    $prev=$index
    $max=[Math]::Max([long]$max,$dt)
}
if($prev -lt 208){throw 'Missing tail'}
[pscustomobject]@{pid=$p.Id;events=$events.Count;last=$prev;maxDelayUs=$max*1e6/$hz;discarded=@($events|Where-Object dropped -eq '1').Count}
