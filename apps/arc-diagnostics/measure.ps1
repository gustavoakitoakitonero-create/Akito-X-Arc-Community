#Requires -Version 7
# SPDX-License-Identifier: GPL-3.0-or-later
param([Parameter(Mandatory)][string]$DisplayDir,[Parameter(Mandatory)][string]$PanelDir,
      [Parameter(Mandatory)][string]$OutDir)
$ErrorActionPreference='Stop'
if(Get-Process -Name AkitoXArcCore,ArcDiagnostico,ArcPresentFixture -ErrorAction SilentlyContinue){throw 'Teste isolado requer ocioso'}
$fixture=(Resolve-Path "$DisplayDir/ArcPresentFixture.exe").Path
$app=(Resolve-Path "$PanelDir/ArcDiagnostico.exe").Path
foreach($file in Import-Csv "$PanelDir/SHA256.csv"){
 if((Get-FileHash "$PanelDir/$($file.Name)").Hash -ne $file.SHA256){throw 'Hash do painel'}
}
$dest=(New-Item -ItemType Directory -Path $OutDir).FullName
$hz=[Diagnostics.Stopwatch]::Frequency
$root="$env:LOCALAPPDATA/AkitoX-Arc-Diagnostics"
$results=@()
function Get-ArcAverage($rows,$key){
 $vals=@($rows|Where-Object {$_.$key -ne ''}|ForEach-Object {[double]::Parse($_.$key,[cultureinfo]::InvariantCulture)})
 if(!$vals){return $null}
 [math]::Round(($vals|Measure-Object -Average).Average,4)
}
foreach($mode in 'base','hidden','shown','hidden','shown','base','shown','base','hidden'){
 $n=$results.Count+1
 $raw="$dest/$n-$mode.csv"
 $test=Start-Process -FilePath $fixture -WindowStyle Hidden -RedirectStandardOutput $raw -PassThru
 $panel=$null
 if($mode -ne 'base'){
    $opts=@('--fixture','--once','--pid',"$($test.Id)")
    if($mode -eq 'hidden'){$opts+='--hidden'}else{$opts+='--show'}
    $panel=Start-Process -FilePath $app -ArgumentList $opts -PassThru
 }
 if(!$test.WaitForExit(35000) -or $test.ExitCode){throw "DX12 $n"}
 $test.WaitForExit()
 $a=@(Import-Csv $raw -Header frame,qpc,hr)
 if($a.Count -ne 210){throw "Eventos de teste $n"}
 $d=for($j=1;$j -lt $a.Count;$j++){
     if([int]$a[$j].frame -ne $j -or [int]$a[$j].hr -ne 0 -or [long]$a[$j].qpc -le [long]$a[$j-1].qpc){throw 'Sequência'}
     1000.0*([long]$a[$j].qpc-[long]$a[$j-1].qpc)/$hz
 }
 $s=@($d|Sort-Object)
 $cpu=$ram=$null
 if($panel){
    if(!$panel.WaitForExit(10000) -or $panel.ExitCode){throw "Painel $n"}
    $dir=(Get-ChildItem $root -Directory -Filter "*-$($test.Id)"|Sort-Object LastWriteTime -Descending|Select-Object -First 1).FullName
    $samples=@(Import-Csv "$dir/amostras.csv"|Where-Object {[int]$_.n -gt 0})
    if(!$samples -or @($samples|Where-Object {[int]$_.visible -ne [int]($mode -eq 'shown')}).Count){throw "Visibilidade $mode"}
    if(!($samples|Where-Object {$_.cpu_pct -ne ''})){throw 'Sem sensores'}
    $cpu=Get-ArcAverage $samples 'tools_cpu_pct'
    $ram=Get-ArcAverage $samples 'tools_ws_mib'
    Copy-Item -LiteralPath $dir -Destination "$dest/session-$n" -Recurse
 }
 $result=[pscustomobject]@{Pass=$n;Mode=$mode;Samples=$d.Count;PresentPerSec=[math]::Round(1000/($d|Measure-Object -Average).Average,4)
    P95=[math]::Round($s[[math]::Ceiling(.95*$d.Count)-1],4);P99=[math]::Round($s[[math]::Ceiling(.99*$d.Count)-1],4)
    Above50ms=@($d|Where-Object {$_ -gt 50}).Count;ToolsCpu=$cpu;ToolsMiB=$ram}
 $results+=$result
 $result|ConvertTo-Json -Compress
 $result|Export-Csv "$dest/medidas.csv" -Append
}
'QPC imediatamente antes de Present. Carga leve DX12 limitada a 30 Hz, sem equivalência com gameplay.'|Out-File "$dest/LEIA-ME.txt" -NoClobber
