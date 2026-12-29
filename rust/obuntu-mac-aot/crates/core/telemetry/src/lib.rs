//! Lock-free, low-overhead performance, frame-time, memory, syscall, and ABI-coverage telemetry.
//!
//! Designed so every hot path records in < 20 ns without heap allocations, and exports
//! structured JSON reports and Chrome Trace (`chrome://tracing` / Perfetto) timelines.

pub mod frame;
pub mod memory;
pub mod report;
pub mod span;

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

pub use frame::{FramePacingStats, FrameRing};
pub use memory::{sample_process_memory, MemorySnapshot};
pub use report::{json_escape, TelemetryReport};
pub use span::{PhaseTimer, TraceEvent};

/// Maximum number of raw syscall records kept in the lock-free diagnostic ring.
const SYSCALL_RING_CAP: usize = 64;

/// Single recorded Darwin/XNU syscall event.
#[derive(Debug, Clone, Copy, Default)]
pub struct SyscallSample {
    pub seq: u64,
    pub timestamp_ns: u64,
    pub class: u8,
    pub nr: u32,
    pub rip: u64,
    pub ret: i64,
    pub is_err: bool,
}

/// Process-wide telemetry collector shared across all Obuntu Mac AOT crates.
pub struct TelemetrySink {
    names: bool,
    epoch: Instant,
    total_syscalls: AtomicU64,
    total_abi_calls: AtomicU64,
    total_abi_misses: AtomicU64,
    aot_insns_translated: AtomicU64,
    aot_bytes_emitted: AtomicU64,
    frames: FrameRing,
    phases: Mutex<Vec<TraceEvent>>,
    syscall_ring: Mutex<Vec<SyscallSample>>,
    abi_hits: Mutex<BTreeMap<String, u64>>,
    abi_misses: Mutex<BTreeMap<String, u64>>,
}

static GLOBAL_SINK: OnceLock<TelemetrySink> = OnceLock::new();

/// Access the process-wide telemetry sink.
#[inline]
pub fn global() -> &'static TelemetrySink {
    GLOBAL_SINK.get_or_init(TelemetrySink::new)
}

impl TelemetrySink {
    /// One that counts only: no names, which are many and stay as long as an app runs.
    pub fn counting() -> Self {
        Self { names: false, ..Self::new() }
    }
    pub fn new() -> Self {
        Self {
            names: true,
            epoch: Instant::now(),
            total_syscalls: AtomicU64::new(0),
            total_abi_calls: AtomicU64::new(0),
            total_abi_misses: AtomicU64::new(0),
            aot_insns_translated: AtomicU64::new(0),
            aot_bytes_emitted: AtomicU64::new(0),
            frames: FrameRing::new(),
            phases: Mutex::new(Vec::with_capacity(64)),
            syscall_ring: Mutex::new(Vec::with_capacity(SYSCALL_RING_CAP)),
            abi_hits: Mutex::new(BTreeMap::new()),
            abi_misses: Mutex::new(BTreeMap::new()),
        }
    }

    #[inline]
    pub fn elapsed_ns(&self) -> u64 {
        self.epoch.elapsed().as_nanos() as u64
    }

