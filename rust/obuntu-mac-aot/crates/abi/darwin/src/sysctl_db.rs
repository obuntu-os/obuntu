//! Host-backed Darwin `sysctl` database shared by `sysctl`, `sysctlbyname` and
//! `sysctlnametomib`.
//!
//! Every value comes from the running Linux host (`/sys/devices/system/cpu`, `/proc`), except the
//! macOS identity (`crate::os_identity`). Names that macOS defines with static OIDs use them;
//! the rest get stable dynamic OIDs (`>= 100`, like XNU's `OID_AUTO`), so a MIB from
//! `sysctlnametomib` always round-trips through `sysctl`. Unknown names fail with `ENOENT`.

use crate::os_identity;
use std::collections::BTreeSet;
use std::ffi::{c_char, c_int, c_void, CStr};
use std::path::Path;
use std::sync::OnceLock;

const ENOENT: c_int = 2;
const EPERM: c_int = 1;
const ENOMEM: c_int = 12;
const EINVAL: c_int = 22;

const CTL_UNSPEC: i32 = 0;
const CTL_KERN: i32 = 1;
const CTL_VM: i32 = 2;
const CTL_NET: i32 = 4;
const CTL_HW: i32 = 6;
const CTL_MACHDEP: i32 = 7;
const KERN_PROC: i32 = 14;
const KERN_PROC_ALL: i32 = 0;
const KERN_PROC_PID: i32 = 1;
const OID_AUTO_START: i32 = 100;

/// Names with fixed OIDs in XNU's `<sys/sysctl.h>`.
const STATIC_OIDS: &[(&str, i32, i32)] = &[
    ("kern.ostype", CTL_KERN, 1),
    ("kern.osrelease", CTL_KERN, 2),
    ("kern.osrevision", CTL_KERN, 3),
    ("kern.version", CTL_KERN, 4),
    ("kern.maxproc", CTL_KERN, 6),
    ("kern.maxfiles", CTL_KERN, 7),
    ("kern.argmax", CTL_KERN, 8),
    ("kern.hostname", CTL_KERN, 10),
    ("kern.boottime", CTL_KERN, 21),
    ("kern.maxfilesperproc", CTL_KERN, 29),
    ("kern.maxprocperuid", CTL_KERN, 30),
    ("kern.osversion", CTL_KERN, 65),
    ("vm.loadavg", CTL_VM, 2),
    ("vm.swapusage", CTL_VM, 5),
    ("hw.machine", CTL_HW, 1),
    ("hw.model", CTL_HW, 2),
    ("hw.ncpu", CTL_HW, 3),
    ("hw.byteorder", CTL_HW, 4),
    ("hw.physmem", CTL_HW, 5),
    ("hw.usermem", CTL_HW, 6),
    ("hw.pagesize", CTL_HW, 7),
    ("hw.cpufrequency", CTL_HW, 15),
    ("hw.cachelinesize", CTL_HW, 16),
    ("hw.l1icachesize", CTL_HW, 17),
    ("hw.l1dcachesize", CTL_HW, 18),
    ("hw.l2cachesize", CTL_HW, 20),
    ("hw.l3cachesize", CTL_HW, 22),
    ("hw.tbfrequency", CTL_HW, 23),
    ("hw.memsize", CTL_HW, 24),
    ("hw.activecpu", CTL_HW, 25),
    ("hw.target", CTL_HW, 26),
    ("hw.product", CTL_HW, 27),
];

/// `(linux /proc/cpuinfo flag, Darwin machdep.cpu.features token, hw.optional name)`.
const X86_FEATURES: &[(&str, &str, &str)] = &[
    ("fpu", "FPU", "floatingpoint"),
    ("mmx", "MMX", "mmx"),
    ("sse", "SSE", "sse"),
    ("sse2", "SSE2", "sse2"),
    ("pni", "SSE3", "sse3"),
    ("ssse3", "SSSE3", "supplementalsse3"),
    ("sse4_1", "SSE4.1", "sse4_1"),
    ("sse4_2", "SSE4.2", "sse4_2"),
    ("aes", "AES", "aes"),
    ("avx", "AVX1.0", "avx1_0"),
    ("f16c", "F16C", "f16c"),
    ("rdrand", "RDRAND", "rdrand"),
    ("fma", "FMA", "fma"),
    ("popcnt", "POPCNT", ""),
    ("pclmulqdq", "PCLMULQDQ", ""),
    ("cx16", "CX16", ""),
    ("movbe", "MOVBE", ""),
    ("xsave", "XSAVE", ""),
    ("osxsave", "OSXSAVE", ""),
    ("tsc", "TSC", ""),
    ("ht", "HTT", ""),
];

/// `(linux flag, machdep.cpu.leaf7_features token, hw.optional name)`.
const X86_LEAF7: &[(&str, &str, &str)] = &[
    ("avx2", "AVX2", "avx2_0"),
    ("bmi1", "BMI1", "bmi1"),
    ("bmi2", "BMI2", "bmi2"),
    ("erms", "ERMS", "enfstrg"),
    ("adx", "ADX", "adx"),
    ("rdseed", "RDSEED", "rdseed"),
    ("sha_ni", "SHA", "sha"),
    ("avx512f", "AVX512F", "avx512f"),
    ("avx512cd", "AVX512CD", "avx512cd"),
    ("avx512dq", "AVX512DQ", "avx512dq"),
    ("avx512bw", "AVX512BW", "avx512bw"),
    ("avx512vl", "AVX512VL", "avx512vl"),
    ("smep", "SMEP", ""),
    ("smap", "SMAP", ""),
];

