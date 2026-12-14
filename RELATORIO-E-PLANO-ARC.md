# Intel Arc B580 · Diagnóstico de 13 de dezembro de 2026

## Onde estamos

Na rodada 96 acompanhamos a personagem no alojamento, junto à janela e ao mural, e a transição para o corredor. Houve movimento da câmera e sinal de áudio. O percurso inclui uma cena dirigida. Ainda não validamos dois minutos contínuos de controle livre em regiões diferentes.

### Medições

O teste rodou em uma B580 de 12 GB, driver 32.0.101.9261, i7-10700K, 32 GB de RAM, Windows 11 e DirectX 12. O núcleo `d7b403e` usou o perfil Series S, rota 005, XeSS SR de 768 × 432 para 1920 × 1080, limite de 60 FPS, RT desligado, sem geração de quadros e com DRED ativo. A fila inicial preparou 3.485 pipelines. Após dez segundos de aquecimento, o registro durou 120,008911 segundos.

| Indicador | Rodada 96 |
| --- | ---: |
| FPS médio do produtor | 25,09 |
| 1% low do produtor | 13,97 FPS |
| Tempo de quadro médio | 39,86 ms |
| P50 / P95 / P99 do produtor | 38,37 / 53,58 / 61,24 ms |
| Intervalos do produtor / eventos de exibição do Windows | 3.011 / 3.011 |
| Descartes registrados pelo Windows | 0 |
| Exibição estimada pelos intervalos do Windows / 1% low | 25,09 / 14,81 FPS |
| Segundos com pelo menos 30 eventos | 16 de 120 |
| GPU ativa média / P95 | 39,53 / 50,99 ms |
| Motor mais ocupado do processo, média | 97,68% |
| CPU do processo / total, médias | 65,60% / 73,38% |
| RAM residente / commit privado, médias | 9,80 / 19,69 GiB |
| VRAM dedicada do processo, média | 8,56 GiB |
| Temperatura máxima da GPU | 59 °C |

A GPU ficou ativa por mais de 33,33 ms em 2.587 intervalos. Esse é o tempo total disponível para cada quadro a 30 FPS. A rodada 93 registrou 25,06 FPS com instrumentação comparável. Não há evidência de ganho relevante de FPS na 96. Eventos de apresentação e exibição não comprovam imagens únicas nem medem a latência física do monitor.

## Erros, mudanças e evidências

### Picos de memória

No teste isolado, 12 threads pediram 64 KiB cada ao mesmo tempo. O caminho anterior podia reservar 12 blocos de 128 MiB. A alteração `d7b403e` permite que uma thread crie o bloco e as demais procurem espaço novamente após a publicação. A espera é limitada e há uma alternativa de alocação individual.

Nas seis repetições de referência foram 1.536 MiB por lote. Nas seis com o agrupamento, 128 MiB. A diferença de 1.408 MiB se aplica a essa carga específica. No jogo, dois crescimentos de memória para upload agruparam nove solicitantes adicionais sem expiração da espera. Também restringimos a inspeção do cache de shaders da NVIDIA a adaptadores desse fabricante.

### Tela parcial, piscadas e objetos escuros

A grade de iluminação confere o tamanho efetivo da máscara e o formato dos recursos. O perfil B580 também tem opções de sincronização da memória compartilhada de grupos de compute e de divisão de listas DIRECT longas. Não extrapolamos uma correção de resolução para todas as cenas.

Na rodada 96, quatro ocorrências de verde já apareciam nas duas leituras pareadas da entrada do XeSS. Só havia quatro amostras da saída, insuficientes para comparar a sequência temporal. Não há base para atribuir a falha ao XeSS. Um escurecimento amplo apareceu no quadro 7.358.

### Leituras nulas de três componentes

Os deslocamentos 47.440 e 92.960 não são múltiplos de 12. O código anterior podia recusar a vista do buffer porque não havia espaço para um recurso sobreposto na posição necessária. Uma solução com reserva inicial de 128 KiB passou no teste físico em um ramo separado. A candidata escolhida usa o deslocamento em bytes do próprio recurso, sem reserva adicional.

A revisão `3f16840` exige B580, formato tipado R32G32B32_FLOAT, extensão válida, suporte a ID3D12Device15 e OPTIONS22. A [especificação de vistas do Direct3D 12](https://microsoft.github.io/DirectX-Specs/d3d/D3D12RevisedCreateViews.html) permite alinhamento de quatro bytes nesse formato. Mantemos a recusa segura quando o dispositivo ou a faixa não permitem a leitura.

O teste comum com o runtime do sistema recusou a primeira leitura. Com o Agility SDK 1.620.2 e a camada de depuração correspondente, o teste físico fez 18 leituras, comparou 972 palavras de 32 bits e registrou zero mensagens. A regressão de GPU, pipelines e shaders aprovou 562 testes, com 61 ignorados pela suíte normal. Executamos o teste físico separadamente. A compilação Release terminou com sucesso. **Esse candidato é posterior à rodada 96. Ainda não medimos seu efeito no jogo.**

### Remoção do dispositivo

Na rodada 95, o quadro 4.801 terminou com DXGI_ERROR_DEVICE_HUNG (0x887A0006) e o Windows registrou LiveKernelEvent 141. A memória comprometida disponível só caiu abaixo de 4 GiB cerca de 1,55 s depois da notificação de remoção. A falha de mapeamento do XeSS também surgiu depois. Não identificamos a causa raiz. A rodada 96 terminou pelo limite de tempo do supervisor, sem uma nova remoção. Mantivemos o TDR do Windows intacto.

## Próximos testes

1. Comparar a mesma rota com e sem a correção da vista por bytes, mantendo RT e geração desligados.
2. Correlacionar as piscadas com os dados de iluminação por quadro e verificar a estabilidade em trajetos livres.
3. Reduzir o tempo ativo da GPU e medir a sobrecarga de instrumentação.
4. Validar 30 FPS sustentados, preservar a versão e prosseguir para 60 FPS no DirectX 12.
