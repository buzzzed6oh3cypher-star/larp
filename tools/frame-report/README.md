# Compare frame timing windows

Run with Python 3.9 or newer. Give the log, a start (inclusive), an end
(exclusive) and a new output stem. Use the same scene and settings for each run.

    python frame_report.py run.log 2026-01-01T09:00:00-03:00 2026-01-01T12:02:00Z sample
    python -m unittest

This example selects two minutes starting at noon UTC. Both boundaries and
the presentation summary timestamps must include `Z` or a numeric offset
such as `+05:30`. Fractions of a second may contain up to six digits. The
tool compares instants in UTC and writes UTC timestamps ending in `Z`.
It rejects missing offsets, invalid timestamps and empty or reversed intervals.

The CSV keeps individual reports, selected by the timestamp of the presentation
summary. The JSON gives FPS from frame-weighted milliseconds, the median of
window P95 values and the largest reported interval. A full-run P95 cannot be
reconstructed from window percentiles. Boundaries select whole reports.

Optional GPU columns need LARP_CARD_TIMES=1 and a matching frame count.
The logger lists only the heaviest zones. A missing zone stays unknown and
coverage counts reports containing each metric. Queue waits may overlap.

## Exact title-frame intervals (opt-in)

Set `LARP_FRAME_CAPTURE` to an absolute path to a new file before launching
Larp directly. The launcher must pass the setting through after clearing
the LARP environment. The file will not overwrite a prior capture. Each
title-frame meter writes its Windows QPC timestamp and stream ID, 16 bytes
per frame, with no forced disk flush. Normal gameplay with this option
unset has no capture clock queries, locks or writes. Measure capture
overhead separately before relying on the benchmark.

    python frame_capture_report.py run.bin --list-streams
    python frame_capture_report.py run.bin --stream 0 --start-qpc 12345678 --end-qpc 23456789

Omit boundaries to summarize the entire selected stream, including loading
and pauses. For gameplay comparisons, mark equivalent gameplay phases
using QPC ticks (e.g. PowerShell's [Diagnostics.Stopwatch]::GetTimestamp()).
Both endpoints of each interval must fall inside the inclusive-start,
exclusive-end window. No interval is inferred between distinct presenters,
or before the first or after the last timestamp.

Average FPS is interval count divided by total elapsed time; lows are the
inverse mean duration of the slowest ceil(N/100) and ceil(N/1000) intervals.
All timing is computed from integer QPC ticks before conversion to seconds.
The report gives sample counts, tail counts, maximum and spike counts.
Fewer than 1000 intervals is flagged as a short sample. Check the Larp log
for capture errors, check phase coverage, and verify normal exit: a file
with a whole number of records does not prove that all frames were captured.

The record is the existing title-frame meter's arrival, including pacing
or waiting, not GPU completion or physical display. It does not count
additional generated swap-chain presents. PresentMon 2.x with
`--qpc_time` can provide a separate presentation trace on the same Windows
clock; its CPU-start timestamp is not the same event as this meter's
timestamp. Do not equate present counts with genuine frame counts. Validate
stream and event correspondence (especially with frame generation enabled)
on actual gameplay before claiming agreement.

## Series S fixed-route benchmark (Ampere installation)

Adapted from LuhCEO/larpCEO's route armer. Use the installed standard
`launch.ps1` and `ampere-profile.ps1`; these must be present and match the
expected launcher structure. Copy the two PowerShell scripts and
`frame_capture_report.py` together into the installation's bin folder,
or run them from the source tree with explicit installation paths.

    powershell -NoProfile -File launch-series-s-benchmark.ps1 -InstallRoot <installation> -OwnedSlab Off
    powershell -NoProfile -File run-series-s-route.ps1 -RunDirectory <printed run directory> -PresentMonPath <PresentMon 2.6.1 executable> -Seconds 180

Use On for the shared-buffer experiment and Off for its control; keep all
other settings, route, cache and warm-up equivalent. The launcher uses
Series S and cpu-reflex-overlap, preserves the installation's saved options
and graphics, clears diagnostic GPU timestamps, and records title-frame
QPC timestamps. Start the route only after pipelines finish and the driver
is at the agreed in-world starting point. Follow the ARMED message. The
PresentMon recording has small margins around the exact QPC route; both
reports select intervals inside the same route, using their distinct events.
GPU telemetry includes the recorder margins. The recorder runs elevated.

The armer validates process identity, settings, logged FG/async-off state,
allocator flag, cache completion and both data files before posting the
lifecycle-hooked SC_CLOSE. It never force-kills Larp or stops another trace.
Use -KeepOpen to omit shutdown. A failure leaves the game open where
possible and retains data. Report errors or multiple title streams must be
resolved before claiming a complete benchmark. The exact title and
PresentMon results are not interchangeable; compare like metrics.

### Frame-pacing controls

For a stable 30-FPS source baseline, pass `-FrameRate 30` to the benchmark
launcher. `Saved` (default) preserves options.ini, while 30/40/60 override
only the effective launch-time cap. Saved options and graphics remain
unchanged. The metadata records the requested and effective rate.

`-ReflexSleep Profile` preserves the installed profile (default). The
explicit On and Off values allow a separate Reflex pre-tick sleep A/B,
without changing async compute or graphics. Keep these settings identical
when comparing allocator modes. Do not run external frame generation while
benchmarking. A cap is a ceiling, not a promise of 30 FPS; inspect slow-tail
frame times and spikes in equivalent gameplay windows before accepting it.
