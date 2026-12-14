# Akito X Arc · Intel Arc on DirectX 12

Experimental Windows x64 compatibility research for Intel Arc A-Series and B-Series graphics cards. The Arc B580 is our reference GPU. This is the public source for **Community 01**.

[Windows test kit and checksums](https://github.com/gustavoakitoakitonero-create/Akito-X-Arc-Community/releases/tag/community-01) · [Setup guide](START-HERE.md) · [Benchmarks](https://gustavoakitoakitonero-create.github.io/Akito-X-Arc-Site/) · [Português](https://gustavoakitoakitonero-create.github.io/Akito-X-Arc-Site/pt-br.html) · [Discord](https://discord.gg/sGXFsScgjz)

## What we want to learn

Can other Arc cards reproduce green flashes, dark geometry or a device hang? Report the GPU, driver, build, scene, duration, resolution, XeSS setting, RT state and steps to reproduce in the results forum. Use only authorized software. Never share game files or unredacted logs.

The previous B580 run averaged 25.09 producer FPS with a 13.97 FPS 1% low over a mixed 120-second route. Community 01 includes a later fix for reading three-component GPU buffers by byte offset. The earlier result does **not** measure this build. We have not demonstrated sustained 30 FPS, resolved every graphical fault or validated all models.

## Build Community 01

Use a clean checkout on Windows x64. Install Visual Studio C++ build tools, MSVC, the Windows SDK including DXC, WebView2, Rust 1.98.1 via rustup, PowerShell 7.4 or later, Node.js 24 and pnpm 11.25.0. Use a path without spaces. Internet access is needed for uncached dependencies and upstream license notices.

```powershell
git clone --branch community-01 https://github.com/gustavoakitoakitonero-create/Akito-X-Arc-Community.git
Set-Location Akito-X-Arc-Community
./scripts/community-build.ps1
```

The build uses the pinned Cargo and pnpm lockfiles. The build script runs frontend tests and builds the core and launcher. The packaging script checks the shader set, collects notices and creates a fresh Windows ZIP and SHA-256 manifest in `out`. The application fetches additional components separately when requested. Use the steps in [START-HERE.md](START-HERE.md). The scripts for other distributions in the upstream history are not the release procedure for Community 01.

## Origin and changes

Fork of VODKA by skuza and contributors, based on revision `88d765f726927340520885a15d95ec960cc3e2ce`. Akito X Arc modifications from December 12–13, 2026 correspond to development revision `3f16840a0756a3b48f05d2947a38ba0fdcf12bda`. They cover Arc adapter selection, XeSS Super Resolution, shader and buffer fixes, memory allocation and diagnostics. Frame generation is disabled. The public snapshot uses separate packaging scripts and omits local backup and monitoring jobs.

[GPL-3.0-or-later](LICENSE) · [Credits and upstream notices](CREDITS.md) · [Technical report in Portuguese](RELATORIO-E-PLANO-ARC.md)

No game, proprietary SDKs, keys, saves, crash dumps or personal configuration are distributed here. This project is independent of Intel, Microsoft and the game publisher.