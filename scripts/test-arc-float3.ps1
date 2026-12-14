#Requires -Version 7
# SPDX-License-Identifier: GPL-3.0-or-later
# Run from a separate pwsh -NoProfile -File process. No system changes.
param([Parameter(Mandatory)][string]$SdkDirectory)
$ErrorActionPreference = 'Stop'
$dir = (Resolve-Path -LiteralPath $SdkDirectory).Path
$expected = @{
    'D3D12Core.dll'='70A6D47D335B4A15180544C01A35B84474522A369DC582D85FE057313A3AEAA0'
    'd3d12SDKLayers.dll'='3140822F550003D322B0A0681E0C40AF7364C561296A1D7EEB96B3258C9CD32D'
}
if (Get-Process -Name AkitoXArcCore -ErrorAction SilentlyContinue) { throw 'Active QA session' }
Push-Location (Split-Path $PSScriptRoot -Parent)
try {
    $id="arc-float3-$(Get-Date -Format yyyyMMdd-HHmmssfff)-$PID"
    $stage = Join-Path $PWD "out/qa/$id"
    $log = Join-Path $PWD "out/reports/$id"
    New-Item -ItemType Directory -Path "$stage/D3D12" | Out-Null
    [void][IO.Directory]::CreateDirectory((Split-Path $log))
    foreach ($file in $expected.Keys) {
        $dst = "$stage/D3D12/$file"
        [IO.File]::Copy((Join-Path $dir $file), $dst, $false)
        if ((Get-FileHash -LiteralPath $dst).Hash -ne $expected[$file]) { throw "SDK mismatch $file" }
    }
    $env:LARP_RT='off'
    $env:LARP_ARC_FLOAT3_BYTES='1'
    $env:LARP_HEAP_DIRECT='0'
    $env:LARP_D3D12_DEBUG='1'
    cargo rustc --offline --locked -j 8 -p larp-gpu --profile test --tests --message-format=json -- -C link-arg=/EXPORT:D3D12SDKVersion,DATA -C link-arg=/EXPORT:D3D12SDKPath,DATA > "$log.jsonl" 2> "$log.build.log"
    if ($LASTEXITCODE) { throw "See $log.jsonl and $log.build.log" }
    $exe = @(Get-Content "$log.jsonl" | ConvertFrom-Json | Where-Object { $_.executable -and $_.target.name -eq 'larp_gpu' })
    if ($exe.Count -ne 1) { throw 'Expected a unique GPU test executable' }
    [IO.File]::Copy($exe[0].executable, "$stage/test.exe", $false)
    & "$stage/test.exe" 'shadow::arc_float3::arc_b580_float3_byte_readback' --exact --ignored --nocapture *> "$log.log"
    $exit = $LASTEXITCODE
    Get-Content "$log.log"
    if ($exit -or !(Select-String -LiteralPath "$log.log" -SimpleMatch 'B580 float3 reads=18 words=972 messages=0' -Quiet)) { throw "Incomplete readback $log.log" }
} finally {
    Pop-Location
}