/// Apple Silicon `hw.optional` features the arm64 translator implements.
const ARM64_OPTIONAL_PRESENT: &[&str] = &[
    "hw.optional.arm64",
    "hw.optional.floatingpoint",
    "hw.optional.neon",
    "hw.optional.neon_hpfp",
    "hw.optional.AdvSIMD",
    "hw.optional.armv8_crc32",
    "hw.optional.arm.FEAT_CRC32",
];

// --- Host topology ---

#[derive(Default)]
struct CacheInfo {
    l1i: u64,
    l1d: u64,
    l2: u64,
    l3: u64,
    line: u64,
}

struct PerfLevel {
    name: &'static str,
    cpus: Vec<u32>,
}

struct Host {
    logical: u32,
    logical_max: u32,
    physical: u32,
    packages: u32,
    perf_levels: Vec<PerfLevel>,
    cache: CacheInfo,
    freq_hz: u64,
    freq_max_hz: u64,
    freq_min_hz: u64,
    flags: BTreeSet<String>,
    vendor: String,
    brand: String,
    family: u32,
    model: u32,
    stepping: u32,
}

fn read_trim(path: impl AsRef<Path>) -> Option<String> {
    std::fs::read_to_string(path).ok().map(|s| s.trim().to_owned())
}

fn read_u64(path: impl AsRef<Path>) -> Option<u64> {
    read_trim(path)?.parse().ok()
}

/// Parses a Linux cpulist (`0-3,8,10-11`).
fn parse_cpulist(s: &str) -> Vec<u32> {
    let mut out = Vec::new();
    for part in s.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        match part.split_once('-') {
            Some((a, b)) => {
                if let (Ok(a), Ok(b)) = (a.parse::<u32>(), b.parse::<u32>()) {
                    out.extend(a..=b);
                }
            }
            None => out.extend(part.parse::<u32>().ok()),
        }
    }
    out
}

/// Parses sysfs cache sizes such as `48K` or `24576K`.
fn parse_size(s: &str) -> Option<u64> {
    let s = s.trim();
    let (num, mul) = match s.chars().last()? {
        'K' => (&s[..s.len() - 1], 1024),
        'M' => (&s[..s.len() - 1], 1024 * 1024),
        'G' => (&s[..s.len() - 1], 1024 * 1024 * 1024),
        _ => (s, 1),
    };
    num.parse::<u64>().ok().map(|n| n * mul)
}

fn cpu_dir(cpu: u32) -> String {
    format!("/sys/devices/system/cpu/cpu{cpu}")
}

fn caches_of(cpu: u32) -> CacheInfo {
    let mut c = CacheInfo::default();
    for idx in 0..8 {
        let base = format!("{}/cache/index{idx}", cpu_dir(cpu));
        let (Some(level), Some(kind), Some(size)) = (
            read_u64(format!("{base}/level")),
            read_trim(format!("{base}/type")),
            read_trim(format!("{base}/size")).and_then(|s| parse_size(&s)),
        ) else {
            continue;
        };
        match (level, kind.as_str()) {
            (1, "Instruction") => c.l1i = size,
            (1, "Data") => {
                c.l1d = size;
                c.line = read_u64(format!("{base}/coherency_line_size")).unwrap_or(c.line);
            }
            (2, _) => c.l2 = size,
            (3, _) => c.l3 = size,
            _ => {}
        }
    }
    c
}

fn physical_cores(cpus: &[u32]) -> u32 {
    let cores: BTreeSet<(u64, u64)> = cpus
        .iter()
        .filter_map(|&c| {
            let t = format!("{}/topology", cpu_dir(c));
            Some((read_u64(format!("{t}/physical_package_id"))?, read_u64(format!("{t}/core_id"))?))
        })
        .collect();
    (cores.len() as u32).max(1)
}

fn cpuinfo_field(text: &str, key: &str) -> Option<String> {
    text.lines()
        .find(|l| l.split(':').next().map(str::trim) == Some(key))
        .and_then(|l| l.split_once(':'))
        .map(|(_, v)| v.trim().to_owned())
}

fn sysconf(name: c_int) -> i64 {
    extern "C" {
        fn sysconf(name: c_int) -> i64;
    }
    unsafe { sysconf(name) }
}

