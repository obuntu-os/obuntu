//! AI-assisted debug diagnostic layer for heap, stack, register, VMA, and ABI/ObjC ring-buffer
//! inspection during `obuntu-mac-aot` execution.
//!
//! Active automatically in `debug` builds (`cfg(debug_assertions)`) or when `OBUNTU_MAC_DIAG=1`
//! is set in release builds, adding zero overhead on the hot path in normal release runs.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

/// Whether extended AI diagnostics (ring buffer, heap/stack annotation, VMA map) are active.
#[inline]
pub fn diag_enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| cfg!(debug_assertions) || std::env::var_os("OBUNTU_MAC_DIAG").is_some())
}

// --- Synthesized / Tracked Heap Allocation Registry ---

static TRACKED_PTRS: OnceLock<Mutex<HashMap<usize, String>>> = OnceLock::new();

fn tracked_ptrs() -> &'static Mutex<HashMap<usize, String>> {
    TRACKED_PTRS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Tag a heap/static address with a human-readable origin (e.g. synthesized NSString cell,
/// ObjC stub, TLV template, ARM64 trampoline) so crash reports immediately identify it.
pub fn tag_address(addr: usize, label: impl Into<String>) {
    if addr == 0 || !diag_enabled() {
        return;
    }
    if let Ok(mut map) = tracked_ptrs().try_lock() {
        if map.len() < 16_384 {
            map.insert(addr, label.into());
        }
    }
}

pub fn lookup_tag(addr: usize) -> Option<String> {
    tracked_ptrs().try_lock().ok()?.get(&addr).cloned()
}

// --- Per-Thread Low-Overhead Diagnostic Ring Buffer ---

const RING_CAP: usize = 32;

struct RingBuf {
    entries: [String; RING_CAP],
    head: usize,
    count: usize,
}

impl RingBuf {
    fn new() -> Self {
        Self {
            entries: std::array::from_fn(|_| String::new()),
            head: 0,
            count: 0,
        }
    }

    fn push(&mut self, msg: String) {
        self.entries[self.head] = msg;
        self.head = (self.head + 1) % RING_CAP;
        self.count = (self.count + 1).min(RING_CAP);
    }

    fn recent(&self, max: usize) -> Vec<String> {
        let n = self.count.min(max);
        let mut out = Vec::with_capacity(n);
        let start = (self.head + RING_CAP - n) % RING_CAP;
        for i in 0..n {
            let s = &self.entries[(start + i) % RING_CAP];
            if !s.is_empty() {
                out.push(s.clone());
            }
        }
        out
    }
}

thread_local! {
    static THREAD_RING: RefCell<RingBuf> = RefCell::new(RingBuf::new());
}

/// Record a lightweight trace event into the calling thread's diagnostic ring buffer.
#[inline]
pub fn record_event(msg: impl FnOnce() -> String) {
    if !diag_enabled() {
        return;
    }
    let _ = THREAD_RING.try_with(|r| {
        if let Ok(mut buf) = r.try_borrow_mut() {
            buf.push(msg());
        }
    });
}

// --- Linux x86_64 `ucontext_t` Register Snapshot ---

#[derive(Debug, Clone, Copy, Default)]
pub struct X64Regs {
    pub r8: u64,
    pub r9: u64,
    pub r10: u64,
    pub r11: u64,
    pub r12: u64,
    pub r13: u64,
    pub r14: u64,
    pub r15: u64,
    pub rdi: u64,
    pub rsi: u64,
    pub rbp: u64,
    pub rbx: u64,
    pub rdx: u64,
    pub rax: u64,
    pub rcx: u64,
    pub rsp: u64,
    pub rip: u64,
    pub efl: u64,
    pub err: u64,
    pub trapno: u64,
}

impl X64Regs {
    /// Extract x86_64 `gregset_t` from Linux `ucontext_t` (`uc_mcontext.gregs` at byte offset 40).
    pub unsafe fn from_ucontext(uctx: *const u8) -> Self {
        if uctx.is_null() {
            return Self::default();
        }
        let g = |idx: usize| -> u64 { unsafe { *(uctx.add(40 + idx * 8) as *const u64) } };
        Self {
            r8: g(0),
            r9: g(1),
            r10: g(2),
            r11: g(3),
            r12: g(4),
            r13: g(5),
            r14: g(6),
            r15: g(7),
            rdi: g(8),
            rsi: g(9),
            rbp: g(10),
            rbx: g(11),
            rdx: g(12),
            rax: g(13),
            rcx: g(14),
            rsp: g(15),
            rip: g(16),
            efl: g(17),
            err: g(19),
            trapno: g(20),
        }
    }
}

// --- `/proc/self/maps` VMA Lookup ---

#[derive(Debug, Clone)]
pub struct VmaRegion {
    pub start: u64,
    pub end: u64,
    pub perms: String,
    pub label: String,
}

pub fn read_proc_maps() -> Vec<VmaRegion> {
    let Ok(text) = std::fs::read_to_string("/proc/self/maps") else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(256);
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let Some(range) = parts.next() else { continue; };
        let Some(perms) = parts.next() else { continue; };
        let _off = parts.next();
        let _dev = parts.next();
        let _ino = parts.next();
        let label = parts.collect::<Vec<_>>().join(" ");
        if let Some((a, b)) = range.split_once('-') {
            if let (Ok(start), Ok(end)) = (u64::from_str_radix(a, 16), u64::from_str_radix(b, 16)) {
                out.push(VmaRegion {
                    start,
                    end,
                    perms: perms.to_owned(),
                    label: if label.is_empty() { "[anon]".into() } else { label },
                });
            }
        }
    }
    out
}

