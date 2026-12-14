#Requires -Version 7
# SPDX-License-Identifier: GPL-3.0-or-later
param([switch]$B580,[switch]$WarpMismatch)
$ErrorActionPreference='Stop'
$root=Split-Path -Parent $PSScriptRoot
$build=Join-Path $root ('out\cluster-srv-'+(Get-Date -Format yyyyMMdd-HHmmssfff))
[IO.Directory]::CreateDirectory($build)|Out-Null
$vswhere=Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
$vs=& $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
Push-Location $build
try{
    Import-Module (Join-Path $vs 'Common7\Tools\Microsoft.VisualStudio.DevShell.dll')
    Enter-VsDevShell -VsInstallPath $vs -SkipAutomaticLocation -DevCmdArguments '-no_logo -arch=x64 -host_arch=x64'
    $dxc=Join-Path ${env:ProgramFiles(x86)} 'Windows Kits\10\bin\10.0.28000.0\x64\dxc.exe'
    foreach($variant in 'uint','uint4','float4'){
        $macro=$variant.ToUpperInvariant()+'_VARIANT=1'
        & $dxc -T cs_6_6 -E main -D $macro -Fo "arc-cluster-$variant.dxil" "$PSScriptRoot\arc-cluster.hlsl"
        if($LASTEXITCODE){throw 'DXC'}
    }
    & cl.exe /nologo /std:c++20 /O2 /EHsc /utf-8 /W4 /WX /Fe:arc-cluster.exe "$PSScriptRoot\arc-cluster.cpp" d3d12.lib dxgi.lib
    if($LASTEXITCODE){throw 'MSVC'}
    foreach($variant in 'uint','uint4','float4'){
        & .\arc-cluster.exe warp $variant
        if($LASTEXITCODE){throw "WARP $variant"}
        if($B580){
            & .\arc-cluster.exe b580 $variant
            if($LASTEXITCODE){throw "B580 $variant"}
        }
    }
    if($WarpMismatch){
        & .\arc-cluster.exe warp mismatch
        if($LASTEXITCODE){throw 'WARP mismatch'}
    }
} finally {Pop-Location}
