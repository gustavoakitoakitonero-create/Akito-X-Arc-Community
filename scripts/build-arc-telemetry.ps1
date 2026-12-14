#Requires -Version 7
param([switch]$IntelEnergy, [switch]$Check, [switch]$CommitOnly, [switch]$Offload,[string]$NewToolsDir)
if ($Offload -and !$IntelEnergy) {throw 'Use -Offload with -IntelEnergy'}
if ($CommitOnly -and ($IntelEnergy -or $Check)) { throw 'Commit-only mode has no GPU counters' }
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$dir = Join-Path $root 'out\tools'
if($NewToolsDir){$dir=(New-Item -ItemType Directory -Path $NewToolsDir).FullName}
[IO.Directory]::CreateDirectory($dir) | Out-Null
$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
$vs = & $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
if (!$vs) { throw 'MSVC x64 not found' }
$extra = @()
if ($IntelEnergy) {
    $ig = Join-Path $root 'out\igcl'
    $expected = @{
        'igcl_api.h'='8A60349AC2C5CBBC24DCFD68529881C07BFF4CCC28327A4EA4221E807AF37C26'
        'LICENSE'='9F639077F02F8F38546B76CBE44B678142F51045FFB11318E4252D07E247B079'
        'License.txt'='A294067C552F4B1298C7CA0EA6DC1626F18E0F40FE7651F775731CF66C9CB0DE'
    }
    foreach ($file in $expected.Keys) {
        if ((Get-FileHash -LiteralPath (Join-Path $ig $file)).Hash -ne $expected[$file]) {
            throw "Expected official Intel IGCL revision 1db55c364b15649427a71a05d950ab9c1eaf9a07 for $file"
        }
    }
    $dll = Join-Path $env:SystemRoot 'System32\ControlLib.dll'
    if ((Get-AuthenticodeSignature -LiteralPath $dll).Status -ne 'Valid') {throw 'Intel loader not verified'}
    $extra = @('/DARC_IGCL',"/I$ig")
}
Push-Location $dir
try {
    Import-Module (Join-Path $vs 'Common7\Tools\Microsoft.VisualStudio.DevShell.dll')
    Enter-VsDevShell -VsInstallPath $vs -SkipAutomaticLocation -DevCmdArguments '-no_logo -arch=x64 -host_arch=x64'
    $tool = if ($IntelEnergy) {'ArcTelemetryIntel-Hung03T.exe'} else {'ArcTelemetry-Hung03T.exe'}
    if ($CommitOnly) { $tool = 'ArcCommit-Story.exe' }
    if ($Offload) {
        $tool = 'ArcTelemetryIntel-Offload.exe'
        $extra += @('/DARC_OFFLOAD')
    }
    if ($Check) {
        $tool = "Check-$tool"
        $extra += @('/DARC_TELEMETRY_CHECK','d3d12.lib')
    }
    & cl.exe /nologo /std:c++20 /EHsc /utf-8 /O2 /W4 /WX "/Fo:$tool.obj" @extra "/Fe:$tool" "$PSScriptRoot\arc-telemetry.cpp" dxgi.lib pdh.lib gdi32.lib psapi.lib
    if ($LASTEXITCODE) {throw 'Telemetry build failed'}
    Get-FileHash -LiteralPath (Join-Path $dir $tool)
} finally {
    Pop-Location
}
