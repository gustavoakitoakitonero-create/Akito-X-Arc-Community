#Requires -Version 7
# SPDX-License-Identifier: GPL-3.0-or-later
# Compare the same opening dialogue after visually confirming camera alignment.
# PNG luma is a code-value metric (not linear radiance or displayed frame rate).
param([Parameter(Mandatory)][string]$On,[Parameter(Mandatory)][string]$Off,
      [Parameter(Mandatory)][string]$OutputFile)
$ErrorActionPreference='Stop'
Add-Type -AssemblyName System.Drawing
if((Get-FileHash "$On/route.txt").Hash -ne (Get-FileHash "$Off/route.txt").Hash){throw 'Different routes'}
$rows=foreach($run in @($On,$Off)){
    $log=Join-Path $run 'core.log'
    $path=Join-Path $run 'captures/frame-3640.png'
    $mode=if($run -eq $On){'hardware'}else{'off'}
    $mark=if($run -eq $On){'host ray tracing: on,'}else{'host ray tracing: LARP_RT=off,'}
    if(!(Select-String -SimpleMatch -LiteralPath $log -Pattern $mark -Quiet)){throw 'RT mode unconfirmed'}
    $check=Select-String -LiteralPath $log -Pattern 'AKITO-X-ARC-BUILD-ID:([^;]+);'|Select-Object -First 1
    if(!$check){throw 'Missing build'}
    $build=$check.Matches[0].Groups[1].Value
    $img=[Drawing.Bitmap]::new($path)
    try{
        if($img.Width -ne 960 -or $img.Height -ne 540){throw 'Unexpected dimensions'}
        foreach($region in @(@('face',303,186,374,274),@('central-face',316,202,361,259))){
            $label,$x1,$y1,$x2,$y2=$region
            $dark=0; $sum=0.0; $n=0
            for($y=$y1;$y -lt $y2;$y++){
                for($x=$x1;$x -lt $x2;$x++){
                    $p=$img.GetPixel($x,$y)
                    $v=.2126*$p.R+.7152*$p.G+.0722*$p.B
                    $n++; $sum+=$v
                    if($v -lt 24){$dark++}
                }
            }
            [pscustomobject]@{Build=$build;RT=$mode;Frame=3640;Region=$label;Pixels=$n;Mean=[math]::Round($sum/$n,2);Below24Pct=[math]::Round(100*$dark/$n,2);SHA256=(Get-FileHash $path).Hash}
        }
    }finally{$img.Dispose()}
}
if(($rows.Build |Sort-Object -Unique).Count -ne 1){throw 'Build mismatch'}
$rows|Export-Csv -LiteralPath $OutputFile -NoClobber
$rows|Format-Table RT,Region,Pixels,Mean,Below24Pct
