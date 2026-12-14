#Requires -Version 7
# SPDX-License-Identifier: GPL-3.0-or-later
$ErrorActionPreference = 'Stop'
$out = Join-Path (Split-Path $PSScriptRoot) 'out'
$stamp = Get-Date -Format yyyyMMdd-HHmmssfff
[void][IO.Directory]::CreateDirectory("$out\reports")
$exe = "$out\arc-read-$stamp.exe"
$log = "$out\reports\arc-read-$stamp.log"
if ((Test-Path -LiteralPath $exe) -or (Test-Path -LiteralPath $log)) { throw 'Existing benchmark' }
rustc --edition 2024 -O "$PSScriptRoot\arc-read-reuse.rs" -o $exe
if ($LASTEXITCODE) { throw 'Reader benchmark failed to compile' }
"SHA256 $((Get-FileHash -LiteralPath $exe).Hash)" | Tee-Object -FilePath $log
foreach ($round in 1..3) {
    "Round $round" | Tee-Object -FilePath $log -Append
    & $exe | Tee-Object -FilePath $log -Append
    if ($LASTEXITCODE) { throw 'Single worker verification failed' }
    & $exe --parallel | Tee-Object -FilePath $log -Append
    if ($LASTEXITCODE) { throw 'Parallel verification failed' }
}
foreach ($mode in 'base','reuse','reuse','base','base','reuse','reuse','base') {
    $spec = [Diagnostics.ProcessStartInfo]::new($exe,"--memory-$mode")
    $spec.UseShellExecute = $false
    $spec.CreateNoWindow = $true
    $spec.RedirectStandardOutput = $true
    $p = [Diagnostics.Process]::Start($spec)
    try {
        $read = $p.StandardOutput.ReadLineAsync()
        if (!$read.Wait(10000) -or $read.Result -ne "idle mode=$([int]($mode -eq 'reuse'))") { throw 'No idle window' }
        $p.Refresh()
        $sample = "mode=$mode working_bytes=$($p.WorkingSet64) private_bytes=$($p.PrivateMemorySize64)"
        if ($p.HasExited -or !$p.WaitForExit(10000) -or $p.ExitCode) { throw 'Memory verification failed' }
        $sample | Tee-Object -FilePath $log -Append
    } finally { $p.Dispose() }
}
$log
