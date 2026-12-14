#Requires -Version 7
# SPDX-License-Identifier: GPL-3.0-or-later
param([ValidateRange(1,5)][int]$Rounds=2,[switch]$DebugOnly,[switch]$InlineOnly,[switch]$XeOnly,[ValidateSet('swap4','swapbytes','perm')][string]$ReproPermutation)
$ErrorActionPreference='Stop'
$root=Split-Path -Parent $PSScriptRoot
$build=Join-Path $root 'out\hung02-tests'
[IO.Directory]::CreateDirectory($build)|Out-Null
$vswhere=Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
$vs=& $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
[IO.Directory]::CreateDirectory((Join-Path $root 'out\reports'))|Out-Null
if($XeOnly -and $ReproPermutation){throw 'Select either the regression or a standalone reproducer'}
if($XeOnly){
    $previous=$env:ARC_PROBE_DIR
    Push-Location $root
    try {
        $env:ARC_PROBE_DIR=$build
        cargo test --offline --locked -p larp-shader --lib -j 2 arc_permute_shader -- --ignored --nocapture
        if($LASTEXITCODE -or !(Test-Path -LiteralPath (Join-Path $build 'arcperm.dxil'))){throw 'Arc DXIL'}
    } finally { $env:ARC_PROBE_DIR=$previous;Pop-Location }
}
Push-Location $build
try {
    Import-Module (Join-Path $vs 'Common7\Tools\Microsoft.VisualStudio.DevShell.dll')
    Enter-VsDevShell -VsInstallPath $vs -SkipAutomaticLocation -DevCmdArguments '-no_logo -arch=x64 -host_arch=x64'
    $dxc=Join-Path ${env:ProgramFiles(x86)} 'Windows Kits\10\bin\10.0.28000.0\x64\dxc.exe'
    if($InlineOnly){
        if($XeOnly -or $ReproPermutation){throw 'Select one suite'}
        & $dxc -T cs_6_5 -D RAY=1 -D MIXED=1 -E trace8 -Fo mixed8.dxil "$PSScriptRoot\arc-hung02.hlsl"
        if($LASTEXITCODE){throw 'DXC mixed8'}
        foreach($s in 'trace8','consume32'){
            & $dxc -T cs_6_5 -D RAY=1 -E $s -Fo "$s.dxil" "$PSScriptRoot\arc-hung02.hlsl"
            if($LASTEXITCODE){throw "DXC $s"}
        }
        & cl.exe /nologo /std:c++20 /O2 /EHsc /utf-8 /W4 /WX /Fe:arc-inline.exe "$PSScriptRoot\arc-hung02.cpp" d3d12.lib dxgi.lib
        if($LASTEXITCODE){throw 'MSVC'}
        $flags=@()
        if($DebugOnly){$flags=@('debug');$Rounds=1}
        foreach($round in 1..$Rounds){
            foreach($mode in 'trace8direct','trace8','trace8empty','mixed8','mixed8empty'){
                $result=& .\arc-inline.exe $mode @flags
                if($LASTEXITCODE -or $result -notmatch 'verified=32'){throw "DXR $mode failed"}
                "$round $mode $result"
            }
        }
        return
    }
    foreach($s in 'tri','shade','fill','ray','permute','masked','lds','swap4','swapbytes','swap16','swaplds','swapbytesOd'){
        $profile=@{tri='vs_6_5';fill='cs_6_5';shade='ps_6_5';ray='ps_6_5';permute='cs_6_5';masked='ps_6_5';lds='cs_6_5';swap4='cs_6_5';swapbytes='cs_6_5';swap16='cs_6_5';swaplds='cs_6_5';swapbytesOd='cs_6_5'}[$s]
        $entry=if($s -eq 'ray'){'shade'}else{$s}
        $argList=if($s -eq 'ray'){@('-D','RAY=1')}else{@()}
        if($s -eq 'swapbytesOd'){$argList=@('-Od');$entry='swapbytes'}
        & $dxc -T $profile -E $entry @argList -Fo "$s.dxil" "$PSScriptRoot\arc-hung02.hlsl"
        if($LASTEXITCODE){throw "DXC $s"}
    }
    & cl.exe /nologo /std:c++20 /O2 /EHsc /utf-8 /W4 /WX /Fe:arc-hung02.exe "$PSScriptRoot\arc-hung02.cpp" d3d12.lib dxgi.lib
    if($LASTEXITCODE){throw 'MSVC'}
    $group=if($DebugOnly){'debug'}else{'matrix'}
    $dst=Join-Path $root ('out\reports\arc-hung02-'+$group+'-'+(Get-Date -Format 'yyyyMMdd-HHmmssfff')+'.csv')
    'round,mode,draw_calls,pso_requests,lists,verified_pixels,dxr_tier,pso_cpu_ms,record_cpu_ms,submit_wait_cpu_ms,as_record_ms,slowest_list,slowest_list_ms,gpu_ms'|Out-File $dst -NoClobber
    [string[]]$modes='base','dred','async','cpuwait','retire','lazy','split','heaps','indirect','ray'
    if($XeOnly){$modes='base','mask1','mask0','d16','d32','lds','swap16','swaplds','swapbytesOd'}
    if($XeOnly){$modes+='arcperm'}
    if($ReproPermutation){$modes=@($ReproPermutation)}
    $flags=@()
    if($DebugOnly){$flags=@('debug');$Rounds=1}
    foreach($round in 1..$Rounds){
        foreach($mode in $modes){
            $line=& .\arc-hung02.exe $mode @flags
            if($LASTEXITCODE -or $line -notmatch "^$mode,9937,209,32,10240,"){throw "Invalid run $mode ($LASTEXITCODE)"}
            "$round,$line" |Add-Content $dst
            "$round,$line"
        }
        [Array]::Reverse($modes)
    }
    $dst
} finally { Pop-Location }