fn find_vma(maps: &[VmaRegion], addr: u64) -> Option<&VmaRegion> {
    maps.iter().find(|r| addr >= r.start && addr < r.end)
}

/// Classify any 64-bit pointer across NULL, stack/guard proximity, Mach-O images, ObjC/CF heap
/// objects, host ABI symbols, tagged allocations, and `/proc/self/maps` VMAs.
pub fn classify_pointer(
    addr: u64,
    rsp: u64,
    maps: &[VmaRegion],
    images: &[(String, usize, usize, i64)],
) -> String {
    if addr == 0 {
        return "NULL".into();
    }
    if addr < 0x10000 {
        return format!("NULL+{addr:#x}");
    }
    if let Some(tag) = lookup_tag(addr as usize) {
        return format!("TAG({tag})");
    }
    if let Some(sym) = crate::abi_host::symbol_name_for_addr(addr as usize) {
        return format!("HOST_SYM({sym})");
    }
    if obuntu_abi_objc::runtime::is_known_objc_class(addr as usize) {
        let cname = unsafe {
            std::ffi::CStr::from_ptr(obuntu_abi_objc::runtime::class_getName(addr as *const _))
                .to_string_lossy()
        };
        return format!("ObjcClass({cname})");
    }
    let is_readable = find_vma(maps, addr).is_some_and(|v| v.perms.contains('r'));
    if is_readable && obuntu_abi_objc::runtime::is_objc_instance(addr as *const std::ffi::c_void) {
        let cls = obuntu_abi_objc::runtime::object_getClass(addr as *const std::ffi::c_void);
        let cname = if !cls.is_null() {
            unsafe {
                std::ffi::CStr::from_ptr(obuntu_abi_objc::runtime::class_getName(cls))
                    .to_string_lossy()
                    .into_owned()
            }
        } else {
            "?".into()
        };
        return format!("ObjcInstance({cname})");
    }
    for (name, base, span, slide) in images {
        let b = *base as u64;
        if addr >= b && addr < b + (*span as u64) {
            let short = std::path::Path::new(name)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(name);
            let unslid = addr.wrapping_sub(*slide as u64);
            return format!("MACHO({short} va={unslid:#x})");
        }
    }
    let stack_note = if rsp >= 0x1000 {
        let diff = addr as i128 - rsp as i128;
        if (-65536..=65536).contains(&diff) {
            Some(if diff < 0 {
                format!("BELOW_RSP(-{:#x})", (-diff) as u64)
            } else {
                format!("STACK(+{:#x})", diff as u64)
            })
        } else {
            None
        }
    } else {
        None
    };
    if let Some(vma) = find_vma(maps, addr) {
        let off = addr - vma.start;
        let base_desc = format!("VMA({} {}+{:#x})", vma.perms, vma.label, off);
        if let Some(sn) = stack_note {
            return format!("{sn} {base_desc}");
        }
        return base_desc;
    }
    if let Some(sn) = stack_note {
        return format!("{sn} UNMAPPED");
    }
    "UNMAPPED".into()
}

