# Akito X ARC 0.8.0 — Battlemage Edition

## Português · Início Rápido

1. Extraia o pacote completo em uma pasta própria com permissão de escrita, fora da pasta do jogo. Mantenha os três executáveis, as pastas de shaders (`dx12/` e `shader-replace/`) e as licenças juntos.
2. Abra **AkitoX-Arc.exe**. Em **Configurações**, aponte sua instalação autorizada do jogo e confira as pastas de dados, saves e cache.
3. Em **Componentes**, verifique ou instale DirectX 12 Agility SDK, SDL3 e Intel XeSS Super Resolution (FSR também está disponível).
4. Para a **Intel Arc B580**, selecione **Padrão B580 · Series S**, DirectX 12, `1920 × 1080`, **XeSS Equilibrado**, **RT por hardware**, **Async Compute desligado** e **Geração de Quadros desligada**.
5. Conclua a preparação de shaders e clique em **Jogar**. O ajuste de threads da tradução diferida (`LARP_DEFER_LISTS`) e do pré-carregamento adapta-se automaticamente ao processador do PC.
6. As preferências da `0.8.0` são gravadas em `launcher-config-0.8.0.json` sem alterar arquivos de versões anteriores (`0.7.2` ou `0.7.1`). Seus saves e o cache `bm2-dx12` continuam preservados. Use os botões **PT-BR / EN** na barra lateral (ou **Configurações → Aparência e idioma**) para alternar o idioma do launcher em 1 clique.

## English · Quick Start

1. Extract the entire package into a writable folder outside the game directory. Keep all three executables, both shader folders (`dx12/` and `shader-replace/`), and all license files together.
2. Open **AkitoX-Arc.exe**. Use the **PT-BR / EN** quick buttons in the left sidebar (or **Settings → Appearance & Language**) to switch the launcher to English at any time. In **Settings**, point to your authorized game installation and verify your data, save, and cache paths.
3. In **Runtimes**, verify or install DirectX 12 Agility SDK, SDL3, and Intel XeSS Super Resolution (FSR is also available).
4. For **Intel Arc B580**, select **B580 Default · Series S**, DirectX 12, `1920 × 1080`, **XeSS Balanced**, **Hardware RT**, **Async Compute Off**, and **Frame Generation Off**.
5. Complete shader preparation and click **Play**. Deferred command-list translation workers (`LARP_DEFER_LISTS`) and shader preload threads automatically scale to your host CPU.
6. Preferences for `0.8.0` are stored in `launcher-config-0.8.0.json` without modifying earlier `0.7.2` or `0.7.1` settings. Existing saves and `bm2-dx12` caches remain compatible.
