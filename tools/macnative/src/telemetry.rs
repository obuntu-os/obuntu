//! Always-on live runtime performance monitoring, anomaly hooks, and on-demand AI/dev drill-down.
//!
//! Zero hot-path overhead: each subsystem bumps a single relaxed `AtomicU64`.
//! Every 1 second a low-priority thread computes CPU%, RSS, Shmem, FPS/presents, draw latency,
//! and checks automatic anomaly triggers (`cpu_high`, `mem_high`, `slow_frame`), writing an
//! atomic JSON snapshot to `$XDG_RUNTIME_DIR/obuntu-mac/telemetry/<pid>.json` and appending
//! structured anomaly events to `events.jsonl`.
//!
//! A zero-CPU idle Unix domain control socket at `<pid>.sock` enables live drill-down without
//! restarting the app (`obuntu-mac diag ps|watch|events|inspect|views|trace`).

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, Once, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub static CA_FLUSHES: AtomicU64 = AtomicU64::new(0);
pub static MTL_COMMITS: AtomicU64 = AtomicU64::new(0);
pub static IOSURFACE_SYNCS: AtomicU64 = AtomicU64::new(0);
pub static APPKIT_DRAWS: AtomicU64 = AtomicU64::new(0);
pub static WL_PRESENTS: AtomicU64 = AtomicU64::new(0);
pub static SLOW_FRAMES: AtomicU64 = AtomicU64::new(0);
pub static LAST_DRAW_US: AtomicU64 = AtomicU64::new(0);
pub static MAX_DRAW_US: AtomicU64 = AtomicU64::new(0);
pub static XNU_SYSCALLS: AtomicU64 = AtomicU64::new(0);
pub static IPC_SENDS: AtomicU64 = AtomicU64::new(0);
pub static RESIZE_EVENTS: AtomicU64 = AtomicU64::new(0);
pub static AUDIO_RENDERS: AtomicU64 = AtomicU64::new(0);
pub static ANOMALY_COUNT: AtomicU64 = AtomicU64::new(0);

static TRACE_XNU: AtomicBool = AtomicBool::new(false);
static TRACE_DRAW: AtomicBool = AtomicBool::new(false);
static TRACE_RESIZE: AtomicBool = AtomicBool::new(false);
static TRACE_IPC: AtomicBool = AtomicBool::new(false);
static LAST_SLOW_EVENT_S: AtomicU64 = AtomicU64::new(0);

// Collision-free in-process thread profiler using Linux real-time signal SIGRTMIN+5 (39),
// which macOS (max sig 31), glibc (32/33), and Chromium (SIGPROF=27) never use.
const SAMPLE_SIG: i32 = 39;
const SYS_TGKILL: i64 = 234;
static SAMPLE_INSTALLED: AtomicBool = AtomicBool::new(false);
static SAMPLE_LOCK: Mutex<()> = Mutex::new(());
static SAMPLE_DONE: AtomicBool = AtomicBool::new(false);
static SAMPLE_RIP: AtomicU64 = AtomicU64::new(0);
static SAMPLE_RSP: AtomicU64 = AtomicU64::new(0);
static SAMPLE_RBP: AtomicU64 = AtomicU64::new(0);
static SAMPLE_RAX: AtomicU64 = AtomicU64::new(0);
static SAMPLE_RDI: AtomicU64 = AtomicU64::new(0);
static SAMPLE_FRAMES: [AtomicU64; 6] = [
    AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0),
    AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0),
];

#[cfg(target_arch = "x86_64")]
extern "C" fn sample_sig_handler(_sig: i32, _info: *const u8, uctx: *mut u8) {
    if uctx.is_null() {
        return;
    }
    const GREGS_OFF: usize = 40;
    const REG_RDI: usize = 8;
    const REG_RBP: usize = 10;
    const REG_RAX: usize = 13;
    const REG_RSP: usize = 15;
    const REG_RIP: usize = 16;
    let gregs = unsafe { uctx.add(GREGS_OFF) as *const i64 };
    let rip = unsafe { *gregs.add(REG_RIP) as u64 };
    let rsp = unsafe { *gregs.add(REG_RSP) as u64 };
    let rbp = unsafe { *gregs.add(REG_RBP) as u64 };
    let rax = unsafe { *gregs.add(REG_RAX) as u64 };
    let rdi = unsafe { *gregs.add(REG_RDI) as u64 };
    SAMPLE_RIP.store(rip, Ordering::Relaxed);
    SAMPLE_RSP.store(rsp, Ordering::Relaxed);
    SAMPLE_RBP.store(rbp, Ordering::Relaxed);
    SAMPLE_RAX.store(rax, Ordering::Relaxed);
    SAMPLE_RDI.store(rdi, Ordering::Relaxed);
    // Conservative frame-pointer walk (only within +/- 256 KiB of RSP so we never fault).
    let mut fp = rbp;
    for slot in &SAMPLE_FRAMES {
        if fp >= rsp && fp <= rsp.saturating_add(256 * 1024) && (fp & 7) == 0 {
            let next_fp = unsafe { *(fp as *const u64) };
            let ret = unsafe { *((fp + 8) as *const u64) };
            slot.store(ret, Ordering::Relaxed);
            if next_fp <= fp {
                break;
            }
            fp = next_fp;
        } else {
            slot.store(0, Ordering::Relaxed);
            break;
        }
    }
    SAMPLE_DONE.store(true, Ordering::Release);
}

fn ensure_sampler_installed() {
    #[cfg(target_arch = "x86_64")]
    {
        if SAMPLE_INSTALLED.swap(true, Ordering::SeqCst) {
            return;
        }
        extern "C" {
            fn sigaction(sig: i32, act: *const u8, old: *mut u8) -> i32;
        }
        let mut act = [0u8; 152];
        act[0..8].copy_from_slice(&(sample_sig_handler as usize as u64).to_le_bytes());
        // SA_SIGINFO (4) | SA_RESTART (0x1000_0000)
        act[136..140].copy_from_slice(&(4i32 | 0x1000_0000i32).to_le_bytes());
        unsafe { sigaction(SAMPLE_SIG, act.as_ptr(), std::ptr::null_mut()) };
    }
}

