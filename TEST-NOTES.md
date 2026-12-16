# Community 02 · launcher 0.6.1

## B580 test notes · December 16, 2026

The launcher defaults to hardware ray tracing and respects a previously saved setting. Check the RT setting before testing. Keep FG and MFG off.

During a separate manual run with a diagnostic development build, Windows recorded 45,890 displayed frames over 2,039 measured seconds, or 22.51 FPS. The machine used a B580 with 12 GB of VRAM, DirectX 12, hardware RT and XeSS Super Resolution from 1280 × 720 to 1920 × 1080. Only 74 of those seconds reached 30 displayed FPS. The route varied and diagnostics affected timing. The Community 02 kit has no performance rating from that run.

The previous run still showed distant pop-in and surfaces crossing the view. No device removal was recorded during that run. Earlier device hangs remain unresolved.

## Reproducing the isolated check

Run ./scripts/test-arc-packed-mesh.ps1 -EyePlane from PowerShell 7 on a B580 with the DirectX debug layer and the Windows SDK. The test uses separate geometry without game data. It checks forward and reverse depth, vertices on or behind the eye plane, and direct and indirect mesh dispatches.

The same fixture passed on the Windows debug runtime and in a separate local test using Agility 620. Each run covered 48 normal cases with exact pixel masks and detected 16 intentionally corrupted triangles. This check does not cover the game's instance selection, its depth pyramid values or its visibility decisions.
