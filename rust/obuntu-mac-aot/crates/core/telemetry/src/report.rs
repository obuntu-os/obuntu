//! Zero-dependency JSON and Chrome Trace (`chrome://tracing`) telemetry serializers.

use crate::{FramePacingStats, MemorySnapshot, SyscallSample, TraceEvent};
use std::collections::BTreeMap;
use std::fmt::Write;

#[derive(Debug, Clone)]
pub struct TelemetryReport {
    pub uptime_ns: u64,
    pub memory: MemorySnapshot,
    pub frame_pacing: FramePacingStats,
    pub total_syscalls: u64,
    pub total_abi_calls: u64,
    pub total_abi_misses: u64,
    pub aot_insns_translated: u64,
    pub aot_bytes_emitted: u64,
    pub phases: Vec<TraceEvent>,
    pub recent_syscalls: Vec<SyscallSample>,
    pub abi_hits: BTreeMap<String, u64>,
    pub abi_misses: BTreeMap<String, u64>,
}

pub fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out
}

fn write_kv_map(out: &mut String, map: &BTreeMap<String, u64>) {
    out.push('{');
    for (i, (k, v)) in map.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        let _ = write!(out, "\"{}\":{}", json_escape(k), v);
    }
    out.push('}');
}

impl TelemetryReport {
    /// Emit a complete machine-readable JSON telemetry report.
    pub fn to_json(&self) -> String {
        let mut out = String::with_capacity(1024);
        let _ = write!(
            out,
            "{{\"uptime_ms\":{:.3},\"memory\":{{\"rss_kib\":{},\"pss_kib\":{},\"private_dirty_kib\":{},\"shared_clean_kib\":{},\"vm_size_kib\":{},\"vm_peak_kib\":{}}},\"frame_pacing\":{{\"total_frames\":{},\"samples\":{},\"p50_us\":{:.2},\"p95_us\":{:.2},\"p99_us\":{:.2},\"max_us\":{:.2},\"avg_us\":{:.2},\"over_120hz_budget\":{},\"over_60hz_budget\":{}}},\"counters\":{{\"total_syscalls\":{},\"total_abi_calls\":{},\"total_abi_misses\":{},\"aot_insns_translated\":{},\"aot_bytes_emitted\":{}}},\"phases\":[",
            self.uptime_ns as f64 / 1_000_000.0,
            self.memory.rss_kib,
            self.memory.pss_kib,
            self.memory.private_dirty_kib,
            self.memory.shared_clean_kib,
            self.memory.vm_size_kib,
            self.memory.vm_peak_kib,
            self.frame_pacing.total_frames,
            self.frame_pacing.samples,
            self.frame_pacing.p50_us,
            self.frame_pacing.p95_us,
            self.frame_pacing.p99_us,
            self.frame_pacing.max_us,
            self.frame_pacing.avg_us,
            self.frame_pacing.over_120hz_budget,
            self.frame_pacing.over_60hz_budget,
            self.total_syscalls,
            self.total_abi_calls,
            self.total_abi_misses,
            self.aot_insns_translated,
            self.aot_bytes_emitted,
        );
        for (i, p) in self.phases.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            let _ = write!(
                out,
                "{{\"category\":\"{}\",\"name\":\"{}\",\"start_us\":{:.3},\"duration_us\":{:.3}}}",
                json_escape(p.category),
                json_escape(p.name),
                p.start_ns as f64 / 1_000.0,
                p.duration_ns as f64 / 1_000.0,
            );
        }
        out.push_str("],\"abi_hits\":");
        write_kv_map(&mut out, &self.abi_hits);
        out.push_str(",\"abi_misses\":");
        write_kv_map(&mut out, &self.abi_misses);
        out.push('}');
        out
    }

    /// Emit a Chrome Trace (`chrome://tracing` / Perfetto) JSON timeline of recorded phases.
    pub fn to_chrome_trace_json(&self) -> String {
        let pid = std::process::id();
        let mut out = String::from("{\"traceEvents\":[");
        for (i, p) in self.phases.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            let _ = write!(
                out,
                "{{\"name\":\"{}\",\"cat\":\"{}\",\"ph\":\"X\",\"ts\":{:.3},\"dur\":{:.3},\"pid\":{},\"tid\":1}}",
                json_escape(p.name),
                json_escape(p.category),
                p.start_ns as f64 / 1_000.0,
                p.duration_ns as f64 / 1_000.0,
                pid,
            );
        }
        out.push_str("]}");
        out
    }
}
