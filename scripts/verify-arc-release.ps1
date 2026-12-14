# Local build comparison. Never runs a title, a provider, or a downloaded file.
param([string]$Package = 'out\Arc-DX12', [string]$CoreTargetDir = 'target')
$ErrorActionPreference = 'Stop'
Set-Location (Split-Path -Parent $PSScriptRoot)
$pkg = (Resolve-Path -LiteralPath $Package).Path
function Compare-Artifact([string]$source, [string]$name) {
    $expected = (Get-FileHash -LiteralPath $source -Algorithm SHA256).Hash
    $actual = (Get-FileHash -LiteralPath (Join-Path $pkg $name) -Algorithm SHA256).Hash
    if ($expected -ne $actual) { throw "Build differs from $name" }
    return $actual
}
$launcher = Compare-Artifact 'launcher\src-tauri\target\release\larp-launcher.exe' 'AkitoX-Arc.exe'
$core = Compare-Artifact (Join-Path $CoreTargetDir 'release\akitox-arc-core.exe') 'AkitoXArcCore.exe'
$catalog = Get-Content -LiteralPath 'launcher\src-tauri\src\runtimes.rs' -Raw
$expected = @('D3D12\D3D12Core.dll','SDL3.dll','xess\libxess.dll',
    'fsr\amd_fidelityfx_loader_dx12.dll','fsr\amd_fidelityfx_upscaler_dx12.dll')
$bins = @(Get-ChildItem $pkg -Recurse -File -Force | Where-Object Extension -in '.dll','.exe' |
    ForEach-Object { [IO.Path]::GetRelativePath($pkg, $_.FullName) })
if (Compare-Object ($expected + @('AkitoXArcCore.exe','AkitoX-Arc.exe')) $bins) { throw 'Unexpected binaries' }
foreach ($lib in $expected) {
    $hash = (Get-FileHash -LiteralPath (Join-Path $pkg $lib)).Hash
    $name = [regex]::Escape([IO.Path]::GetFileName($lib))
    if ($catalog -notmatch ('"'+$name+'"\s*,\s*"[^"]*"\s*,\s*"'+$hash+'"')) { throw "Unpinned runtime $lib" }
}
foreach ($notice in 'LICENSE','D3D12\LICENSE.txt','D3D12\LICENSE-CODE.txt','sdl3-license.txt','xess\LICENSE.txt','fsr\LICENSE.md') {
    if ((Get-Item -LiteralPath (Join-Path $pkg $notice)).Length -le 0) { throw "Missing $notice" }
}
# Check the actual replacement DXIL, even when the base translation passed.
$guarded = & node (Join-Path $PSScriptRoot 'arc-dxr-guards.mjs') (Join-Path $pkg 'shader-replace')
if ($LASTEXITCODE -ne 0) { throw 'Replacement DXR guard validation failed' }
$shaders = @(Get-ChildItem 'target\shader-replace' -File)
if (!$shaders.Count -or (Compare-Object $shaders.Name @(Get-ChildItem "$pkg\shader-replace" -File -Name))) {
    throw 'Incomplete or stale shader set'
}
foreach ($s in $shaders) { $null = Compare-Artifact $s.FullName "shader-replace\$($s.Name)" }
$css = Get-Content 'launcher\dist\assets\*.css' -Raw
$js = Get-Content 'launcher\dist\assets\*.js' -Raw
$palette = [regex]::Match($css,'--bg:[^}]+').Value
foreach ($key in '--bg: #080F19','--bg-elevated: #101E2E','--accent: #00A8FF','--ok: #00EF91') {
    if (!$palette.Contains($key)) {throw "Missing $key"}
}
if ($js -match 'vodka|skuza|ko-fi|fluxer|larpcity|install-dlss-fg|apply-mfg' -or
    $js -notmatch 'Ctrl \+ F9' -or $js -notmatch 'arc-symbol' -or $js -notmatch 'AkitoXArcCore.exe') {
    throw 'Launcher branding or profile regression'
}
$config = Get-Content -LiteralPath 'launcher\src-tauri\tauri.conf.json' -Raw | ConvertFrom-Json
if ($config.productName -ne 'Akito X Arc' -or $config.app.windows[0].title -ne $config.productName) {
    throw 'Invalid window title'
}
[ordered]@{
    Product = $config.productName
    LauncherSHA256 = $launcher
    CoreSHA256 = $core
    PinnedLibraries = $expected.Count
    ShaderFilesMatched = $shaders.Count
    GuardedRayGetters = (($guarded -join [Environment]::NewLine | ConvertFrom-Json) | Measure-Object guarded -Sum).Sum
    ThemeTokensMatched = 4
    ExternalFrameGenerationLibraries = 0
    Check = 'Compiled resources and package integrity only'
} | ConvertTo-Json