fn sample_thread_once(tid: u32) -> Option<(u64, u64, u64, [u64; 6])> {
    #[cfg(not(target_arch = "x86_64"))]
    {
        let _ = tid;
        return None;
    }
    #[cfg(target_arch = "x86_64")]
    {
        ensure_sampler_installed();
        let _g = SAMPLE_LOCK.lock().ok()?;
        for s in &SAMPLE_FRAMES {
            s.store(0, Ordering::Relaxed);
        }
        SAMPLE_DONE.store(false, Ordering::Release);
        extern "C" {
            fn syscall(n: i64, ...) -> i64;
        }
        let pid = std::process::id() as i64;
        let rc = unsafe { syscall(SYS_TGKILL, pid, tid as i64, SAMPLE_SIG as i64) };
        if rc != 0 {
            return None;
        }
        for _ in 0..40 {
            if SAMPLE_DONE.load(Ordering::Acquire) {
                let mut fr = [0u64; 6];
                for (i, s) in SAMPLE_FRAMES.iter().enumerate() {
                    fr[i] = s.load(Ordering::Relaxed);
                }
                return Some((
                    SAMPLE_RIP.load(Ordering::Relaxed),
                    SAMPLE_RAX.load(Ordering::Relaxed),
                    SAMPLE_RDI.load(Ordering::Relaxed),
                    fr,
                ));
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        None
    }
}

fn build_sample_json(tid_arg: Option<u32>) -> String {
    let tid = tid_arg.unwrap_or_else(|| {
        sample_threads()
            .into_iter()
            .find(|t| t.comm != "obuntu-telemetry" && t.comm != "obuntu-diag-ctl")
            .map(|t| t.tid)
            .unwrap_or_else(std::process::id)
    });
    let mut out = format!("{{\"pid\":{},\"tid\":{tid},\"samples\":[", std::process::id());
    for i in 0..5 {
        if i > 0 {
            std::thread::sleep(Duration::from_millis(10));
            out.push(',');
        }
        if let Some((rip, rax, rdi, frames)) = sample_thread_once(tid) {
            let sym = crate::loader::describe(rip);
            let mut fstr = String::from("[");
            let mut first = true;
            for f in frames {
                if f == 0 {
                    break;
                }
                if !first {
                    fstr.push(',');
                }
                first = false;
                fstr.push_str(&format!("\"{}\"", json_escape(&crate::loader::describe(f))));
            }
            fstr.push(']');
            out.push_str(&format!(
                "{{\"rip\":\"{rip:#x}\",\"sym\":\"{}\",\"rax\":\"{rax:#x}\",\"rdi\":\"{rdi:#x}\",\"frames\":{fstr}}}",
                json_escape(&sym)
            ));
        } else {
            out.push_str("null");
        }
    }
    out.push_str("]}\n");
    out
}

#[derive(Clone)]
struct AnomalyEvent {
    ts_ms: u64,
    kind: String,
    severity: String,
    detail: String,
}

static EVENTS: OnceLock<Mutex<VecDeque<AnomalyEvent>>> = OnceLock::new();
const MAX_EVENTS: usize = 64;

fn events_buf() -> &'static Mutex<VecDeque<AnomalyEvent>> {
    EVENTS.get_or_init(|| Mutex::new(VecDeque::with_capacity(MAX_EVENTS)))
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[inline]
pub fn trace_xnu() -> bool {
    TRACE_XNU.load(Ordering::Relaxed)
}
#[inline]
pub fn trace_draw() -> bool {
    TRACE_DRAW.load(Ordering::Relaxed)
}
#[inline]
pub fn trace_resize() -> bool {
    TRACE_RESIZE.load(Ordering::Relaxed)
}
#[inline]
pub fn trace_ipc() -> bool {
    TRACE_IPC.load(Ordering::Relaxed)
}

pub fn set_trace_flag(flag: &str, on: bool) -> bool {
    match flag {
        "xnu" => TRACE_XNU.store(on, Ordering::Relaxed),
        "draw" => TRACE_DRAW.store(on, Ordering::Relaxed),
        "resize" => TRACE_RESIZE.store(on, Ordering::Relaxed),
        "ipc" => TRACE_IPC.store(on, Ordering::Relaxed),
        "all" => {
            TRACE_XNU.store(on, Ordering::Relaxed);
            TRACE_DRAW.store(on, Ordering::Relaxed);
            TRACE_RESIZE.store(on, Ordering::Relaxed);
            TRACE_IPC.store(on, Ordering::Relaxed);
        }
        _ => return false,
    }
    true
}

#[inline]
pub fn inc_ca_flush() {
    CA_FLUSHES.fetch_add(1, Ordering::Relaxed);
    ensure_started();
}
#[inline]
pub fn inc_mtl_commit() {
    MTL_COMMITS.fetch_add(1, Ordering::Relaxed);
    ensure_started();
}
#[inline]
pub fn inc_iosurface_sync() {
    IOSURFACE_SYNCS.fetch_add(1, Ordering::Relaxed);
}
#[inline]
pub fn inc_xnu_syscall() {
    XNU_SYSCALLS.fetch_add(1, Ordering::Relaxed);
}
#[inline]
pub fn inc_ipc_send() {
    IPC_SENDS.fetch_add(1, Ordering::Relaxed);
}
#[inline]
pub fn inc_resize_event() {
    RESIZE_EVENTS.fetch_add(1, Ordering::Relaxed);
}
#[inline]
pub fn inc_audio_render() {
    AUDIO_RENDERS.fetch_add(1, Ordering::Relaxed);
}
#[inline]
pub fn note_appkit_draw(elapsed_us: u64, stages: impl Fn() -> String) {
    APPKIT_DRAWS.fetch_add(1, Ordering::Relaxed);
    LAST_DRAW_US.store(elapsed_us, Ordering::Relaxed);
    let mut prev = MAX_DRAW_US.load(Ordering::Relaxed);
    while elapsed_us > prev {
        match MAX_DRAW_US.compare_exchange_weak(prev, elapsed_us, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => break,
            Err(cur) => prev = cur,
        }
    }
    if elapsed_us >= 33_000 {
        SLOW_FRAMES.fetch_add(1, Ordering::Relaxed);
    }
    if elapsed_us >= 100_000 {
        let now_s = now_ms() / 1000;
        let last = LAST_SLOW_EVENT_S.load(Ordering::Relaxed);
        if now_s >= last.saturating_add(2)
            && LAST_SLOW_EVENT_S
                .compare_exchange(last, now_s, Ordering::Relaxed, Ordering::Relaxed)
                .is_ok()
        {
            record_event(
                "slow_frame",
                if elapsed_us >= 500_000 { "high" } else { "warn" },
                &format!("appkit draw took {:.1}ms ({})", elapsed_us as f64 / 1000.0, stages()),
            );
        }
    }
    if trace_draw() {
        eprintln!(
            "obuntu-diag[draw] pid={} draw_us={} wl_presents={}",
            std::process::id(),
            elapsed_us,
            WL_PRESENTS.load(Ordering::Relaxed)
        );
    }
    ensure_started();
}
#[inline]
pub fn inc_wl_present() {
    WL_PRESENTS.fetch_add(1, Ordering::Relaxed);
}

/// Record a structured runtime anomaly/hook event into the in-process ring buffer
/// and append it to `$XDG_RUNTIME_DIR/obuntu-mac/telemetry/events.jsonl`.
pub fn record_event(kind: &str, severity: &str, detail: &str) {
    ANOMALY_COUNT.fetch_add(1, Ordering::Relaxed);
    let ts_ms = now_ms();
    let ev = AnomalyEvent {
        ts_ms,
        kind: kind.to_string(),
        severity: severity.to_string(),
        detail: detail.to_string(),
    };
    if let Ok(mut q) = events_buf().lock() {
        if q.len() >= MAX_EVENTS {
            q.pop_front();
        }
        q.push_back(ev);
    }
    if std::env::var_os("OBUNTU_MAC_NO_TELEMETRY").is_some() {
        return;
    }
    let dir = telemetry_dir();
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("events.jsonl");
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        let pid = std::process::id();
        let app = app_label();
        let line = format!(
            "{{\"ts_ms\":{ts_ms},\"pid\":{pid},\"app\":\"{}\",\"kind\":\"{}\",\"severity\":\"{}\",\"detail\":\"{}\"}}\n",
            json_escape(&app),
            json_escape(kind),
            json_escape(severity),
            json_escape(detail),
        );
        let _ = f.write_all(line.as_bytes());
    }
}

pub fn telemetry_dir() -> PathBuf {
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    base.join("obuntu-mac").join("telemetry")
}

fn app_label() -> String {
    let p = crate::libsystem::executable_path();
    if !p.is_empty() {
        if let Some(name) = Path::new(&p).file_name().and_then(|n| n.to_str()) {
            return name.to_string();
        }
    }
    read_proc_stats().0
}

/// Returns (comm, rss_kb, shmem_kb, vm_kb, threads).
fn read_proc_stats() -> (String, u64, u64, u64, u64) {
    let mut name = String::new();
    let mut rss_kb = 0u64;
    let mut shmem_kb = 0u64;
    let mut vm_kb = 0u64;
    let mut threads = 0u64;
    if let Ok(st) = std::fs::read_to_string("/proc/self/status") {
        for line in st.lines() {
            if let Some(v) = line.strip_prefix("Name:") {
                name = v.trim().to_string();
            } else if let Some(v) = line.strip_prefix("VmRSS:") {
                rss_kb = v.split_whitespace().next().and_then(|s| s.parse().ok()).unwrap_or(0);
            } else if let Some(v) = line.strip_prefix("RssShmem:") {
                shmem_kb = v.split_whitespace().next().and_then(|s| s.parse().ok()).unwrap_or(0);
            } else if let Some(v) = line.strip_prefix("VmSize:") {
                vm_kb = v.split_whitespace().next().and_then(|s| s.parse().ok()).unwrap_or(0);
            } else if let Some(v) = line.strip_prefix("Threads:") {
                threads = v.trim().parse().unwrap_or(0);
            }
        }
    }
    (name, rss_kb, shmem_kb, vm_kb, threads)
}

/// Read total process CPU ticks (utime + stime) from `/proc/self/stat`.
fn read_cpu_ticks(stat_path: &str) -> u64 {
    let Ok(s) = std::fs::read_to_string(stat_path) else {
        return 0;
    };
    let Some(rparen) = s.rfind(')') else {
        return 0;
    };
    let fields: Vec<&str> = s[rparen + 1..].split_whitespace().collect();
    // After ')': field 0=state, 11=utime, 12=stime
    let utime: u64 = fields.get(11).and_then(|v| v.parse().ok()).unwrap_or(0);
    let stime: u64 = fields.get(12).and_then(|v| v.parse().ok()).unwrap_or(0);
    utime.saturating_add(stime)
}

fn clk_tck() -> u64 {
    extern "C" {
        fn sysconf(name: i32) -> i64;
    }
    static TCK: OnceLock<u64> = OnceLock::new();
    *TCK.get_or_init(|| {
        let v = unsafe { sysconf(2) }; // _SC_CLK_TCK = 2 on Linux
        if v > 0 { v as u64 } else { 100 }
    })
}

struct ThreadSample {
    tid: u32,
    comm: String,
    state: String,
    wchan: String,
    ticks: u64,
}

fn sample_threads() -> Vec<ThreadSample> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir("/proc/self/task") else {
        return out;
    };
    for ent in rd.flatten() {
        let Ok(tid) = ent.file_name().to_string_lossy().parse::<u32>() else {
            continue;
        };
        let base = ent.path();
        let comm = std::fs::read_to_string(base.join("comm"))
            .unwrap_or_default()
            .trim()
            .to_string();
        let wchan = std::fs::read_to_string(base.join("wchan"))
            .unwrap_or_default()
            .trim()
            .to_string();
        let stat = std::fs::read_to_string(base.join("stat")).unwrap_or_default();
        let (state, ticks) = if let Some(rp) = stat.rfind(')') {
            let f: Vec<&str> = stat[rp + 1..].split_whitespace().collect();
            let st = f.first().copied().unwrap_or("?").to_string();
            let u: u64 = f.get(11).and_then(|v| v.parse().ok()).unwrap_or(0);
            let s: u64 = f.get(12).and_then(|v| v.parse().ok()).unwrap_or(0);
            (st, u.saturating_add(s))
        } else {
            ("?".into(), 0)
        };
        out.push(ThreadSample { tid, comm, state, wchan, ticks });
    }
    out.sort_by(|a, b| b.ticks.cmp(&a.ticks));
    out
}

