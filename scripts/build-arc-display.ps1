#Requires -Version 7
# SPDX-License-Identifier: GPL-3.0-or-later
# Intel PresentMon API v2.5.1 (MIT), commit 3e06c7dcb922e411bae38503b51ab501be61c37f.
# Use the official IntelPresentMon/PresentMonAPI2/PresentMonAPI.h in -IncludeDir.
param([Parameter(Mandatory)][string]$IncludeDir,[Parameter(Mandatory)][string]$OutDir,
      [switch]$SmallBatchTest)
$ErrorActionPreference='Stop'
$header=Join-Path $IncludeDir 'PresentMonAPI.h'
if((Get-FileHash $header).Hash -ne '2E37E98AA7167EFA012203239B3D9318F9EA5759A5627C5EDEED4C27031FC244'){throw 'Unexpected PresentMon API header'}
$dll='C:\Program Files\Intel\PresentMonSharedService\PresentMonAPI2.dll'
if((Get-FileHash $dll).Hash -ne '0859E22071180AB9074BD1F74B5D380E852DC155E21221D62E393F58F1614C65' -or (Get-AuthenticodeSignature $dll).Status -ne 'Valid'){throw 'Intel PresentMon 2.5.1 DLL not verified'}
if((Get-Service PresentMonSharedService).Status -ne 'Running'){throw 'PresentMon service is not running'}
$vswhere=Join-Path ([Environment]::GetFolderPath('ProgramFilesX86')) 'Microsoft Visual Studio\Installer\vswhere.exe'
$vs=& $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
$inc=(Resolve-Path $IncludeDir).Path
$work=New-Item -ItemType Directory -Path $OutDir
Push-Location $work.FullName
try{
    Import-Module (Join-Path $vs 'Common7\Tools\Microsoft.VisualStudio.DevShell.dll')
    Enter-VsDevShell -VsInstallPath $vs -SkipAutomaticLocation -DevCmdArguments '-no_logo -arch=x64 -host_arch=x64'
    $env:TEMP=$work.FullName
    $env:TMP=$env:TEMP
    $defines=@()
    if($SmallBatchTest){$defines+='/DARC_PM_TEST_SMALL_BATCH'}
    & cl.exe /nologo /std:c++20 /EHsc /W4 /O2 /guard:cf /utf-8 @defines "/I$inc" "$PSScriptRoot\arc-display.cpp" /Fe:ArcDisplay.exe /link /guard:cf
    if($LASTEXITCODE){throw 'compiler'}
    Get-FileHash .\ArcDisplay.exe |ForEach-Object Hash
    & cl.exe /nologo /std:c++20 /EHsc /W4 /O2 /guard:cf /utf-8 "$PSScriptRoot\arc-present-fixture.cpp" /Fe:ArcPresentFixture.exe /link /guard:cf
    if($LASTEXITCODE){throw 'fixture compiler'}
    Get-FileHash .\ArcPresentFixture.exe |ForEach-Object Hash
    & .\ArcDisplay.exe --probe
    if($LASTEXITCODE){throw 'PresentMon probe failed'}
}finally{Pop-Location}
