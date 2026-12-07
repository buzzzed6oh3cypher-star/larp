# Dot-source after the distribution launcher's LARP_* environment cleanup.
# All experiments use the same memory-aware worker budget unless Reference.
param(
    [ValidateSet('reference','memory-aware','smooth','stream-budget','async-compute','reflex-overlap','world-retention','texture-cache','shadow-cache','dred-control','residency-control','copy-control','descriptor-control','cpu-balanced','cpu-control','cpu-wide-2','cpu-wide-3','cpu-profile')]
    [string]$Profile = 'cpu-balanced'
)

# Explicit values make each launch independent of prior test selections.
foreach ($name in @('LARP_PRELOAD_THREADS','LARP_PRELOAD_CPU','LARP_DSTORAGE_WORKERS','LARP_REFLEX_SLEEP','LARP_RESIDENCY_PRIORITY','LARP_OPT_COPY_BATCH','LARP_FAST_HEAP_TABLES','LARP_SUBRENDER_WORKERS','LARP_KEEP_WORLD_LOAD','LARP_TEXTURE_AT_CACHE','LARP_COPY_MEMO','LARP_HITCH_TELEMETRY','LARP_CPU_HYBRID','LARP_WIDE_WORKERS','LARP_CARD_TIMES')) {
    Remove-Item -LiteralPath "Env:$name" -ErrorAction SilentlyContinue
}
$env:LARP_D3D12_DRED = '1'
$env:LARP_HITCH_TELEMETRY = '1'
if ($Profile -ne 'reference') {
    $env:LARP_PRELOAD_THREADS = '6'
    $env:LARP_DSTORAGE_WORKERS = '8'
}
# Original five recording threads avoid the patch that turns async
# compute off. The game's own async-compute setting still controls it.
if ($Profile -in @('smooth','async-compute')) { $env:LARP_SUBRENDER_WORKERS = '5' }
if ($Profile -in @('smooth','world-retention','cpu-balanced','cpu-control','cpu-wide-2','cpu-wide-3','cpu-profile')) { $env:LARP_KEEP_WORLD_LOAD = '1' }
if ($Profile -in @('smooth','texture-cache')) { $env:LARP_TEXTURE_AT_CACHE = '1' }
if ($Profile -in @('smooth','shadow-cache')) { $env:LARP_COPY_MEMO = '1' }
if ($Profile -eq 'smooth') { $env:LARP_REFLEX_SLEEP = '0' }
# Keep recording and submission threads on normal Windows scheduling.
if ($Profile -in @('cpu-balanced','cpu-wide-2','cpu-wide-3','cpu-profile')) { $env:LARP_CPU_HYBRID = '1' }
if ($Profile -eq 'cpu-wide-2') { $env:LARP_WIDE_WORKERS = '2' }
if ($Profile -eq 'cpu-wide-3') { $env:LARP_WIDE_WORKERS = '3' }
if ($Profile -eq 'cpu-profile') { $env:LARP_CARD_TIMES = '1' }
# stream-budget is applied by the launcher only when options.ini says default.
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
if ($Profile -in @('smooth','reflex-overlap')) {
    Write-Warning 'Experimental queue-overlap test: input latency may increase.'
}