fn hottest_thread_summary() -> String {
    let threads = sample_threads();
    for t in &threads {
        if t.comm == "obuntu-telemetry" || t.comm == "obuntu-diag-ctl" {
            continue;
        }
        let rip_s = if t.state == "R" {
            sample_thread_once(t.tid)
                .map(|(rip, _, _, _)| format!(",rip={}", crate::loader::describe(rip)))
                .unwrap_or_default()
        } else {
            String::new()
        };
        return format!("{}({}:{},wchan={}{})", t.comm, t.tid, t.state, t.wchan, rip_s);
    }
    String::new()
}

pub fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {}
            c => out.push(c),
        }
    }
    out
}

fn format_events_json() -> String {
    let q = events_buf().lock().unwrap_or_else(|e| e.into_inner());
    let mut out = String::from("[");
    for (i, e) in q.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str(&format!(
            "{{\"ts_ms\":{},\"kind\":\"{}\",\"severity\":\"{}\",\"detail\":\"{}\"}}",
            e.ts_ms,
            json_escape(&e.kind),
            json_escape(&e.severity),
            json_escape(&e.detail)
        ));
    }
    out.push(']');
    out
}

fn build_inspect_json() -> String {
    let pid = std::process::id();
    let app = app_label();
    let (comm, rss_kb, shmem_kb, vm_kb, threads_cnt) = read_proc_stats();
    let threads = sample_threads();
    let mut th_json = String::from("[");
    for (i, t) in threads.iter().take(24).enumerate() {
        if i > 0 {
            th_json.push(',');
        }
        th_json.push_str(&format!(
            "{{\"tid\":{},\"comm\":\"{}\",\"state\":\"{}\",\"wchan\":\"{}\",\"cpu_ticks\":{}}}",
            t.tid,
            json_escape(&t.comm),
            json_escape(&t.state),
            json_escape(&t.wchan),
            t.ticks
        ));
    }
    th_json.push(']');

    let img_count = crate::loader::dyld_count();
    let mut imgs_json = String::from("[");
    for i in 0..img_count.min(48) {
        if i > 0 {
            imgs_json.push(',');
        }
        let base = crate::loader::dyld_header(i);
        let slide = crate::loader::dyld_slide(i);
        let name_ptr = crate::loader::dyld_name(i);
        let name = if name_ptr.is_null() {
            String::new()
        } else {
            unsafe { std::ffi::CStr::from_ptr(name_ptr) }.to_string_lossy().into_owned()
        };
        imgs_json.push_str(&format!(
            "{{\"base\":\"{base:#x}\",\"slide\":\"{slide:#x}\",\"path\":\"{}\"}}",
            json_escape(&name)
        ));
    }
    imgs_json.push(']');

    format!(
        "{{\"pid\":{pid},\"app\":\"{}\",\"comm\":\"{}\",\"rss_mb\":{:.1},\"shmem_mb\":{:.1},\"vm_mb\":{:.1},\
\"threads_count\":{threads_cnt},\"counters\":{{\"ca_flushes\":{},\"mtl_commits\":{},\"iosurface_syncs\":{},\
\"appkit_draws\":{},\"wl_presents\":{},\"resize_events\":{},\"xnu_syscalls\":{},\"ipc_sends\":{},\"audio_renders\":{},\
\"last_draw_us\":{},\"max_draw_us\":{},\"slow_frames\":{},\"anomalies\":{}}},\
\"trace\":{{\"xnu\":{},\"draw\":{},\"resize\":{},\"ipc\":{}}},\
\"threads\":{th_json},\"images_total\":{img_count},\"images\":{imgs_json},\"events\":{}}}\n",
        json_escape(&app),
        json_escape(&comm),
        rss_kb as f64 / 1024.0,
        shmem_kb as f64 / 1024.0,
        vm_kb as f64 / 1024.0,
        CA_FLUSHES.load(Ordering::Relaxed),
        MTL_COMMITS.load(Ordering::Relaxed),
        IOSURFACE_SYNCS.load(Ordering::Relaxed),
        APPKIT_DRAWS.load(Ordering::Relaxed),
        WL_PRESENTS.load(Ordering::Relaxed),
        RESIZE_EVENTS.load(Ordering::Relaxed),
        XNU_SYSCALLS.load(Ordering::Relaxed),
        IPC_SENDS.load(Ordering::Relaxed),
        AUDIO_RENDERS.load(Ordering::Relaxed),
        LAST_DRAW_US.load(Ordering::Relaxed),
        MAX_DRAW_US.load(Ordering::Relaxed),
        SLOW_FRAMES.load(Ordering::Relaxed),
        ANOMALY_COUNT.load(Ordering::Relaxed),
        trace_xnu(),
        trace_draw(),
        trace_resize(),
        trace_ipc(),
        format_events_json(),
    )
}

