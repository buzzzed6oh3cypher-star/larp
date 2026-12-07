//! Bounded, allocation-free per-present hitch sampling. Counters are
//! process-wide observations, not exclusive critical-path timings.
use std::time::{Duration, Instant};

pub(super) const N: usize = 18;
pub(super) type Counters = [u64; N];

#[derive(Clone, Copy, Debug)]
pub(super) struct Sample {
    pub at: Instant,
    pub us: u64,
    pub frame: u64,
    pub counters: Counters,
    pub pipelines: u64,
}

pub(super) struct Trace {
    previous: Counters,
    frame: u64,
    pub counts: [u64; 3],
    pub worst: [Option<Sample>; 4],
}

impl Trace {
    pub fn new(previous: Counters) -> Self {
        Self { previous, frame: 0, counts: [0; 3], worst: [None; 4] }
    }
    // Refresh after existing periodic reports reset their counters. Do not
    // consume any counter or change the existing report's accounting.
    pub fn rebase(&mut self, counters: Counters) {
        self.previous = counters;
    }
    pub fn observe(&mut self, at: Instant, gap: Duration, now: Counters, pipelines: u64) {
        let counters = std::array::from_fn(|i| {
            // Another report may have reset a counter; never underflow.
            if now[i] >= self.previous[i] { now[i] - self.previous[i] } else { now[i] }
        });
        self.previous = now;
        self.frame = self.frame.saturating_add(1);
        let us = gap.as_micros().min(u128::from(u64::MAX)) as u64;
        for (i, threshold) in [50_000, 75_000, 100_000].into_iter().enumerate() {
            if us >= threshold {
                self.counts[i] = self.counts[i].saturating_add(1);
            }
        }
        if us < 50_000 { return; }
        let sample = Sample { at, us, frame: self.frame, counters, pipelines };
        // Keep only the four slowest gaps in the reporting window, sorted
        // worst first. No allocations, locks or I/O on the per-frame path.
        let at = self.worst.iter().position(|s| s.is_none_or(|s| us > s.us));
        if let Some(at) = at {
            for i in (at + 1..self.worst.len()).rev() {
                self.worst[i] = self.worst[i - 1];
            }
            self.worst[at] = Some(sample);
        }
    }
    pub fn take(&mut self) -> ([u64; 3], [Option<Sample>; 4]) {
        (std::mem::take(&mut self.counts), std::mem::take(&mut self.worst))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hitch_thresholds_and_bounded_worst() {
        let at = Instant::now();
        let mut t = Trace::new([0; N]);
        for ms in [10, 50, 75, 100, 90, 120, 60] {
            t.observe(at, Duration::from_millis(ms), [ms; N], 0);
        }
        let (counts, worst) = t.take();
        assert_eq!(counts, [6, 4, 2]);
        assert_eq!(worst.map(|s| s.unwrap().us), [120_000, 100_000, 90_000, 75_000]);
        assert_eq!(worst[0].unwrap().frame, 6);
        assert_eq!(worst[0].unwrap().at, at);
        assert_eq!(worst[0].unwrap().pipelines, 0);
        assert_eq!(t.counts, [0; 3]);
        assert!(t.worst.iter().all(Option::is_none));
    }
    #[test]
    fn hitch_reset_counters_do_not_underflow() {
        let mut t = Trace::new([100; N]);
        t.observe(Instant::now(), Duration::from_millis(80), [4; N], 3);
        assert_eq!(t.worst[0].unwrap().counters, [4; N]);
        t.rebase([50; N]);
        t.observe(Instant::now(), Duration::from_millis(100), [65; N], 1);
        assert_eq!(t.worst[0].unwrap().counters, [15; N]);
        assert_eq!(t.worst[0].unwrap().pipelines, 1);
    }
}
