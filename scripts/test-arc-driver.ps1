#Requires -Version 7
# SPDX-License-Identifier: GPL-3.0-or-later
$ErrorActionPreference='Stop'
$root=Split-Path $PSScriptRoot -Parent
$stamp=Get-Date -Format yyyyMMdd-HHmmssfff
$build="$root\out\driver-$stamp"
$dst="$root\out\reports\arc-driver-$stamp.csv"
$source="$root\out\hung02-tests"
if(!(Test-Path "$source\arcperm.dxil") -and (Test-Path "$root\out\tools\Driver9261\arcperm.dxil")){
    $source="$root\out\tools\Driver9261"
}
$agility="$root\out\Arc-DX12-Hung03-ea0adcc\D3D12\D3D12Core.dll"
if(!(Test-Path -LiteralPath $agility)){$agility="$root\out\Arc-DX12\D3D12\D3D12Core.dll"}
$pin='70A6D47D335B4A15180544C01A35B84474522A369DC582D85FE057313A3AEAA0'
if((Get-FileHash -LiteralPath $agility).Hash -ne $pin){throw 'Agility source hash'}
$vswhere='C:\Program Files (x86)\Microsoft Visual Studio\Installer\vswhere.exe'
$vs=& $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
$adapter=@(Get-CimInstance Win32_VideoController|Where-Object PNPDeviceID -like '*VEN_8086&DEV_E20B*')
if($adapter.Count -ne 1){throw 'Expected exactly one B580'}
$driver=$adapter[0].DriverVersion
function Get-ArcDriverIdentity {
    $key=(Get-ItemProperty -LiteralPath "HKLM:\SYSTEM\CurrentControlSet\Enum\$($adapter[0].PNPDeviceID)").Driver
    $values=Get-ItemProperty -LiteralPath "HKLM:\SYSTEM\CurrentControlSet\Control\Class\$key"
    $inf=(Get-FileHash -LiteralPath "$env:windir\INF\$($values.InfPath)").Hash
    if($values.DriverVersion -ne $driver){throw 'Driver version changed'}
    "$($values.WhqlSignedDriver),$inf"
}
$identity=Get-ArcDriverIdentity
$hashes=@{}
New-Item -ItemType Directory -Path "$build\D3D12"|Out-Null
[IO.Directory]::CreateDirectory("$root\out\reports")|Out-Null
[IO.File]::Copy($agility,"$build\D3D12\D3D12Core.dll",$false)
if((Get-FileHash "$build\D3D12\D3D12Core.dll").Hash -ne $pin){throw 'Agility test hash'}
foreach($s in 'fill','lds','swap4','swapbytes','swapbytesOd','permute','swap16','swaplds','arcperm'){
    if(!(Test-Path "$source\$s.dxil")){throw 'Generate local test DXIL first with test-arc-hung02.ps1 -XeOnly'}
    [IO.File]::Copy("$source\$s.dxil","$build\$s.dxil",$false)
    $hashes[$s]=(Get-FileHash "$build\$s.dxil").Hash
}
Push-Location $build
try{
    Import-Module (Join-Path $vs 'Common7\Tools\Microsoft.VisualStudio.DevShell.dll')
    Enter-VsDevShell -VsInstallPath $vs -SkipAutomaticLocation -DevCmdArguments '-no_logo -arch=x64 -host_arch=x64'
    'runtime,adapter,id,shader,words,wrong,unwritten,first,expected,actual,removed_reason,dxil_sha256,b580_driver,b580_whql,b580_inf_sha256'|Out-File -LiteralPath $dst -NoClobber
    $failures=0
    foreach($runtime in 'system','agility620'){
        $flags=@()
        if($runtime -eq 'agility620'){$flags=@('/DARC_AGILITY')}
        & cl.exe @flags /nologo /std:c++20 /O2 /EHsc /utf-8 /W4 /WX "/Fe:$runtime.exe" "$PSScriptRoot\arc-driver.cpp" d3d12.lib dxgi.lib
        if($LASTEXITCODE){throw 'MSVC'}
        foreach($target in 'warp','b580'){
            $lines=@(& ".\$runtime.exe" $target)
            $status=$LASTEXITCODE
            if($status -notin 0,4 -or $lines.Count -ne $hashes.Count){throw "Driver test incomplete $runtime $target $status"}
            if((Get-ArcDriverIdentity) -ne $identity){throw 'Driver changed during comparison'}
            $seen=@{}
            foreach($row in $lines){
                $f=$row.Split(',')
                $s=$f[3]
                if($f.Count -ne 11 -or $f[0] -ne $runtime -or $f[1] -ne $target -or $seen[$s] -or !$hashes[$s] -or $hashes[$s] -ne (Get-FileHash "$s.dxil").Hash){throw 'Test identity mismatch'}
                $seen[$s]=$true
                "$row,$($hashes[$s]),$driver,$identity"|Add-Content -LiteralPath $dst
                if($f[5] -ne '0' -or $f[6] -ne '0' -or $f[10] -ne '00000000'){$row;$failures++}
            }
        }
    }
    $dst
    if($failures){Write-Warning "CPU oracle mismatch in $failures rows";exit 4}
}finally{Pop-Location}