fn host() -> &'static Host {
    static HOST: OnceLock<Host> = OnceLock::new();
    HOST.get_or_init(|| {
        const SC_NPROCESSORS_CONF: c_int = 83;
        const SC_NPROCESSORS_ONLN: c_int = 84;
        let online = read_trim("/sys/devices/system/cpu/online")
            .map(|s| parse_cpulist(&s))
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| (0..sysconf(SC_NPROCESSORS_ONLN).max(1) as u32).collect());
        let packages: BTreeSet<u64> = online
            .iter()
            .filter_map(|&c| read_u64(format!("{}/topology/physical_package_id", cpu_dir(c))))
            .collect();
        // Intel hybrid parts list performance and efficiency cores separately.
        let p_cores = read_trim("/sys/devices/cpu_core/cpus").map(|s| parse_cpulist(&s)).unwrap_or_default();
        let e_cores = read_trim("/sys/devices/cpu_atom/cpus").map(|s| parse_cpulist(&s)).unwrap_or_default();
        let perf_levels = if !p_cores.is_empty() && !e_cores.is_empty() {
            vec![
                PerfLevel { name: "Performance", cpus: p_cores },
                PerfLevel { name: "Efficiency", cpus: e_cores },
            ]
        } else {
            vec![PerfLevel { name: "Performance", cpus: online.clone() }]
        };
        let cpuinfo = std::fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
        let flags = cpuinfo_field(&cpuinfo, "flags")
            .map(|f| f.split_whitespace().map(str::to_owned).collect())
            .unwrap_or_default();
        let freq = format!("{}/cpufreq", cpu_dir(online[0]));
        let mhz_hz = cpuinfo_field(&cpuinfo, "cpu MHz")
            .and_then(|m| m.parse::<f64>().ok())
            .map(|m| (m * 1e6) as u64)
            .unwrap_or(0);
        let khz = |f: &str| read_u64(format!("{freq}/{f}")).map(|k| k * 1000);
        let freq_max_hz = khz("cpuinfo_max_freq").unwrap_or(mhz_hz);
        Host {
            logical: online.len() as u32,
            logical_max: sysconf(SC_NPROCESSORS_CONF).max(online.len() as i64) as u32,
            physical: physical_cores(&online),
            packages: (packages.len() as u32).max(1),
            perf_levels,
            cache: caches_of(online[0]),
            freq_hz: khz("base_frequency").unwrap_or(freq_max_hz),
            freq_max_hz,
            freq_min_hz: khz("cpuinfo_min_freq").unwrap_or(freq_max_hz),
            flags,
            vendor: cpuinfo_field(&cpuinfo, "vendor_id").unwrap_or_default(),
            brand: cpuinfo_field(&cpuinfo, "model name").unwrap_or_default(),
            family: cpuinfo_field(&cpuinfo, "cpu family").and_then(|v| v.parse().ok()).unwrap_or(0),
            model: cpuinfo_field(&cpuinfo, "model").and_then(|v| v.parse().ok()).unwrap_or(0),
            stepping: cpuinfo_field(&cpuinfo, "stepping").and_then(|v| v.parse().ok()).unwrap_or(0),
        }
    })
}

fn meminfo_kib(key: &str) -> Option<u64> {
    let text = std::fs::read_to_string("/proc/meminfo").ok()?;
    text.lines()
        .find_map(|l| l.strip_prefix(key)?.strip_prefix(':'))
        .and_then(|v| v.split_whitespace().next()?.parse().ok())
}

fn hostname() -> String {
    extern "C" {
        fn gethostname(name: *mut c_char, len: usize) -> c_int;
    }
    let mut buf = [0u8; 256];
    if unsafe { gethostname(buf.as_mut_ptr() as *mut c_char, buf.len()) } != 0 {
        return String::new();
    }
    let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    String::from_utf8_lossy(&buf[..end]).into_owned()
}

fn boot_time_secs() -> i64 {
    std::fs::read_to_string("/proc/stat")
        .ok()
        .and_then(|s| s.lines().find_map(|l| l.strip_prefix("btime ")?.trim().parse().ok()))
        .unwrap_or(0)
}

#[repr(C)]
struct Rlimit {
    cur: u64,
    max: u64,
}

fn rlimit_cur(resource: c_int) -> Option<u64> {
    extern "C" {
        fn getrlimit(resource: c_int, rlim: *mut Rlimit) -> c_int;
    }
    let mut r = Rlimit { cur: 0, max: 0 };
    (unsafe { getrlimit(resource, &mut r) } == 0).then_some(r.cur)
}

// --- Values ---

fn int32(v: impl TryInto<i32>) -> Vec<u8> {
    v.try_into().unwrap_or(i32::MAX).to_le_bytes().to_vec()
}

fn int64(v: u64) -> Vec<u8> {
    QUAD_MARK.with(|m| m.set(true));
    v.to_le_bytes().to_vec()
}