fn handle_ctl_client(mut stream: UnixStream) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    let mut line = String::new();
    let Ok(mut reader) = stream.try_clone().map(BufReader::new) else {
        return;
    };
    if reader.read_line(&mut line).is_err() {
        return;
    }
    let parts: Vec<&str> = line.split_whitespace().collect();
    let resp = match parts.first().copied() {
        Some("PING") => {
            let pid = std::process::id();
            format!("{{\"ok\":true,\"pid\":{pid},\"app\":\"{}\"}}\n", json_escape(&app_label()))
        }
        Some("INSPECT") => build_inspect_json(),
        Some("VIEWS") => {
            let mut j = crate::frameworks::appkit::dump_window_tree_json();
            j.push('\n');
            j
        }
        Some("EVENTS") => format!("{}\n", format_events_json()),
        Some("XNU") => format!("{}\n", crate::xnu_syscall::recent_xnu_json()),
        Some("CLICK") if parts.len() >= 3 => {
            let x: f64 = parts[1].parse().unwrap_or(0.0);
            let y: f64 = parts[2].parse().unwrap_or(0.0);
            let win: i64 = parts.get(3).and_then(|s| s.parse().ok()).unwrap_or(0);
            let ok = crate::frameworks::appkit::synthetic_click(win, x, y);
            format!("{{\"ok\":{ok},\"x\":{x},\"y\":{y},\"win\":{win}}}\n")
        }
        Some("TYPE") if parts.len() >= 3 => {
            let win: i64 = parts[1].parse().unwrap_or(0);
            let text = line.splitn(3, ' ').nth(2).unwrap_or("");
            let ok = crate::frameworks::appkit::synthetic_type(win, text);
            format!("{{\"ok\":{ok},\"win\":{win},\"len\":{}}}\n", text.len())
        }
        Some("WINDOW") if parts.len() >= 3 => {
            let n: Vec<f64> = parts[3..].iter().filter_map(|s| s.parse().ok()).collect();
            let r = <[f64; 4]>::try_from(n).unwrap_or_default();
            let ok = crate::frameworks::appkit::window_command(parts[1].parse().unwrap_or(0), parts[2], r);
            format!("{{\"ok\":{ok}}}\n")
        }
        Some("REOPEN") => {
            let ok = crate::frameworks::appkit::reopen_app();
            format!("{{\"ok\":{ok}}}\n")
        }
        Some("SAMPLE") => {
            let tid = parts.get(1).and_then(|s| s.parse::<u32>().ok());
            build_sample_json(tid)
        }
        Some("HEAP") => build_heap_json(),
        Some("STACKS") => build_stacks_json(),
        Some("TRACE") if parts.len() >= 3 => {
            let on = matches!(parts[2], "on" | "1" | "true");
            if set_trace_flag(parts[1], on) {
                format!(
                    "{{\"ok\":true,\"flag\":\"{}\",\"enabled\":{on},\"trace\":{{\"xnu\":{},\"draw\":{},\"resize\":{},\"ipc\":{}}}}}\n",
                    json_escape(parts[1]),
                    trace_xnu(),
                    trace_draw(),
                    trace_resize(),
                    trace_ipc()
                )
            } else {
                "{\"ok\":false,\"error\":\"unknown flag (use xnu|draw|resize|ipc|all)\"}\n".into()
            }
        }
        _ => "{\"ok\":false,\"error\":\"commands: PING | INSPECT | VIEWS | EVENTS | HEAP | STACKS | SAMPLE [tid] | XNU | TRACE <flag> <on|off>\"}\n".into(),
    };
    let _ = stream.write_all(resp.as_bytes());
}

fn init_trace_env() {
    if std::env::var_os("OBUNTU_MAC_TRACE_XNU").is_some() {
        TRACE_XNU.store(true, Ordering::Relaxed);
    }
    if std::env::var_os("OBUNTU_MAC_TRACE_DRAW").is_some() {
        TRACE_DRAW.store(true, Ordering::Relaxed);
    }
    if std::env::var_os("OBUNTU_MAC_TRACE_RESIZE").is_some() {
        TRACE_RESIZE.store(true, Ordering::Relaxed);
    }
    if std::env::var_os("OBUNTU_MAC_TRACE_IPC").is_some() {
        TRACE_IPC.store(true, Ordering::Relaxed);
    }
}

