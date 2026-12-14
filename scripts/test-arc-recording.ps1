# Run with pwsh -NoProfile -File in an isolated process on the B580.
param([switch]$CompareArcBudgets)
Set-Location (Split-Path $PSScriptRoot -Parent)
$ErrorActionPreference='Stop';$env:LARP_D3D12_DEBUG='1';$env:LARP_D3D12_DRED='compute';$env:LARP_ARC_REMOVAL_WATCH='1';$env:LARP_CARD_WAIT_BOUND_S='8';$env:LARP_ARC_MESH_EXIT='vertex'
$d=New-Item -ItemType Directory -Path "out/reports/arc-budget-$(Get-Date -Format yyyyMMdd-HHmmssfff)";$env:LARP_DATA_DIR=$d.FullName;$d.Name
function Invoke-ArcRecordingTest([string]$case){
 $log=Join-Path $d.FullName "$case-$env:LARP_DEFER_LISTS-$env:LARP_ARC_ALLOCATOR_PER_LIST-$env:LARP_ARC_LIST_BUDGET.log"
 cargo test --offline --locked -p larp-gpu --lib $case -- --ignored --test-threads=1 --nocapture *> $log
 if($LASTEXITCODE -or !(Select-String -Path $log '1 passed; 0 failed' -Quiet)){Get-Content $log -Tail 19;throw "$case"}
 Get-Content $log|Where-Object {$_ -match 'thin=|\.{3} ok|query=|survive|verified|B580:'}|Select-Object -First 2
}
if($CompareArcBudgets){
 # Match the paired mesh transition and DIRECT recycling used by the route.
 $env:LARP_ARC_MESH_EXIT='paired'
 $env:LARP_ARC_DIRECT_REUSE='1'
 $env:LARP_ARC_ALLOCATOR_PER_LIST='1'
}
foreach($thin in '0','1'){
 $env:LARP_DEFER_LISTS=$thin
 if($CompareArcBudgets){
  foreach($size in '256','384'){
   $env:LARP_ARC_LIST_BUDGET=$size
   Invoke-ArcRecordingTest arc_budget_parts_keep_query_and_order
  }
  continue
 }
 foreach($policy in '0','1'){
  $env:LARP_ARC_ALLOCATOR_PER_LIST=$policy
  foreach($size in '0','256','32'){
    $env:LARP_ARC_LIST_BUDGET=$size
    Invoke-ArcRecordingTest arc_budget_parts_keep_query_and_order
  }
 }
 $env:LARP_ARC_LIST_BUDGET='256'
 if($thin -eq '1'){Invoke-ArcRecordingTest arc_deferred_lists_survive_front_release}
 else{Invoke-ArcRecordingTest wait32_mask_on_guest_queues;Invoke-ArcRecordingTest arc_descriptor_heaps_survive_guest_replacement;Invoke-ArcRecordingTest arc_native_mesh_exit_state}
}
$expected=if($CompareArcBudgets){4}else{16}
$logs=@(Get-ChildItem "$d\arc-removal*.log");if($logs.Count -ne $expected){throw "expected $expected separate watch logs"}
foreach ($entry in $logs) {
 $lines=@(Get-Content -LiteralPath $entry.FullName)
 if($lines.Count -ne 1 -or $lines[0] -notmatch '^armed pid=\d+ unix_ms=\d+ dred=true$'){throw "unexpected notification $entry"}
}
Write-Output "$expected tests passed, $expected watchers armed without device removal"
