# Validação na Intel Arc B580

Use PowerShell 7 no Windows x64. Consulte o [guia de compilação](README-ARC.md). Mantenha o launcher normal e os dados pessoais separados das sessões de diagnóstico.

## Regressão

```powershell
cargo test --locked -p larp-gpu -p larp-shader -p larp-pipeline --lib
```

A contagem acima não cobre automaticamente os testes marcados como ignorados. Para repetir os dois ensaios físicos, use a B580 sem o jogo em execução e com as dependências já disponíveis para compilação offline.

```powershell
pwsh -NoProfile -File scripts/test-arc-pc-growth.ps1
pwsh -NoProfile -File scripts/test-arc-float3.ps1 -SdkDirectory .\sdk\build\native\bin\x64
```

O segundo comando supõe que o pacote Microsoft.Direct3D.D3D12 1.620.2 esteja extraído em `sdk`. Ajuste o caminho local. O script confere os hashes de D3D12Core.dll e d3d12SDKLayers.dll e os usa em uma pasta isolada de teste. Não inclua essa pasta na publicação.

## Opções de diagnóstico

| Variável no processo de teste | Função |
| --- | --- |
| `LARP_RT=off` | Mantém a estrutura de cena vazia nas chamadas de compatibilidade DXR |
| `LARP_ARC_PC_GROW=1` | Agrupa os pedidos concorrentes de crescimento da memória de sistema na B580 |
| `LARP_ARC_FLOAT3_BYTES=1` | Testa a leitura por bytes onde uma vista tipada válida ficaria nula |
| `LARP_D3D12_DRED=compute` | Ativa diagnóstico para investigar remoção da GPU |

Mude uma opção por vez. Use o mesmo percurso, driver, cache e resolução. Separe compilação de execução efetiva e recuse a amostra se houver perda de foco ou congelamento. Compare os intervalos do produtor e os de exibição separadamente.

## Como relatar erros

Informe modelo da GPU, driver, revisão, resolução interna e de saída, método de reconstrução, trecho do percurso, comportamento esperado e observado. Para falhas de dispositivo, acrescente apenas o código do erro, horário relativo e marcador DRED relevante, se disponível. Remova nomes pessoais, caminhos de usuário e identificadores. Não envie arquivos do jogo, saves, chaves, dumps, logs completos ou SDKs restritos.
