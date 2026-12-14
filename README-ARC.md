# Akito X Arc

Fork local de VODKA, de skuza e colaboradores, criado em 12/12/2026 a partir de `88d765f726927340520885a15d95ec960cc3e2ce`. O histórico local a partir dessa revisão está na branch `akitox-arc`. As alterações deste fork seguem a GPL-3.0-or-later do projeto. Consulte [LICENSE](LICENSE). Bibliotecas externas conservam seus respectivos termos.

## Política de backups

O primeiro gameplay interativo comprovado gera 002_First_Gameplay. Depois, 003_DX12_30FPS_Stable registra 30 FPS reais e sustentados e 004_DX12_60FPS_Stable registra 60 FPS reais e sustentados em DX12. Só após validar e restaurar 004 começa o estudo de Vulkan ou da arquitetura híbrida. Antes de alterações estruturais ou de alto risco, faça uma cópia Pre_Change. Toda cópia exige verificação, restauração e réplica no disco E, sem sobrescrever versões anteriores.

Use scripts/checkpoint-arc.ps1 com -Name Pre_Change antes de intervenções de risco. Para os marcos numerados, use -Name com o identificador do marco e -GameplayValidated apenas depois de confirmar as evidências da sessão. A opção registra a validação humana. Preserve os registros técnicos do percurso em out/reports.

## Usar o perfil Intel

1. Abra **AkitoX-Arc.exe** em out\Arc-DX12. A janela de preparação pode aparecer na primeira abertura. O núcleo esperado ao lado do launcher é `AkitoXArcCore.exe`.
2. Na tela de jogo ou em **Configurações → Reconstrução de imagem**, escolha **Qualidade**, **Equilibrado** ou **Desempenho**. O fork prioriza a B580 e depois as demais Arc discretas reconhecidas, preservando a ordem DXGI em caso de empate.
3. Cada perfil seleciona XeSS Super Resolution e desliga Reflex e reconstrução de raios DLSS. Para uma referência nativa, desligue o upscaler e confira a resolução interna efetiva antes de classificar a captura.
4. Este fork restringe a apresentação a quadros de base. As opções de geração, interpolação e MFG estão desativadas no núcleo e ausentes do pacote. XeLL não está incluído. A documentação histórica de origem pode descrever recursos fora deste pacote.
5. Use somente títulos autorizados neste ambiente. Os testes do launcher e do dispositivo são independentes da execução de um título.

O launcher inicia em português brasileiro. As configurações e o WebView ficam em `%APPDATA%\app.akitox.arc`. Não há migração automática dos saves. A atualização automática do projeto de origem está desconectada para preservar as mudanças locais. Para voltar à instalação anterior, use o launcher original no diretório de origem.

## Controles e benchmark

- **F9** alterna a telemetria.
- **Ctrl + F9** inicia um percurso automático relativo. Use em modo local, com o personagem a pé, em área livre. Há 10 segundos de aquecimento e 120 de registro. O controle atua apenas nos analógicos do título. O percurso combina quatro curvas com trechos retos, sem conhecimento do terreno ou detecção de obstáculos.
- **Shift + F9** marca uma medição com controle manual. Repetir o atalho encerra a coleta sem pontuar. Perda de foco, oclusão, abertura de F10, geração de quadros e preparação que bloqueia a entrada invalidam a amostra. O percurso entrega o controle ao detectar ação no teclado ou movimento deliberado do controle.
- Examine os arquivos de intervalos, o resumo TXT e as séries de memória DXGI (*.dxgi.csv) e de cena (*.scene.csv) criados em `benchmarks` dentro da pasta de dados. Compare somente amostras de jogo confirmadas no mesmo local e percurso. A análise local usa Node.js 24.

~~~powershell
$dir = Join-Path $env:APPDATA 'app.akitox.arc\data\benchmarks'
Get-ChildItem -LiteralPath $dir -Filter 'arc-*.csv' | Where-Object Name -Match '^arc-\d+-\d+\.csv$' | ForEach-Object {
    node scripts/arc-benchmark.mjs $_.FullName
}
~~~

A captura inclui cinco faixas de 32 pixels do plano principal, antes das sobreposições adicionadas pelo host. Os arquivos contêm contagens, sem pixels. A linha inicial, a mudança de formato, uma lacuna na sequência ou uma leitura perdida não geram uma comparação de movimento. Zero regiões alteradas pode indicar uma pausa, uma câmera parada ou congelamento. Alteração de cor também pode resultar de ruído ou de uma animação local. O resultado não comprova por si só gameplay, movimento do personagem ou exibição física.

O arquivo de cena também registra, por intervalo de submissão, as chamadas de computação, consultas ao cache, tempo de tradução de shaders, criações e carregamentos de pipelines e a soma dos tempos nessas operações. Trabalhadores paralelos podem terminar no mesmo intervalo. Os tempos das tarefas não devem ser somados ao tempo de quadro nem atribuídos automaticamente à sua causa.

A gravação final é assíncrona. Espere o resumo TXT antes de analisar a série. Para cruzar com os contadores de CPU, GPU, RAM e energia, consulte [o coletor para B580](VALIDACAO-B580.md). Use o mesmo modo de instrumentação em comparações de desempenho.

Consulte o [relatório e plano de validação](RELATORIO-E-PLANO-ARC.md) para evidências, critérios e limites do diagnóstico.

## Reproduzir a compilação local

Use PowerShell 7 na raiz do fork com a versão Rust do projeto, MSVC, Windows SDK e DXC, WebView2, Node.js 24 e pnpm. Os comandos abaixo preservam os arquivos de dependências travados.

~~~powershell
$env:VODKA_BUILD_ID = 'akitox-arc-dx12-scene-01'
cargo build --release --locked -p larp --bin akitox-arc-core
cargo test --locked -p larp-gpu -p larp-hle --lib arc_
$env:LARP_XESS_PATH = (Resolve-Path 'out\Arc-DX12\xess').Path
cargo test --locked -p larp-gpu --lib xess::tests::arc_b580_xess_device -- --ignored --nocapture
cargo test --locked -p larp-gpu --lib arc_bench::scene::device_test::arc_scene_b580 -- --ignored --exact --nocapture
Set-Location launcher
pnpm install --frozen-lockfile --ignore-scripts
node --test tests/*.test.mjs
pnpm run build
Set-Location src-tauri
cargo test --locked
cargo build --locked --release
~~~

O pacote local contém o launcher compilado em launcher/src-tauri/target/release/larp-launcher.exe sob o nome AkitoX-Arc.exe e o núcleo de target/release/akitox-arc-core.exe sob o nome AkitoXArcCore.exe. Os shaders são produzidos em target/shader-replace. As bibliotecas de terceiros preservam as licenças próprias em xess, D3D12, fsr e sdl3-license.txt. O [SDK XeSS 3.0.2 da Intel](https://github.com/intel/xess/releases/tag/v3.0.2) foi conferido por hash e assinatura das DLLs. O teste físico depende da B580 e do pacote XeSS verificado. A distribuição local não inclui arquivos do jogo.

## Verificação local

Depois de compilar e montar o pacote, execute **scripts/verify-arc-release.ps1** na raiz do fork. Ele compara os binários e shaders do pacote com a compilação local, verifica a lista de bibliotecas e suas assinaturas de conteúdo SHA-256, as licenças incluídas e os recursos do frontend. Para restaurar um checkpoint, consulte RESTORE.txt na cópia externa. A restauração do pacote é independente da recompilação, que precisa da toolchain e do cache de dependências ou de acesso aos respectivos registros.
