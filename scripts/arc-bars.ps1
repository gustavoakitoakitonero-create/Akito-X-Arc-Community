# SPDX-License-Identifier: GPL-3.0-or-later
# A framing change is a comparability warning, not proof of input or a cutscene.
param([Parameter(Mandatory)][string]$Stories,
      [Parameter(Mandatory)][int[]]$Passes,
      [Parameter(Mandatory)][string]$OutputFile,
      [ValidateRange(1,2147483647)][int]$AnchorFrame=3640,
      [ValidateRange(0,3600)][int]$OffsetSeconds=0)
$ErrorActionPreference='Stop'
Add-Type -AssemblyName System.Drawing
$rows=foreach($i in $Passes){
    $dir=Join-Path $Stories "story$i/captures"
    if($OffsetSeconds -and $AnchorFrame -ne 3640){throw 'Relative windows start at frame 3640'}
    $key=if($OffsetSeconds){"plus$OffsetSeconds"}else{"$AnchorFrame"}
    $window=Get-Content -LiteralPath "$PSScriptRoot/../out/reports/arc-producer-story$i-$key.json" -Raw | ConvertFrom-Json -DateKind String
    $start=[DateTimeOffset]::Parse($window.anchorUTC).UtcDateTime
    $capture=(Get-Item -LiteralPath "$dir/frame-$AnchorFrame.png").LastWriteTimeUtc.AddSeconds($OffsetSeconds)
    $lastHash=$null
    if($start -lt $capture.AddMilliseconds(-1) -or $start -gt $capture.AddSeconds(1)){throw "Capture and producer anchors disagree"}
    foreach($f in Get-ChildItem -LiteralPath $dir -File -Filter 'frame-*.png'|Sort-Object LastWriteTimeUtc){
        $seconds=($f.LastWriteTimeUtc-$start).TotalSeconds
        if($seconds -lt 0 -or $seconds -ge $window.seconds){continue}
        $b=[Drawing.Bitmap]::new($f.FullName)
        try{
            # Keep the original 57 columns and sample ratios even when the
            # capture size or aspect ratio changes between frames.
            if($b.Width -lt 64 -or $b.Height -lt 64){throw "Capture too small $f"}
            $edges=foreach($row in 3,15,25,514,524,536){[int][math]::Floor($row*$b.Height/540)}
            $inside=foreach($row in 36,150,270,400,503){[int][math]::Floor($row*$b.Height/540)}
            $black=0
            $lit=0
            foreach($column in 2..58){
                $x=[int][math]::Floor($column*$b.Width/60)
                foreach($y in $edges){
                    $c=$b.GetPixel($x,$y)
                    if(($c.R+$c.G+$c.B) -le 6){$black++}
                }
                foreach($y in $inside){
                    $c=$b.GetPixel($x,$y)
                    if(($c.R+$c.G+$c.B) -gt 45){$lit++}
                }
            }
            $hash=(Get-FileHash -LiteralPath $f.FullName -Algorithm SHA256).Hash
            [pscustomobject]@{pass=$i;frame=[int]($f.BaseName -replace 'frame-','');offset_s=[math]::Round($seconds,3)
                black_edges=$black;lit_inside=$lit;bars=($black -ge 335 -and $lit -ge 30)
                width=$b.Width;height=$b.Height
                same_png_as_previous=if($lastHash){$hash -eq $lastHash}else{$null};sha256=$hash}
            $lastHash=$hash
        }finally{$b.Dispose()}
    }
}
if(!$rows){throw 'Missing image samples'}
$rows|Export-Csv -LiteralPath $OutputFile -NoClobber
$rows|Group-Object pass|ForEach-Object {
    $bars=@($_.Group|Where-Object bars)
    [pscustomobject]@{pass=$_.Name;captures=$_.Count;bars=$bars.Count;first=$bars[0].offset_s;last=$bars[-1].offset_s
        identical_pairs=@($_.Group|Where-Object same_png_as_previous).Count}
}
