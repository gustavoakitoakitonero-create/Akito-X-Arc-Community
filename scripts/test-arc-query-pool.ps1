# Run in isolated processes so device lifetime and DXGI baselines match.
[CmdletBinding()]
param([ValidateRange(1,50)][int]$Pairs = 10)
$ErrorActionPreference='Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)
$build = cargo test --locked --offline -p larp-gpu --lib --no-run --message-format=json
if ($LASTEXITCODE) {throw 'Build failed'}
$exe = @($build | ConvertFrom-Json | Where-Object {
    $_.reason -eq 'compiler-artifact' -and $_.target.name -eq 'larp_gpu' -and $_.executable
} | Select-Object -ExpandProperty executable)
if ($exe.Count -ne 1) {throw 'Expected one GPU test executable'}
$test = $exe[0]
$log = 'out/reports/arc-query-' + (Get-Date -Format yyyyMMdd-HHmmssfff) + '.log'
[void][IO.Directory]::CreateDirectory((Split-Path $log))
(Get-FileHash $test).Hash | Out-File $log -NoClobber
$records = foreach ($round in 0..$Pairs) {
    foreach ($order in 0,1) {
        $psi = [Diagnostics.ProcessStartInfo]::new($test)
        $psi.Arguments = '--ignored --exact query::arc_pool_test::arc_query_pool_reuse --nocapture --test-threads=1'
        $psi.UseShellExecute = $false
        $psi.CreateNoWindow = $true
        $psi.RedirectStandardError = $true
        $psi.RedirectStandardOutput = $true
        $psi.Environment['LARP_CARD_WAIT_BOUND_S']='8'
        $mode = ($order + $round) % 2
        $psi.Environment['LARP_ARC_QUERY_POOL']=[string]$mode
        if (!$round) {$psi.Environment['LARP_D3D12_DEBUG']='1'}
        else {[void]$psi.Environment.Remove('LARP_D3D12_DEBUG')}
        $child = [Diagnostics.Process]::Start($psi)
        try {
            $out = $child.StandardOutput.ReadToEndAsync()
            $err = $child.StandardError.ReadToEndAsync()
            if (!$child.WaitForExit(30000)) {
                $child.Kill()
                throw "Timed out in round $round mode $mode"
            }
            $body = $err.Result + $out.Result
            "round=$round mode=$mode", $body | Add-Content $log
            if ($child.ExitCode -or $body -notmatch '1 passed' -or
                $body -notmatch 'pooled=(true|false) live_pairs=(\d+) distinct_maps=(\d+) dxgi_local_delta=(-?\d+) dxgi_shared_delta=(-?\d+)') {
                throw "Failed round $round mode $mode, see $log"
            }
            if ([bool]::Parse($Matches[1]) -ne [bool]$mode) {throw 'Unexpected mode'}
            [pscustomobject]@{round=$round;debugRequested=(!$round);pool=$mode;live=[int]$Matches[2];maps=[int]$Matches[3];localBytes=[long]$Matches[4];sharedBytes=[long]$Matches[5]}
        } finally {$child.Dispose()}
    }
}
$records | Export-Csv "$log.csv" -NoClobber
$records | Format-Table
Write-Output $log
