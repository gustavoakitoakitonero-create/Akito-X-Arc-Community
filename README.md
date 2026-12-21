# Akito X ARC 0.7.0 · Battlemage Edition

**Open-source Windows launcher for Intel Arc graphics cards.** Akito X ARC is a community fork of VODKA with an integrated Battlemage DX12 renderer. Project author and maintainer · [Gustavo Akito](https://github.com/gustavoakitoakitonero-create). See [upstream authors and licenses](CREDITS.md).

**Up to 28 FPS without Frame Generation** on the Intel Arc B580 during the best five-second window of a two-minute KR06B test. That run averaged **23.41 base FPS**. The result comes from a development build and varies with the scene.

[Download 0.7.0 for Windows x64](https://github.com/gustavoakitoakitonero-create/Akito-X-Arc-Community/releases/tag/v0.7.0) · [Install or update](START-HERE.md) · [Benchmarks](https://gustavoakitoakitonero-create.github.io/Akito-X-Arc-Site/) · [Changes](CHANGELOG.md)

## Português

**Launcher de código aberto para Intel Arc, por Gustavo Akito.** Na B580, o Akito X ARC chegou a **28 FPS sem geração de quadros** durante cinco segundos. A média do percurso completo de dois minutos ficou em **23,41 FPS base**. O ensaio usou a versão experimental KR06B, com saída em Full HD. O desempenho varia com a cena.

[Instalar ou atualizar](START-HERE.md#instalação-ou-atualização) · [Medição completa](https://gustavoakitoakitonero-create.github.io/Akito-X-Arc-Site/pt-br.html)

## Intel Arc A-Series and B-Series testers wanted

Players with A-Series and B-Series cards can help check distant objects, trees, boats, controls and frame times. Please report clean runs too. Share the GPU, driver, build, scene, resolution, RT and FG settings, time played and reproducible symptoms. Omit personal data, saves, logs and game assets.

**Procuramos testadores com placas Arc A e B.** Entre em **#my-intel-gpu**, consulte **#open-testing** e conte como foi em **#results-and-bugs**. Não é preciso programar.

[Discord](https://discord.gg/sGXFsScgjz) · [Fluxer](https://fluxer.gg/MAJWu49z)

## What is included

- Windows launcher, local game and controller configuration, shader preparation, cache reuse, and a DirectX 12 path built from Battlemage Unified v0.6.1-test with Akito changes.
- Independent Series S and Series X profiles. PS5 Pro is an experimental quality preset on the Series X execution path with XeSS. Native PS5 emulation and PSSR are unavailable.
- B580-specific individual descriptor counters, temporary CPU memory reuse and hybrid uploads. These settings can be disabled for a single launcher process with `AKITO_BM4_DISABLE=1`. This keeps the same integrated core.
- The earlier DX12 path and experimental Vulkan code remain available. The integrated Series S DX12 path is the reference. Use the built-in B580 preset after upgrading to avoid inheriting incompatible options.
- The package uses your own local cache and data folders. The launcher verifies the matching executables and DX12 shader inventory before use. Download missing runtimes through the launcher.

## Tested configuration

Windows 11 x64, Intel Core i7-10700K, 32 GB RAM, Intel Arc B580 12 GB, driver 32.0.101.9261. Use an AVX2 CPU, WebView2, a compatible DX12 driver and an authorized installation. Start with Series S, 1080p output, XeSS Balanced, hardware RT, high global illumination, and Frame Generation and Async Compute off.

| Development test | Duration | Mean base FPS | What was observed |
| --- | ---: | ---: | --- |
| KR06B, individual counters and CPU reuse | 120 s | 23.41 | 2,810 frames. Best five seconds averaged 28.00 FPS |
| KR06B, counters, CPU reuse and hybrid uploads | 300 s | 21.74 | Player reported stable image and controls |
| W1, stationary balcony camera | 120 s | 16.22 | Independent research build, 9.94 FPS 1% low |

The first test used DX12, Series S, XeSS at 1136 × 640 to 1920 × 1080, hardware RT, a 120 FPS cap and FG off. We counted engine frames in 24 consecutive five-second intervals. The interval from 50 to 55 seconds contained 140 frames. Per-second counts were 28, 27, 27, 30 and 28. The complete sample lasted 120.015 s. The 1% low was 13.05 FPS. P50/P95/P99 frame times were 41.66/59.01/70.87 ms. The route and executable affect results. These measurements do not certify a frame rate for the portable build.

## Current limits

The player confirmed that the BM2 Series S session on the B580 no longer showed the earlier object flicker, disappearing trees or misplaced geometry. Other cards, scenes and drivers still need coverage. Boats can flip or move slowly in heavier Series X and Pro scenes. GPU hangs have occurred in earlier experiments. Stop after a driver hang and keep system protections enabled. Sustained 30 base FPS remains an open target. The portable build needs wider gameplay validation.

## Build the public source

Use a clean checkout in a path without spaces on Windows x64, Rust 1.98.1 via rustup, Visual Studio C++ tools, Windows SDK with DXC on PATH, WebView2, PowerShell 7.4+, Node.js 24 and pnpm 11.25. Internet is needed for uncached dependencies and notices.

```powershell
./scripts/community-build.ps1
```

The script builds the integrated renderer in `battlemage/` and the original backend at the root, compiles the shaders, tests the launcher and writes the ZIP and checksums in `out/`. Extract the package outside the source tree before first use.

## Licensing

GPL-3.0-or-later with third-party notices preserved. See [LICENSE](LICENSE), [CREDITS.md](CREDITS.md), [VODKA history](README-VODKA.md) and the source archive for this version. No game files, save data, personal caches or vendor runtime DLLs are distributed. Independent project, unaffiliated with Intel, Microsoft or Sony.
