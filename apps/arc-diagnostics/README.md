# Akito X Arc · Diagnóstico DX12 1.0

Aplicativo externo para Windows x64 e Intel Arc B580. Inicie ArcDiagnostico.exe antes ou durante uma sessão. O ícone azul de informação na bandeja oferece os comandos e a pasta de sessões. O programa fica oculto até ser chamado. O jogo continua independente. Fechar o diagnóstico encerra somente seus próprios coletores.

- Ctrl + Shift + F10 mostra ou oculta a janela sem ativá-la. Use --show para iniciar visível.
- Ctrl + Shift + F11 coloca uma marca com hora local e UTC em eventos.tsv. Pressione logo após observar uma falha. A marca inclui o atraso de reação.
- Se o atalho estiver ocupado, use o menu da bandeja. Saia pelo mesmo menu quando não precisar coletar. Janelas sem bordas permitem composição. Em tela cheia exclusiva o painel pode ficar invisível.
- A abertura pelo launcher não exige alteração do núcleo. Se houver mais de um AkitoXArcCore.exe use --pid com o PID escolhido. --once encerra o monitor após o processo. --log aponta para o core.log da sessão. Sem caminho explícito, se existir, só acompanha novas linhas do launcher.log do perfil. Use --no-log para excluir logs.
- Nenhuma entrada simulada, injeção no processo, envio à rede, modificação de drivers ou alteração de gráficos. Um painel externo ainda pode mudar a composição de vídeo. Use oculto para localizar um problema e sem o aplicativo para o controle de desempenho.

## Ler os dados

Em %LOCALAPPDATA%\AkitoX-Arc-Diagnostics cada execução tem uma pasta de hora UTC e PID. A pasta contém hashes de origem, séries de sensores e eventos de exibição, amostras.csv, eventos.tsv e Resumo.md ao encerrar. As gravações são locais. Arquive manualmente o que deseja manter. Para evitar misturar janelas, reinicie o aplicativo em observações acima de duas horas.

FPS Windows é 1000 dividido pela duração média dos eventos de exibição válidos da superfície observada nos últimos 10 segundos. A linha tracejada indica 33,3 ms. A escala do gráfico termina em 80 ms. Percentis usam o posto superior. O 1% low é o inverso da média das maiores durações de 1% da janela, com um mínimo de 100 eventos. O aplicativo rejeita séries fora de ordem, eventos incompatíveis, descontinuidades e leituras antigas. Tipos não classificados do PresentMon não comprovam imagens únicas. Não certifica FPS físico no monitor, movimento ou gameplay.

CPU é a fração da capacidade total do computador usada pelo processo. GPU é o motor mais ocupado do processo. GPU ativa vem de GPU Busy do PresentMon em eventos exibidos. RAM é o conjunto residente. VRAM vem do contador dedicado do processo. A potência se refere ao chip inteiro. Os valores são aproximados e provêm de relógios diferentes. — indica ausência de dado. A atualização de sensores é de aproximadamente 1 Hz. Custo soma painel e seus processos, excluindo serviço externo e compositor. O diagnóstico sinaliza hipóteses para testes, sem somar tempos que podem se sobrepor.

O detector de pulsos requer linhas Arc RGB rows opcionais do núcleo, disponíveis nos candidatos de diagnóstico. O painel não habilita cópias de GPU e não identifica personagens. A análise detalhada de cor usa scripts/arc-rgb-stages.mjs. Se o observador do núcleo gerar arc-removal no diretório de dados, o resumo pode incorporar o incidente para o mesmo PID e período. O DRED indica progresso, sem atribuir culpa à próxima operação. Para reprocessar, use ArcDiagnostico.exe --summary pastaDaSessão --dred arquivoDoObservador.log. O analisador adicional do repositório pode comparar os intervalos de 1, 5 e 30 segundos anteriores ao incidente por node scripts/arc-incident-window.mjs out/reports destino.json pastaDaRodada [outraPasta]. Exige as séries de commit de QA a 10 Hz com respectivos metadados, além dos logs do núcleo e do observador.

## Compilação e validação

Na raiz do fork, com PowerShell 7, SDK .NET com Roslyn e .NET Framework 4.8 x64, Visual Studio C++, Intel PresentMon 2.5.1 em execução e os cabeçalhos oficiais verificados pelos scripts do repositório, use diretórios novos.

~~~powershell
pwsh -File scripts/build-arc-display.ps1 -IncludeDir $pmHeaders -OutDir $pm
pwsh -File scripts/build-arc-telemetry.ps1 -IntelEnergy -Offload -NewToolsDir $sensors
pwsh -File apps/arc-diagnostics/build.ps1 -DisplayDir $pm -ToolsDir $sensors -OutDir $app
pwsh -File apps/arc-diagnostics/measure.ps1 -DisplayDir $pm -PanelDir $app -OutDir $reports
~~~

O último comando usa a janela DX12 própria da B580, com nove passagens em três ordens e dois coletores. Mede apenas cadência antes de Present para a carga com frequência solicitada de 30 Hz. Os helpers são verificados por SHA-256 incluído ao compilar. Preserve a pasta de distribuição e as licenças. Fontes no repositório do fork sob GPL-3.0-or-later. Bibliotecas proprietárias de sistema e runtime Intel não são empacotadas.
