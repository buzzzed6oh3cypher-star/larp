//! Opt-in CPU submission timing at the existing Tracy stage boundaries.
//! Keep the slowest completed samples in a bounded reporting window.
use super::Place;
use std::sync::{
    Mutex, OnceLock,
    atomic::{AtomicU64, Ordering::Relaxed},
};
use windows_sys::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};

const STAGES: usize = Place::Sync as usize + 1;
const KEEP: usize = 16;

#[derive(Clone, Copy)]
struct Config {
    hz: u64,
    threshold: u64,
    threshold_ms: u64,
}

fn threshold_ms(value: Option<&str>) -> Option<u64> {
    value?
        .trim()
        .parse::<u64>()
        .ok()
        .filter(|&ms| (1..=1000).contains(&ms))
}

fn config() -> Option<Config> {
    static CONFIG: OnceLock<Option<Config>> = OnceLock::new();
    *CONFIG.get_or_init(|| {
        let value = std::env::var("LARP_SUBMIT_SPIKES_MS").ok();
        let Some(threshold_ms) = threshold_ms(value.as_deref()) else {
            if value
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty() && s.trim() != "0")
            {
                tracing::warn!("invalid LARP_SUBMIT_SPIKES_MS; submission diagnostics disabled");
            }
            return None;
        };
        let mut hz = 0i64;
        // SAFETY: writable i64.
        if unsafe { QueryPerformanceFrequency(&mut hz) } == 0 || hz <= 0 {
            tracing::warn!("submission spike capture: QPC frequency unavailable");
            return None;
        }
        let hz = hz as u64;
        let threshold = hz.saturating_mul(threshold_ms).div_ceil(1000);
        tracing::info!(
            threshold_ms,
            qpc_frequency_hz = hz,
            retained_per_report = KEEP,
            "submission spike capture enabled"
        );
        Some(Config {
            hz,
            threshold,
            threshold_ms,
        })
    })
}

fn now() -> Option<u64> {
    let mut tick = 0i64;
    // SAFETY: writable i64.
    (unsafe { QueryPerformanceCounter(&mut tick) } != 0 && tick >= 0).then_some(tick as u64)
}

#[derive(Clone, Copy)]
struct Sample {
    begin: u64,
    end: u64,
    stage_ticks: [u64; STAGES],
    number: u64,
    lists: usize,
    queue: usize,
    own: bool,
    late: bool,
}

impl Sample {
    fn total(&self) -> u64 {
        self.end - self.begin
    }
}

struct Active {
    sample: Sample,
    phase: usize,
}

impl Active {
    fn new(tick: u64, lists: usize, queue: usize, own: bool, late: bool) -> Self {
        Self {
            sample: Sample {
                begin: tick,
                end: tick,
                stage_ticks: [0; STAGES],
                number: 0,
                lists,
                queue,
                own,
                late,
            },
            phase: Place::Lock as usize,
        }
    }

    fn advance(&mut self, tick: u64, next: usize) -> bool {
        if tick < self.sample.end || next >= STAGES {
            return false;
        }
        self.sample.stage_ticks[self.phase] += tick - self.sample.end;
        self.sample.end = tick;
        self.phase = next;
        true
    }
}

#[derive(Default)]
struct Window {
    seen: u64,
    samples: [Option<Sample>; KEEP],
}

impl Window {
    fn insert(&mut self, sample: Sample) {
        self.seen = self.seen.saturating_add(1);
        if let Some(slot) = self.samples.iter_mut().find(|s| s.is_none()) {
            *slot = Some(sample);
        } else if let Some(slot) = self.samples.iter_mut().min_by_key(|s| s.unwrap().total()) {
            if sample.total() > slot.unwrap().total() {
                *slot = Some(sample);
            }
        }
    }
}

static WINDOW: Mutex<Window> = Mutex::new(Window {
    seen: 0,
    samples: [None; KEEP],
});
static BUSY_DROPS: AtomicU64 = AtomicU64::new(0);
static CLOCK_DROPS: AtomicU64 = AtomicU64::new(0);

/// Stack-owned; no state escapes the thread before a qualifying sample is
/// completed. A disabled recorder takes no clock samples or telemetry locks.
pub(crate) struct Submission {
    active: Option<(Config, Active)>,
}

impl Submission {
    pub(crate) fn new(lists: usize, queue: usize, own: bool, late: bool) -> Self {
        let active = config().and_then(|c| {
            if let Some(tick) = now() {
                Some((c, Active::new(tick, lists, queue, own, late)))
            } else {
                CLOCK_DROPS.fetch_add(1, Relaxed);
                None
            }
        });
        Self { active }
    }

    pub(crate) fn number(&mut self, number: u64) {
        if let Some((_, a)) = &mut self.active {
            a.sample.number = number;
        }
    }

