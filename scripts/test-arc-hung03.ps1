#Requires -Version 7
# SPDX-License-Identifier: GPL-3.0-or-later
param([switch]$Capture,[switch]$Agility)
$ErrorActionPreference='Stop'
$root=Split-Path -Parent $PSScriptRoot
$build=Join-Path $root 'out\hung03-tests'
$compilerFlags=@()
if($Agility){
    $build=Join-Path $root 'out\hung03-tests-agility'
    $core='D3D12\D3D12Core.dll'
    $src=Join-Path $root "out\Arc-DX12-Hung03-ea0adcc\$core"
    if(!(Test-Path -LiteralPath $src)){ $src=Join-Path $root "out\Arc-DX12\$core" }
    $pin='70A6D47D335B4A15180544C01A35B84474522A369DC582D85FE057313A3AEAA0'
    if((Get-FileHash -LiteralPath $src).Hash -ne $pin){throw 'Agility source hash'}
    [IO.Directory]::CreateDirectory("$build\D3D12")|Out-Null
    if(!(Test-Path -LiteralPath "$build\$core")){[IO.File]::Copy($src,"$build\$core",$false)}
    if((Get-FileHash -LiteralPath "$build\$core").Hash -ne $pin){throw 'Agility test hash'}
    $compilerFlags=@('/DARC_AGILITY')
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
    & $dxc -T cs_6_5 -E fill -Fo fill.dxil "$PSScriptRoot\arc-hung02.hlsl"
    if($LASTEXITCODE){throw "DXC"}
    & cl.exe @compilerFlags /nologo /std:c++20 /O2 /EHsc /utf-8 /W4 /WX /Fe:arc-hung03.exe "$PSScriptRoot\arc-hung03.cpp" d3d12.lib dxgi.lib
    if($LASTEXITCODE){throw 'MSVC'}
    if($Capture){
        $dst=Join-Path $root ('out\reports\arc-hung03-capture-'+(Get-Date -Format yyyyMMdd-HHmmssfff)+'.log')
        $unverified=0
        foreach($n in 197,198){
            foreach($m in 'hw','compute'){
                & .\arc-hung03.exe $m $n capture 2>&1 | Tee-Object -FilePath $dst -Append
                if($LASTEXITCODE -eq 3){$unverified++;continue}
                if($LASTEXITCODE){throw "DRED capture failed for $m $n"}
            }
        }
        $dst
        if($unverified){Write-Warning "DRED mapping unverified in $unverified cases";exit 3}
        return
    }
    $dst=Join-Path $root ('out\reports\arc-hung03-dispatch-'+(Get-Date -Format yyyyMMdd-HHmmssfff)+'.csv')
    'runtime,pass,mode,operations,markers,words,replays,record_ms,min_gpu_ms,median_gpu_ms,max_gpu_ms'|Out-File -LiteralPath $dst -NoClobber
    $modes=@('off','crumbs','faults','hw','compute')
    # The redistributable ships D3D12Core alone. Run SDKLayers on the OS runtime.
    $passes=@('debug','forward','reverse')
    if($Agility){$passes=@('forward','reverse');Write-Warning 'Agility performance passes only. Debug layer uses the system runtime.'}
    foreach($pass in $passes){
        if($pass -eq 'reverse'){[Array]::Reverse($modes)}
        $flags=@()
        if($pass -eq 'debug'){$flags=@('debug')}
        foreach($n in 197,198){
            foreach($m in $modes){
                $row=& .\arc-hung03.exe $m $n @flags
                if($LASTEXITCODE -or $row -notlike "$m,$n,*"){throw "check $m $n"}
                "$(if($Agility){'agility'}else{'system'}),$pass,$row" |Add-Content $dst
            }
        }
    }
    $dst
}finally{Pop-Location}