thread_local! {
    /// Set by `int64` while computing a value: XNU's `sysctl_io_number` lets callers read a
    /// 64-bit number into a 32-bit buffer when it fits, which only applies to numbers.
    static QUAD_MARK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The value of `name` and whether it is a 64-bit number.
fn typed_value(name: &str) -> Option<(Vec<u8>, bool)> {
    QUAD_MARK.with(|m| m.set(false));
    let v = value(name)?;
    let quad = QUAD_MARK.with(|m| m.get()) && v.len() == 8;
    Some((v, quad))
}

fn cstr(s: &str) -> Vec<u8> {
    let mut v = s.as_bytes().to_vec();
    v.push(0);
    v
}

fn feature_string(table: &[(&str, &str, &str)]) -> String {
    let h = host();
    table
        .iter()
        .filter(|(flag, _, _)| h.flags.contains(*flag))
        .map(|(_, token, _)| *token)
        .collect::<Vec<_>>()
        .join(" ")
}

fn perf_level_value(level: &PerfLevel, key: &str) -> Option<Vec<u8>> {
    let c = caches_of(level.cpus[0]);
    match key {
        "logicalcpu" | "logicalcpu_max" => Some(int32(level.cpus.len() as u32)),
        "physicalcpu" | "physicalcpu_max" => Some(int32(physical_cores(&level.cpus))),
        "name" => Some(cstr(level.name)),
        "l1icachesize" if c.l1i > 0 => Some(int32(c.l1i)),
        "l1dcachesize" if c.l1d > 0 => Some(int32(c.l1d)),
        "l2cachesize" if c.l2 > 0 => Some(int32(c.l2)),
        _ => None,
    }
}

fn optional_value(feature: &str) -> Option<Vec<u8>> {
    let name = format!("hw.optional.{feature}");
    if os_identity::guest_is_arm64() {
        let present = ARM64_OPTIONAL_PRESENT.contains(&name.as_str());
        return (present || feature.starts_with("arm.FEAT_")).then(|| int32(present as u32));
    }
    let h = host();
    if feature == "x86_64" {
        return Some(int32(1));
    }
    X86_FEATURES
        .iter()
        .chain(X86_LEAF7)
        .find(|(_, _, opt)| !opt.is_empty() && *opt == feature)
        .map(|(flag, _, _)| int32(h.flags.contains(*flag) as u32))
}

fn swap_usage() -> Vec<u8> {
    // struct xsw_usage { u64 total, avail, used; u32 pagesize; bool encrypted; }
    let total = meminfo_kib("SwapTotal").unwrap_or(0) * 1024;
    let free = meminfo_kib("SwapFree").unwrap_or(0) * 1024;
    let mut b = Vec::with_capacity(32);
    b.extend(total.to_le_bytes());
    b.extend(free.to_le_bytes());
    b.extend(total.saturating_sub(free).to_le_bytes());
    b.extend((sysconf(30) as u32).to_le_bytes()); // _SC_PAGESIZE
    b.extend([0u8; 4]);
    b
}

fn load_avg() -> Vec<u8> {
    // struct loadavg { fixpt_t ldavg[3]; long fscale; } with FSCALE = 2048
    const FSCALE: f64 = 2048.0;
    let avgs: Vec<u32> = std::fs::read_to_string("/proc/loadavg")
        .unwrap_or_default()
        .split_whitespace()
        .take(3)
        .map(|v| (v.parse::<f64>().unwrap_or(0.0) * FSCALE) as u32)
        .collect();
    let mut b = Vec::with_capacity(24);
    for i in 0..3 {
        b.extend(avgs.get(i).copied().unwrap_or(0).to_le_bytes());
    }
    b.extend([0u8; 4]);
    b.extend((FSCALE as i64).to_le_bytes());
    b
}

/// The value of `name`, or `None` when this host has no such sysctl.
pub fn value(name: &str) -> Option<Vec<u8>> {
    let h = host();
    let arm64 = os_identity::guest_is_arm64();
    if let Some(rest) = name.strip_prefix("hw.perflevel") {
        let (idx, key) = rest.split_once('.')?;
        return perf_level_value(h.perf_levels.get(idx.parse::<usize>().ok()?)?, key);
    }
    if let Some(feature) = name.strip_prefix("hw.optional.") {
        return optional_value(feature);
    }
    let mem = meminfo_kib("MemTotal").unwrap_or(0) * 1024;
    Some(match name {
        "kern.ostype" => cstr("Darwin"),
        "kern.osrelease" => cstr(os_identity::DARWIN_RELEASE),
        "kern.osrevision" => int32(199_506),
        "kern.version" => cstr(os_identity::DARWIN_KERNEL_VERSION),
        "kern.osversion" => cstr(os_identity::MACOS_BUILD),
        "kern.osproductversion" => cstr(os_identity::MACOS_VERSION_STRING),
        "kern.hostname" => cstr(&hostname()),
        "kern.boottime" => {
            // struct timeval { i64 tv_sec; i32 tv_usec; } padded to 16 bytes
            let mut b = boot_time_secs().to_le_bytes().to_vec();
            b.extend([0u8; 8]);
            b
        }
        "kern.bootsessionuuid" => cstr(&read_trim("/proc/sys/kernel/random/boot_id")?.to_uppercase()),
        "kern.maxproc" => int32(read_u64("/proc/sys/kernel/pid_max")?),
        "kern.maxprocperuid" => int32(rlimit_cur(6)?), // RLIMIT_NPROC
        "kern.maxfiles" => int32(read_u64("/proc/sys/fs/file-max")?),
        "kern.maxfilesperproc" => int32(read_u64("/proc/sys/fs/nr_open")?),
        "kern.argmax" => int32(sysconf(0)), // _SC_ARG_MAX
        "kern.hv_support" => int32(0),      // no Hypervisor.framework
        "kern.hv_vmm_present" => int32(h.flags.contains("hypervisor") as u32),
        "sysctl.proc_translated" => int32(0),
        "vm.pagesize" | "hw.pagesize" => {
            let ps = sysconf(30) as u64; // _SC_PAGESIZE
            if name == "hw.pagesize" { int64(ps) } else { int32(ps) }
        }
        "vm.swapusage" => swap_usage(),
        "vm.loadavg" => load_avg(),
        "hw.machine" => cstr(if arm64 { "arm64" } else { "x86_64" }),
        "hw.model" | "hw.product" => cstr(if arm64 { os_identity::MAC_MODEL_ARM64 } else { os_identity::MAC_MODEL_X86_64 }),
        "hw.target" => cstr(if arm64 { os_identity::MAC_BOARD_ARM64 } else { os_identity::MAC_BOARD_X86_64 }),
        "hw.ncpu" | "hw.activecpu" | "hw.logicalcpu" => int32(h.logical),
        "hw.logicalcpu_max" => int32(h.logical_max),
        "hw.physicalcpu" | "hw.physicalcpu_max" => int32(h.physical),
        "hw.packages" => int32(h.packages),
        "hw.nperflevels" => int32(h.perf_levels.len() as u32),
        "hw.byteorder" => int32(1234),
        "hw.memsize" => int64(mem),
        "hw.physmem" | "hw.usermem" => int32(mem.min(i32::MAX as u64)),
        "hw.cachelinesize" if h.cache.line > 0 => int64(h.cache.line),
        "hw.l1icachesize" if h.cache.l1i > 0 => int64(h.cache.l1i),
        "hw.l1dcachesize" if h.cache.l1d > 0 => int64(h.cache.l1d),
        "hw.l2cachesize" if h.cache.l2 > 0 => int64(h.cache.l2),
        "hw.l3cachesize" if h.cache.l3 > 0 => int64(h.cache.l3),
        "hw.cpufrequency" if h.freq_hz > 0 => int64(h.freq_hz),
        "hw.cpufrequency_max" if h.freq_max_hz > 0 => int64(h.freq_max_hz),
        "hw.cpufrequency_min" if h.freq_min_hz > 0 => int64(h.freq_min_hz),
        // mach_absolute_time counts nanoseconds (timebase 1/1).
        "hw.tbfrequency" => int64(1_000_000_000),
        "hw.cputype" => int32(if arm64 { 0x0100_000Cu32 as i32 } else { 0x0100_0007 }),
        "hw.cpusubtype" => int32(match (arm64, h.flags.contains("avx2")) {
            (true, _) => 0, // CPU_SUBTYPE_ARM64_ALL
            (false, true) => 8, // CPU_SUBTYPE_X86_64_H (Haswell and newer)
            (false, false) => 3, // CPU_SUBTYPE_X86_64_ALL
        }),
        "hw.cpufamily" => int32(0), // CPUFAMILY_UNKNOWN: not an Apple-shipped CPU
        "hw.cpu64bit_capable" => int32(1),
        "machdep.cpu.vendor" if !h.vendor.is_empty() => cstr(&h.vendor),
        "machdep.cpu.brand_string" if !h.brand.is_empty() => cstr(&h.brand),
        "machdep.cpu.family" => int32(h.family),
        "machdep.cpu.model" => int32(h.model),
        "machdep.cpu.stepping" => int32(h.stepping),
        "machdep.cpu.features" => cstr(&feature_string(X86_FEATURES)),
        "machdep.cpu.leaf7_features" => cstr(&feature_string(X86_LEAF7)),
        "machdep.cpu.core_count" | "machdep.cpu.cores_per_package" => int32(h.physical / h.packages),
        "machdep.cpu.thread_count" | "machdep.cpu.logical_per_package" => int32(h.logical / h.packages),
        _ => return None,
    })
}

/// Every name this host answers, in a fixed order (dynamic OIDs are indices into it).
fn all_names() -> &'static [String] {
    static NAMES: OnceLock<Vec<String>> = OnceLock::new();
    NAMES.get_or_init(|| {
        let mut names: Vec<String> = STATIC_OIDS.iter().map(|(n, _, _)| (*n).to_owned()).collect();
        let fixed = [
            "kern.osproductversion", "kern.bootsessionuuid", "kern.hv_support", "kern.hv_vmm_present",
            "sysctl.proc_translated", "vm.pagesize", "hw.logicalcpu", "hw.logicalcpu_max",
            "hw.physicalcpu", "hw.physicalcpu_max", "hw.packages", "hw.nperflevels",
            "hw.cpufrequency_max", "hw.cpufrequency_min", "hw.cputype", "hw.cpusubtype",
            "hw.cpufamily", "hw.cpu64bit_capable", "hw.optional.x86_64", "machdep.cpu.vendor",
            "machdep.cpu.brand_string", "machdep.cpu.family", "machdep.cpu.model",
            "machdep.cpu.stepping", "machdep.cpu.features", "machdep.cpu.leaf7_features",
            "machdep.cpu.core_count", "machdep.cpu.cores_per_package", "machdep.cpu.thread_count",
            "machdep.cpu.logical_per_package",
        ];
        names.extend(fixed.iter().map(|s| (*s).to_owned()));
        for (_, _, opt) in X86_FEATURES.iter().chain(X86_LEAF7).filter(|(_, _, o)| !o.is_empty()) {
            names.push(format!("hw.optional.{opt}"));
        }
        names.extend(ARM64_OPTIONAL_PRESENT.iter().map(|s| (*s).to_owned()));
        for i in 0..host().perf_levels.len() {
            for key in ["logicalcpu", "logicalcpu_max", "physicalcpu", "physicalcpu_max", "name",
                        "l1icachesize", "l1dcachesize", "l2cachesize"] {
                names.push(format!("hw.perflevel{i}.{key}"));
            }
        }
        let mut seen = BTreeSet::new();
        names.retain(|n| seen.insert(n.clone()));
        names
    })
}

