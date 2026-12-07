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
