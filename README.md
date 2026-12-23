# Akito X ARC 0.7.1 · Battlemage Edition

**Open-source Windows launcher for Intel Arc graphics cards.** Akito X ARC is a community fork of VODKA with an integrated Battlemage DX12 renderer. Project author and maintainer · [Gustavo Akito](https://github.com/gustavoakitoakitonero-create). See [upstream authors and licenses](CREDITS.md).

**Up to 29.8 FPS without Frame Generation** in lighter bay/underwater windows on the Intel Arc B580, **23.22–24.00 base FPS** in two-minute open-world ReBAR Direct runs (**0 pauses >100 ms** in 2,728 frames, **−0.76 GiB VRAM**), and **19.26 base FPS @ 7.6–7.7k draws** in heavy veranda→street testing using the exact public shader pack. Results vary with scene and route.

[Download 0.7.1 for Windows x64](https://github.com/gustavoakitoakitonero-create/Akito-X-Arc-Community/releases/tag/v0.7.1) · [Install or update](START-HERE.md) · [Benchmarks](https://gustavoakitoakitonero-create.github.io/Akito-X-Arc-Site/) · [Changes](CHANGELOG.md)

## Português

**Launcher de código aberto para Intel Arc, por Gustavo Akito.** A **0.7.1** ativa **ReBAR Direct (`GPU_UPLOAD`)** (`89–92%` do heap e `99,2–99,8%` dos objetos gravados direto na GPU — **398× menos cópias**), coalescimento isolado de `object_send`, otimizações DX12 W1–W6 e **5 novos shaders HLSL abertos** para Intel Xe2 (ArcVI + Darner `v2026.12.22.01` sem `[WaveSize(32)]` + `Gather_Secondary`). Na B580 (1080p, XeSS Equilibrado, RT Hardware, FG OFF): **23,22–24,00 FPS base** (`P50 39,5–40,0 ms`, **0 pausas >100 ms** em 2.728 quadros e **−0,76 GiB VRAM**) no percurso aberto e **19,26 FPS @ 7,6–7,7k draws** na rota pesada veranda→rua. O cache de shaders `larp-shader` da 0.7.0 permanece 100% compatível.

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
| **0.7.1 public shader pack (`W7`, heavy veranda→street)** | 120 s | 17.18 (19.26 @ 7.6–7.7k) | Avg 8,882 draws (peak 13,582); P50 52.69 ms, `prep 6.1 ms`, `small 2.62 ms`, VRAM 8.07 GiB |
| **0.7.1 ReBAR Direct (`W6C`, open world + bay)** | 120 s | **23.22** | 2,728 frames, **0 pauses >100 ms** (`worst 95.39 ms`), P50 40.03 ms, VRAM 7.78 GiB* |
| **0.7.1 ReBAR Direct (`W6B`, open world + bay)** | 120 s | **24.00** | 2,951 frames, 1 pause >100 ms (`worst 107.08 ms`), P50 39.50 ms, VRAM 7.71 GiB* |
| KR06B, individual counters and CPU reuse (0.7.0) | 120 s | 23.41 | 2,810 frames. Best five seconds averaged 28.00 FPS |
| KR06B, counters, CPU reuse and hybrid uploads | 300 s | 21.74 | Player reported stable image and controls |

*\*Includes 1–2 brief underwater windows (`1.2–3.4k` draws). Even strictly inside matched `5.0–6.5k` and `8.0–9.5k` draw bands, ReBAR Direct delivered +1.5 to +3.0 FPS with −48% `prep_ms`, −57% `submit.small`, and −0.76 to −0.83 GiB VRAM.*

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