fn top_level(name: &str) -> i32 {
    match name.split('.').next() {
        Some("kern") => CTL_KERN,
        Some("vm") => CTL_VM,
        Some("hw") => CTL_HW,
        Some("machdep") => CTL_MACHDEP,
        _ => CTL_UNSPEC,
    }
}

/// The MIB for `name` (static OID, or `[top, 100 + index]`).
pub fn mib_for(name: &str) -> Option<Vec<i32>> {
    if let Some(&(_, a, b)) = STATIC_OIDS.iter().find(|(n, _, _)| *n == name) {
        return Some(vec![a, b]);
    }
    let idx = all_names().iter().position(|n| n == name)?;
    Some(vec![top_level(name), OID_AUTO_START + idx as i32])
}

/// The name for a two-level MIB, if any.
pub fn name_for(mib: &[i32]) -> Option<String> {
    let [a, b] = *mib else { return None };
    if let Some((n, _, _)) = STATIC_OIDS.iter().find(|(_, x, y)| *x == a && *y == b) {
        return Some((*n).to_owned());
    }
    let n = all_names().get(usize::try_from(b - OID_AUTO_START).ok()?)?;
    (top_level(n) == a).then(|| n.clone())
}

// --- KERN_PROC ---

/// Darwin `struct kinfo_proc` (x86_64/arm64 LP64 layout, 648 bytes).
const KINFO_PROC_SIZE: usize = 648;
const P_TRACED: u32 = 0x0000_0800;

