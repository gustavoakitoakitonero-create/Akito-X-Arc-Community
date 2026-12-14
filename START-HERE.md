# Akito X Arc · Community 01

Experimental Windows x64 test kit for Intel Arc graphics cards, with the B580 as our reference. Based on VODKA by skuza and contributors. Independent project, unaffiliated with Intel or Microsoft.

## Before you start

1. Download only from [the project release](https://github.com/gustavoakitoakitonero-create/Akito-X-Arc-Community/releases/tag/community-01). Verify the ZIP with `Get-FileHash -Algorithm SHA256 .\Akito-X-Arc-Community-01-win64.zip` in PowerShell. Compare the full value with SHA256SUMS.txt. The build is unsigned. Keep Windows security protections enabled.
2. Extract to a new, writable folder outside the game installation. Keep the launcher, core and `shader-replace` together. Preserve your previous installation, settings and saves. This is an experimental build. It can crash or hang the GPU.
3. Use Windows 11 x64 with WebView2 and a current Intel graphics driver. Open **AkitoX-Arc.exe**. In Settings, confirm the core path points to **AkitoXArcCore.exe** in this new folder. A previous installation may have left a different path.
4. Before starting a test, open **Runtimes** (Componentes). Install the missing components from their publishers. The Arc profile lists DirectX 12 Agility, SDL3, XeSS Super Resolution and FSR Super Resolution. These downloads require internet access and are subject to their own licenses. Keep frame generation off. No game, key, save file or proprietary SDK is included.
5. Use only software authorized for your environment. For a baseline, keep ray tracing off and record the actual input resolution and display resolution. Change one setting at a time. Stop after a device hang. Keep Windows TDR unchanged.

## What to report

Use the results forum in the Akito X Arc community. Include Community 01, GPU, driver, RAM, test duration, scene, settings, average FPS, 1% low if available, and steps to repeat any glitch. Redact personal data. Do not upload game files or complete crash dumps.

Known issues include green or black flicker, dark geometry and unresolved device hangs. The earlier 25.09 FPS result on the B580 belongs to run 96 on a different core. We have not validated sustained 30 FPS, the visual fix in gameplay, or other GPU models with this package.

[Complete corresponding source, license and build instructions](https://github.com/gustavoakitoakitonero-create/Akito-X-Arc-Community/tree/community-01) · [Project updates](https://gustavoakitoakitonero-create.github.io/Akito-X-Arc-Site/) · [Português](https://gustavoakitoakitonero-create.github.io/Akito-X-Arc-Site/pt-br.html)

## Português brasileiro

Confira o SHA-256 do ZIP. Extraia tudo em uma pasta nova e separada dos jogos. Preserve os saves e o pacote anterior. Abra **AkitoX-Arc.exe**, confirme o caminho do **AkitoXArcCore.exe** desta pasta e instale os componentes ausentes em **Componentes**. Use apenas software autorizado. Comece com ray tracing e geração de quadros desligados. Se o driver travar, interrompa o teste. Relate modelo da GPU, driver, resolução, duração e o que observou. Não envie arquivos do jogo nem dados pessoais.

GPL-3.0-or-later. See LICENSE, CREDITS.md and THIRD-PARTY-NOTICES.txt. Modified by the Akito X Arc project, December 12–13, 2026.
