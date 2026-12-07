# Ampere performance investigation

This experimental branch is based on upstream 5eb9796ab66e2b3ec6083ef23da3a6822d45df5b and retains the local diagnostic changes. It includes upstream residency priorities, fast heap-table lookup, coalesced copy preparation, buffer/region improvements and bounded pipeline retention. It is not a verified FPS improvement.

## Reproducible comparisons

Use the same save, camera route, 2560x1440 output, DLSS Balanced, frame generation off, console profile, frame-rate cap and warm cache for each run. Compare at least three 120-second captures with identical settings, excluding loading/menu. Use native presented-frame durations (not generated frames) and retain logs and crashes.

- Reference: upstream defaults; DRED on, no serialized timing mode.
- Memory-aware: six preload workers and eight DirectStorage workers, keeping existing retention safeguards. This is a starting point for 32 GiB RAM, not a universal optimum.
- Reflex overlap experiment: only change LARP_REFLEX_SLEEP=0. This may increase latency or worsen pacing; do not assume the wait itself is wasted GPU time.
- DRED control: only change LARP_D3D12_DRED=0, then restore diagnostics after benchmarking.
- Residency control: only change LARP_RESIDENCY_PRIORITY=0.
- Copy and descriptor controls: independently test LARP_OPT_COPY_BATCH=0 and LARP_FAST_HEAP_TABLES=0.
- No experimental resource freeing, forced affinity, watchdog changes, cache purge, or quality reduction by default.

The normal release now logs existing queue occupancy, inter-queue dependency waits, submitting-thread waits, and presentation queue depth at the existing frame-summary cadence. Queue occupancy is not SM utilization. Those metrics identify whether CPU preparation, dependency waits or queued GPU work merit deeper profiling.

For shader investigation, use a separate diagnostics-feature build with LARP_GPU_TIMING set only during a dedicated short trace. This serializes lists and changes their overlap, so do not compare its FPS directly with normal gameplay. Use the recorded shader/pipeline identities to investigate specific hot operations before altering shader translation.

Rollback: retain the preceding executable, launcher, shader assets and manifest; never overwrite saves or clear the original cache.

## Stutter-focused experimental profile

The default `smooth` profile enables the existing bounded world-load retention,
texture lookup cache and weak shadow memo; selects five recording threads so the
eight-thread patch does not disable the title's async compute; skips Reflex
pre-tick sleep; and, when the existing stream budget is default, passes
`--stream-budget 3977` (MiB), no higher than the Series S title's original pool.
On Series X this is a cap, not a restoration of its original larger pool.
Explicit options.ini stream budgets take precedence. The higher budget may
increase residency pressure, and the five-thread and cache changes have not
been gameplay-validated on this Windows RTX 3080.

Every profile enables LARP_HITCH_TELEMETRY. It records counts of inter-present
gaps >=50/75/100 ms and up to the four worst per existing five-second log
window, using snapshots of existing process counters. Counter deltas are
approximate and may include work from other threads/frames or omit work across
report resets; durations are not additive critical-path time. Queue counters
may be credited when an idle/wait stretch ends. No additional GPU fences,
per-draw locks, shader changes or unsafe synchronization shortcuts are added.

Choose one independent test using the normal launch wrapper:
`series-s.cmd -AmpereProfile stream-budget`, `async-compute`,
`reflex-overlap`, `world-retention`, `texture-cache`, or `shadow-cache`.
`memory-aware` restores the prior profile behavior with hitch telemetry.
Benchmark PresentMon 1% and 0.1% lows, displayed durations, VRAM headroom,
rendering correctness, and device-loss events on the same route before
attributing gains or promoting any experiment.

## CPU-focused revision (Alder Lake)

The default cpu-balanced profile restores the prior eight-recording-thread and default Reflex sleep behavior while preserving 3977 MiB streaming budget when default, bounded world pipeline retention, six preload workers, eight DirectStorage workers, DRED and hitch telemetry. The experimental async-compute and lookup caches remain selectable. CPU-set selection is limited to the background pipeline blob writer (LARP_CPU_HYBRID=1); rendering, submission, relay, resource destruction and critical memory work remain under normal Windows scheduling. Homogeneous CPUs, Wine and failed topology queries fall back without pinning. The new FIFO memory job queue removes a second per-job heap allocation and replaces per-job completion mutex acquisition with atomic decrement plus notification at batch completion. Existing job dependencies and GPU fences remain unchanged. cpu-control disables E-core selection; cpu-wide-2 and cpu-wide-3 independently reduce refresh-worker count from the i5-12600KF default of four; cpu-profile enables non-serializing LARP_CARD_TIMES for a separate diagnostic run. These are experiments until matched-route benchmarks confirm gains.