fn kinfo_proc(pid: i32) -> Option<[u8; KINFO_PROC_SIZE]> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    // `pid (comm) state ppid ...`: comm may contain spaces/parens, so split at the last ')'.
    let open = stat.find('(')?;
    let close = stat.rfind(')')?;
    let comm = &stat[open + 1..close];
    let rest: Vec<&str> = stat[close + 1..].split_whitespace().collect();
    let state = rest.first()?.chars().next()?;
    let ppid: i32 = rest.get(1)?.parse().ok()?;
    let start_ticks: u64 = rest.get(19)?.parse().ok()?;
    let field = |k: &str| status.lines().find_map(|l| l.strip_prefix(k)).map(str::trim);
    let traced = field("TracerPid:").and_then(|v| v.parse::<i32>().ok()).unwrap_or(0) != 0;
    let uid: u32 = field("Uid:").and_then(|v| v.split_whitespace().next()?.parse().ok()).unwrap_or(0);

    let mut k = [0u8; KINFO_PROC_SIZE];
    let hz = sysconf(2).max(1) as u64; // _SC_CLK_TCK
    let start = boot_time_secs() as u64 + start_ticks / hz;
    let start_us = (start_ticks % hz) * 1_000_000 / hz;
    k[0..8].copy_from_slice(&start.to_le_bytes()); // kp_proc.p_starttime.tv_sec
    k[8..12].copy_from_slice(&(start_us as i32).to_le_bytes());
    let flag = 0x0000_0004 /* P_LP64 */ | if traced { P_TRACED } else { 0 };
    k[32..36].copy_from_slice(&flag.to_le_bytes()); // kp_proc.p_flag
    k[36] = match state {
        'R' => 2, // SRUN
        'T' | 't' => 4, // SSTOP
        'Z' | 'X' => 5, // SZOMB
        _ => 3, // SSLEEP
    };
    k[40..44].copy_from_slice(&pid.to_le_bytes()); // kp_proc.p_pid
    let name = comm.as_bytes();
    let n = name.len().min(16);
    k[243..243 + n].copy_from_slice(&name[..n]); // kp_proc.p_comm[17]
    k[392..396].copy_from_slice(&uid.to_le_bytes()); // kp_eproc.e_pcred.p_ruid
    k[420..424].copy_from_slice(&uid.to_le_bytes()); // kp_eproc.e_ucred.cr_uid
    k[560..564].copy_from_slice(&ppid.to_le_bytes()); // kp_eproc.e_ppid
    Some(k)
}

fn kern_proc(mib: &[i32]) -> Option<Vec<u8>> {
    match mib.get(2..) {
        Some([KERN_PROC_PID, pid]) => Some(kinfo_proc(*pid).map(|k| k.to_vec()).unwrap_or_default()),
        Some([KERN_PROC_ALL]) | Some([KERN_PROC_ALL, _]) => {
            let mut out = Vec::new();
            for entry in std::fs::read_dir("/proc").ok()?.flatten() {
                if let Some(k) = entry.file_name().to_str().and_then(|s| s.parse().ok()).and_then(kinfo_proc) {
                    out.extend_from_slice(&k);
                }
            }
            Some(out)
        }
        _ => None,
    }
}

