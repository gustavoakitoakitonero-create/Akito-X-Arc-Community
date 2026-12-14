# Use only fresh build outputs. No game files, personal settings or vendor DLLs.
$ErrorActionPreference='Stop'
$PSNativeCommandUseErrorActionPreference=$true
if (!(Test-Path -LiteralPath './launcher/src-tauri/Cargo.lock')) {throw 'Run from the repository root'}
$base='Akito-X-Arc-Community-01-win64'
$dir=Join-Path (Get-Location) "out/$base"
if ((Test-Path -LiteralPath $dir) -or (Test-Path -LiteralPath "$dir.zip")) {throw 'A package already exists. Preserve it and use a fresh checkout.'}
New-Item -ItemType Directory -Path "$dir/shader-replace" | Out-Null
Copy-Item -LiteralPath 'launcher/src-tauri/target/release/larp-launcher.exe' -Destination "$dir/AkitoX-Arc.exe"
Copy-Item -LiteralPath 'target/release/akitox-arc-core.exe' -Destination "$dir/AkitoXArcCore.exe"
Copy-Item -LiteralPath 'LICENSE','START-HERE.md','CREDITS.md','target/THIRD-PARTY-NOTICES.txt' -Destination $dir
$compiled=@(Get-ChildItem 'target/shader-replace' -File)
$expected=@(Get-ChildItem 'shaders/replace' -File | Where-Object Name -Match '^[0-9a-f]{16}\.[^.]+\.(hlsl|views|interface)$' | ForEach-Object {$_.Name -replace '\.hlsl$','.dxil'})
if (!$expected.Count -or (Compare-Object $expected $compiled.Name)) {throw 'Shader set differs from source'}
foreach ($file in $compiled){
    if($file.LinkType){throw 'Unexpected link'}
    Copy-Item -LiteralPath $file.FullName -Destination "$dir/shader-replace"
}
$validated = & node scripts/arc-dxr-guards.mjs "$dir/shader-replace"
if($LASTEXITCODE){throw 'Shader checks failed'}
$manifest=Get-ChildItem $dir -Recurse -File | Sort-Object FullName | ForEach-Object {
    $name=[IO.Path]::GetRelativePath($dir,$_.FullName).Replace('\','/')
    '{0}  {1}' -f (Get-FileHash -LiteralPath $_.FullName).Hash.ToLowerInvariant(),$name
}
$manifest | Set-Content -LiteralPath "$dir/FILES.sha256" -Encoding ascii
[IO.Compression.ZipFile]::CreateFromDirectory($dir,"$dir.zip",[IO.Compression.CompressionLevel]::Optimal,$true)
'{0}  {1}.zip' -f (Get-FileHash -LiteralPath "$dir.zip").Hash.ToLowerInvariant(),$base | Set-Content -LiteralPath 'out/SHA256SUMS.txt' -Encoding ascii
Get-Content -LiteralPath 'out/SHA256SUMS.txt'
