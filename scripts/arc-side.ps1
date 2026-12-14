# SPDX-License-Identifier: GPL-3.0-or-later
# Compare preselected 960x540 preview edges to two displaced controls.
# Values are weighted RGB code levels. Not calibrated luminance.
param(
 [Parameter(Mandatory)][string]$Stories,
 [Parameter(Mandatory)][ValidateRange(1,9999)][int]$StoryNumber,
 [Parameter(Mandatory)][ValidateSet('1120x624','960x544','768x432')][string]$Render,
 [Parameter(Mandatory)][string]$OutputFile
)
$ErrorActionPreference='Stop'
$dir=(Resolve-Path -LiteralPath $Stories).Path
foreach($i in @($StoryNumber)){
  $story=Join-Path $dir "story$i"
  $x1,$x2,$y1,$y2=switch ($Render){'1120x624'{247,219,406,425}'768x432'{240,240,254,286}'960x544'{256,224,254,286}}
  $frames=@(& (Join-Path $PSScriptRoot 'arc-grid.ps1') -Captures (Join-Path $story 'captures') -Render $Render)
  if(!$frames.Count){throw 'No captures in the selected range'}
  $r=foreach($f in $frames){
    $file=Join-Path $story "captures\frame-$($f.Frame).png"
    if(!(Test-Path $file)){throw "absent $file"}
    $b=[Drawing.Bitmap]::new($file)
    try{
      foreach($j in 0,1){
        $x=if(!$j){$x1}else{$x2}
        $from=if(!$j){30}else{$y2}
        $to=if(!$j){$y1}else{436}
        foreach($dx in -12,0,12){
          $l=0.0;$rgt=0.0;$drops=0
          for($y=$from;$y -lt $to;$y+=2){
            $a=$b.GetPixel($x+$dx-2,$y)
            $z=$b.GetPixel($x+$dx+1,$y)
            $v=0.2126*$a.R+0.7152*$a.G+0.0722*$a.B
            $w=0.2126*$z.R+0.7152*$z.G+0.0722*$z.B
            $l+=$v;$rgt+=$w
            if($v-$w -gt 15){$drops++}
          }
          $n=[math]::Ceiling(($to-$from)/2)
          [pscustomobject]@{story=$i;frame=$f.Frame;region=$j;x=$x;offset=$dx;left=[math]::Round($l/$n,2);right=[math]::Round($rgt/$n,2);drop=[math]::Round(($l-$rgt)/$n,2);fraction=[math]::Round($drops/$n,3)}
        }
      }
    }finally{$b.Dispose()}
  }
  $r|Export-Csv -NoClobber -LiteralPath $OutputFile
  $r|Group-Object offset|ForEach-Object {"$i $($_.Name) count=$($_.Count) mean=$([math]::Round(($_.Group|Measure-Object drop -Average).Average,2))"}
  $r|Where-Object { $_.frame -eq 5396 -and $_.offset -eq 0 }|Format-Table
}
