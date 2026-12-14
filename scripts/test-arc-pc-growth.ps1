# SPDX-License-Identifier: GPL-3.0-or-later
# Run in a separate pwsh -NoProfile -File process. Set CARGO_TARGET_DIR externally.
[CmdletBinding()]
param([string]$ReadLog)
$ErrorActionPreference = 'Stop'

function Read-ArcMatrix([string]$Path) {
    $lines = Get-Content -LiteralPath $Path
    $rows = @()
    $sequence = foreach ($kind in 'upload','shared','readback') {
        foreach ($flag in 0,1,1,0) { "kind=$kind grow=$flag" }
    }
    $current = $null
    foreach ($line in $lines) {
        if ($line -match '^kind=') {
            if ($current -or $line -ne $sequence[$rows.Count]) { throw "Unexpected test order $line" }
            $current = $line
        } elseif ($line -match 'arc_burst kind=(\w+) count=12 heaps=(\d+) bytes=(\d+) used=786432 private_delta=(-?\d+) max_us=(\d+) idle=1 messages=0$') {
            if (!$current -or !$current.StartsWith("kind=$($Matches[1].ToLowerInvariant()) ")) { throw 'Matrix mismatch' }
            $rows += [pscustomobject]@{
                Kind=$Matches[1]; Grow=[int]$current.Substring($current.Length-1)
                Heaps=[int]$Matches[2]; Bytes=[long]$Matches[3]; PrivateDelta=[long]$Matches[4]; MaxUs=[long]$Matches[5]
            }
            $current = $null
        }
    }
    if ($current -or $rows.Count -ne 12 -or
        @($lines -match '^test result: ok\. 1 passed; 0 failed;').Count -ne 14 -or
        @($lines -match 'arc_fallback elapsed_us=\d+ messages=0$').Count -ne 1 -or
        @($lines -match '^PC heaps 67108864 bytes each, held, reused and retired once').Count -ne 1 -or
        @($lines -match '^PC heaps 134217728 bytes each, held, reused and retired once').Count -ne 1) {
        throw "Incomplete B580 run $Path"
    }
    $rows
}

if ($ReadLog) { Read-ArcMatrix $ReadLog; return }
Push-Location (Join-Path $PSScriptRoot '..')
$keys = 'LARP_D3D12_DEBUG','ARC_TEST_PC_KIND','LARP_ARC_PC_GROW','LARP_ARC_PC_SPARES'
$previous = @{}
foreach ($key in $keys) { $previous[$key] = [Environment]::GetEnvironmentVariable($key) }
try {
    $env:LARP_ARC_PC_SPARES = $null
    [void][IO.Directory]::CreateDirectory((Join-Path $PWD 'out/reports'))
    if(Get-Process AkitoXArcCore -ErrorAction SilentlyContinue){throw 'active QA'}
    $env:LARP_D3D12_DEBUG='1'
    $log="out/reports/arc-burst-$(Get-Date -Format yyyyMMdd-HHmmss-fff)-$PID.log"
    if(Test-Path $log){throw 'exists'}
    function Invoke-ArcBurstTest([string]$test) {
     cargo test --offline --locked -j 8 -p larp-gpu --lib $test -- --ignored --nocapture --test-threads=1 *>> $log
     if($LASTEXITCODE){Get-Content $log -Tail 16;throw $test}
    }
    foreach ($kind in 'upload','shared','readback') {
     $env:ARC_TEST_PC_KIND=$kind
     foreach ($value in '0','1','1','0'){
      $env:LARP_ARC_PC_GROW=$value
      "kind=$kind grow=$value" |Out-File $log -Append
      Invoke-ArcBurstTest arc_b580_concurrent_upload
     }
    }
    $env:LARP_ARC_PC_GROW='1'
    Invoke-ArcBurstTest arc_b580_pending_growth_falls_back
    Invoke-ArcBurstTest arc_b580_pc_spares
    Read-ArcMatrix $log
} finally {
    foreach ($key in $keys) { [Environment]::SetEnvironmentVariable($key, $previous[$key]) }
    Pop-Location
}
