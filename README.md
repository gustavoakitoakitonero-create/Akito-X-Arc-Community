# Akito X Arc · Intel Arc on DirectX 12

## Intel Arc A-Series & B-Series testers needed · Precisamos de testadores com Intel Arc A e B

**Have an Intel Arc A-Series or B-Series GPU?** Help us check whether distant objects flicker or jump into view. A clean run matters too. You don’t need to code.

**Tem uma Intel Arc da série A ou B?** Ajude a descobrir em quais placas os objetos distantes piscam ou aparecem perto da câmera. Se a imagem ficar estável, conte também. Não precisa saber programar.

**[Join Discord · Entrar no Discord](https://discord.gg/sGXFsScgjz)  ·  [Join Fluxer · Entrar no Fluxer](https://fluxer.gg/MAJWu49z)**

Start in **#my-intel-gpu** with your model, VRAM and driver. See **#open-testing** for the current test and share your findings in **#results-and-bugs**.

Informe modelo, VRAM e driver em **#my-intel-gpu**. Veja o teste em **#open-testing** e envie o resultado em **#results-and-bugs**.

[English guide](https://gustavoakitoakitonero-create.github.io/Akito-X-Arc-Site/#test-guide) · [Guia em português](https://gustavoakitoakitonero-create.github.io/Akito-X-Arc-Site/pt-br.html#test-guide)

[December 16 update · Mudanças desde a Community 01](UPDATE-2026-12-16.md)

Experimental Windows x64 compatibility research for Intel Arc A-Series and B-Series graphics cards. The Arc B580 is our reference GPU. This is the **Community 02 source preview**. The published Windows download remains **Community 01**.

[Community 01 Windows kit and checksums](https://github.com/gustavoakitoakitonero-create/Akito-X-Arc-Community/releases/tag/community-01) · [Setup guide](START-HERE.md) · [Benchmarks](https://gustavoakitoakitonero-create.github.io/Akito-X-Arc-Site/) · [Português](https://gustavoakitoakitonero-create.github.io/Akito-X-Arc-Site/pt-br.html) · [Discord](https://discord.gg/sGXFsScgjz)

## What we want to learn

Can other Arc cards reproduce green flashes, dark geometry or a device hang? Report the GPU, driver, build, scene, duration, resolution, XeSS setting, RT state and steps to reproduce in the results forum. Use only authorized software. Never share game files or unredacted logs.

The 0.6.1 launcher preview uses a DX12 core that keeps geometry and mapping references alive until their upload completes. On the B580, two isolated clipping tests matched the CPU reference for 96 cases and detected all 32 intentionally misplaced vertices. The game still shows distant flicker, misplaced surfaces and incorrect reflections. Sustained 30 FPS and stability across Arc models remain open. See [the test notes](TEST-NOTES.md).

## Build Community 02

Use a clean checkout on Windows x64. Install Visual Studio C++ build tools, MSVC, the Windows SDK including DXC, WebView2, Rust 1.98.1 via rustup, PowerShell 7.4 or later, Node.js 24 and pnpm 11.25.0. Use a path without spaces. Internet access is needed for uncached dependencies and upstream license notices.

```powershell
git clone --branch main https://github.com/gustavoakitoakitonero-create/Akito-X-Arc-Community.git
Set-Location Akito-X-Arc-Community
./scripts/community-build.ps1
```

The build uses the pinned Cargo and pnpm lockfiles. The build script runs frontend tests and builds the core and launcher. The packaging script checks the shader set, collects notices and creates a fresh Windows ZIP and SHA-256 manifest in `out`. The application fetches additional components separately when requested. Use the steps in [START-HERE.md](START-HERE.md). The scripts for other distributions in the upstream history are not the release procedure for Community 02.

## Origin and changes

Fork of VODKA by skuza and contributors, based on revision `88d765f726927340520885a15d95ec960cc3e2ce`. Akito X Arc modifications from December 12–16, 2026 include changes through `cb0df1c83f7e5b7b115114740989c33d1bb26216` and subsequent meshlet diagnostics in this source tree. They cover Arc adapter selection, XeSS Super Resolution, shader and buffer fixes, memory allocation and diagnostics. Frame generation is disabled. The public snapshot uses separate packaging scripts and omits local backup and monitoring jobs.

[GPL-3.0-or-later](LICENSE) · [Credits and upstream notices](CREDITS.md) · [Technical report in Portuguese](RELATORIO-E-PLANO-ARC.md)

No game, proprietary SDKs, keys, saves, crash dumps or personal configuration are distributed here. This project is independent of Intel, Microsoft and the game publisher.
