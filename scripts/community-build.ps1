# SPDX-License-Identifier: GPL-3.0-or-later
# Windows x64 with PowerShell 7.4 or later, run in the checkout root
$ErrorActionPreference='Stop'
$PSNativeCommandUseErrorActionPreference=$true
if (!(Test-Path -LiteralPath 'battlemage/apps/larp/Cargo.toml')) { throw 'Run in the repository root.' }
$env:VODKA_BUILD_ID='akitox-arc-v0.7.1'
$env:LARP_BUILD='Akito-X-ARC-0.7.1'
$env:LARP_COMMIT='v0.7.1'
$env:LARP_DXC_JOBS='2'
$env:CARGO_BUILD_JOBS='7'
$env:RAYON_NUM_THREADS='7'
$env:CARGO_PROFILE_RELEASE_DEBUG='0'
$env:RUSTFLAGS="--remap-path-prefix=$env:USERPROFILE=builder --remap-path-prefix=$((Get-Location).Path)=source -C link-arg=/PDBALTPATH:%_PDB%"
$env:CARGO_TARGET_DIR=$null
if (!(Get-Command dxc.exe -ErrorAction SilentlyContinue)) {
    $sdk=Get-ChildItem -Path "${env:ProgramFiles(x86)}\Windows Kits\10\bin\*\x64\dxc.exe" | Sort-Object FullName -Descending | Select-Object -First 1
    if (!$sdk) { throw 'Install the x64 Windows SDK shader compiler.' }
    $env:Path=$sdk.DirectoryName+';'+$env:Path
}
Push-Location battlemage
try { cargo build --locked --release -p larp --bin akitox-arc-bm2 } finally { Pop-Location }
cargo build --locked --release -p larp --bin akitox-arc-core
Push-Location launcher
try {
    pnpm install --frozen-lockfile --ignore-scripts
    node --test tests/*.test.mjs
    pnpm run build
} finally { Pop-Location }
./scripts/community-package.ps1 -Prepare
$dir = Join-Path (Get-Location).Path 'out/Akito-X-ARC-0.7.1-win64'
$env:ARC_PACKAGE_ROOT = $dir
$env:ARC_QA_LABEL = 'Battlemage Edition'
$env:ARC_BM_MANIFEST = $null
$env:ARC_QA_CORE = (Get-FileHash -LiteralPath "$dir/AkitoXArcCore.exe").Hash.ToLowerInvariant()
$env:ARC_BM2_MANIFEST = (Get-FileHash -LiteralPath "$dir/BM2.json").Hash.ToLowerInvariant()
$env:ARC_BM4_MANIFEST = (Get-FileHash -LiteralPath "$dir/AkitoXArcBM4.exe").Hash.ToLowerInvariant()
Push-Location launcher/src-tauri
try {
    cargo test --release --locked
    cargo build --release --locked
} finally { Pop-Location }
node scripts/community-notices.mjs
./scripts/community-package.ps1
