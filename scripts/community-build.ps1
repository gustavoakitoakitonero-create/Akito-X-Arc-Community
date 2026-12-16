# Run from the root of a fresh checkout in PowerShell 7.
$ErrorActionPreference='Stop'
$PSNativeCommandUseErrorActionPreference=$true
if (!(Test-Path -LiteralPath './launcher/src-tauri/Cargo.lock')) {throw 'Run from the repository root'}
$env:VODKA_BUILD_ID='akitox-arc-community-02'
$env:RUSTFLAGS="--remap-path-prefix=$env:USERPROFILE=builder --remap-path-prefix=$((Get-Location).Path)=source -C link-arg=/PDBALTPATH:%_PDB%"
$env:CARGO_PROFILE_RELEASE_DEBUG='0'
cargo build --locked --release -p larp --bin akitox-arc-core
Push-Location launcher
try {
    pnpm install --frozen-lockfile --ignore-scripts
    node --test tests/*.test.mjs
    pnpm run build
    Push-Location src-tauri
    try {cargo build --locked --release} finally {Pop-Location}
} finally {Pop-Location}
node scripts/community-notices.mjs
./scripts/community-package.ps1
