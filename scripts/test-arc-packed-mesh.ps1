#Requires -Version 7
# SPDX-License-Identifier: GPL-3.0-or-later
param([switch]$Wide,[switch]$GroupCounts,[switch]$EyePlane,[switch]$Agility,[switch]$Retail,[string]$OutputRoot=(Join-Path (Split-Path $PSScriptRoot -Parent) 'out\reports'))
$ErrorActionPreference='Stop'
$mode=if($Retail -or $Agility){'retail'}else{'debug'}
$name='packed-mesh-'+(Get-Date -Format yyyyMMdd-HHmmssfff)
$out=Join-Path $OutputRoot $name
New-Item -ItemType Directory -Path $out | Out-Null
$log=Join-Path $out 'result.log'
$result='FALHA'
Push-Location $out
try {
    $flags=@()
    if($Agility){
        $src=Join-Path (Split-Path $PSScriptRoot -Parent) 'out\Arc-DX12-Alloc-acea7d7\D3D12\D3D12Core.dll'
        $pin='70A6D47D335B4A15180544C01A35B84474522A369DC582D85FE057313A3AEAA0'
        if((Get-FileHash -LiteralPath $src).Hash -ne $pin){throw 'Agility source hash'}
        New-Item -ItemType Directory -Path D3D12 | Out-Null
        Copy-Item -LiteralPath $src -Destination D3D12
        if((Get-FileHash -LiteralPath D3D12\D3D12Core.dll).Hash -ne $pin){throw 'Agility hash'}
        $flags+='/DARC_AGILITY'
    }
    $vswhere=Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
    $vs=& $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
    Import-Module (Join-Path $vs 'Common7\Tools\Microsoft.VisualStudio.DevShell.dll')
    Enter-VsDevShell -VsInstallPath $vs -SkipAutomaticLocation -DevCmdArguments '-no_logo -arch=x64 -host_arch=x64'
    $dxc=Join-Path ${env:ProgramFiles(x86)} 'Windows Kits\10\bin\10.0.28000.0\x64\dxc.exe'
    $defs=@()
    if($EyePlane){
        if($GroupCounts){throw 'Use apenas um ensaio por vez'}
        $Wide=$true
        $flags+='/DEYE_AUDIT'
        $defs+=@('-D','EYE_AUDIT=1')
    }
    if($GroupCounts){$Wide=$true; $flags+='/DCOUNT_AUDIT'; $defs+=@('-D','COUNT_AUDIT=1')}
    if($Wide){ $flags+='/DWIDE'; $defs+=@('-D','WIDE=1') }
    foreach($entry in 'ms,meshMain','ps,ps'){
        $stage,$fn=$entry.Split(',')
        & $dxc @defs -T "${stage}_6_5" -E $fn -Fo "packed-$stage.dxil" "$PSScriptRoot\arc-packed-mesh.hlsl" 2>&1 | Tee-Object -FilePath $log -Append
        if($LASTEXITCODE){throw "DXC $stage"}
    }
    & cl.exe @flags /nologo /std:c++20 /O2 /EHsc /utf-8 /W4 /WX /Fe:packed.exe "$PSScriptRoot\arc-packed-mesh.cpp" d3d12.lib dxgi.lib 2>&1 | Tee-Object -FilePath $log -Append
    if($LASTEXITCODE){throw 'MSVC'}
    if(Get-Process AkitoXArcCore -ErrorAction SilentlyContinue){throw 'Aguardar saída do jogo antes de isolar a GPU'}
    & .\packed.exe $mode 2>&1 | Tee-Object -FilePath $log -Append
    if($LASTEXITCODE -or !(Select-String -LiteralPath $log -Pattern '^PASS$' -Quiet)){throw 'GPU ou comparação'}
    $result='APROVADO'
} catch {
    $_.Exception.Message | Add-Content -LiteralPath $log
    throw
} finally {
    $body=[Net.WebUtility]::HtmlEncode([IO.File]::ReadAllText($log))
    $link=if(Test-Path "corners-$mode.csv"){"<a href='corners-$mode.csv'>Vértices, instâncias, posições e índices por face</a>"}else{''}
    $cases=if($Wide){'128 threads, 31 instâncias em grupos de até 1, 8, 16 e 32. Esperados 2.208 pixels sem recorte e 912 com recorte. A coluna firstLane identifica a onda do vértice no grupo. splitInstances conta instâncias com vértices em ondas distintas.'}else{'32 threads, cinco instâncias em grupos de até 1, 2 e 4. Esperados 336 pixels sem recorte e 132 com recorte.'}
    if($GroupCounts -and (Test-Path "counts-$mode.csv")){
        $link+=" · <a href='counts-$mode.csv'>Contagens e flags por thread</a>"
    }
    $html="<!doctype html><html lang='pt-BR'><meta charset='UTF-8'><title>Meshlets · $name</title><body style='font:16px Segoe UI;background:#102030;color:#eef;padding:4vw'><h1>Meshlets agrupados · $result</h1><p>$name · DX12 · B580 · $mode · Agility $Agility</p><p>$cases Dois formatos de malha. Referência independente na CPU. Os controles negativos trocam um vértice válido de outra instância. Um resultado aprovado exige detectar ambos e reproduzir os controles íntegros sem divergências. Com W positivo variável, o plano próximo corta metade da largura em Z normal (near=1) e invertido (near=2).</p><pre style='white-space:pre-wrap'>$body</pre><div style='background:#ddd'>$link</div><p>Ensaio isolado sem dados do jogo. Falha exige revisão antes de qualquer uso. Próximo passo após aprovação é verificar a autoria no desenho da cena.</p></body></html>"
    if($GroupCounts){
        $html="<!doctype html><html lang='pt-BR'><meta charset='utf-8'><title>Integridade por grupo</title><body style='font:16px Segoe UI;background:#102030;color:#eef;padding:4vw'><h1>Contagens entre ondas · $result</h1><p>$name · DX12 · B580 · $mode · Agility $Agility</p><p>31 instâncias, uma ou quatro chamadas de grupo por despacho de 128 threads por grupo. Os registros simulam contagens de vértices e primitivas. O teste usa exclusivamente as contagens íntegras na rasterização.</p><p>O caso 0 mantém todos iguais. Os casos 1 e 2 reduzem o número de vértices ou primitivas apenas nas ondas sem o thread zero. O caso 3 reduz o número de vértices no primeiro participante de cada onda. Os bits 1 e 2 do valor flags indicam discordância de V e P na onda. As máscaras 4 e 8 comparam cada thread com o zero do grupo após barreira. A CPU reagrupa os dados pelo líder observado e verifica todos os bits, vértices, índices e pixels.</p><pre style='white-space:pre-wrap'>$body</pre><div style='background:#ddd'>$link</div><p>Teste sintético, sem executar o jogo. Verificar a uniformidade por grupo nos programas de movimento e sombra antes de atribuir as listras ou a remoção do dispositivo a essa hipótese.</p></body></html>"
    }
    if($EyePlane){
        $html="<!doctype html><html lang='pt-BR'><meta charset='utf-8'><title>Meshlets no plano da câmera</title><body style='font:16px Segoe UI;background:#102030;color:#eef;padding:4vw'><h1>Cruzamento do plano da câmera · $result</h1><p>$name · B580 · DX12 · $mode · Agility $Agility · <a style='color:#8ef' href='result.log'>Registro</a></p><p>DispatchMesh e ExecuteIndirect com grupos de até 1, 8, 16 e 32 instâncias. Em todos os casos, 31 instâncias e 46 triângulos. Os números ímpares usam Z convencional e os pares usam Z invertido. Referência independente por semiplanos inteiros na CPU.</p><p>Casos 3 e 4 cruzam W de −0,5 a 1 e devem cobrir 668 pixels. Em 5 e 6, W parte de zero e a expectativa é 732 pixels. Em 7 e 8 os vértices estão atrás do olho e a expectativa é zero. Os controles 19 e 20 trocam um único índice por outro legal da instância 0. Espera-se detectar uma troca e cobertura diferente em cada caso injetado.</p><div style='background:#ddd'>$link</div><pre style='white-space:pre-wrap'>$body</pre><p>Rasterização isolada. A autoria dos pixels do jogo e a decisão de oclusão da cena continuam em aberto.</p></body></html>"
    }
    $html | Set-Content -LiteralPath "$out\session-review.html" -Encoding utf8
    Write-Output $out
    Pop-Location
}
