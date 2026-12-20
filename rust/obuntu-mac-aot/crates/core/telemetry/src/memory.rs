//! Linux `/proc/self/smaps_rollup` and `/proc/self/status` memory footprint sampler.

use std::fs;

#[derive(Debug, Clone, Copy, Default)]
pub struct MemorySnapshot {
    pub rss_kib: u64,
    pub pss_kib: u64,
    pub private_dirty_kib: u64,
    pub shared_clean_kib: u64,
    pub vm_size_kib: u64,
    pub vm_peak_kib: u64,
}

fn parse_kib_field(content: &str, key: &str) -> u64 {
    for line in content.lines() {
        if let Some(rest) = line.strip_prefix(key) {
            if let Some(num) = rest.split_whitespace().next() {
                if let Ok(v) = num.parse::<u64>() {
                    return v;
                }
            }
        }
    }
    0
}

/// Sample current process RSS, PSS, private dirty, shared clean, and VmSize/VmPeak (KiB).
pub fn sample_process_memory() -> MemorySnapshot {
    let mut snap = MemorySnapshot::default();
    if let Ok(status) = fs::read_to_string("/proc/self/status") {
        snap.rss_kib = parse_kib_field(&status, "VmRSS:");
        snap.vm_size_kib = parse_kib_field(&status, "VmSize:");
        snap.vm_peak_kib = parse_kib_field(&status, "VmPeak:");
    }
    if let Ok(smaps) = fs::read_to_string("/proc/self/smaps_rollup") {
        let smaps_rss = parse_kib_field(&smaps, "Rss:");
        if smaps_rss > 0 {
            snap.rss_kib = smaps_rss;
        }
        snap.pss_kib = parse_kib_field(&smaps, "Pss:");
        snap.private_dirty_kib = parse_kib_field(&smaps, "Private_Dirty:");
        snap.shared_clean_kib = parse_kib_field(&smaps, "Shared_Clean:");
    }
    snap
}