pub fn ensure_started() {
    static START: Once = Once::new();
    START.call_once(|| {
        init_trace_env();
        if std::env::var_os("OBUNTU_MAC_NO_TELEMETRY").is_some() {
            return;
        }
        let pid = std::process::id();
        let dir = telemetry_dir();
        let _ = std::fs::create_dir_all(&dir);

        if cfg!(debug_assertions) || std::env::var_os("OBUNTU_MAC_DIAG_CRASH").is_some() {
            install_crash_flight_recorder(&dir, pid);
        }

        // 1. Live control socket listener (blocks idle at 0% CPU until queried).
        let sock_path = dir.join(format!("{pid}.sock"));
        let _ = std::fs::remove_file(&sock_path);
        if let Ok(listener) = UnixListener::bind(&sock_path) {
            let _ = std::thread::Builder::new()
                .name("obuntu-diag-ctl".into())
                .spawn(move || {
                    for conn in listener.incoming().flatten() {
                        handle_ctl_client(conn);
                    }
                });
        }

        // 2. 1Hz performance telemetry & anomaly detector thread.
        let _ = std::thread::Builder::new()
            .name("obuntu-telemetry".into())
            .spawn(move || {
                let dst = dir.join(format!("{pid}.json"));
                let tmp = dir.join(format!(".{pid}.tmp"));
                let mut prev_ca = 0u64;
                let mut prev_mtl = 0u64;
                let mut prev_io = 0u64;
                let mut prev_draw = 0u64;
                let mut prev_wl = 0u64;
                let mut prev_xnu = 0u64;
                let mut prev_ipc = 0u64;
                let mut prev_rsz = 0u64;
                let mut prev_aud = 0u64;
                let mut prev_ticks = read_cpu_ticks("/proc/self/stat");
                let mut high_cpu_streak = 0u32;
                let mut last_cpu_alert_s = 0u64;
                let mut last_mem_alert_s = 0u64;
                let tck = clk_tck() as f64;

                loop {
                    std::thread::sleep(Duration::from_secs(1));
                    let ca = CA_FLUSHES.load(Ordering::Relaxed);
                    let mtl = MTL_COMMITS.load(Ordering::Relaxed);
                    let io = IOSURFACE_SYNCS.load(Ordering::Relaxed);
                    let draw = APPKIT_DRAWS.load(Ordering::Relaxed);
                    let wl = WL_PRESENTS.load(Ordering::Relaxed);
                    let xnu = XNU_SYSCALLS.load(Ordering::Relaxed);
                    let ipc = IPC_SENDS.load(Ordering::Relaxed);
                    let rsz = RESIZE_EVENTS.load(Ordering::Relaxed);
                    let aud = AUDIO_RENDERS.load(Ordering::Relaxed);
                    let slow = SLOW_FRAMES.load(Ordering::Relaxed);
                    let last_us = LAST_DRAW_US.load(Ordering::Relaxed);
                    let max_us = MAX_DRAW_US.swap(0, Ordering::Relaxed);
                    let ticks = read_cpu_ticks("/proc/self/stat");
                    let cpu_pct = (ticks.saturating_sub(prev_ticks) as f64 / tck) * 100.0;
                    prev_ticks = ticks;

                    let (comm, rss_kb, shmem_kb, vm_kb, threads) = read_proc_stats();
                    let rss_mb = rss_kb as f64 / 1024.0;
                    let shmem_mb = shmem_kb as f64 / 1024.0;
                    let app = app_label();

                    let hot = if cpu_pct >= 85.0 {
                        hottest_thread_summary()
                    } else {
                        String::new()
                    };

                    // Automatic anomaly hooks:
                    let now_s = now_ms() / 1000;
                    if cpu_pct >= 90.0 {
                        high_cpu_streak = high_cpu_streak.saturating_add(1);
                        if high_cpu_streak >= 3 && now_s >= last_cpu_alert_s.saturating_add(15) {
                            last_cpu_alert_s = now_s;
                            record_event(
                                "cpu_high",
                                "high",
                                &format!("cpu={cpu_pct:.1}% streak={high_cpu_streak}s hot={hot} xnu/s={}", xnu.saturating_sub(prev_xnu)),
                            );
                        }
                    } else {
                        high_cpu_streak = 0;
                    }
                    if (rss_mb >= 4096.0 || shmem_mb >= 2048.0) && now_s >= last_mem_alert_s.saturating_add(30) {
                        last_mem_alert_s = now_s;
                        record_event(
                            "mem_high",
                            "high",
                            &format!("rss={rss_mb:.0}MB shmem={shmem_mb:.0}MB threads={threads}"),
                        );
                    }

                    let anom = ANOMALY_COUNT.load(Ordering::Relaxed);
                    let body = format!(
                        "{{\"pid\":{pid},\"app\":\"{}\",\"comm\":\"{}\",\"cpu_pct\":{cpu_pct:.1},\
\"rss_mb\":{rss_mb:.1},\"shmem_mb\":{shmem_mb:.1},\"vm_mb\":{:.1},\"threads\":{threads},\
\"ca_flushes_s\":{},\"mtl_commits_s\":{},\"iosurface_syncs_s\":{},\
\"appkit_draws_s\":{},\"wl_presents_s\":{},\"resize_events_s\":{},\"xnu_syscalls_s\":{},\
\"ipc_sends_s\":{},\"audio_renders_s\":{},\"last_draw_us\":{last_us},\"max_draw_us\":{max_us},\
\"slow_frames\":{slow},\"anomalies\":{anom},\"hot_thread\":\"{}\"}}\n",
                        json_escape(&app),
                        json_escape(&comm),
                        vm_kb as f64 / 1024.0,
                        ca.saturating_sub(prev_ca),
                        mtl.saturating_sub(prev_mtl),
                        io.saturating_sub(prev_io),
                        draw.saturating_sub(prev_draw),
                        wl.saturating_sub(prev_wl),
                        rsz.saturating_sub(prev_rsz),
                        xnu.saturating_sub(prev_xnu),
                        ipc.saturating_sub(prev_ipc),
                        aud.saturating_sub(prev_aud),
                        json_escape(&hot),
                    );
                    prev_ca = ca;
                    prev_mtl = mtl;
                    prev_io = io;
                    prev_draw = draw;
                    prev_wl = wl;
                    prev_xnu = xnu;
                    prev_ipc = ipc;
                    prev_rsz = rsz;
                    prev_aud = aud;
                    if std::fs::write(&tmp, &body).is_ok() {
                        let _ = std::fs::rename(&tmp, &dst);
                    }
                }
            });
    });
}

// --- `obuntu-mac diag` CLI (AI & developer live performance + drill-down tool) ---

fn pid_alive(pid: u32) -> bool {
    Path::new(&format!("/proc/{pid}")).exists()
}

fn json_field_str<'a>(line: &'a str, key: &str) -> String {
    let pat = format!("\"{key}\":\"");
    let Some(i) = line.find(&pat) else { return String::new() };
    let rest = &line[i + pat.len()..];
    let mut out = String::new();
    let mut esc = false;
    for c in rest.chars() {
        if esc {
            out.push(c);
            esc = false;
        } else if c == '\\' {
            esc = true;
        } else if c == '"' {
            break;
        } else {
            out.push(c);
        }
    }
    out
}

fn json_field_num(line: &str, key: &str) -> String {
    let pat = format!("\"{key}\":");
    let Some(i) = line.find(&pat) else { return "0".into() };
    let rest = &line[i + pat.len()..];
    rest.chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.' || *c == '-')
        .collect()
}

fn collect_live_snapshots() -> Vec<(u32, String)> {
    let dir = telemetry_dir();
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(&dir) else {
        return out;
    };
    for ent in rd.flatten() {
        let p = ent.path();
        let name = ent.file_name().to_string_lossy().to_string();
        if let Some(stem) = name.strip_suffix(".json") {
            if let Ok(pid) = stem.parse::<u32>() {
                if !pid_alive(pid) {
                    let _ = std::fs::remove_file(&p);
                    let _ = std::fs::remove_file(dir.join(format!("{pid}.sock")));
                    continue;
                }
                if let Ok(body) = std::fs::read_to_string(&p) {
                    out.push((pid, body.trim().to_string()));
                }
            }
        } else if let Some(stem) = name.strip_suffix(".sock") {
            if let Ok(pid) = stem.parse::<u32>() {
                if !pid_alive(pid) {
                    let _ = std::fs::remove_file(&p);
                }
            }
        }
    }
    out.sort_by_key(|(pid, _)| *pid);
    out
}

fn print_ps_table(snaps: &[(u32, String)], as_json: bool) {
    if as_json {
        print!("[");
        for (i, (_, j)) in snaps.iter().enumerate() {
            if i > 0 {
                print!(",");
            }
            print!("{j}");
        }
        println!("]");
        return;
    }
    if snaps.is_empty() {
        println!("No live obuntu-mac processes reporting telemetry.");
        return;
    }
    println!(
        "{:<8} {:<18} {:<15} {:>6} {:>7} {:>6} {:>4} {:>5} {:>5} {:>7} {:>5} {:>4} {}",
        "PID", "APP", "COMM", "CPU%", "RSS_MB", "SHM_MB", "FPS", "MTL/s", "XNU/s", "DRAW_us", "SLOW", "ANOM", "HOT_THREAD"
    );
    for (pid, j) in snaps {
        let app = json_field_str(j, "app");
        let comm = json_field_str(j, "comm");
        let cpu = json_field_num(j, "cpu_pct");
        let rss = json_field_num(j, "rss_mb");
        let shm = json_field_num(j, "shmem_mb");
        let fps = json_field_num(j, "wl_presents_s");
        let mtl = json_field_num(j, "mtl_commits_s");
        let xnu = json_field_num(j, "xnu_syscalls_s");
        let draw = json_field_num(j, "last_draw_us");
        let slow = json_field_num(j, "slow_frames");
        let anom = json_field_num(j, "anomalies");
        let hot = json_field_str(j, "hot_thread");
        println!(
            "{:<8} {:<18.18} {:<15.15} {:>6} {:>7} {:>6} {:>4} {:>5} {:>5} {:>7} {:>5} {:>4} {}",
            pid, app, comm, cpu, rss, shm, fps, mtl, xnu, draw, slow, anom, hot
        );
    }
}

