# Arm after the player reaches the same in-world starting point.
# Adapted from LuhCEO/larpCEO's fixed-route lifecycle close.
param(
    [Parameter(Mandatory=$true)][string]$RunDirectory,
    [Parameter(Mandatory=$true)][string]$PresentMonPath,
    [ValidateRange(10,1800)][int]$Seconds = 180,
    [string]$Python = 'python',
    [switch]$KeepOpen
)
$ErrorActionPreference = 'Stop'
$r = (Resolve-Path -LiteralPath $RunDirectory).Path
$pmExe = (Resolve-Path -LiteralPath $PresentMonPath).Path
$m = Get-Content -LiteralPath (Join-Path $r 'metadata.json') -Raw | ConvertFrom-Json
if ($m.mode -notin @('clean','submit-diagnostic') -or $m.console -ne 'series-s' -or $m.ampere_profile -ne 'cpu-reflex-overlap' -or $m.PSObject.Properties.Name -contains 'game_exit_code') {
    throw 'Expected an active Series S benchmark.'
}
if ($m.qpc_frequency -ne [Diagnostics.Stopwatch]::Frequency) { throw 'QPC frequency mismatch.' }
$root = (Resolve-Path -LiteralPath $m.install_root).Path
$sampleRoot = Join-Path $root 'logs\performance-samples'
if (!$r.StartsWith($sampleRoot + '\',[StringComparison]::OrdinalIgnoreCase)) { throw 'Unexpected run folder.' }
$p = Get-Process -Id $m.game_pid
$null = $p.Handle
$expected = Join-Path $root 'bin\larp.exe'
if ($p.ProcessName -ne 'larp' -or $p.Path -ne $expected -or
    $p.StartTime.ToUniversalTime().Ticks.ToString() -ne $m.game_start_utc_ticks -or
    (Get-FileHash -LiteralPath $expected).Hash -ne $m.executable_sha256) { throw 'Game identity mismatch.' }
$command = (Get-CimInstance Win32_Process -Filter "ProcessId=$($p.Id)").CommandLine
if ($command -notmatch '--console\s+series-s\b') { throw 'Not Series S.' }
foreach ($check in @(
    @('options.ini','options_sha256'),@('data\7952987A\settings.ini','settings_sha256'),
    @('bin\launch.ps1','launcher_sha256'),@('bin\ampere-profile.ps1','profile_sha256')
)) {
    if ((Get-FileHash -LiteralPath (Join-Path $root $check[0])).Hash -ne $m.($check[1])) { throw "Changed setting or launcher: $($check[0])" }
}
$logs = @((Join-Path $root 'logs\play.log'),(Join-Path $root 'logs\play.log.err')) | Where-Object { Test-Path -LiteralPath $_ }
if (!(Select-String -Path $logs -Pattern 'recording threads:.*async compute off' -Quiet) -or
    !(Select-String -Path $logs -SimpleMatch 'frame generation off at the start' -Quiet) -or
    !(Select-String -Path $logs -SimpleMatch 'pipelines: every queued one is made' -Quiet) -or
    !(Select-String -Path $logs -SimpleMatch 'recording title-frame QPC timestamps' -Quiet) -or
    (Select-String -Path $logs -SimpleMatch 'the card''s time by what ran (LARP_CARD_TIMES)' -Quiet)) {
    throw 'Clean gameplay preflight failed: check pipelines, title timestamps, FG, async and diagnostics.'
}
$expectedFlag = if ($m.owned_slab_requested -eq 'On') { 'true' } else { 'false' }
$flagLines = @(Select-String -Path $logs -SimpleMatch 'shared GPU-owned buffer heaps (LARP_OPT_OWNED_SLAB)' | ForEach-Object {$_.Line -replace '\x1b\[[0-9;]*m',''})
if (!($flagLines -match "on=$expectedFlag")) { throw 'Allocator setting not verified in the game log.' }
if ($null -ne $m.uploaded_slab_requested) {
    $uploadedExpected = if ($m.uploaded_slab_requested -eq 'On') { 'true' } else { 'false' }
    $uploadedLines = @(Select-String -Path $logs -SimpleMatch 'shared 64 KiB uploaded buffer heaps (LARP_OPT_UPLOADED_SLAB)' | ForEach-Object {$_.Line -replace '\x1b\[[0-9;]*m',''})
    if (!($uploadedLines -match "on=$uploadedExpected")) { throw 'Uploaded-object allocator setting not verified in the game log.' }
}
$spikeLines = @(Select-String -Path $logs -SimpleMatch 'submission spike capture enabled' | ForEach-Object {$_.Line -replace '\x1b\[[0-9;]*m',''})
if ($m.mode -eq 'submit-diagnostic') {
    if ($m.submit_spikes_ms -lt 1 -or $m.submit_spikes_ms -gt 1000 -or
        !($spikeLines -match "threshold_ms=$($m.submit_spikes_ms)\b")) {
        throw 'Requested submission spike capture not verified.'
    }
} elseif ($spikeLines.Count -ne 0 -or ($null -ne $m.submit_spikes_ms -and $m.submit_spikes_ms -ne 0)) {
    throw 'Submission diagnostics active in a clean benchmark.'
}
$reporter = Join-Path $PSScriptRoot 'frame_capture_report.py'
if (!(Test-Path -LiteralPath $reporter)) { throw 'Missing title frame reporter.' }
$frames = Join-Path $r 'title-frames.bin'
if (!(Test-Path -LiteralPath $frames) -or (Get-Item -LiteralPath $frames).Length -le 32) { throw 'Title capture is not recording.' }
if (Get-CimInstance Win32_Process | Where-Object { $_.Name -match '^PresentMon(?:[-.]|$)' -and $_.Name -notmatch 'Service' }) {
    throw 'Another PresentMon capture is running.'
}
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class LarpRouteClose {
    [DllImport("user32.dll", SetLastError=true)]
    public static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint pid);
    [DllImport("user32.dll", CharSet=CharSet.Unicode, ExactSpelling=true, SetLastError=true)]
    public static extern IntPtr GetPropW(IntPtr hwnd, string name);
    [DllImport("user32.dll", SetLastError=true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    public static extern bool PostMessageW(IntPtr hwnd, uint message, UIntPtr wParam, IntPtr lParam);
}
'@
function Get-TitleWindow {
    $p.Refresh()
    if ($p.HasExited) { throw 'Title already exited.' }
    $h = $p.MainWindowHandle
    $owner = [uint32]0
    if ($h -eq [IntPtr]::Zero -or [LarpRouteClose]::GetWindowThreadProcessId($h,[ref]$owner) -eq 0 -or
        $owner -ne [uint32]$p.Id) {
        throw 'No verified title-owned window. No close sent.'
    }
    # v1.2.4 uses a process-local hook map rather than a Win32 property.
    # Check the most recent lifecycle marker for this exact HWND, with
    # the existing property as a compatibility check for older builds.
    $hookPattern = "title window: lifecycle hook (installed|removed) hwnd=$($h.ToInt64())\b"
    $hook = @(Select-String -Path $logs -SimpleMatch 'title window: lifecycle hook ' | ForEach-Object {$_.Line -replace '\x1b\[[0-9;]*m',''} | Where-Object {$_ -match $hookPattern} | Sort-Object | Select-Object -Last 1)
    if ($hook.Count -gt 0) {
        if ($hook[0] -notmatch 'lifecycle hook installed') {
            throw 'Title window lifecycle hook has been removed. No close sent.'
        }
    } elseif ([LarpRouteClose]::GetPropW($h,'larp.wndproc') -eq [IntPtr]::Zero) {
        throw 'No verified lifecycle-hooked title window. No close sent.'
    }
    return $h
}
$null = Get-TitleWindow
$route = Join-Path $r 'route-window.json'
# A second armer must not start another recording.
New-Item -ItemType File -Path $route -ErrorAction Stop | Out-Null
$session = 'Larp-' + (Split-Path -Leaf $r)
$csv = Join-Path $r 'presentmon.csv'
$gpuCsv = Join-Path $r 'gpu.csv'
$gpuErr = Join-Path $r 'gpu.err.log'
$pmArgs = @('--process_id',$p.Id,'--qpc_time','--no_console_stats','--no_track_input',
    '--timed',($Seconds+20),'--terminate_after_timed','--session_name',$session,
    '--output_file',('"' + $csv + '"'))
$recorder = Start-Process -FilePath $pmExe -ArgumentList $pmArgs -Verb RunAs -PassThru
$null = $recorder.Handle
$telemetry = $null
try {
    $smi = (Get-Command nvidia-smi.exe -ErrorAction Stop).Source
    $query = 'timestamp,temperature.gpu,power.draw,power.limit,clocks.gr,clocks.mem,utilization.gpu,utilization.memory,memory.used,memory.total,clocks_event_reasons.sw_thermal_slowdown,clocks_event_reasons.hw_thermal_slowdown'
    $telemetry = Start-Process -FilePath $smi -ArgumentList "--query-gpu=$query --format=csv,nounits --loop-ms=1000" -RedirectStandardOutput $gpuCsv -RedirectStandardError $gpuErr -WindowStyle Hidden -PassThru
    $ready = [DateTime]::UtcNow.AddSeconds(12)
    do {
        if ($p.HasExited -or $recorder.HasExited -or $telemetry.HasExited) { throw 'Recording or game exited before the route.' }
        Start-Sleep -Milliseconds 200
        $ok = (Test-Path -LiteralPath $csv) -and (Test-Path -LiteralPath $gpuCsv) -and (Get-Item -LiteralPath $gpuCsv).Length -gt 300
    } until ($ok -or [DateTime]::UtcNow -ge $ready)
    if (!$ok) { throw 'Recorder files not ready; game left open.' }
    $freq = [Diagnostics.Stopwatch]::Frequency
    $start = [Diagnostics.Stopwatch]::GetTimestamp()
    $end = $start + [long]$Seconds * $freq
    $utc = [DateTime]::UtcNow
    $phase = [ordered]@{
        duration_seconds=$Seconds; mode=$m.mode; submit_spikes_ms=$m.submit_spikes_ms; start_qpc=$start.ToString(); end_qpc=$end.ToString()
        qpc_frequency=$freq; start_utc=$utc.ToString('o'); end_utc=$utc.AddSeconds($Seconds).ToString('o')
        game_pid=$p.Id; presentmon_pid=$recorder.Id; gpu_pid=$telemetry.Id; session=$session
        exit_method='WM_SYSCOMMAND / SC_CLOSE via Larp suspend/save hook'
    }
    $phase | ConvertTo-Json | Set-Content -LiteralPath $route -Encoding UTF8
    Write-Host "ARMED: drive the fixed route for $Seconds seconds now."
    while ([Diagnostics.Stopwatch]::GetTimestamp() -lt $end) {
        if ($p.HasExited -or $recorder.HasExited -or $telemetry.HasExited) { throw 'Premature exit during fixed route.' }
        $left = ($end - [Diagnostics.Stopwatch]::GetTimestamp()) * 1000 / $freq
        if ($left -gt 0) { Start-Sleep -Milliseconds ([int][Math]::Min(250,[Math]::Max(1,$left))) }
    }
    Write-Host 'Route ended. Finalizing and checking data.'
    # Recorder has a bounded timer, so no global ETW stop or force-kill is needed.
    if (!$recorder.WaitForExit(30000) -or $recorder.ExitCode -ne 0) { throw 'PresentMon finalization failed; game left open.' }
} finally {
    if ($telemetry -and !$telemetry.HasExited) { Stop-Process -Id $telemetry.Id -ErrorAction SilentlyContinue }
}
# The exact title-frame window is independent of the recorder's startup.
# Copy via a shared read handle, then parse only complete binary records.
$snap = Join-Path $r 'title-frames-check.bin'
$inputStream = [IO.File]::Open($frames,[IO.FileMode]::Open,[IO.FileAccess]::Read,[IO.FileShare]::ReadWrite)
try {
    $length = $inputStream.Length
    if ($length -lt 48) { throw 'Title frame file incomplete.' }
    $complete = $length - ($length % 16)
    $outputStream = [IO.File]::Open($snap,[IO.FileMode]::CreateNew,[IO.FileAccess]::Write)
    try {
        $buf = New-Object byte[] 65536
        $left = $complete
        while ($left -gt 0) {
            $n = $inputStream.Read($buf,0,[int][Math]::Min($buf.Length,$left))
            if ($n -le 0) { throw 'Title capture shortened.' }
            $outputStream.Write($buf,0,$n)
            $left -= $n
        }
    } finally { $outputStream.Dispose() }
} finally { $inputStream.Dispose() }
try {
    $result = & $Python $reporter $snap --start-qpc $start --end-qpc $end
    if ($LASTEXITCODE -ne 0) { throw 'Title-frame report failed; no automatic close.' }
    $title = ($result -join [Environment]::NewLine) | ConvertFrom-Json
} finally { Remove-Item -LiteralPath $snap -ErrorAction SilentlyContinue }
$minFrames = [Math]::Min(1000,$Seconds*10)
if ($title.intervals -lt $minFrames -or $title.duration_seconds -lt ($Seconds-3) -or $title.duration_seconds -gt $Seconds -or $title.qpc_frequency_hz -ne $freq) {
    throw 'Insufficient title-frame coverage; game left open.'
}
$title | ConvertTo-Json -Depth 4 | Set-Content -LiteralPath (Join-Path $r 'title-summary.json') -Encoding UTF8
# PresentMon uses CPU-start QPC; it is not the title-meter timestamp.
$rows = @(Import-Csv -LiteralPath $csv | Where-Object { $_.ProcessID -eq [string]$p.Id })
$group = $rows | Group-Object SwapChainAddress | Sort-Object Count -Descending | Select-Object -First 1
if (!$group) { throw 'No PresentMon rows for the game.' }
$keys = $group.Group[0].PSObject.Properties.Name
$qpcKey = @('QPCTime','CPUStartQPC','CPUStartQpc') | Where-Object { $keys -contains $_ } | Select-Object -First 1
if (!$qpcKey) { throw 'Missing PresentMon QPC column; no automatic close.' }
$times = @()
$previous = $null
foreach ($row in $group.Group) {
    $tick = [long]0
    if (![long]::TryParse([string]$row.$qpcKey,[ref]$tick)) { throw 'Invalid PresentMon QPC value.' }
    if ($null -ne $previous -and $tick -le $previous) { throw 'Nonmonotonic PresentMon QPC.' }
    if ($null -ne $previous -and $previous -ge $start -and $tick -lt $end) {
        $v = [double]0
        if ([double]::TryParse($row.MsBetweenPresents,[Globalization.NumberStyles]::Float,[Globalization.CultureInfo]::InvariantCulture,[ref]$v) -and $v -gt 0 -and ![double]::IsInfinity($v)) { $times += $v }
    }
    $previous = $tick
}
$gpuRows = @(Import-Csv -LiteralPath $gpuCsv)
$duration = ($times | Measure-Object -Sum).Sum / 1000
if ($times.Count -lt $minFrames -or $duration -lt ($Seconds-5) -or $duration -gt ($Seconds+2) -or $gpuRows.Count -lt ($Seconds-5)) {
    throw 'Incomplete presentation or GPU telemetry; game left open.'
}
$sorted = @($times | Sort-Object -Descending)
$k1 = [int][Math]::Ceiling($times.Count*.01)
$k01 = [int][Math]::Ceiling($times.Count*.001)
$present = [ordered]@{
    intervals=$times.Count; duration_seconds=$duration; average_fps=($times.Count/$duration)
    one_percent_low_fps=(1000/(($sorted|Select-Object -First $k1|Measure-Object -Average).Average))
    point_one_percent_low_fps=(1000/(($sorted|Select-Object -First $k01|Measure-Object -Average).Average))
    one_percent_tail_intervals=$k1; point_one_percent_tail_intervals=$k01; maximum_frame_ms=$sorted[0]
    swap_chain=$group.Name; gpu_telemetry_samples=$gpuRows.Count
    note='Present intervals selected by CPU-start QPC window; title-meter results are separate. GPU telemetry covers recorder window including short margins.'
}
$present | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $r 'present-summary.json') -Encoding UTF8
$phase['validated'] = $true
$phase | ConvertTo-Json | Set-Content -LiteralPath $route -Encoding UTF8
Write-Host 'VALIDATED: exact title and presentation data saved.'
if ($KeepOpen) { Write-Host 'Game left open by request.'; return }
$h = Get-TitleWindow
# CloseMainWindow sends WM_CLOSE; Larp's lifecycle hook listens to SC_CLOSE.
if (![LarpRouteClose]::PostMessageW($h,0x0112,[UIntPtr]::new([uint32]0xF060),[IntPtr]::Zero)) { throw 'SC_CLOSE failed; no force kill.' }
$phase['close_requested_utc'] = [DateTime]::UtcNow.ToString('o')
$phase | ConvertTo-Json | Set-Content -LiteralPath $route -Encoding UTF8
if (!$p.WaitForExit(30000)) { throw 'Title did not close; no force kill.' }
$deadline = [DateTime]::UtcNow.AddSeconds(15)
do {
    Start-Sleep -Milliseconds 250
    $final = Get-Content -LiteralPath (Join-Path $r 'metadata.json') -Raw | ConvertFrom-Json
    $done = ($final.PSObject.Properties.Name -contains 'game_exit_code') -and (Test-Path -LiteralPath (Join-Path $r 'larp.log'))
} until ($done -or [DateTime]::UtcNow -ge $deadline)
if (!$done -or $final.game_exit_code -ne 0 -or !$final.lifecycle_close_observed -or !$final.suspended_observed) {
    throw 'Capture saved, but clean suspend/exit and log finalization were not verified.'
}
$phase['clean_shutdown_verified'] = $true
$phase | ConvertTo-Json | Set-Content -LiteralPath $route -Encoding UTF8
Write-Host 'GAME CLOSED GRACEFULLY; save/suspend hook and finalized log verified.'
