#Requires -Version 7
# SPDX-License-Identifier: GPL-3.0-or-later
# Run via pwsh -NoProfile -File scripts/test-arc-rtorder.ps1 [-Agility].
# No title, private cache or vendor SDK required beyond the Windows toolchain.
param([switch]$Agility,[string]$Package='out\Arc-DX12-Hung03V-66287b2')
Set-Location (Split-Path -Parent $PSScriptRoot)
[void][IO.Directory]::CreateDirectory("$pwd\out\reports")
$ErrorActionPreference='Stop'
if(Get-Process AkitoXArcCore -ErrorAction SilentlyContinue){throw 'core active'}
$env:LARP_RT_POSITIONS_MB='8'
$env:LARP_RT='hardware'
$env:ARC_MIXED8="$pwd\out\arc-rtorder-mixed8-$(Get-Date -Format yyyyMMddHHmmssfff).dxil"
$dxc='C:\Program Files (x86)\Windows Kits\10\bin\10.0.28000.0\x64\dxc.exe'
& $dxc -T cs_6_5 -D RAY=1 -D MIXED=1 -E trace8 -Fo "$env:ARC_MIXED8" scripts/arc-hung02.hlsl
if($LASTEXITCODE){throw 'DXC'}
if(!$Agility){
    $env:LARP_D3D12_DEBUG='1'
    $log="out/reports/arc-rtorder-debug-$(Get-Date -Format yyyyMMddHHmmss).log"
    $log
    cargo test --locked --offline -j 2 -p larp-gpu --lib arc_b580_rebuild_scratch_and_traverse -- --ignored --nocapture --test-threads=1 2>&1 |Tee-Object $log|Select-Object -Last 25
    if($LASTEXITCODE -or !(Select-String -Path $log -SimpleMatch '1 passed; 0 failed')){throw 'DXR validation'}
    return
}
# Export the same version and relative SDK path as the core in a private test directory.
$pkg=(Resolve-Path -LiteralPath $Package).Path
Remove-Item Env:LARP_D3D12_DEBUG -ErrorAction SilentlyContinue
$hash='70A6D47D335B4A15180544C01A35B84474522A369DC582D85FE057313A3AEAA0'
$stamp=Get-Date -Format yyyyMMddHHmmssfff
$dir=(New-Item -ItemType Directory "out\arc-rtorder-$stamp").FullName
$log="$pwd\out\reports\arc-rtorder-agility-$stamp.log"
$dir;$log
New-Item -ItemType Directory "$dir\D3D12"|Out-Null
Copy-Item "$pkg\D3D12\D3D12Core.dll" "$dir\D3D12"
if((Get-FileHash "$dir\D3D12\D3D12Core.dll").Hash -ne $hash){throw 'Agility pin'}
rustc --edition=2024 --crate-type=lib --emit=obj apps/larp/src/agility.rs -o "$dir\agility.obj"
if($LASTEXITCODE){throw 'agility export'}
cargo rustc --locked --offline --profile test -p larp-gpu --lib -j 2 --message-format=json -- -C "link-arg=$dir\agility.obj" -C 'link-arg=/EXPORT:D3D12SDKVersion,DATA' -C 'link-arg=/EXPORT:D3D12SDKPath,DATA' > "$dir\messages.jsonl"
if($LASTEXITCODE){Get-Content "$dir\messages.jsonl" -Tail 3;throw 'test build'}
$artifact=Get-Content "$dir\messages.jsonl" |ForEach-Object {$_|ConvertFrom-Json}|Where-Object {$_.target.name -eq "larp_gpu" -and $_.executable -and $_.profile.test}
if(!$artifact){throw 'test binary not found'}
Copy-Item -LiteralPath $artifact.executable -Destination "$dir\arc-rtorder.exe"
if(Get-Process AkitoXArcCore -ErrorAction SilentlyContinue){throw 'core active'}
$job=Start-Process -FilePath "$dir\arc-rtorder.exe" -WindowStyle Hidden -ArgumentList 'arc_b580_rebuild_scratch_and_traverse','--ignored','--nocapture','--test-threads=1' -PassThru -RedirectStandardOutput "$dir\test.txt" -RedirectStandardError "$dir\err.txt"
$path=$null
for($i=0;$i -lt 100 -and !$job.HasExited;$i++){
 Start-Sleep -Milliseconds 150
 $job.Refresh()
 $path=($job.Modules|Where-Object ModuleName -eq 'D3D12Core.dll').FileName
 if($path){break}
}
if(!$job.WaitForExit(120000)){throw 'test timeout'}
@("Loaded D3D12Core = $path";Get-Content "$dir\test.txt";Get-Content "$dir\err.txt") |Tee-Object $log
if($path -ne "$dir\D3D12\D3D12Core.dll" -or $job.ExitCode -ne 0 -or !(Select-String -Path $log -SimpleMatch '1 passed; 0 failed') -or !(Select-String -Path $log -SimpleMatch 'words=512')){throw 'Agility test incomplete'}
