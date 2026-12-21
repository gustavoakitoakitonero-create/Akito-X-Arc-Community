# Akito X ARC 0.7.0 · Battlemage Edition

Windows x64 launcher for Intel Arc. A GPU hang is possible on experimental profiles. Keep the Windows timeout and driver protections enabled.

## Install or update

1. Download `Akito-X-ARC-0.7.0-win64.zip` and `SHA256SUMS.txt` from the [public release](https://github.com/gustavoakitoakitonero-create/Akito-X-Arc-Community/releases/tag/v0.7.0). Compare the ZIP entry with `Get-FileHash -Algorithm SHA256 .\Akito-X-ARC-0.7.0-win64.zip`. Stop if the hashes differ.
2. Extract the full ZIP to a fresh writable folder outside the game and source trees. Leave your saves and existing data in place. Keep all three programs and both shader folders together.
3. Open **AkitoX-Arc.exe**. In Settings select your own authorized installation. Check the data and cache folders before playing. The earlier QA profile is separate. Existing Community settings take precedence on upgrades.
4. Open **Runtimes** and install missing components from their publishers. Check DirectX 12 Agility, SDL3 and XeSS Super Resolution. The launcher also offers FSR. Internet access and the individual runtime terms apply. No vendor DLLs are included.
5. Select **B580 default · S**, 1920 × 1080, hardware RT, XeSS Balanced, FG and async compute off. Complete shader preparation. The first load can take longer. Keep the local cache for later launches.
6. Run **Play**. Compare the bridge, trees and moving objects. If the driver hangs, stop the test. Report the GPU, driver, resolution, scene, settings, duration and symptoms. Omit personal information and game data.

## Instalação ou atualização

Compare o SHA-256 do ZIP com a linha correspondente em `SHA256SUMS.txt`. Extraia tudo em uma pasta nova com permissão de escrita, fora do jogo. Abra **AkitoX-Arc.exe**, indique sua própria instalação autorizada e confira as pastas de dados e cache. Em **Componentes**, instale as dependências necessárias diretamente dos fornecedores. Selecione **Padrão B580 · S**, 1080p, XeSS Equilibrado, RT por hardware e FG desligado. Aguarde os shaders e clique em **Jogar**. O perfil de teste privado fica separado. Preserve os seus saves.

Series X and PS5 Pro use heavier graphics settings. PS5 Pro uses Series X as a base. Boat physics can become unstable or slow at low FPS. The Vulkan backend remains experimental. No native PlayStation or PSSR implementation is included.

[Source and build instructions](https://github.com/gustavoakitoakitonero-create/Akito-X-Arc-Community) · [Discord](https://discord.gg/sGXFsScgjz) · [Fluxer](https://fluxer.gg/MAJWu49z)