// --- C entry points ---

fn trace_sysctl() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("OBUNTU_MAC_TRACE_SYSCTL").is_some())
}

fn set_errno(e: c_int) -> c_int {
    extern "C" {
        fn __errno_location() -> *mut c_int;
    }
    unsafe { *__errno_location() = e };
    -1
}

/// Darwin `sysctl` copy-out semantics (`ENOMEM` on a short buffer, size query on null).
/// A 64-bit number may be read into a 4-byte buffer when its value fits, as in XNU.
fn copy_out(data: &[u8], quad: bool, oldp: *mut c_void, oldlenp: *mut usize, newp: *const c_void) -> c_int {
    if !newp.is_null() {
        return set_errno(EPERM);
    }
    if oldlenp.is_null() {
        return if oldp.is_null() { 0 } else { set_errno(EINVAL) };
    }
    let avail = unsafe { *oldlenp };
    if oldp.is_null() {
        unsafe { *oldlenp = data.len() };
        return 0;
    }
    if quad && avail == 4 {
        let v = u64::from_le_bytes(data.try_into().unwrap_or([0; 8]));
        if v > u32::MAX as u64 {
            return set_errno(ENOMEM);
        }
        unsafe {
            *(oldp as *mut u32) = v as u32;
            *oldlenp = 4;
        }
        return 0;
    }
    let n = avail.min(data.len());
    unsafe {
        std::ptr::copy_nonoverlapping(data.as_ptr(), oldp as *mut u8, n);
        *oldlenp = n;
    }
    if n < data.len() { set_errno(ENOMEM) } else { 0 }
}

pub extern "C" fn darwin_sysctl(
    name: *const c_int,
    namelen: u32,
    oldp: *mut c_void,
    oldlenp: *mut usize,
    newp: *mut c_void,
    _newlen: usize,
) -> c_int {
    if name.is_null() || namelen < 2 || namelen > 12 {
        return set_errno(EINVAL);
    }
    let mib = unsafe { std::slice::from_raw_parts(name, namelen as usize) };
    let data = if mib[0] == CTL_KERN && mib[1] == KERN_PROC {
        kern_proc(mib).map(|d| (d, false))
    } else if mib[0] == CTL_NET {
        crate::sysctl_route::route_sysctl(mib).map(|d| (d, false))
    } else {
        name_for(mib).and_then(|n| typed_value(&n))
    };
    if trace_sysctl() {
        let cap = if oldlenp.is_null() { 0 } else { unsafe { *oldlenp } };
        eprintln!("[sysctl] mib={mib:?} name={:?} buf={cap} -> {:?}", name_for(mib), data.as_ref().map(|d| d.0.len()));
    }
    match data {
        Some((d, quad)) => copy_out(&d, quad, oldp, oldlenp, newp),
        None => set_errno(ENOENT),
    }
}

pub extern "C" fn darwin_sysctlbyname(
    name: *const c_char,
    oldp: *mut c_void,
    oldlenp: *mut usize,
    newp: *mut c_void,
    _newlen: usize,
) -> c_int {
    if name.is_null() {
        return set_errno(EINVAL);
    }
    let key = unsafe { CStr::from_ptr(name) }.to_string_lossy();
    if trace_sysctl() {
        let cap = if oldlenp.is_null() { 0 } else { unsafe { *oldlenp } };
        eprintln!("[sysctlbyname] {key} buf={cap} -> {:?}", typed_value(&key).map(|d| d.0.len()));
    }
    match typed_value(&key) {
        Some((d, quad)) => copy_out(&d, quad, oldp, oldlenp, newp),
        None => {
            if std::env::var_os("OBUNTU_MAC_TRACE_SYSCTL").is_some() {
                eprintln!("[sysctlbyname] unknown key: {key:?}");
            }
            set_errno(ENOENT)
        }
    }
}

