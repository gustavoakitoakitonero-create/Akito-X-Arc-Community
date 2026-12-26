# SPDX-License-Identifier: GPL-3.0-or-later
# PowerShell 7.4+ on Windows. Package only outputs built in this checkout.
param([switch]$Prepare)
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$base = 'Akito-X-ARC-0.8.0-win64'
$root = (Get-Location).Path
$dir = Join-Path $root "out/$base"
if (!(Test-Path -LiteralPath 'launcher/src-tauri/Cargo.lock')) { throw 'Run from the project root.' }
function Get-ArcDigest([string]$Path) {
    return (Get-FileHash -Algorithm SHA256 -LiteralPath $Path).Hash.ToLowerInvariant()
}
function Copy-ArcShaderSet([string]$Source,[string]$Target,[bool]$IsBM) {
    $all = @(Get-ChildItem -LiteralPath $Source -Recurse -File)
    $count = 0
    foreach ($f in $all) {
        $rel = [IO.Path]::GetRelativePath($Source,$f.FullName)
        if ($f.LinkType -or $rel -notmatch '^((intel|nvidia-od)\\)?(heap-2097152\\)?[0-9a-f]{16}\.[a-zA-Z0-9_-]+\.(dxil|views|interface)$') {
            throw "Unexpected shader entry $rel"
        }
        $sourceFile = $f.Name -replace '\.dxil$','.hlsl'
        $shaders = if ($IsBM) {'battlemage/shaders/replace'} else {'shaders/replace'}
        if (!(Test-Path -LiteralPath (Join-Path $shaders $sourceFile))) { throw "Unmatched shader $rel" }
        $dst = Join-Path $Target $rel
        [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($dst))
        Copy-Item -LiteralPath $f.FullName -Destination $dst
        $count++
    }
    if ($count -ne $(if ($IsBM) {413} else {178})) {throw "Unexpected shader count $count"}
}
if ($Prepare) {
    if ((Test-Path -LiteralPath $dir) -or (Test-Path -LiteralPath "$dir.zip")) {throw 'Use a fresh output directory.'}
    [void][IO.Directory]::CreateDirectory($dir)
    Copy-Item -LiteralPath 'target/release/akitox-arc-core.exe' -Destination "$dir/AkitoXArcCore.exe"
    Copy-Item -LiteralPath 'battlemage/target/release/akitox-arc-bm2.exe' -Destination "$dir/AkitoXArcBM4.exe"
    Copy-ArcShaderSet "$root\target\shader-replace" "$dir\shader-replace" $false
    Copy-ArcShaderSet "$root\battlemage\target\shader-replace" "$dir\dx12\shader-replace" $true
    $files = [ordered]@{}
    foreach ($f in (Get-ChildItem -LiteralPath "$dir/dx12" -Recurse -File | Sort-Object FullName)) {
        $files[[IO.Path]::GetRelativePath("$dir/dx12",$f.FullName)] = Get-ArcDigest $f.FullName
    }
    [IO.File]::WriteAllText("$dir/BM2.json",(@{files=$files} | ConvertTo-Json -Depth 4 -Compress))
    return
}
if (Test-Path -LiteralPath "$dir.zip") { throw 'ZIP already present.' }
if ((Get-ArcDigest "$dir/AkitoXArcCore.exe") -ne $env:ARC_QA_CORE -or
    (Get-ArcDigest "$dir/BM2.json") -ne $env:ARC_BM2_MANIFEST -or
    (Get-ArcDigest "$dir/AkitoXArcBM4.exe") -ne $env:ARC_BM4_MANIFEST) {throw 'Rebuild with matching core hashes.'}
Copy-Item -LiteralPath 'launcher/src-tauri/target/release/larp-launcher.exe' -Destination "$dir/AkitoX-Arc.exe"
Copy-Item -LiteralPath 'LICENSE','START-HERE.md','CREDITS.md','README.md','CHANGELOG.md','target/THIRD-PARTY-NOTICES.txt' -Destination $dir
Copy-Item -LiteralPath 'battlemage/crates/larp-gpu/assets/fonts/OFL.txt' -Destination "$dir/FONT-LICENSE.txt"
Copy-Item -LiteralPath 'battlemage/crates/larp-gpu/d3d12ma/LICENSE.txt' -Destination "$dir/D3D12MA-LICENSE.txt"
Copy-Item -LiteralPath 'battlemage/crates/larp-gpu/src/nis/LICENSE.txt' -Destination "$dir/NIS-LICENSE.txt"
$allowed = @('AkitoX-Arc.exe','AkitoXArcCore.exe','AkitoXArcBM4.exe','BM2.json','LICENSE','START-HERE.md','CREDITS.md','README.md','CHANGELOG.md','THIRD-PARTY-NOTICES.txt','FONT-LICENSE.txt','D3D12MA-LICENSE.txt','NIS-LICENSE.txt')
[void][IO.Directory]::CreateDirectory((Join-Path $root 'out/v0.8.0'))
$manifest = Get-ChildItem -LiteralPath $dir -Recurse -File | Sort-Object FullName | ForEach-Object {
    $name = [IO.Path]::GetRelativePath($dir,$_.FullName).Replace('\','/')
    if ($_.LinkType -or ($name -notin $allowed -and $name -notmatch '^(dx12/)?shader-replace/((intel|nvidia-od)/)?(heap-2097152/)?[0-9a-f]{16}\.[a-zA-Z0-9_-]+\.(dxil|views|interface)$')) {throw $name}
    '{0}  {1}' -f (Get-ArcDigest $_.FullName),$name
}
if ($manifest.Count -ne (591+$allowed.Count)) { throw 'Package inventory failed.' }
$manifest | Set-Content -LiteralPath "$dir/FILES.sha256" -Encoding ascii
[IO.Compression.ZipFile]::CreateFromDirectory($dir,"$dir.zip",[IO.Compression.CompressionLevel]::Optimal,$true)
'{0}  {1}.zip' -f (Get-ArcDigest "$dir.zip"),$base | Set-Content -LiteralPath 'out/v0.8.0/SHA256SUMS.txt' -Encoding ascii
Get-Content -LiteralPath 'out/v0.8.0/SHA256SUMS.txt'
