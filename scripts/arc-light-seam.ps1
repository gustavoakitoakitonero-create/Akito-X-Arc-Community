# SPDX-License-Identifier: GPL-3.0-or-later
# QA only. Compare the two predicted edges of the old quarter-mask
# artifact with displaced controls. A score is not proof of correctness.
param(
 [Parameter(Mandatory)][string]$Session,
 [Parameter(Mandatory)][string]$OutputFile,
 [int]$First=3640, [int]$Last=4950,
 # Only compare common capture IDs for a historical run without grid telemetry.
 [string]$HistoricalFrameSelection
)
$ErrorActionPreference='Stop'
if($First -gt $Last){throw 'Invalid frame window'}
$log=Join-Path $Session core.log
# Only use contexts actually created by the renderer. The preferences file
# may name a different upscaler and loaded libraries are not dispatches.
$pattern="(?<sr>XeSS|FSR): the title's upscaler context made flags=\S+ max_render=(?<w>\d+)x(?<h>\d+) (?:output|max_upscale)=(?<out>\d+x\d+) "
$shapes=@(Select-String -LiteralPath $log -Pattern $pattern | ForEach-Object {$_.Matches[0].Value} | Sort-Object -Unique)
if($shapes.Count -ne 1 -or $shapes[0] -notmatch $pattern){throw 'Need a single known internal render size'}
$w=[int]$Matches.w; $h=[int]$Matches.h
$sr=$Matches.sr; $display=$Matches.out
if($w -lt 128 -or $h -lt 128){throw 'Image too small for displaced controls'}
$cols=[Math]::Ceiling($w/32);$rows=[Math]::Ceiling($h/32)
$cells=$cols*$rows*13
$mask=$cells*32
$bindings=@(Select-String -LiteralPath $log -Pattern "Arc grid PS binding .*slot=4 .*elements=$mask .*valid=(true|false)" |ForEach-Object {$_.Matches[0].Groups[1].Value})
if($HistoricalFrameSelection){
 if($bindings.Count){throw 'Historical mode is only for logs without grid observations'}
 $ref=@(Import-Csv -LiteralPath $HistoricalFrameSelection)
 if(!$ref.Count -or @($ref|Where-Object { $_.render -ne "${w}x${h}" }).Count){throw 'Mismatched comparison size'}
 $frames=@($ref|ForEach-Object {[int]$_.frame}|Sort-Object -Unique)
}elseif(!$bindings.Count){throw 'No matching grid observation'}
$inputDir=Join-Path $Session captures
$result=foreach($file in (Get-ChildItem -LiteralPath $inputDir -Filter 'frame-*.png' -File | Sort-Object Name)){
 if($file.BaseName -notmatch '^frame-(\d+)$'){continue}
 $frame=[int]$Matches[1]
 if($frame -lt $First -or $frame -gt $Last){continue}
 if($HistoricalFrameSelection -and $frame -notin $frames){continue}
 $b=[Drawing.Bitmap]::new($file.FullName)
 try{
  # Exclude the ambiguous row and the outer margins. A fractional
  # quarter-column covers one more column in the upper band.
  $base=[Math]::Floor($cols/4);$split=($cols/4-$base)*$rows
  $upper=[Math]::Floor($split)*32*$b.Height/$h
  $lower=[Math]::Ceiling($split)*32*$b.Height/$h
  foreach($j in 0,1){
   $left=if($j){$base}else{$base+1}
   $x=[int][Math]::Round($left*32*$b.Width/$w)
   $a=if($j){[Math]::Max(0.06*$b.Height,$lower)}else{0.06*$b.Height}
   $z=if($j){0.93*$b.Height}else{[Math]::Min(0.93*$b.Height,$upper)}
   if($z-$a -lt 12 -or $x -lt 15 -or $x+14 -ge $b.Width){continue}
   foreach($dx in -12,0,12){
    $sum=0.0;$n=0;$drops=0
    for($y=[int][Math]::Ceiling($a);$y -lt $z;$y+=2){
     $p=$b.GetPixel($x+$dx-2,$y);$q=$b.GetPixel($x+$dx+1,$y)
     $drop=0.2126*($p.R-$q.R)+0.7152*($p.G-$q.G)+0.0722*($p.B-$q.B)
     $sum+=$drop; $n++
     if($drop -gt 15){$drops++}
    }
    [pscustomobject]@{frame=$frame;render="${w}x${h}";maskWords=$mask;band=$j;x=$x;offset=$dx;samples=$n;drop=[Math]::Round($sum/$n,3);fraction=[Math]::Round($drops/$n,3);upscaler=$sr;output=$display}
   }
  }
 }finally{$b.Dispose()}
}
if(!$result.Count){throw 'No valid comparisons'}
if($HistoricalFrameSelection -and (Compare-Object $ref $result -Property frame,band,x,offset,samples)){
 throw 'Missing frames or incompatible sample geometry'
}
$result|Export-Csv -LiteralPath $OutputFile -NoClobber
if($HistoricalFrameSelection){'Image comparison only. No grid observations.'}
else{"slot4 $mask observed $($bindings.Count) eligible $(@($bindings|Where-Object {$_ -eq 'true'}).Count)"}
$result |Group-Object band,offset |ForEach-Object {
 [pscustomobject]@{bandOffset=$_.Name;count=$_.Count;drop=[Math]::Round(($_.Group|Measure-Object drop -Average).Average,2);fraction=[Math]::Round(($_.Group|Measure-Object fraction -Average).Average,3)}
}
