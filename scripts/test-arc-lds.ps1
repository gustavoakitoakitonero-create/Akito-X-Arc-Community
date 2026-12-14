#Requires -Version 7
# SPDX-License-Identifier: GPL-3.0-or-later
# Build independent compute fixtures with the fork and run through the existing B580 oracle.
$ErrorActionPreference='Stop'
$root=Split-Path $PSScriptRoot -Parent
$old=$env:ARC_PROBE_DIR
Push-Location $root
try {
    $d=New-Item -ItemType Directory -Path "out/reports/arc-tgsm-$(Get-Date -Format yyyyMMdd-HHmmssfff)"
    $env:ARC_PROBE_DIR=$d.FullName
    $d.FullName
    cargo test --offline --locked -p larp-shader --lib arc_lds_shader_pair -- --ignored --nocapture *> "$d/shader.log"
    if($LASTEXITCODE -or !(Select-String -LiteralPath "$d/shader.log" -SimpleMatch '1 passed; 0 failed' -Quiet)){
        Get-Content "$d/shader.log" -Tail 22
        throw 'DXIL emission failed'
    }
    Set-Location $d.FullName
    $vswhere=Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
    $vs=& $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
    Import-Module (Join-Path $vs 'Common7\Tools\Microsoft.VisualStudio.DevShell.dll')
    Enter-VsDevShell -VsInstallPath $vs -SkipAutomaticLocation -DevCmdArguments '-no_logo -arch=x64 -host_arch=x64'
    $dxc=Join-Path ${env:ProgramFiles(x86)} 'Windows Kits\10\bin\10.0.28000.0\x64\dxc.exe'
    foreach($i in 0,1){
        $asm=& $dxc -dumpbin "arclds$i.dxil"
        if($LASTEXITCODE){throw 'cannot inspect DXIL'}
        $asm|Out-File "arclds$i.asm" -NoClobber
        $modes=@($asm | ForEach-Object {if($_ -match 'call void @dx.op.barrier\(i32 80, i32 (\d+)\)'){$Matches[1]}})
        "$i modes=$($modes -join ',')"
        # The optimizer folds a fence immediately covered by the full meeting.
        if(($modes -join ',') -ne @('9','8,8,8,9')[$i]){throw 'unexpected memory ordering'}
    }
    foreach($s in 'tri','shade'){
        $profile=if($s -eq 'tri'){'vs_6_5'}else{'ps_6_5'}
        & $dxc -T $profile -E $s -Fo "$s.dxil" "$PSScriptRoot\arc-hung02.hlsl"
        if($LASTEXITCODE){throw "DXC $s"}
    }
    & cl.exe /nologo /std:c++20 /O2 /EHsc /utf-8 /W4 /WX /Fe:arc-lds.exe "$PSScriptRoot\arc-hung02.cpp" d3d12.lib dxgi.lib
    if($LASTEXITCODE){throw 'MSVC'}
    'round,debug,mode,draw_calls,pso_requests,lists,verified_pixels,dxr_tier,pso_cpu_ms,record_cpu_ms,submit_wait_cpu_ms,as_record_ms,slowest_list,slowest_list_ms,gpu_ms'|Out-File results.csv -NoClobber
    $modes=@('arclds0','arclds1')
    foreach($round in 0..4){
        $flags=@()
        if($round -eq 0){$flags=@('debug')}
        foreach($mode in $modes){
            $line=& .\arc-lds.exe $mode @flags
            if($LASTEXITCODE -or $line -notmatch "^$mode,9937,209,32,10240,"){throw "GPU oracle failed for $mode"}
            "$round,$($round -eq 0),$line"|Add-Content results.csv
        }
        [array]::Reverse($modes)
    }
    Get-Content results.csv
} finally {
    $env:ARC_PROBE_DIR=$old
    Pop-Location
}
