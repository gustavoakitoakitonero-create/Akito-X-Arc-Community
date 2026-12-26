# Akito X ARC 0.8.0 — Battlemage Edition

[Windows x64](https://github.com/gustavoakitoakitonero-create/Akito-X-Arc-Community/releases/download/v0.8.0/Akito-X-ARC-0.8.0-win64.zip) · [Source / Código](https://github.com/gustavoakitoakitonero-create/Akito-X-Arc-Community/releases/download/v0.8.0/Akito-X-ARC-0.8.0-source.zip) · [SHA-256](https://github.com/gustavoakitoakitonero-create/Akito-X-Arc-Community/releases/download/v0.8.0/SHA256SUMS.txt)

## English

Akito X ARC is an experimental, open-source Windows x64 launcher and DirectX 12 runtime for Intel Arc GPUs. Gustavo Akito maintains this VODKA fork with the Battlemage Unified renderer.

- **More CPU configurations.** The launcher adjusts command translation and pipeline preload workers to the logical processors available. On the tested i7-10700K it used six workers for each task. Other CPUs still need field testing.
- **Parallel command translation.** The W21 renderer translates command lists on dedicated threads and reuses submission queues. The launcher keeps existing pipeline caches and imports older settings into a separate 0.8.0 configuration.
- **PT-BR / EN.** Switch languages from the launcher sidebar.

**Public package.** The DX12 set contains 413 files built from public shader sources, including metadata. It omits 83 local-only files and uses public versions of 14 other files. The performance figures below come from internal W21 testing with a different shader set. Actual frame rates with this download may differ.

Extract the entire Windows ZIP to a new writable directory. Open **AkitoX-Arc.exe**, select your own authorized installation and check **Runtimes** before preparing shaders. The ZIP excludes game content, saves, caches and vendor runtime DLLs.

## Português

O Akito X ARC é um launcher experimental de código aberto para Windows x64 e placas Intel Arc. Gustavo Akito mantém este fork do VODKA com o renderizador DirectX 12 do Battlemage Unified.

- **Suporte a outros processadores.** O launcher ajusta as threads de tradução de comandos e de pré-carregamento de pipelines conforme os processadores lógicos disponíveis. No i7-10700K testado foram seis para cada tarefa. Procuramos testes em outras CPUs.
- **Tradução paralela de comandos.** A W21 distribui as listas entre threads dedicadas e reutiliza as filas de envio. O launcher preserva os caches e importa preferências anteriores para um arquivo separado da 0.8.0.
- **PT-BR / EN.** Troque o idioma pela barra lateral do launcher.

**Pacote público.** O conjunto DX12 contém 413 arquivos gerados a partir de fontes públicas, incluindo metadados. Excluímos 83 arquivos de uso local e usamos as versões públicas de outros 14. As medições abaixo são do teste interno W21 com outro conjunto de shaders. O desempenho deste download pode variar.

Extraia o ZIP completo em uma pasta nova com permissão de escrita. Abra **AkitoX-Arc.exe**, selecione sua instalação autorizada e confira os **Componentes** antes de preparar os shaders. O ZIP exclui conteúdo do jogo, saves, caches e DLLs de fornecedores.

## Downtown Dense · Centro urbano denso

**Internal benchmark / Medição interna · 4 × 150 s · A/B/B/A · Frame Generation OFF**

Intel Core i7-10700K · Intel Arc B580 12 GB · 32 GB RAM · Windows 11 · 32.0.101.9261 · DirectX 12 · Series S · 1080p · XeSS Balanced (1136 × 640) · Hardware RT ON · Async OFF

| Metric / Métrica | W18B | W21 | Change / Variação |
|---|---:|---:|---:|
| Base FPS / FPS base | 20.240 | 21.813 | +7.77% |
| CPU–GPU gap / Intervalo | 10.483 ms | 6.796 ms | −35.2% |
| GPU 3D | 76.93% | 84.03% | +7.10 pp |

Frames over 100 ms varied between runs (7 in B1, 0 in B2). Sustained 25 and 30 base FPS and native-resolution testing remain goals.

A primeira passagem da W21 teve 7 quadros acima de 100 ms e a segunda teve zero. As próximas metas são 25 e 30 FPS base estáveis e testes em resolução nativa.

**Intel Arc A-Series and B-Series testers wanted / Procuramos testers Intel Arc das séries A e B.** Share your CPU, GPU, driver, scene and base FPS. Informe CPU, placa, driver, cena e FPS sem geração de quadros. Please keep personal files private. Não envie arquivos pessoais.

[Discord](https://discord.gg/sGXFsScgjz) · [Fluxer](https://fluxer.gg/MAJWu49z)

## Build / Compilação

Use Windows x64, Rust 1.98.1 with MSVC, Windows SDK with DXC, WebView2, PowerShell 7.4+, Node.js 24 and pnpm 11.25. In a fresh checkout without spaces in the path, run the following from the repository root. Execute na raiz de uma cópia limpa em um caminho sem espaços.

```powershell
./scripts/community-build.ps1
```

See [START-HERE](START-HERE.md), [CHANGELOG](CHANGELOG.md), [credits and upstream contributions](CREDITS.md) and [GPL-3.0-or-later](LICENSE). The project is independent of Intel, Microsoft and Sony.
