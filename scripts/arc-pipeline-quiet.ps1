# SPDX-License-Identifier: GPL-3.0-or-later
# A higher presentation rate can reach capture 2048 before the world draws.
# No observations yet is not a negative or affirmative verdict on lighting.
function Get-ArcGridState {
    param([Parameter(Mandatory)][string]$Log)
    $observations=@(Select-String -LiteralPath $Log -Pattern 'Arc grid PS binding .*slot=4 .*valid=(?:true|false)|Arc grid raw slot unavailable')
    if ($observations -match 'valid=false|slot unavailable') {return 'invalid'}
    if ($observations -match 'valid=true') {return 'ready'}
    return 'pending'
}

# Only for the end of a bounded QA run. Resource and removal guards
# take precedence and never call this function.
function Test-ArcPipelineQuiet {
    param([Parameter(Mandatory)][string]$Log,[Nullable[datetime]]$UtcNow=$null)
    if (!(Test-Path -LiteralPath $Log -PathType Leaf)) {return $false}
    # Count both the per-frame diagnostic and the periodic host summary.
    # Both use pipeline::making() (WAITING), not GPU fence completion.
    $frames=@(Get-Content -LiteralPath $Log -Tail 180 |
        Where-Object { $_ -match 'host: hitch: frame interval exceeded threshold|host: .*dropped per frame: .*without a host pipeline' } |
        Select-Object -Last 6)
    if ($frames.Count -ne 6) {return $false}
    $previous=$null
    foreach ($line in $frames) {
        if ($line -notmatch '^(?<utc>\d{4}-\d\d-\d\dT[\d:.]+Z)\s.*(?:\bmaking=0(?:\s|$)|\(0 being made\))') {return $false}
        $time=[DateTimeOffset]::Parse($Matches.utc,[cultureinfo]::InvariantCulture).UtcDateTime
        if ($previous -and $time -le $previous) {return $false}
        $previous=$time
    }
    # The renderer can append samples while Get-Content reads the tail.
    # A time taken before the read would classify those samples as future.
    if ($null -eq $UtcNow) {$UtcNow=[datetime]::UtcNow}
    $age=($UtcNow-$previous).TotalSeconds
    return ($age -ge 0 -and $age -lt 2)
}

function Resolve-ArcTimedStop {
    param([Parameter(Mandatory)][string]$Log,
          [AllowNull()][string]$Reason,
          [Nullable[datetime]]$UtcNow=$null)
    # A resource alarm must never turn into an extension.
    if (!$Reason -or $Reason -notmatch '^(end of bounded|secondary ceiling|280 seconds after)') {
        return $Reason
    }
    if (!(Test-Path -LiteralPath $Log -PathType Leaf)) {return 'no log at end of bounded run'}
    if (Test-ArcPipelineQuiet -Log $Log -UtcNow $UtcNow) {return $Reason}
    if ($null -eq $UtcNow) {$UtcNow=[datetime]::UtcNow}
    if (($UtcNow-(Get-Item -LiteralPath $Log).LastWriteTimeUtc).TotalSeconds -gt 90) {
        return 'stale log after bounded run, no progress for 90 seconds'
    }
    return $null
}