/// Darwin `sysctlnametomib(const char *name, int *mibp, size_t *sizep)`.
pub extern "C" fn darwin_sysctlnametomib(name: *const c_char, mibp: *mut c_int, sizep: *mut usize) -> c_int {
    if name.is_null() || sizep.is_null() {
        return set_errno(EINVAL);
    }
    let key = unsafe { CStr::from_ptr(name) }.to_string_lossy();
    let Some(mib) = mib_for(&key).filter(|_| value(&key).is_some()) else {
        return set_errno(ENOENT);
    };
    let cap = unsafe { *sizep };
    if mibp.is_null() {
        unsafe { *sizep = mib.len() };
        return 0;
    }
    if cap < mib.len() {
        return set_errno(ENOMEM);
    }
    unsafe {
        std::ptr::copy_nonoverlapping(mib.as_ptr(), mibp, mib.len());
        *sizep = mib.len();
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn by_name(n: &str) -> (c_int, Vec<u8>) {
        let c = std::ffi::CString::new(n).unwrap();
        let mut len = 0usize;
        let rc = darwin_sysctlbyname(c.as_ptr(), std::ptr::null_mut(), &mut len, std::ptr::null_mut(), 0);
        if rc != 0 {
            return (rc, Vec::new());
        }
        let mut buf = vec![0u8; len];
        let rc = darwin_sysctlbyname(c.as_ptr(), buf.as_mut_ptr().cast(), &mut len, std::ptr::null_mut(), 0);
        (rc, buf)
    }

    #[test]
    fn values_come_from_the_host() {
        let (rc, ncpu) = by_name("hw.ncpu");
        assert_eq!(rc, 0);
        let ncpu = i32::from_le_bytes(ncpu[..4].try_into().unwrap());
        assert!(ncpu >= 1);
        assert_eq!(ncpu as u32, host().logical);
        let (_, phys) = by_name("hw.physicalcpu");
        assert!(i32::from_le_bytes(phys[..4].try_into().unwrap()) <= ncpu);
        let (_, mem) = by_name("hw.memsize");
        assert_eq!(u64::from_le_bytes(mem[..8].try_into().unwrap()), meminfo_kib("MemTotal").unwrap() * 1024);
        assert_eq!(by_name("kern.ostype").1, b"Darwin\0");
        assert_eq!(by_name("kern.hostname").1, cstr(&hostname()));
        assert_eq!(by_name("no.such.sysctl").0, -1);
    }

    #[test]
    fn mibs_round_trip_and_short_buffers_report_enomem() {
        for n in all_names() {
            if value(n).is_none() {
                continue;
            }
            let c = std::ffi::CString::new(n.as_str()).unwrap();
            let mut mib = [0 as c_int; 12];
            let mut sz = mib.len();
            assert_eq!(darwin_sysctlnametomib(c.as_ptr(), mib.as_mut_ptr(), &mut sz), 0, "{n}");
            let mut len = 0usize;
            assert_eq!(darwin_sysctl(mib.as_ptr(), sz as u32, std::ptr::null_mut(), &mut len, std::ptr::null_mut(), 0), 0, "{n}");
            assert_eq!(len, value(n).unwrap().len(), "{n}");
        }
        assert_eq!(mib_for("hw.ncpu"), Some(vec![CTL_HW, 3]));
        assert_eq!(mib_for("hw.cpufrequency"), Some(vec![CTL_HW, 15]));
        // HW_PRODUCT (27): apps size-query it and allocate `len - 1` bytes without checking.
        let mut len = 0usize;
        assert_eq!(darwin_sysctl([CTL_HW, 27].as_ptr(), 2, std::ptr::null_mut(), &mut len, std::ptr::null_mut(), 0), 0);
        assert!(len > 1);
        let mut one = [0u8; 1];
        let mut len = 1usize;
        let c = c"kern.ostype";
        assert_eq!(darwin_sysctlbyname(c.as_ptr(), one.as_mut_ptr().cast(), &mut len, std::ptr::null_mut(), 0), -1);
        assert_eq!(len, 1);
        // 64-bit numbers can be read as 32-bit when they fit (XNU sysctl_io_number).
        let mut page = 0u32;
        let mut len = 4usize;
        assert_eq!(darwin_sysctlbyname(c"hw.pagesize".as_ptr(), (&mut page as *mut u32).cast(), &mut len, std::ptr::null_mut(), 0), 0);
        assert_eq!((page as i64, len), (sysconf(30), 4));
        // ...but strings never are, even when they happen to be 8 bytes long.
        let mut four = [0u8; 4];
        let mut len = 4usize;
        assert_eq!(darwin_sysctlbyname(c"hw.machine".as_ptr(), four.as_mut_ptr().cast(), &mut len, std::ptr::null_mut(), 0), -1);
    }

    #[test]
    fn kern_proc_pid_reports_this_process() {
        let pid = std::process::id() as i32;
        let mib = [CTL_KERN, KERN_PROC, KERN_PROC_PID, pid];
        let mut k = [0u8; KINFO_PROC_SIZE];
        let mut len = k.len();
        assert_eq!(darwin_sysctl(mib.as_ptr(), 4, k.as_mut_ptr().cast(), &mut len, std::ptr::null_mut(), 0), 0);
        assert_eq!(len, KINFO_PROC_SIZE);
        assert_eq!(i32::from_le_bytes(k[40..44].try_into().unwrap()), pid);
        let ppid = std::os::unix::process::parent_id() as i32;
        assert_eq!(i32::from_le_bytes(k[560..564].try_into().unwrap()), ppid);
        let traced = std::fs::read_to_string("/proc/self/status").unwrap().contains("TracerPid:\t0");
        assert_eq!(u32::from_le_bytes(k[32..36].try_into().unwrap()) & P_TRACED == 0, traced);
    }

    #[test]
    fn cpulist_and_size_parsing() {
        assert_eq!(parse_cpulist("0-3,8,10-11"), vec![0, 1, 2, 3, 8, 10, 11]);
        assert_eq!(parse_size("48K"), Some(49152));
        assert_eq!(parse_size("24M"), Some(25_165_824));
    }
}
