#Requires -Version 7
# SPDX-License-Identifier: GPL-3.0-or-later
param([switch]$B580)
$ErrorActionPreference='Stop'
$root=Split-Path -Parent $PSScriptRoot
$build=Join-Path $root ('out\null-uav-'+(Get-Date -Format yyyyMMdd-HHmmssfff))
[IO.Directory]::CreateDirectory($build)|Out-Null
$vswhere=Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
$vs=& $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
Push-Location $build
try{
    Import-Module (Join-Path $vs 'Common7\Tools\Microsoft.VisualStudio.DevShell.dll')
    Enter-VsDevShell -VsInstallPath $vs -SkipAutomaticLocation -DevCmdArguments '-no_logo -arch=x64 -host_arch=x64'
    $dxc=Join-Path ${env:ProgramFiles(x86)} 'Windows Kits\10\bin\10.0.28000.0\x64\dxc.exe'
    & $dxc -T cs_6_5 -E main -Fo arc-null-uav.dxil "$PSScriptRoot\arc-null-uav.hlsl"
    if($LASTEXITCODE){throw 'DXC'}
    & cl.exe /nologo /std:c++20 /O2 /EHsc /utf-8 /W4 /WX /Fe:arc-null-uav.exe "$PSScriptRoot\arc-null-uav.cpp" d3d12.lib dxgi.lib
    if($LASTEXITCODE){throw 'MSVC'}
    & .\arc-null-uav.exe warp raw
    if($LASTEXITCODE){throw 'WARP raw'}
    if($B580){
        & .\arc-null-uav.exe b580 raw
        if($LASTEXITCODE){throw 'B580 raw'}
    }
    & .\arc-null-uav.exe warp typed
    if($LASTEXITCODE){throw 'WARP typed'}
} finally {Pop-Location}