fn ctl_query(pid: &str, cmd: &str) -> Result<String, String> {
    let sock = telemetry_dir().join(format!("{pid}.sock"));
    let mut s = UnixStream::connect(&sock)
        .map_err(|e| format!("cannot connect to pid {pid} ({}): {e}", sock.display()))?;
    let _ = s.set_read_timeout(Some(Duration::from_secs(3)));
    s.write_all(format!("{cmd}\n").as_bytes())
        .map_err(|e| format!("write to pid {pid}: {e}"))?;
    let mut out = String::new();
    let mut r = BufReader::new(s);
    r.read_line(&mut out)
        .map_err(|e| format!("read from pid {pid}: {e}"))?;
    Ok(out)
}

pub fn cli(args: &[String]) -> Result<(), String> {
    match args.first().map(String::as_str) {
        Some("ps") => {
            let as_json = args.iter().any(|a| a == "--json");
            let snaps = collect_live_snapshots();
            print_ps_table(&snaps, as_json);
            Ok(())
        }
        Some("watch") => {
            let interval: u64 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(1).max(1);
            loop {
                print!("\x1b[2J\x1b[H");
                println!("obuntu-mac live telemetry (every {interval}s, Ctrl+C to stop)\n");
                let snaps = collect_live_snapshots();
                print_ps_table(&snaps, false);
                let _ = std::io::stdout().flush();
                std::thread::sleep(Duration::from_secs(interval));
            }
        }
        Some("events") => {
            let n: usize = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(30);
            let path = telemetry_dir().join("events.jsonl");
            let Ok(text) = std::fs::read_to_string(&path) else {
                println!("No anomaly events recorded yet.");
                return Ok(());
            };
            let lines: Vec<&str> = text.lines().collect();
            let start = lines.len().saturating_sub(n);
            for l in &lines[start..] {
                println!("{l}");
            }
            Ok(())
        }
        Some("inspect") if args.len() >= 2 => {
            let out = ctl_query(&args[1], "INSPECT")?;
            print!("{out}");
            Ok(())
        }
        Some("views") if args.len() >= 2 => {
            let out = ctl_query(&args[1], "VIEWS")?;
            print!("{out}");
            Ok(())
        }
        Some("sample") if args.len() >= 2 => {
            let cmd = if let Some(tid) = args.get(2) {
                format!("SAMPLE {tid}")
            } else {
                "SAMPLE".to_string()
            };
            let out = ctl_query(&args[1], &cmd)?;
            print!("{out}");
            Ok(())
        }
        Some("xnu") if args.len() >= 2 => {
            let out = ctl_query(&args[1], "XNU")?;
            print!("{out}");
            Ok(())
        }
        Some("heap") if args.len() >= 2 => {
            let out = ctl_query(&args[1], "HEAP")?;
            print!("{out}");
            Ok(())
        }
        Some("stacks") if args.len() >= 2 => {
            let out = ctl_query(&args[1], "STACKS")?;
            print!("{out}");
            Ok(())
        }
        Some("crashes") => {
            let n: usize = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(10);
            let dir = telemetry_dir();
            let mut files: Vec<(std::time::SystemTime, PathBuf)> = Vec::new();
            if let Ok(rd) = std::fs::read_dir(&dir) {
                for ent in rd.flatten() {
                    let name = ent.file_name().to_string_lossy().to_string();
                    if name.starts_with("crash-") && name.ends_with(".json") {
                        let mt = ent.metadata().and_then(|m| m.modified()).unwrap_or(UNIX_EPOCH);
                        files.push((mt, ent.path()));
                    }
                }
            }
            files.sort_by_key(|(t, _)| *t);
            let start = files.len().saturating_sub(n);
            if files.is_empty() {
                println!("No crash flight-recorder reports found in {}", dir.display());
            } else {
                for (_, p) in &files[start..] {
                    if let Ok(txt) = std::fs::read_to_string(p) {
                        println!("{}", txt.trim());
                    }
                }
            }
            Ok(())
        }
        Some("click") if args.len() >= 4 => {
            let win = args.get(4).map(String::as_str).unwrap_or("0");
            let out = ctl_query(&args[1], &format!("CLICK {} {} {}", args[2], args[3], win))?;
            print!("{out}");
            Ok(())
        }
        Some("type") if args.len() >= 4 => {
            let text = args[3..].join(" ");
            let out = ctl_query(&args[1], &format!("TYPE {} {}", args[2], text))?;
            print!("{out}");
            Ok(())
        }
        Some("window") if args.len() >= 4 => {
            print!("{}", ctl_query(&args[1], &format!("WINDOW {}", args[2..].join(" ")))?);
            Ok(())
        }
        Some("reopen") if args.len() >= 2 => {
            let out = ctl_query(&args[1], "REOPEN")?;
            print!("{out}");
            Ok(())
        }
        Some("trace") if args.len() >= 4 => {
            let out = ctl_query(&args[1], &format!("TRACE {} {}", args[2], args[3]))?;
            print!("{out}");
            Ok(())
        }
        _ => Err(
            "usage: obuntu-mac diag ps [--json] | watch [sec] | events [n] | crashes [n] | inspect <pid> | heap <pid> | stacks <pid> | views <pid> | sample <pid> [tid] | xnu <pid> | trace <pid> <xnu|draw|resize|ipc|all> <on|off>"
                .into(),
        ),
    }
}

// --- Live AI Heap, All-Thread Stack Walk, and Debug Crash Flight-Recorder ---

#[repr(C)]
struct MallInfo2 {
    arena: usize,
    ordblks: usize,
    smblks: usize,
    hblks: usize,
    hblkhd: usize,
    usmblks: usize,
    fsmblks: usize,
    uordblks: usize,
    fordblks: usize,
    keepcost: usize,
}