fn current_thread_stack_bounds() -> Option<(u64, u64)> {
    extern "C" {
        fn pthread_self() -> usize;
        fn pthread_getattr_np(thread: usize, attr: *mut u8) -> i32;
        fn pthread_attr_getstack(attr: *const u8, stackaddr: *mut *mut u8, stacksize: *mut usize) -> i32;
        fn pthread_attr_destroy(attr: *mut u8) -> i32;
    }
    let mut attr = [0u8; 64];
    let mut base: *mut u8 = std::ptr::null_mut();
    let mut size: usize = 0;
    unsafe {
        if pthread_getattr_np(pthread_self(), attr.as_mut_ptr()) != 0 {
            return None;
        }
        let rc = pthread_attr_getstack(attr.as_ptr(), &mut base, &mut size);
        pthread_attr_destroy(attr.as_mut_ptr());
        if rc == 0 && !base.is_null() && size > 0 {
            Some((base as u64, (base as u64).saturating_add(size as u64)))
        } else {
            None
        }
    }
}

/// Emit a structured AI-ready crash diagnostic report covering fault diagnosis, full registers,
/// heap/stack/VMA pointer classification, stack window, and recent thread ring-buffer events.
pub fn emit_crash_diagnostics(
    sig: i32,
    si_addr: u64,
    uctx: *const u8,
    images: &[(String, usize, usize, i64)],
) {
    if !diag_enabled() {
        return;
    }
    let regs = unsafe { X64Regs::from_ucontext(uctx) };
    let maps = read_proc_maps();

    // High-level automated fault classification
    let diagnosis = if sig == 11 {
        if si_addr < 0x10000 {
            format!("NULL pointer dereference at offset {si_addr:#x}")
        } else if si_addr == regs.rip {
            match find_vma(&maps, regs.rip) {
                Some(v) if !v.perms.contains('x') => format!(
                    "NX execution fault: jumped to non-executable {} ({})",
                    v.perms, v.label
                ),
                None => "Jumped to unmapped instruction address".into(),
                Some(v) => format!("Instruction fetch fault in {} ({})", v.perms, v.label),
            }
        } else if let Some(v) = find_vma(&maps, si_addr) {
            if v.perms.starts_with("---") {
                format!("Guard page hit ({}) — likely stack overflow or heap guard", v.label)
            } else if !v.perms.contains('w') && (regs.err & 2) != 0 {
                format!("Write to read-only mapping {} ({})", v.perms, v.label)
            } else {
                format!("Access fault in {} ({})", v.perms, v.label)
            }
        } else if regs.rsp >= 0x1000 && si_addr < regs.rsp && regs.rsp - si_addr < 1024 * 1024 {
            format!("Unmapped access {:#x} bytes below RSP (stack overflow/stale stack?)", regs.rsp - si_addr)
        } else {
            "Unmapped memory dereference".into()
        }
    } else if sig == 5 {
        "SIGTRAP (int3 / Chromium CHECK failure or __builtin_trap)".into()
    } else if sig == 4 {
        "SIGILL (ud2 / illegal instruction or trap)".into()
    } else {
        format!("Signal {sig}")
    };

    eprintln!("[obuntu-diag] === AI HEAP/STACK DIAGNOSTIC REPORT ===");
    eprintln!("[obuntu-diag] diagnosis : {diagnosis}");
    if let Some((slo, shi)) = current_thread_stack_bounds() {
        let used = shi.saturating_sub(regs.rsp);
        let free = regs.rsp.saturating_sub(slo);
        eprintln!(
            "[obuntu-diag] stack     : [{slo:#018x}..{shi:#018x}) total={} KiB used={} KiB headroom={} KiB",
            (shi - slo) / 1024,
            used / 1024,
            free / 1024
        );
    }
    eprintln!(
        "[obuntu-diag] fault     : sig={sig} err={:#x} trap={:#x} rip={:#018x} ({}) si_addr={:#018x} ({})",
        regs.err,
        regs.trapno,
        regs.rip,
        classify_pointer(regs.rip, regs.rsp, &maps, images),
        si_addr,
        classify_pointer(si_addr, regs.rsp, &maps, images),
    );
    eprintln!(
        "[obuntu-diag] regs      : rax={:#x} rbx={:#x} rcx={:#x} rdx={:#x} rsi={:#x} rdi={:#x}",
        regs.rax, regs.rbx, regs.rcx, regs.rdx, regs.rsi, regs.rdi
    );
    eprintln!(
        "[obuntu-diag]           : rbp={:#x} rsp={:#x} r8={:#x} r9={:#x} r12={:#x} r13={:#x} r14={:#x} r15={:#x}",
        regs.rbp, regs.rsp, regs.r8, regs.r9, regs.r12, regs.r13, regs.r14, regs.r15
    );

    // Annotate interesting non-small register pointers
    for (rname, val) in [
        ("rdi", regs.rdi),
        ("rsi", regs.rsi),
        ("rdx", regs.rdx),
        ("rax", regs.rax),
        ("rbx", regs.rbx),
        ("rcx", regs.rcx),
        ("rsp", regs.rsp),
    ] {
        if val >= 0x10000 {
            let desc = classify_pointer(val, regs.rsp, &maps, images);
            eprintln!("[obuntu-diag] ptr {rname:3}   : {val:#018x} -> {desc}");
        }
    }

    // Annotated stack window (first 8 words) when RSP is in a readable VMA
    if let Some(sv) = find_vma(&maps, regs.rsp) {
        if sv.perms.contains('r') {
            for k in 0..8usize {
                let slot = regs.rsp.saturating_add((k * 8) as u64);
                if slot + 8 <= sv.end {
                    let w = unsafe { *(slot as *const u64) };
                    if w >= 0x10000 {
                        let desc = classify_pointer(w, regs.rsp, &maps, images);
                        eprintln!("[obuntu-diag] stk[+{:#04x}] : {w:#018x} -> {desc}", k * 8);
                    }
                }
            }
        }
    }

    // Dump per-thread ObjC ring buffer (zero-alloc capture!)
    let recent_objc = obuntu_abi_objc::dispatch::recent_objc_sends(16);
    if !recent_objc.is_empty() {
        eprintln!("[obuntu-diag] recent ObjC sends ({}):", recent_objc.len());
        for ev in &recent_objc {
            eprintln!("[obuntu-diag]   {ev}");
        }
    }

    // Dump per-thread ABI/ARM64 ring buffer
    let recent = THREAD_RING
        .try_with(|r| r.try_borrow().map(|b| b.recent(16)).unwrap_or_default())
        .unwrap_or_default();
    if !recent.is_empty() {
        eprintln!("[obuntu-diag] recent events ({}):", recent.len());
        for ev in &recent {
            eprintln!("[obuntu-diag]   {ev}");
        }
    }

    // Optional machine-readable JSON dump for automated tooling
    if let Ok(path) = std::env::var("OBUNTU_MAC_DIAG_JSON") {
        let esc = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
        let events_json = recent
            .iter()
            .map(|e| format!("\"{}\"", esc(e)))
            .collect::<Vec<_>>()
            .join(",");
        let json = format!(
            "{{\"sig\":{sig},\"diagnosis\":\"{}\",\"rip\":\"{:#x}\",\"rip_class\":\"{}\",\"si_addr\":\"{:#x}\",\"si_addr_class\":\"{}\",\"rsp\":\"{:#x}\",\"rbp\":\"{:#x}\",\"rdi\":\"{:#x}\",\"rsi\":\"{:#x}\",\"rdx\":\"{:#x}\",\"rax\":\"{:#x}\",\"events\":[{}]}}\n",
            esc(&diagnosis),
            regs.rip,
            esc(&classify_pointer(regs.rip, regs.rsp, &maps, images)),
            si_addr,
            esc(&classify_pointer(si_addr, regs.rsp, &maps, images)),
            regs.rsp,
            regs.rbp,
            regs.rdi,
            regs.rsi,
            regs.rdx,
            regs.rax,
            events_json
        );
        let _ = std::fs::write(path, json);
    }
    eprintln!("[obuntu-diag] ==========================================");
}

/// The name a system library has for the function that begins at an address.
pub(crate) fn host_symbol(f: usize) -> Option<String> {
    let h = crate::abi_host::HostDlInfo::at(f as *const _)?;
    // SAFETY: the library's own text.
    (!h.sname.is_null() && h.saddr as usize == f).then(|| unsafe { std::ffi::CStr::from_ptr(h.sname) }.to_string_lossy().into_owned())
}
