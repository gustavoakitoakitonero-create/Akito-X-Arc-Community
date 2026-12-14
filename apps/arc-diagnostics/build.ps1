#Requires -Version 7
# SPDX-License-Identifier: GPL-3.0-or-later
param([Parameter(Mandatory)][string]$DisplayDir,[Parameter(Mandatory)][string]$OutDir,[Parameter(Mandatory)][string]$ToolsDir)
$ErrorActionPreference='Stop'
$root=(Resolve-Path "$PSScriptRoot/../..").Path
if(Test-Path -LiteralPath $OutDir){throw 'Use uma pasta nova'}
$pm=Join-Path $DisplayDir 'ArcDisplay.exe'
$sensors="$ToolsDir/ArcTelemetryIntel-Offload.exe"
$compiler=(Get-ChildItem "$env:ProgramFiles/dotnet/sdk/*/Roslyn/bincore/csc.dll" |Sort-Object LastWriteTime -Descending | Select-Object -First 1).FullName
$ref="$env:windir/Microsoft.NET/Framework64/v4.0.30319"
if(!$compiler -or !(Test-Path "$ref/System.Windows.Forms.dll")){throw 'SDK .NET e .NET Framework x64 necessários'}
$pmHash=(Get-FileHash $pm).Hash
$hardwareHash=(Get-FileHash $sensors).Hash
$dest=(New-Item -ItemType Directory $OutDir).FullName
Copy-Item -LiteralPath $pm,$sensors -Destination $dest
$exe="$dest/ArcDiagnostico.exe"
$pins="$dest/Pins.cs"
"namespace ArcDiagnostics {internal static class Pins {internal const string Display=""$pmHash"", Telemetry=""$hardwareHash"";}}" | Out-File $pins -NoClobber -Encoding utf8
$refs=@("mscorlib","System","System.Core","System.Drawing","System.Windows.Forms")|ForEach-Object {"/reference:$ref/$_.dll"}
& dotnet $compiler /nologo /noconfig /nostdlib /utf8output /target:winexe /platform:x64 /warnaserror /optimize+ /deterministic "/out:$exe" @refs "$PSScriptRoot/Metrics.cs" "$PSScriptRoot/Session.cs" "$PSScriptRoot/Panel.cs" "$PSScriptRoot/Report.cs" $pins
if($LASTEXITCODE){throw 'Falha de compilação'}
$check=Start-Process -FilePath $exe -ArgumentList '--test' -WindowStyle Hidden -Wait -PassThru
if($check.ExitCode){throw "Testes $($check.ExitCode)"}
if(Test-Path "$PSScriptRoot/README.md"){Copy-Item "$PSScriptRoot/README.md" -Destination $dest}
foreach($license in "$root/LICENSE","$root/out/igcl/LICENSE","$root/out/igcl/License.txt","$DisplayDir/../LICENSE.txt"){
 if(Test-Path $license){Copy-Item -LiteralPath $license -Destination (Join-Path $dest ("LICENSE-"+(Get-FileHash $license).Hash.Substring(0,8)+".txt"))}
}
@(Get-ChildItem $dest -File)|ForEach-Object {[pscustomobject]@{Name=$_.Name;SHA256=(Get-FileHash $_.FullName).Hash}} | Export-Csv "$dest/SHA256.csv" -NoClobber
Get-FileHash $exe |ForEach-Object Hash