fn build_heap_json() -> String {
    extern "C" {
        fn mallinfo2() -> MallInfo2;
    }
    let mi = unsafe { mallinfo2() };
    let mut rss_kb = 0u64;
    let mut pss_kb = 0u64;
    let mut anon_kb = 0u64;
    let mut priv_dirty_kb = 0u64;
    let mut shmem_kb = 0u64;
    let mut swap_kb = 0u64;
    if let Ok(rollup) = std::fs::read_to_string("/proc/self/smaps_rollup") {
        for line in rollup.lines() {
            let mut sp = line.split_whitespace();
            let key = sp.next().unwrap_or("");
            let val: u64 = sp.next().and_then(|v| v.parse().ok()).unwrap_or(0);
            match key {
                "Rss:" => rss_kb = val,
                "Pss:" => pss_kb = val,
                "Anonymous:" => anon_kb = val,
                "Private_Dirty:" => priv_dirty_kb = val,
                "Shmem:" => shmem_kb = val,
                "Swap:" => swap_kb = val,
                _ => {}
            }
        }
    }
    // Parse top 20 VMAs by RSS from /proc/self/smaps.
    let mut vmas: Vec<(u64, u64, String, String, String)> = Vec::new();
    if let Ok(smaps) = std::fs::read_to_string("/proc/self/smaps") {
        let mut cur_range = String::new();
        let mut cur_perms = String::new();
        let mut cur_name = String::new();
        let mut cur_rss = 0u64;
        let mut cur_pss = 0u64;
        let flush = |vmas: &mut Vec<(u64, u64, String, String, String)>,
                     range: &mut String, perms: &mut String, name: &mut String, rss: &mut u64, pss: &mut u64| {
            if !range.is_empty() && *rss > 0 {
                vmas.push((*rss, *pss, std::mem::take(range), std::mem::take(perms), std::mem::take(name)));
            } else {
                range.clear();
                perms.clear();
                name.clear();
            }
            *rss = 0;
            *pss = 0;
        };
        for line in smaps.lines() {
            if let Some(rest) = line.strip_prefix("Rss:") {
                cur_rss = rest.split_whitespace().next().and_then(|v| v.parse().ok()).unwrap_or(0);
            } else if let Some(rest) = line.strip_prefix("Pss:") {
                cur_pss = rest.split_whitespace().next().and_then(|v| v.parse().ok()).unwrap_or(0);
            } else if line.as_bytes().first().is_some_and(|b| b.is_ascii_hexdigit()) && line.contains('-') && line.contains(' ') {
                flush(&mut vmas, &mut cur_range, &mut cur_perms, &mut cur_name, &mut cur_rss, &mut cur_pss);
                let mut sp = line.split_whitespace();
                cur_range = sp.next().unwrap_or("").to_string();
                cur_perms = sp.next().unwrap_or("").to_string();
                let _off = sp.next();
                let _dev = sp.next();
                let _ino = sp.next();
                cur_name = sp.collect::<Vec<&str>>().join(" ");
                if cur_name.is_empty() {
                    cur_name = "[anon]".into();
                }
            }
        }
        flush(&mut vmas, &mut cur_range, &mut cur_perms, &mut cur_name, &mut cur_rss, &mut cur_pss);
    }
    vmas.sort_by(|a, b| b.0.cmp(&a.0));
    let mut top = String::from("[");
    for (i, (rss, pss, range, perms, name)) in vmas.iter().take(20).enumerate() {
        if i > 0 {
            top.push(',');
        }
        top.push_str(&format!(
            "{{\"range\":\"{}\",\"perms\":\"{}\",\"rss_kb\":{rss},\"pss_kb\":{pss},\"name\":\"{}\"}}",
            json_escape(range),
            json_escape(perms),
            json_escape(name),
        ));
    }
    top.push(']');
    format!(
        "{{\"ok\":true,\"pid\":{},\"app\":\"{}\",\"debug_build\":{},\
\"malloc\":{{\"arena_kb\":{},\"in_use_kb\":{},\"free_kb\":{},\"mmap_chunks\":{},\"mmap_kb\":{},\"keepcost_kb\":{}}},\
\"smaps\":{{\"rss_kb\":{rss_kb},\"pss_kb\":{pss_kb},\"anon_kb\":{anon_kb},\"private_dirty_kb\":{priv_dirty_kb},\"shmem_kb\":{shmem_kb},\"swap_kb\":{swap_kb}}},\
\"top_vmas\":{top}}}\n",
        std::process::id(),
        json_escape(&app_label()),
        cfg!(debug_assertions),
        mi.arena / 1024,
        mi.uordblks / 1024,
        mi.fordblks / 1024,
        mi.hblks,
        mi.hblkhd / 1024,
        mi.keepcost / 1024,
    )
}

fn build_stacks_json() -> String {
    let threads = sample_threads();
    let mut out = format!(
        "{{\"ok\":true,\"pid\":{},\"app\":\"{}\",\"threads\":[",
        std::process::id(),
        json_escape(&app_label()),
    );
    let mut emitted = 0usize;
    for t in threads.iter().take(32) {
        if t.comm == "obuntu-telemetry" || t.comm == "obuntu-diag-ctl" {
            continue;
        }
        if emitted > 0 {
            out.push(',');
        }
        emitted += 1;
        if let Some((rip, rsp, rbp, frames)) = sample_thread_once(t.tid) {
            let mut fr = String::from("[");
            for (fi, &a) in frames.iter().enumerate() {
                if a == 0 {
                    break;
                }
                if fi > 0 {
                    fr.push(',');
                }
                fr.push_str(&format!(
                    "{{\"addr\":\"{a:#x}\",\"sym\":\"{}\"}}",
                    json_escape(&crate::loader::describe(a))
                ));
            }
            fr.push(']');
            out.push_str(&format!(
                "{{\"tid\":{},\"comm\":\"{}\",\"state\":\"{}\",\"wchan\":\"{}\",\"cpu_ticks\":{},\
\"rip\":\"{rip:#x}\",\"rip_sym\":\"{}\",\"rsp\":\"{rsp:#x}\",\"rbp\":\"{rbp:#x}\",\"frames\":{fr}}}",
                t.tid,
                json_escape(&t.comm),
                json_escape(&t.state),
                json_escape(&t.wchan),
                t.ticks,
                json_escape(&crate::loader::describe(rip)),
            ));
        } else {
            out.push_str(&format!(
                "{{\"tid\":{},\"comm\":\"{}\",\"state\":\"{}\",\"wchan\":\"{}\",\"cpu_ticks\":{},\"frames\":[]}}",
                t.tid,
                json_escape(&t.comm),
                json_escape(&t.state),
                json_escape(&t.wchan),
                t.ticks,
            ));
        }
    }
    out.push_str("]}\n");
    out
}

static mut CRASH_PATH_BUF: [u8; 256] = [0; 256];
static CRASH_PATH_READY: AtomicBool = AtomicBool::new(false);

fn fmt_hex_buf(dst: &mut [u8], pos: &mut usize, mut val: u64) {
    let prefix = b"0x";
    if *pos + 18 >= dst.len() {
        return;
    }
    dst[*pos..*pos + 2].copy_from_slice(prefix);
    *pos += 2;
    let mut tmp = [0u8; 16];
    let mut n = 0usize;
    if val == 0 {
        tmp[0] = b'0';
        n = 1;
    } else {
        while val != 0 && n < 16 {
            let d = (val & 0xf) as u8;
            tmp[n] = if d < 10 { b'0' + d } else { b'a' + (d - 10) };
            val >>= 4;
            n += 1;
        }
    }
    while n > 0 {
        n -= 1;
        dst[*pos] = tmp[n];
        *pos += 1;
    }
}

fn fmt_str_buf(dst: &mut [u8], pos: &mut usize, s: &[u8]) {
    let avail = dst.len().saturating_sub(*pos);
    let n = s.len().min(avail);
    dst[*pos..*pos + n].copy_from_slice(&s[..n]);
    *pos += n;
}

fn fmt_dec_buf(dst: &mut [u8], pos: &mut usize, mut val: u64) {
    if *pos + 22 >= dst.len() {
        return;
    }
    let mut tmp = [0u8; 20];
    let mut n = 0usize;
    if val == 0 {
        tmp[0] = b'0';
        n = 1;
    } else {
        while val != 0 && n < 20 {
            tmp[n] = b'0' + (val % 10) as u8;
            val /= 10;
            n += 1;
        }
    }
    while n > 0 {
        n -= 1;
        dst[*pos] = tmp[n];
        *pos += 1;
    }
}