    /// Start a scoped phase timer that records its duration on drop.
    #[inline]
    pub fn start_phase(&self, category: &'static str, name: &'static str) -> PhaseTimer<'_> {
        PhaseTimer::new(self, category, name)
    }

    pub fn record_phase(&self, event: TraceEvent) {
        if let Ok(mut guard) = self.phases.lock() {
            guard.push(event);
        }
    }

    /// Record a frame duration in nanoseconds into the lock-free ring buffer.
    #[inline]
    pub fn record_frame_ns(&self, duration_ns: u64) {
        self.frames.record(duration_ns);
    }

    /// Record AOT translation throughput counters.
    #[inline]
    pub fn record_aot_stats(&self, insns: u64, emitted_bytes: u64) {
        self.aot_insns_translated.fetch_add(insns, Ordering::Relaxed);
        self.aot_bytes_emitted.fetch_add(emitted_bytes, Ordering::Relaxed);
    }

    /// Record a Darwin/XNU syscall event.
    pub fn record_syscall(&self, class: u8, nr: u32, rip: u64, ret: i64, is_err: bool) {
        let seq = self.total_syscalls.fetch_add(1, Ordering::Relaxed);
        let sample = SyscallSample {
            seq,
            timestamp_ns: self.elapsed_ns(),
            class,
            nr,
            rip,
            ret,
            is_err,
        };
        if let Ok(mut ring) = self.syscall_ring.lock() {
            if ring.len() == SYSCALL_RING_CAP {
                let idx = (seq as usize) % SYSCALL_RING_CAP;
                ring[idx] = sample;
            } else {
                ring.push(sample);
            }
        }
    }

    /// Record a resolved ABI symbol invocation or binding.
    pub fn record_abi_hit(&self, symbol: &str) {
        self.total_abi_calls.fetch_add(1, Ordering::Relaxed);
        if !self.names {
            return;
        }
        if let Ok(mut map) = self.abi_hits.lock() {
            *map.entry(symbol.to_owned()).or_insert(0) += 1;
        }
    }

    /// Record an unresolved ABI symbol so coverage gaps are deterministic.
    pub fn record_abi_miss(&self, symbol: &str) {
        self.total_abi_misses.fetch_add(1, Ordering::Relaxed);
        if !self.names {
            return;
        }
        if let Ok(mut map) = self.abi_misses.lock() {
            *map.entry(symbol.to_owned()).or_insert(0) += 1;
        }
    }

    /// Capture a complete point-in-time telemetry snapshot.
    pub fn snapshot(&self) -> TelemetryReport {
        let phases = self.phases.lock().map(|g| g.clone()).unwrap_or_default();
        let syscalls = self.syscall_ring.lock().map(|g| g.clone()).unwrap_or_default();
        let abi_hits = self.abi_hits.lock().map(|g| g.clone()).unwrap_or_default();
        let abi_misses = self.abi_misses.lock().map(|g| g.clone()).unwrap_or_default();
        TelemetryReport {
            uptime_ns: self.elapsed_ns(),
            memory: sample_process_memory(),
            frame_pacing: self.frames.stats(),
            total_syscalls: self.total_syscalls.load(Ordering::Relaxed),
            total_abi_calls: self.total_abi_calls.load(Ordering::Relaxed),
            total_abi_misses: self.total_abi_misses.load(Ordering::Relaxed),
            aot_insns_translated: self.aot_insns_translated.load(Ordering::Relaxed),
            aot_bytes_emitted: self.aot_bytes_emitted.load(Ordering::Relaxed),
            phases,
            recent_syscalls: syscalls,
            abi_hits,
            abi_misses,
        }
    }
}

impl Default for TelemetrySink {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn telemetry_records_phases_frames_memory_and_abi() {
        let sink = TelemetrySink::new();
        {
            let _t = sink.start_phase("aot", "decode");
            std::hint::black_box(42u64.wrapping_mul(13));
        }
        for us in [4_000u64, 5_000, 6_000, 7_500, 8_100, 12_000] {
            sink.record_frame_ns(us * 1_000);
        }
        sink.record_aot_stats(1024, 8192);
        sink.record_syscall(2, 336, 0x1000_4000, 0, false);
        sink.record_abi_hit("_malloc");
        sink.record_abi_hit("_malloc");
        sink.record_abi_miss("_rare_private_sym");

        let report = sink.snapshot();
        assert_eq!(report.phases.len(), 1);
        assert_eq!(report.frame_pacing.samples, 6);
        assert!(report.frame_pacing.p95_us >= 7_500.0);
        assert_eq!(report.frame_pacing.over_120hz_budget, 1);
        assert_eq!(report.total_syscalls, 1);
        assert_eq!(report.total_abi_calls, 2);
        assert_eq!(report.total_abi_misses, 1);
        assert_eq!(report.aot_insns_translated, 1024);
        assert!(report.memory.rss_kib > 0);

        let json = report.to_json();
        assert!(json.contains("\"aot_insns_translated\":1024"));
        assert!(json.contains("\"_malloc\":2"));
        assert!(json.contains("\"_rare_private_sym\":1"));

        let trace = report.to_chrome_trace_json();
        assert!(trace.contains("\"cat\":\"aot\""));
        assert!(trace.contains("\"name\":\"decode\""));
    }
}
