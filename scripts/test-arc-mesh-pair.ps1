#Requires -Version 7
# SPDX-License-Identifier: GPL-3.0-or-later
param([switch]$Agility,[switch]$Indexed,[switch]$Transition,[switch]$Paired)
if($Paired -and !$Transition){throw 'Paired requires Transition'}
$ErrorActionPreference='Stop'
$root=Split-Path -Parent $PSScriptRoot
$build=Join-Path $root 'out\mesh-pair-tests'
$compilerFlags=@()
if($Transition){$build+='-transition'}
if($Agility){
    $build=Join-Path $root 'out\mesh-pair-tests-agility'
    if($Transition){$build+='-transition'}
    if($Paired){$build+='-paired'}
    $core='D3D12\D3D12Core.dll'
    $src=Join-Path $root "out\Arc-DX12-Alloc-acea7d7\$core"
    if(!(Test-Path -LiteralPath $src)){ $src=Join-Path $root "out\Arc-DX12\$core" }
    $pin='70A6D47D335B4A15180544C01A35B84474522A369DC582D85FE057313A3AEAA0'
    if((Get-FileHash -LiteralPath $src).Hash -ne $pin){throw 'Agility source hash'}
    [IO.Directory]::CreateDirectory("$build\D3D12")|Out-Null
    if(!(Test-Path -LiteralPath "$build\$core")){[IO.File]::Copy($src,"$build\$core",$false)}
    if((Get-FileHash -LiteralPath "$build\$core").Hash -ne $pin){throw 'Agility test hash'}
    $compilerFlags=@('/DARC_AGILITY')
}
$meshFlags=@('-T','ms_6_5')
if($Paired){
    if(!$Agility){$build+='-paired'}
    $compilerFlags+='/DARC_PAIRED'
}
if($Transition){$compilerFlags+='/DARC_TRANSITION'}
if($Indexed){
    $compilerFlags+='/DARC_INDEXED'
    $meshFlags=@('-T','ms_6_6','-DARC_INDEXED=1')
}
[IO.Directory]::CreateDirectory($build)|Out-Null
[IO.Directory]::CreateDirectory("$root\out\reports")|Out-Null
$vswhere=Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
$vs=& $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
Push-Location $build
try{
    Import-Module (Join-Path $vs 'Common7\Tools\Microsoft.VisualStudio.DevShell.dll')
    Enter-VsDevShell -VsInstallPath $vs -SkipAutomaticLocation -DevCmdArguments '-no_logo -arch=x64 -host_arch=x64'
    $dxc=Join-Path ${env:ProgramFiles(x86)} 'Windows Kits\10\bin\10.0.28000.0\x64\dxc.exe'
    & $dxc -T cs_6_5 -E fill -Fo fill.dxil "$PSScriptRoot\arc-mesh-pair.hlsl"
    if($LASTEXITCODE){throw "DXC"}
    if($Transition){
        & $dxc -T vs_6_0 -E exitVertex -Fo exit.dxil "$PSScriptRoot\arc-mesh-pair.hlsl"
        if($LASTEXITCODE){throw 'DXC vertex'}
    }
    & cl.exe @compilerFlags /nologo /std:c++20 /O2 /EHsc /utf-8 /W4 /WX /Fe:arc-mesh-pair.exe "$PSScriptRoot\arc-mesh-pair.cpp" d3d12.lib dxgi.lib
    if($LASTEXITCODE){throw 'MSVC'}
    & $dxc @meshFlags -E meshMain -Fo mesh.dxil "$PSScriptRoot\arc-mesh-pair.hlsl"
    if($LASTEXITCODE){throw 'DXC mesh'}
    $dst=Join-Path $root ('out\reports\arc-mesh-pair-'+(Get-Date -Format yyyyMMdd-HHmmssfff)+'.log')
    $modes=if($Agility){@('retail')}else{@('debug','retail')}
    "agility=$Agility indexed=$Indexed transition=$Transition paired=$Paired" | Tee-Object -FilePath $dst
    foreach($mode in $modes) {
        & .\arc-mesh-pair.exe $mode 2>&1|Tee-Object -FilePath $dst -Append
        if($LASTEXITCODE){throw "mesh pair $mode"}
    }
} finally {Pop-Location}