#[cfg(target_arch = "x86_64")]
extern "C" fn crash_flight_handler(sig: i32, info: *const u8, uctx: *mut u8) {
    if !CRASH_PATH_READY.load(Ordering::Acquire) || uctx.is_null() {
        return;
    }
    const GREGS_OFF: usize = 40;
    const REG_R8: usize = 0;
    const REG_R9: usize = 1;
    const REG_RDI: usize = 8;
    const REG_RSI: usize = 9;
    const REG_RBP: usize = 10;
    const REG_RDX: usize = 12;
    const REG_RAX: usize = 13;
    const REG_RCX: usize = 14;
    const REG_RSP: usize = 15;
    const REG_RIP: usize = 16;

    let gregs = unsafe { uctx.add(GREGS_OFF) as *const i64 };
    let rip = unsafe { *gregs.add(REG_RIP) as u64 };
    let rsp = unsafe { *gregs.add(REG_RSP) as u64 };
    let rbp = unsafe { *gregs.add(REG_RBP) as u64 };
    let rax = unsafe { *gregs.add(REG_RAX) as u64 };
    let rdi = unsafe { *gregs.add(REG_RDI) as u64 };
    let rsi = unsafe { *gregs.add(REG_RSI) as u64 };
    let rdx = unsafe { *gregs.add(REG_RDX) as u64 };
    let rcx = unsafe { *gregs.add(REG_RCX) as u64 };
    let r8 = unsafe { *gregs.add(REG_R8) as u64 };
    let r9 = unsafe { *gregs.add(REG_R9) as u64 };
    let (si_code, fault_addr) = if info.is_null() {
        (0i32, 0u64)
    } else {
        unsafe { (*(info.add(8) as *const i32), *(info.add(16) as *const u64)) }
    };

    let mut buf = [0u8; 2048];
    let mut pos = 0usize;
    fmt_str_buf(&mut buf, &mut pos, b"{\"sig\":");
    fmt_dec_buf(&mut buf, &mut pos, sig.max(0) as u64);
    fmt_str_buf(&mut buf, &mut pos, b",\"si_code\":");
    fmt_dec_buf(&mut buf, &mut pos, si_code.max(0) as u64);
    fmt_str_buf(&mut buf, &mut pos, b",\"fault_addr\":\"");
    fmt_hex_buf(&mut buf, &mut pos, fault_addr);
    fmt_str_buf(&mut buf, &mut pos, b"\",\"regs\":{\"rip\":\"");
    fmt_hex_buf(&mut buf, &mut pos, rip);
    fmt_str_buf(&mut buf, &mut pos, b"\",\"rsp\":\"");
    fmt_hex_buf(&mut buf, &mut pos, rsp);
    fmt_str_buf(&mut buf, &mut pos, b"\",\"rbp\":\"");
    fmt_hex_buf(&mut buf, &mut pos, rbp);
    fmt_str_buf(&mut buf, &mut pos, b"\",\"rax\":\"");
    fmt_hex_buf(&mut buf, &mut pos, rax);
    fmt_str_buf(&mut buf, &mut pos, b"\",\"rdi\":\"");
    fmt_hex_buf(&mut buf, &mut pos, rdi);
    fmt_str_buf(&mut buf, &mut pos, b"\",\"rsi\":\"");
    fmt_hex_buf(&mut buf, &mut pos, rsi);
    fmt_str_buf(&mut buf, &mut pos, b"\",\"rdx\":\"");
    fmt_hex_buf(&mut buf, &mut pos, rdx);
    fmt_str_buf(&mut buf, &mut pos, b"\",\"rcx\":\"");
    fmt_hex_buf(&mut buf, &mut pos, rcx);
    fmt_str_buf(&mut buf, &mut pos, b"\",\"r8\":\"");
    fmt_hex_buf(&mut buf, &mut pos, r8);
    fmt_str_buf(&mut buf, &mut pos, b"\",\"r9\":\"");
    fmt_hex_buf(&mut buf, &mut pos, r9);
    fmt_str_buf(&mut buf, &mut pos, b"\"},\"frames\":[");
    let mut fp = rbp;
    for i in 0..12 {
        if fp >= rsp && fp <= rsp.saturating_add(256 * 1024) && (fp & 7) == 0 {
            let next_fp = unsafe { *(fp as *const u64) };
            let ret = unsafe { *((fp + 8) as *const u64) };
            if i > 0 {
                fmt_str_buf(&mut buf, &mut pos, b",");
            }
            fmt_str_buf(&mut buf, &mut pos, b"\"");
            fmt_hex_buf(&mut buf, &mut pos, ret);
            fmt_str_buf(&mut buf, &mut pos, b"\"");
            if next_fp <= fp {
                break;
            }
            fp = next_fp;
        } else {
            break;
        }
    }
    fmt_str_buf(&mut buf, &mut pos, b"]}\n");

    extern "C" {
        #[link_name = "open"]
        fn c_open(path: *const std::ffi::c_char, flags: i32, ...) -> i32;
        #[link_name = "write"]
        fn c_write(fd: i32, buf: *const u8, len: usize) -> isize;
        #[link_name = "close"]
        fn c_close(fd: i32) -> i32;
    }
    // O_WRONLY (1) | O_CREAT (0x40) | O_TRUNC (0x200)
    let fd = unsafe { c_open(std::ptr::addr_of!(CRASH_PATH_BUF) as *const std::ffi::c_char, 0x241, 0o600u32) };
    if fd >= 0 {
        unsafe {
            let _ = c_write(fd, buf.as_ptr(), pos);
            let _ = c_close(fd);
        }
    }
}

fn install_crash_flight_recorder(dir: &Path, pid: u32) {
    #[cfg(target_arch = "x86_64")]
    {
        let p = dir.join(format!("crash-{pid}.json"));
        let bytes = p.to_string_lossy().as_bytes().to_vec();
        if bytes.len() >= 255 {
            return;
        }
        unsafe {
            let dst = std::ptr::addr_of_mut!(CRASH_PATH_BUF) as *mut u8;
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), dst, bytes.len());
            *dst.add(bytes.len()) = 0;
        }
        CRASH_PATH_READY.store(true, Ordering::Release);
        extern "C" {
            fn sigaction(sig: i32, act: *const u8, old: *mut u8) -> i32;
        }
        let mut act = [0u8; 152];
        act[0..8].copy_from_slice(&(crash_flight_handler as usize as u64).to_le_bytes());
        // SA_SIGINFO (4) | SA_RESETHAND (0x8000_0000) so normal coredump still fires
        let flags: i32 = 4i32 | (0x8000_0000u32 as i32);
        act[136..140].copy_from_slice(&flags.to_le_bytes());
        for sig in [11i32, 4, 7, 8] {
            unsafe { sigaction(sig, act.as_ptr(), std::ptr::null_mut()) };
        }
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        let _ = (dir, pid);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trace_flags_and_event_ring_work() {
        assert!(!trace_draw());
        assert!(set_trace_flag("draw", true));
        assert!(trace_draw());
        assert!(set_trace_flag("draw", false));
        assert!(!trace_draw());
        assert!(!set_trace_flag("bogus", true));

        let before = ANOMALY_COUNT.load(Ordering::Relaxed);
        record_event("test_hook", "info", "telemetry self-test");
        assert!(ANOMALY_COUNT.load(Ordering::Relaxed) > before);
        let j = format_events_json();
        assert!(j.contains("test_hook"));
        assert!(j.contains("telemetry self-test"));

        let heap = build_heap_json();
        assert!(heap.contains("\"malloc\":"));
        assert!(heap.contains("\"smaps\":"));
        assert!(heap.contains("\"top_vmas\":"));

        let stacks = build_stacks_json();
        assert!(stacks.contains("\"threads\":["));
    }
}