    #[inline]
    pub(crate) fn to(&mut self, place: Place) {
        if let Some((_, a)) = &mut self.active {
            if !now().is_some_and(|tick| a.advance(tick, place as usize)) {
                self.active = None;
                CLOCK_DROPS.fetch_add(1, Relaxed);
            }
        }
        // Preserve the existing profiler transition.
        super::to(place);
    }
}

impl Drop for Submission {
    fn drop(&mut self) {
        let Some((c, mut a)) = self.active.take() else {
            return;
        };
        let phase = a.phase;
        if !now().is_some_and(|tick| a.advance(tick, phase)) {
            CLOCK_DROPS.fetch_add(1, Relaxed);
            return;
        }
        if a.sample.total() < c.threshold {
            return;
        }
        // The submission lock may still be held. Never wait for a telemetry
        // consumer or write a log line here.
        if let Ok(mut w) = WINDOW.try_lock() {
            w.insert(a.sample);
        } else {
            BUSY_DROPS.fetch_add(1, Relaxed);
        }
    }
}

/// Drain at the existing five-second report. Release the lock before
/// tracing; a busy producer postpones this report.
pub(crate) fn line() {
    let Some(c) = config() else { return };
    let Ok(mut w) = WINDOW.try_lock() else { return };
    let mut data = std::mem::take(&mut *w);
    drop(w);
    let busy = BUSY_DROPS.swap(0, Relaxed);
    let clock = CLOCK_DROPS.swap(0, Relaxed);
    if data.seen == 0 && busy == 0 && clock == 0 {
        return;
    }
    let retained = data.samples.iter().flatten().count();
    tracing::info!(
        threshold_ms = c.threshold_ms,
        seen = data.seen,
        retained,
        busy_drops = busy,
        clock_drops = clock,
        "submission spike window"
    );
    data.samples
        .sort_unstable_by_key(|s| std::cmp::Reverse(s.map_or(0, |x| x.total())));
    for s in data.samples.into_iter().flatten() {
        tracing::info!(
            begin_qpc=s.begin, end_qpc=s.end, qpc_frequency_hz=c.hz,
            submission=s.number, lists=s.lists, queue=s.queue, own=s.own, late=s.late,
            stage_ticks=?s.stage_ticks, "submission spike"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn threshold_is_explicit_and_bounded() {
        for value in [
            None,
            Some(""),
            Some("0"),
            Some("-1"),
            Some("1001"),
            Some("on"),
        ] {
            assert_eq!(threshold_ms(value), None);
        }
        assert_eq!(threshold_ms(Some(" 4 ")), Some(4));
        assert_eq!(threshold_ms(Some("1000")), Some(1000));
    }

    #[test]
    fn repeated_stages_accumulate_and_span_is_exact() {
        let mut a = Active::new(100, 3, 0, false, true);
        assert!(a.advance(110, Place::Steps as usize));
        assert!(a.advance(130, Place::Preludes as usize));
        assert!(a.advance(137, Place::Steps as usize));
        assert!(a.advance(159, Place::After as usize));
        assert!(a.advance(160, Place::After as usize));
        assert_eq!(a.sample.stage_ticks[Place::Lock as usize], 10);
        assert_eq!(a.sample.stage_ticks[Place::Steps as usize], 42);
        assert_eq!(a.sample.stage_ticks[Place::Preludes as usize], 7);
        assert_eq!(a.sample.stage_ticks[Place::After as usize], 1);
        assert_eq!(a.sample.stage_ticks.iter().sum::<u64>(), a.sample.total());
        assert!(!a.advance(159, Place::After as usize));
        assert!(!a.advance(161, Place::Queue as usize));
        assert_eq!(a.sample.end, 160);
    }

    #[test]
    fn window_keeps_longest_qualifying_samples() {
        let mut w = Window::default();
        for end in (1..=50).rev() {
            let mut a = Active::new(0, 1, 0, true, true);
            assert!(a.advance(end, Place::Lock as usize));
            w.insert(a.sample);
        }
        let mut a = Active::new(0, 1, 0, false, true);
        assert!(a.advance(75, Place::Lock as usize));
        w.insert(a.sample);
        let mut retained: Vec<_> = w.samples.iter().flatten().map(Sample::total).collect();
        retained.sort_unstable();
        assert_eq!(w.seen, 51);
        assert_eq!(retained.len(), KEEP);
        assert_eq!(retained[0], 36);
        assert_eq!(retained[KEEP - 1], 75);
        assert_eq!(std::mem::take(&mut w).seen, 51);
        assert_eq!(w.seen, 0);
        assert!(w.samples.iter().all(Option::is_none));
    }
}
