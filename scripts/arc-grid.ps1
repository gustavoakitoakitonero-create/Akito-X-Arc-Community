# SPDX-License-Identifier: GPL-3.0-or-later
# Offline diagnostic for 960x540 QA previews. Report periodic
# edges, never infer visual correctness, execution or movement from a score.
param([Parameter(Mandatory)][string]$Captures,
      [ValidateSet('1120x624','960x544','768x432')][string]$Render='1120x624')
$ErrorActionPreference='Stop'
if (-not ('ArcGrid' -as [type])) {
Add-Type -TypeDefinition @'
using System;
public static class ArcGrid {
    static double Amp(double[] edges, int cycles) {
        double c=0, s=0;
        for (int i=1;i<edges.Length;++i) {
            double a=2*Math.PI*i*cycles/edges.Length;
            c+=Math.Cos(a)*edges[i];
            s+=Math.Sin(a)*edges[i];
        }
        return Math.Sqrt(c*c+s*s);
    }
    static double Excess(double[] edges, int cycles) {
        var adjacent=new double[10];
        for(int j=0;j<10;++j)
            adjacent[j]=Amp(edges,cycles+(j<5?j-5:j-4));
        Array.Sort(adjacent);
        return Amp(edges,cycles)-.5*(adjacent[4]+adjacent[5]);
    }
    static int Weight(int delta) { return Math.Min(40,Math.Max(0,Math.Abs(delta)-3)); }
    public static double[] Inspect(byte[] pixels, int stride, int renderWidth, int renderHeight) {
        const int width=960, height=540, bottom=440;
        // Test the column-major quarter-coverage hypothesis independently
        // of the 415 split in the original captures. 30x17 gives 127.5
        // tiles. Exclude the ambiguous 9th row (floor vs ceil).
        // 768x432 has 24x14 tiles, so exactly six columns fit in 1/4.
        // Predict one edge over both bands. Keep the 960x544 row masks
        // for comparison on identical parts of the 960x540 previews.
        int upperEnd=renderWidth==1120?415:254, lowerStart=renderWidth==1120?416:286;
        if (stride<width*3 || pixels.Length!=stride*height) throw new ArgumentException();
        var cols=new double[width];
        var upper=new double[width];
        var lower=new double[width];
        var rows=new double[height];
        var prev=new int[width];
        for(int y=0;y<height;y++) {
            int left=0;
            for(int x=0;x<width;x++) {
                int i=y*stride+x*3;
                int luma=(pixels[i]*19+pixels[i+1]*183+pixels[i+2]*54+128)>>8;
                if(x>0 && y<upperEnd)upper[x]+=Weight(luma-left);
                if(x>0 && y>=lowerStart)lower[x]+=Weight(luma-left);
                if(y>=bottom) {left=luma; continue;}
                if(x>0)cols[x]+=Weight(luma-left);
                if(y>0)rows[y]+=Weight(luma-prev[x]);
                prev[x]=left=luma;
            }
        }
        const double scale=1000.0/(width*bottom);
        // Session 19 showed an abrupt cut at preview column 247. Rank all
        // columns independently before checking the preselected coordinate.
        int peak=1;
        for(int x=2;x<width;x++) if(cols[x]>cols[peak]) peak=x;
        int top=1, low=1;
        for(int x=2;x<width;x++) {
            if(upper[x]>upper[top]) top=x;
            if(lower[x]>lower[low]) low=x;
        }
        return new double[]{scale*Excess(cols,renderWidth/8),scale*Excess(rows,renderHeight/8),
                            peak,cols[peak]/bottom,cols[247]/bottom,
                            upper[top]>0?top:0,lower[low]>0?low:0};
    }
}
'@
}
$format=[Drawing.Imaging.PixelFormat]::Format24bppRgb
$renderWidth,$renderHeight=[int[]]($Render -split 'x')
$top,$low=switch($Render){
    '1120x624' {247,219}
    '960x544' {256,224}
    '768x432' {240,240}
}
foreach($f in (Get-ChildItem -LiteralPath $Captures -File -Filter 'frame-*.png'|Sort-Object Name)){
    if($f.BaseName -notmatch '^frame-(\d+)$'){continue}
    $frame=[int]$Matches[1]
    if($frame -lt 3640 -or $frame -gt 6260){continue}
    $b=[Drawing.Bitmap]::new($f.FullName)
    try {
        if($b.Width -ne 960 -or $b.Height -ne 540){throw 'Unexpected QA size'}
        $data=$b.LockBits([Drawing.Rectangle]::new(0,0,960,540),[Drawing.Imaging.ImageLockMode]::ReadOnly,$format)
        try {
            $buf=[byte[]]::new($data.Stride*540)
            [Runtime.InteropServices.Marshal]::Copy($data.Scan0,$buf,0,$buf.Length)
            $v=[ArcGrid]::Inspect($buf,$data.Stride,$renderWidth,$renderHeight)
        } finally { $b.UnlockBits($data) }
    } finally { $b.Dispose() }
    [pscustomobject]@{
        Frame=$frame
        X=[Math]::Round($v[0],3)
        Y=[Math]::Round($v[1],3)
        Mean=[Math]::Round(($v[0]+$v[1])/2,3)
        StrongestColumn=if($v[3] -gt 0){[int]$v[2]}else{$null}
        Peak=[Math]::Round($v[3],3)
        At247=[Math]::Round($v[4],3)
        Above415=if($Render -eq '1120x624'){[int]$v[5]}
        Below415=if($Render -eq '1120x624'){[int]$v[6]}
        Render=$Render
        UpperPeak=[int]$v[5]
        LowerPeak=[int]$v[6]
        ExpectedPair=($v[5] -eq $top -and $v[6] -eq $low)
    }
}
