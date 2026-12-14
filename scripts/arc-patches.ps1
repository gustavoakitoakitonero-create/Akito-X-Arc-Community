# SPDX-License-Identifier: GPL-3.0-or-later
# Screen-space candidates only. Does not classify characters, cuts or causes.
param([Parameter(Mandatory)][string]$Captures,[Parameter(Mandatory)][string]$OutputFile)
$ErrorActionPreference='Stop'
if(Test-Path -LiteralPath $OutputFile){throw 'Use a new output path'}
Add-Type -AssemblyName System.Drawing
if(!('ArcPatchProbe' -as [type])){
Add-Type -TypeDefinition @'
using System;
public class ArcPatchProbe {
    public int dark,green,boxes,maxArea,x,y,w,h;
    public static ArcPatchProbe Scan(byte[] p,int width,int height) {
        if(width<1 || height<1 || width>8192 || height>8192 || p.Length!=width*height*4)
            throw new ArgumentException();
        int n=width*height;
        var t=new ArcPatchProbe();
        var mask=new byte[n];
        for(int i=0;i<n;i++){
            int b=p[i*4],g=p[i*4+1],r=p[i*4+2];
            int m=Math.Max(r,b);
            if(g>=10 && g<=96 && g>2*m+6)t.green++;
            if(Math.Max(m,g)<=4){mask[i]=1;t.dark++;}
        }
        // Connected components of very dark pixels, with a bright perimeter.
        // Large dark backgrounds and letterbox bars are excluded.
        int[] q=new int[n];
        for(int i=0;i<n;i++){
            if(mask[i]!=1)continue;
            int end=1,left=width,right=0,top=height,bottom=0,border=0,lit=0;
            q[0]=i;mask[i]=2;
            for(int j=0;j<end;j++){
                int k=q[j],x=k%width,y=k/width;
                left=Math.Min(left,x);right=Math.Max(right,x);
                top=Math.Min(top,y);bottom=Math.Max(bottom,y);
                for(int d=0;d<4;d++){
                    if((d==0&&x==0)||(d==1&&x==width-1)||(d==2&&y==0)||(d==3&&y==height-1))continue;
                    int z=k+(d==0?-1:d==1?1:d==2?-width:width);
                    if(mask[z]==1){mask[z]=2;q[end++]=z;}
                    else if(mask[z]==0){
                        border++;
                        if(Math.Max((int)p[4*z],Math.Max(p[4*z+1],p[4*z+2]))>=32)lit++;
                    }
                }
            }
            int w=right-left+1,h=bottom-top+1;
            if(left==0||top==0||right==width-1||bottom==height-1||
               Math.Min(w,h)<3||Math.Max(w,h)>64||Math.Max(w,h)>2*Math.Min(w,h)||
               end*10<w*h*8||border==0||lit*2<border)continue;
            t.boxes++;
            if(end>t.maxArea){t.maxArea=end;t.x=left;t.y=top;t.w=w;t.h=h;}
        }
        return t;
    }
}
'@
}
$rows=foreach($f in Get-ChildItem -LiteralPath $Captures -Filter 'frame-*.png' -File |Sort-Object LastWriteTimeUtc){
    $b=[Drawing.Bitmap]::new($f.FullName)
    try{
        $w=$b.Width;$h=$b.Height
        if($w -gt 8192 -or $h -gt 8192){throw 'Unexpected size'}
        $r=$b.LockBits([Drawing.Rectangle]::new(0,0,$w,$h),[Drawing.Imaging.ImageLockMode]::ReadOnly,[Drawing.Imaging.PixelFormat]::Format32bppArgb)
        try{
            if($r.Stride -ne 4*$w){throw 'Unexpected stride'}
            $buf=[byte[]]::new($r.Stride*$h)
            [Runtime.InteropServices.Marshal]::Copy($r.Scan0,$buf,0,$buf.Length)
        }finally{$b.UnlockBits($r)}
        $t=[ArcPatchProbe]::Scan($buf,$w,$h)
        [pscustomobject]@{frame=[int]($f.BaseName -replace 'frame-','');width=$w;height=$h;black=$t.dark;green=$t.green
            boxes=$t.boxes;area=$t.maxArea;x=$t.x;y=$t.y;w=$t.w;h=$t.h;sha256=(Get-FileHash $f.FullName).Hash}
    }finally{$b.Dispose()}
}
if(!$rows){throw 'No PNG snapshots'}
$rows|Export-Csv -LiteralPath $OutputFile -NoClobber
$rows|Measure-Object boxes,green -Maximum -Sum|Format-Table Property,Count,Maximum,Sum
$rows|Sort-Object area -Descending|Select-Object -First 4 frame,black,green,boxes,area,x,y,w,h|Format-Table
