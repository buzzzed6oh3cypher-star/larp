# Dot-source after the distribution launcher's LARP_* environment cleanup.
# All experiments use the same memory-aware worker budget unless Reference.
param(
    [ValidateSet('reference','memory-aware','reflex-overlap','dred-control','residency-control','copy-control','descriptor-control')]
    [string]$Profile = 'memory-aware'
)

# Explicit values make each launch independent of prior test selections.
foreach ($name in @('LARP_PRELOAD_THREADS','LARP_PRELOAD_CPU','LARP_DSTORAGE_WORKERS','LARP_REFLEX_SLEEP','LARP_RESIDENCY_PRIORITY','LARP_OPT_COPY_BATCH','LARP_FAST_HEAP_TABLES')) {
    Remove-Item -LiteralPath "Env:$name" -ErrorAction SilentlyContinue
}
$env:LARP_D3D12_DRED = '1'
if ($Profile -ne 'reference') {
    $env:LARP_PRELOAD_THREADS = '6'
    $env:LARP_DSTORAGE_WORKERS = '8'
}
switch ($Profile) {
    'reflex-overlap'     { $env:LARP_REFLEX_SLEEP = '0' }
    'dred-control'       { $env:LARP_D3D12_DRED = '0' }
    'residency-control'  { $env:LARP_RESIDENCY_PRIORITY = '0' }
    'copy-control'       { $env:LARP_OPT_COPY_BATCH = '0' }
    'descriptor-control' { $env:LARP_FAST_HEAP_TABLES = '0' }
}
Write-Host "Ampere profile: $Profile (restart to switch profiles)"
if ($Profile -eq 'dred-control') {
    Write-Warning 'DRED disabled for performance comparison only; restore memory-aware after testing.'
}
if ($Profile -eq 'reflex-overlap') {
    Write-Warning 'Experimental queue-overlap test: input latency may increase.'
}
