//! Lock-free fixed-capacity frame-time ring buffer with P50/P95/P99 percentile analysis.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

const FRAME_RING_LEN: usize = 512;
const BUDGET_120HZ_NS: u64 = 8_333_333;
const BUDGET_60HZ_NS: u64 = 16_666_667;

pub struct FrameRing {
    slots: [AtomicU64; FRAME_RING_LEN],
    cursor: AtomicUsize,
    total_frames: AtomicU64,
    over_120hz: AtomicU64,
    over_60hz: AtomicU64,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct FramePacingStats {
    pub total_frames: u64,
    pub samples: usize,
    pub p50_us: f64,
    pub p95_us: f64,
    pub p99_us: f64,
    pub max_us: f64,
    pub avg_us: f64,
    pub over_120hz_budget: u64,
    pub over_60hz_budget: u64,
}

impl FrameRing {
    pub fn new() -> Self {
        Self {
            slots: std::array::from_fn(|_| AtomicU64::new(0)),
            cursor: AtomicUsize::new(0),
            total_frames: AtomicU64::new(0),
            over_120hz: AtomicU64::new(0),
            over_60hz: AtomicU64::new(0),
        }
    }

    #[inline]
    pub fn record(&self, duration_ns: u64) {
        let idx = self.cursor.fetch_add(1, Ordering::Relaxed) % FRAME_RING_LEN;
        self.slots[idx].store(duration_ns, Ordering::Relaxed);
        self.total_frames.fetch_add(1, Ordering::Relaxed);
        if duration_ns > BUDGET_120HZ_NS {
            self.over_120hz.fetch_add(1, Ordering::Relaxed);
        }
        if duration_ns > BUDGET_60HZ_NS {
            self.over_60hz.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub fn stats(&self) -> FramePacingStats {
        let total = self.total_frames.load(Ordering::Relaxed);
        let count = (total as usize).min(FRAME_RING_LEN);
        if count == 0 {
            return FramePacingStats::default();
        }
        let mut samples = Vec::with_capacity(count);
        for slot in &self.slots[..count] {
            let v = slot.load(Ordering::Relaxed);
            if v > 0 {
                samples.push(v);
            }
        }
        if samples.is_empty() {
            return FramePacingStats::default();
        }
        samples.sort_unstable();
        let sum: u128 = samples.iter().map(|&v| v as u128).sum();
        let pct = |num: usize, den: usize| -> f64 {
            let idx = ((samples.len() - 1) * num) / den;
            samples[idx] as f64 / 1_000.0
        };
        FramePacingStats {
            total_frames: total,
            samples: samples.len(),
            p50_us: pct(50, 100),
            p95_us: pct(95, 100),
            p99_us: pct(99, 100),
            max_us: *samples.last().unwrap_or(&0) as f64 / 1_000.0,
            avg_us: (sum as f64 / samples.len() as f64) / 1_000.0,
            over_120hz_budget: self.over_120hz.load(Ordering::Relaxed),
            over_60hz_budget: self.over_60hz.load(Ordering::Relaxed),
        }
    }
}

impl Default for FrameRing {
    fn default() -> Self {
        Self::new()
    }
}
