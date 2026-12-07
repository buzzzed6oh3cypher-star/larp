# Opt-in fixed-route Series S benchmark launcher. Wrap the installed
# Ampere launcher rather than changing its settings, profile or caches.
param(
    [Parameter(Mandatory=$true)][string]$InstallRoot,
    [ValidateSet('Off','On')][string]$OwnedSlab = 'Off',
    [ValidateSet('Off','On')][string]$UploadedSlab = 'Off',
    [ValidateRange(0,1000)][int]$SubmitSpikesMs = 0
)
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path -LiteralPath $InstallRoot).Path
$benchmarkBin = Join-Path $root 'bin'
$launcher = Join-Path $benchmarkBin 'launch.ps1'
$profile = Join-Path $benchmarkBin 'ampere-profile.ps1'
$exe = Join-Path $benchmarkBin 'larp.exe'
$settings = Join-Path $root 'data\7952987A\settings.ini'
if (Get-Process larp -ErrorAction SilentlyContinue) { throw 'Close the previous game first.' }

function Replace-Once([string]$Text,[string]$From,[string]$To) {
    if ([regex]::Matches($Text,[regex]::Escape($From)).Count -ne 1) {
        throw "Launcher anchor changed: $From"
    }
    return $Text.Replace($From,$To)
}

$raw = Get-Content -LiteralPath $launcher -Raw
$raw = Replace-Once $raw '$bin = $PSScriptRoot' '$bin = $benchmarkBin'
$inject = @'
. (Join-Path $bin 'ampere-profile.ps1') -Profile $AmpereProfile
$env:LARP_FRAME_CAPTURE = Join-Path $benchmarkRun 'title-frames.bin'
$env:LARP_OPT_OWNED_SLAB = $benchmarkSlab
$env:LARP_OPT_UPLOADED_SLAB = $benchmarkUploadedSlab
if ($benchmarkSpikesMs -gt 0) {
    $env:LARP_SUBMIT_SPIKES_MS = [string]$benchmarkSpikesMs
} else {
    Remove-Item Env:LARP_SUBMIT_SPIKES_MS -ErrorAction SilentlyContinue
}
Remove-Item Env:LARP_CARD_TIMES -ErrorAction SilentlyContinue
'@
$raw = Replace-Once $raw '. (Join-Path $PSScriptRoot ''ampere-profile.ps1'') -Profile $AmpereProfile' $inject
if ($raw -match '\$PSScriptRoot') { throw 'Unrecognized launcher path dependency.' }
$raw = Replace-Once $raw '$null = $p.Handle' @'
$null = $p.Handle
$benchmarkMeta['game_pid'] = $p.Id
$benchmarkMeta['game_start_utc_ticks'] = $p.StartTime.ToUniversalTime().Ticks.ToString()
$benchmarkMeta['effective_stream_budget'] = $opt['stream_budget']
$benchmarkMeta['frame_rate'] = $opt['frame_rate']
Write-BenchmarkMeta
Write-Host "Benchmark game PID $($p.Id); arm the fixed route after warming up."
'@
$raw = Replace-Once $raw 'exit $p.ExitCode' @'
$benchmarkMeta['game_exit_code'] = $p.ExitCode
$benchmarkMeta['closed_utc'] = [DateTime]::UtcNow.ToString('o')
$benchmarkMeta['lifecycle_close_observed'] = [bool](Select-String -LiteralPath $log -SimpleMatch 'title: constraining then suspending (window closed)' -Quiet)
$benchmarkMeta['suspended_observed'] = [bool](Select-String -LiteralPath $log -SimpleMatch 'title: ending (suspended)' -Quiet)
Copy-Item -LiteralPath $log -Destination (Join-Path $benchmarkRun 'larp.log')
Write-BenchmarkMeta
exit $p.ExitCode
'@
# The launch path is fully checked before any process is started.
$benchmarkRun = Join-Path (Join-Path $root 'logs\performance-samples') ('fixed-route-' + (Get-Date -Format 'yyyyMMdd-HHmmss') + '-' + [Guid]::NewGuid().ToString('N').Substring(0,8))
New-Item -ItemType Directory -Path $benchmarkRun -ErrorAction Stop | Out-Null
$benchmarkSlab = if ($OwnedSlab -eq 'On') { '1' } else { '0' }
$benchmarkUploadedSlab = if ($UploadedSlab -eq 'On') { '1' } else { '0' }
$benchmarkSpikesMs = $SubmitSpikesMs
$benchmarkMeta = [ordered]@{
    mode=$(if ($SubmitSpikesMs -gt 0) {'submit-diagnostic'} else {'clean'}); console='series-s'; ampere_profile='cpu-reflex-overlap'
    submit_spikes_ms=$SubmitSpikesMs
    install_root=$root; started_utc=[DateTime]::UtcNow.ToString('o')
    qpc_frequency=[Diagnostics.Stopwatch]::Frequency
    owned_slab_requested=$OwnedSlab; uploaded_slab_requested=$UploadedSlab; executable_sha256=(Get-FileHash -LiteralPath $exe).Hash
    settings_sha256=(Get-FileHash -LiteralPath $settings).Hash
    options_sha256=(Get-FileHash -LiteralPath (Join-Path $root 'options.ini')).Hash
    launcher_sha256=(Get-FileHash -LiteralPath $launcher).Hash
    profile_sha256=(Get-FileHash -LiteralPath $profile).Hash
}
$benchmarkMetadata = Join-Path $benchmarkRun 'metadata.json'
function Write-BenchmarkMeta {
    $tmp = "$benchmarkMetadata.tmp-$PID"
    $benchmarkMeta | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath $tmp -Encoding UTF8
    if (Test-Path -LiteralPath $benchmarkMetadata) {
        # Windows PowerShell binds a null string argument as an empty path.
        # Give File.Replace a real temporary backup, then remove it only
        # after the atomic replacement has succeeded.
        $previous = "$benchmarkMetadata.previous-$PID-" + [Guid]::NewGuid().ToString('N')
        [IO.File]::Replace($tmp,$benchmarkMetadata,$previous)
        Remove-Item -LiteralPath $previous
    } else {
        [IO.File]::Move($tmp,$benchmarkMetadata)
    }
}
if (Test-Path -LiteralPath (Join-Path $root 'BUILD.txt')) {
    Copy-Item -LiteralPath (Join-Path $root 'BUILD.txt') -Destination (Join-Path $benchmarkRun 'BUILD.txt')
}
Write-BenchmarkMeta
Write-Host "BENCHMARK_RUN=$benchmarkRun"
& ([scriptblock]::Create($raw)) -SeriesS -AmpereProfile cpu-reflex-overlap
