# Akito X Arc · Community 02

Launcher 0.6.1. Experimental Windows x64 test kit for Intel Arc graphics cards, with the B580 as our reference. Based on VODKA by skuza and contributors. Independent project, unaffiliated with Intel or Microsoft.

## Before you start

1. The [Community 01 release](https://github.com/gustavoakitoakitonero-create/Akito-X-Arc-Community/releases/tag/community-01) is the current download. Use [its own guide](https://github.com/gustavoakitoakitonero-create/Akito-X-Arc-Community/blob/community-01/START-HERE.md) and checksums for that package. To test the Community 02 source preview, follow [the local build instructions](README.md#build-community-02). Verify your build against the SHA256SUMS.txt generated alongside it. The build is unsigned. Keep Windows security protections enabled.
2. Extract to a new, writable folder outside the game installation. Keep the launcher, core and `shader-replace` together. Preserve your previous installation, settings and saves. This is an experimental build. It can crash or hang the GPU.
3. Use Windows 11 x64 with WebView2 and a current Intel graphics driver. Open **AkitoX-Arc.exe**. In Settings, confirm the core path points to **AkitoXArcCore.exe** in this new folder. A previous installation may have left a different path.
4. Before starting a test, open **Runtimes** (Componentes). Install the missing components from their publishers. The Arc profile lists DirectX 12 Agility, SDL3, XeSS Super Resolution and FSR Super Resolution. These downloads require internet access and are subject to their own licenses. Keep frame generation off. No game, key, save file or proprietary SDK is included.
5. Use only software authorized for your environment. For this test, enable hardware ray tracing, disable FG and MFG and record the actual input resolution and display resolution. Change one setting at a time. Stop after a device hang. Keep Windows TDR unchanged.

## What to report

Use the results forum in the Akito X Arc community. Include the exact build you used, GPU, driver, RAM, test duration, scene, settings, average FPS, 1% low if available, and steps to repeat any glitch. Redact personal data. Do not upload game files or complete crash dumps.

Known issues include distant objects flickering, strips crossing the view, incorrect water reflections and unresolved device hangs. The earlier 25.09 FPS result on the B580 belongs to run 96 on a different core. We have not validated sustained 30 FPS, the visual fix in gameplay, or other GPU models with this package.

[Complete corresponding source, license and build instructions](https://github.com/gustavoakitoakitonero-create/Akito-X-Arc-Community/tree/main) · [Project updates](https://gustavoakitoakitonero-create.github.io/Akito-X-Arc-Site/) · [Português](https://gustavoakitoakitonero-create.github.io/Akito-X-Arc-Site/pt-br.html)

## Português brasileiro

O download disponível é a Community 01. A Community 02 está em prévia no código-fonte. Identifique a versão testada e confira o SHA-256 do ZIP. Extraia tudo em uma pasta nova e separada dos jogos. Preserve os saves e o pacote anterior. Abra **AkitoX-Arc.exe**, confirme o caminho do **AkitoXArcCore.exe** desta pasta e instale os componentes ausentes em **Componentes**. Use apenas software autorizado. Ative o ray tracing por hardware e mantenha FG e MFG desligados. Se o driver travar, interrompa o teste. Relate modelo da GPU, driver, resolução, duração e o que observou. Não envie arquivos do jogo nem dados pessoais.

GPL-3.0-or-later. See LICENSE, CREDITS.md and THIRD-PARTY-NOTICES.txt. Modified by the Akito X Arc project, December 12–16, 2026.

## Intel Arc A-Series & B-Series testers needed · Precisamos de testadores com Intel Arc A e B

**Have an Intel Arc A-Series or B-Series GPU?** Help us check whether distant objects flicker or jump into view. A clean run matters too. You don’t need to code.

**Tem uma Intel Arc da série A ou B?** Ajude a descobrir em quais placas os objetos distantes piscam ou aparecem perto da câmera. Se a imagem ficar estável, conte também. Não precisa saber programar.

**[Join Discord · Entrar no Discord](https://discord.gg/sGXFsScgjz)  ·  [Join Fluxer · Entrar no Fluxer](https://fluxer.gg/MAJWu49z)**

Start in **#my-intel-gpu** with your model, VRAM and driver. See **#open-testing** for the current test and share your findings in **#results-and-bugs**.

Informe modelo, VRAM e driver em **#my-intel-gpu**. Veja o teste em **#open-testing** e envie o resultado em **#results-and-bugs**.

[English guide](https://gustavoakitoakitonero-create.github.io/Akito-X-Arc-Site/#test-guide) · [Guia em português](https://gustavoakitoakitonero-create.github.io/Akito-X-Arc-Site/pt-br.html#test-guide)
