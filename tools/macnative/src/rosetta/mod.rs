//! Obuntu Rosetta: runs Mac programs built for Apple silicon (arm64/arm64e) on x86_64
//! PCs by dynamically translating A64 machine code to x86-64 in W^X code chunks.
//!
//! - `cpu`: guest register state (`X0-X30`, `SP`, `PC`, `NZCV`, `V0-V31`, `FPCR`/`FPSR`, `TPIDR*`)
//! - `interp` / `fp` / `simd`: complete reference interpreter of the A64 ISA
//! - `x64`: x86-64 machine-code assembler
//! - `jit`: A64 -> x86-64 basic-block translator with register allocation, lazy NZCV flags,
//!   W^X code chunks (`crate::wx::WxChunk`), lock-free block chaining, and IBL cache
//! - `bridge`: Apple arm64 ABI <-> SysV x86-64 bridge + host->guest callback thunks
//! - `cache`: relocatable on-disk translation cache (`~/.cache/obuntu-mac/rosetta`)

pub mod bridge;
pub mod cache;
pub mod cpu;
pub mod fp;
pub mod interp;
pub mod jit;
pub mod simd;
pub mod x64;

#[cfg(test)]
mod tests;

use cpu::Cpu;
use std::cell::RefCell;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{OnceLock, RwLock};

/// Sentinel return address pushed into guest `X30` (LR) when entering guest code from host.
const RETURN_SENTINEL: u64 = 0x0000_7fff_f000_0001;
const GUEST_STACK_SIZE: usize = 8 * 1024 * 1024; // 8 MB per thread

static ACTIVE: AtomicBool = AtomicBool::new(false);

fn guest_ranges() -> &'static RwLock<Vec<(u64, u64)>> {
    static R: OnceLock<RwLock<Vec<(u64, u64)>>> = OnceLock::new();
    R.get_or_init(|| RwLock::new(Vec::new()))
}

#[inline]
pub fn is_active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

#[inline]
pub fn is_guest_code(addr: u64) -> bool {
    if !is_active() || addr == 0 || addr == RETURN_SENTINEL {
        return false;
    }
    let a = interp::strip_pac(addr);
    let r = guest_ranges().read().unwrap();
    r.iter().any(|&(lo, hi)| a >= lo && a < hi)
}

/// Register a loaded arm64 Mach-O image's executable ranges and initialize its disk cache.
pub fn register_image(path: &str, base: u64, _slide: u64, data: &[u8], exec_ranges: &[(u64, u64)]) {
    ACTIVE.store(true, Ordering::SeqCst);
    {
        let mut r = guest_ranges().write().unwrap();
        for &(lo, hi) in exec_ranges {
            if lo < hi && !r.contains(&(lo, hi)) {
                r.push((lo, hi));
            }
        }
    }
    jit::engine().lock().unwrap().register_image(path, base, data, exec_ranges);
}

/// Register a dynamically created guest executable code region (e.g. guest JIT / mprotect).
pub fn register_dynamic_exec_range(lo: u64, hi: u64) {
    if lo >= hi {
        return;
    }
    ACTIVE.store(true, Ordering::SeqCst);
    let mut r = guest_ranges().write().unwrap();
    if !r.contains(&(lo, hi)) {
        r.push((lo, hi));
    }
}

pub fn invalidate_range(start: u64, len: u64) {
    jit::engine().lock().unwrap().invalidate_range(start, len);
}

pub fn flush_disk_cache_quiet() {
    if !is_active() {
        return;
    }
    jit::engine().lock().unwrap().flush_disk_cache();
}

pub fn flush_disk_cache() {
    if !is_active() {
        return;
    }
    let mut eng = jit::engine().lock().unwrap();
    eng.flush_disk_cache();
    if std::env::var_os("OBUNTU_MAC_ROSETTA_STATS").is_some() {
        let s = &eng.stats;
        let total = s.blocks_compiled + s.disk_cache_hits;
        let hit_pct = if total > 0 { (s.disk_cache_hits as f64 * 100.0) / total as f64 } else { 0.0 };
        eprintln!(
            "obuntu-mac (rosetta): blocks_compiled={} disk_cache_hits={} ({:.1}%) chains_linked={} ibl_misses={} interp_fallbacks={} invalidations={}",
            s.blocks_compiled, s.disk_cache_hits, hit_pct, s.chains_linked, s.ibl_misses, s.interp_fallbacks, s.invalidations
        );
    }
}

pub fn stats() -> jit::Stats {
    jit::engine().lock().unwrap().stats.clone()
}

pub fn current_guest_lr() -> u64 {
    if !is_active() {
        return 0;
    }
    let p = LAST_CPU_PTR.with(|c| c.get());
    if p.is_null() { 0 } else { interp::strip_pac(unsafe { (*p).x[30] }) }
}

pub fn current_guest_pc() -> u64 {
    let p = LAST_CPU_PTR.with(|c| c.get());
    if p.is_null() { 0 } else { unsafe { (*p).pc } }
}

pub fn last_guest_regs() -> Option<(u64, u64, u64, u64)> {
    if !is_active() {
        return None;
    }
    let p = LAST_CPU_PTR.with(|c| c.get());
    if p.is_null() {
        return None;
    }
    unsafe {
        let cpu = &*p;
        Some((cpu.pc, interp::strip_pac(cpu.x[30]), cpu.x[0], cpu.x[1]))
    }
}

pub fn describe_fault(rip: u64, gregs: *const u64) -> Option<String> {
    if !is_active() {
        return None;
    }
    // Async-signal-safe fallback dump of guest CPU registers before any heap allocation
    // (in case formatting/locking faults or deadlocks inside the signal handler).
    unsafe {
        extern "C" {
            fn write(fd: i32, buf: *const u8, n: usize) -> isize;
        }
        let r15 = *gregs.add(7);
        let cpu_ptr = if r15 >= 0x10000 && r15 < 0x0000_8000_0000_0000 && (r15 & 7) == 0 && LAST_CPU_PTR.with(|c| c.get()) as u64 == r15 {
            r15 as *const Cpu
        } else {
            LAST_CPU_PTR.with(|c| c.get())
        };
        if !cpu_ptr.is_null() {
            let cpu = &*cpu_ptr;
            let mut buf = [0u8; 320];
            let mut n = 0usize;
            let push_s = |b: &mut [u8], n: &mut usize, s: &[u8]| {
                let k = s.len().min(b.len() - *n);
                b[*n..*n + k].copy_from_slice(&s[..k]);
                *n += k;
            };
            let push_hex = |b: &mut [u8], n: &mut usize, mut v: u64| {
                let mut tmp = [0u8; 18];
                let mut i = 18;
                if v == 0 {
                    i -= 1;
                    tmp[i] = b'0';
                } else {
                    while v != 0 {
                        let d = (v & 0xf) as u8;
                        i -= 1;
                        tmp[i] = if d < 10 { b'0' + d } else { b'a' + (d - 10) };
                        v >>= 4;
                    }
                }
                tmp[i - 2] = b'0';
                tmp[i - 1] = b'x';
                push_s(b, n, &tmp[i - 2..]);
            };
            push_s(&mut buf, &mut n, b"obuntu-mac: [rosetta-sig] pc=");
            push_hex(&mut buf, &mut n, cpu.pc);
            push_s(&mut buf, &mut n, b" lr=");
            push_hex(&mut buf, &mut n, interp::strip_pac(cpu.x[30]));
            push_s(&mut buf, &mut n, b" sp=");
            push_hex(&mut buf, &mut n, cpu.x[31]);
            push_s(&mut buf, &mut n, b" fp=");
            push_hex(&mut buf, &mut n, cpu.x[29]);
            push_s(&mut buf, &mut n, b" x0=");
            push_hex(&mut buf, &mut n, cpu.x[0]);
            push_s(&mut buf, &mut n, b" x1=");
            push_hex(&mut buf, &mut n, cpu.x[1]);
            push_s(&mut buf, &mut n, b" x2=");
            push_hex(&mut buf, &mut n, cpu.x[2]);
            push_s(&mut buf, &mut n, b" x8=");
            push_hex(&mut buf, &mut n, cpu.x[8]);
            push_s(&mut buf, &mut n, b" x20=");
            push_hex(&mut buf, &mut n, cpu.x[20]);
            push_s(&mut buf, &mut n, b"\n");
            let _ = write(2, buf.as_ptr(), n);
        }
    }
    if let Some(s) = jit::engine().try_lock().ok().and_then(|e| e.describe_fault(rip, gregs)) {
        return Some(s);
    }
    let cpu_ptr = LAST_CPU_PTR.with(|c| c.get());
    if !cpu_ptr.is_null() {
        let cpu = unsafe { &*cpu_ptr };
        let pc = cpu.pc;
        let lr = interp::strip_pac(cpu.x[30]);
        return Some(format!(
            "rosetta thread (host_rip={:#x} {}) guest_pc={} ({:#x} {}) lr={} ({:#x}) x0={:#x} x1={:#x} x2={:#x} x8={:#x} x20={:#x} sp={:#x}{}",
            rip,
            crate::loader::host_offset(rip),
            crate::loader::describe_mac_only(pc),
            pc,
            crate::loader::host_offset(pc),
            crate::loader::describe_mac_only(lr),
            lr,
            cpu.x[0],
            cpu.x[1],
            cpu.x[2],
            cpu.x[8],
            cpu.x[20],
            cpu.x[31],
            guest_backtrace(cpu),
        ) + &saved_regs(cpu));
    }
    None
}

/// The callee-saved guest registers, for crash reports: they hold the caller's live pointers.
fn saved_regs(cpu: &Cpu) -> String {
    let mut s = String::from("\n    guest regs:");
    for r in 19..29 {
        s += &format!(" x{r}={:#x}", cpu.x[r]);
    }
    // Words at callee-saved registers that point into this thread's guest stack (readable).
    let sp = cpu.x[31];
    for r in 19..29 {
        let p = cpu.x[r];
        if p >= sp && p < sp + 0x10000 && p & 7 == 0 {
            s += &format!("\n    [x{r}]:");
            for i in 0..14u64 {
                s += &format!(" {:#x}", unsafe { *((p + i * 8) as *const u64) });
            }
        }
    }
    s
}

/// Walk the guest frame-pointer chain (`x29` -> {prev x29, saved lr}) for crash reports.
/// Only reads 8-byte aligned frame records inside this thread's guest stack mapping
/// (between the current `sp` and the stack top), so a corrupt chain cannot fault.
fn guest_backtrace(cpu: &Cpu) -> String {
    let sp = cpu.x[31];
    let bounds = GUEST_THREAD
        .try_with(|c| c.try_borrow().ok().and_then(|g| g.as_ref().map(|g| g.stack_bounds())))
        .ok()
        .flatten();
    let Some((lo, hi)) = bounds else { return String::new() };
    if sp < lo || sp >= hi {
        return String::new();
    }
    let mut fp = cpu.x[29];
    let mut out = String::new();
    for _ in 0..24 {
        if fp < sp || fp >= hi || fp & 7 != 0 {
            break;
        }
        let (next, ret) = unsafe { (*(fp as *const u64), *((fp + 8) as *const u64)) };
        let ret = interp::strip_pac(ret);
        if ret == 0 || ret == RETURN_SENTINEL {
            out.push_str("\n    guest bt: <host>");
            break;
        }
        out.push_str(&format!("\n    guest bt: {} ({:#x})", crate::loader::describe_mac_only(ret), ret));
        if next <= fp {
            break;
        }
        fp = next;
    }
    out
}

// ------------------------------------------------------------------ Per-thread guest state & stack

extern "C" {
    fn mmap(addr: *mut c_void, len: usize, prot: i32, flags: i32, fd: i32, off: i64) -> *mut c_void;
    fn munmap(addr: *mut c_void, len: usize) -> i32;
    fn mprotect(addr: *mut c_void, len: usize, prot: i32) -> i32;
}

struct GuestThread {
    cpu: Box<Cpu>,
    stack_base: u64,
    stack_size: usize,
    active_depth: usize,
}

impl GuestThread {
    fn new() -> Self {
        let raw = unsafe { mmap(std::ptr::null_mut(), GUEST_STACK_SIZE, 1 | 2, 0x22, -1, 0) };
        assert!(raw as isize != -1, "Rosetta guest stack mmap failed");
        // Guard page at bottom of stack
        unsafe { mprotect(raw, 4096, 0) };
        let stack_base = raw as u64;
        let mut cpu = Box::new(Cpu::default());
        cpu.x[31] = stack_base + GUEST_STACK_SIZE as u64 - 256;
        cpu.tpidrro = crate::frameworks::tsd::ensure() as u64;
        jit::init_cpu_jit_fields(&mut cpu);
        GuestThread {
            cpu,
            stack_base,
            stack_size: GUEST_STACK_SIZE,
            active_depth: 0,
        }
    }
    fn stack_bounds(&self) -> (u64, u64) {
        (self.stack_base + 4096, self.stack_base + self.stack_size as u64)
    }
}

impl Drop for GuestThread {
    fn drop(&mut self) {
        if self.stack_base != 0 {
            unsafe { munmap(self.stack_base as *mut c_void, self.stack_size) };
        }
    }
}

thread_local! {
    static GUEST_THREAD: RefCell<Option<GuestThread>> = const { RefCell::new(None) };
    static LAST_CPU_PTR: std::cell::Cell<*const Cpu> = const { std::cell::Cell::new(std::ptr::null()) };
}

fn use_interp_mode() -> bool {
    static MODE: OnceLock<bool> = OnceLock::new();
    *MODE.get_or_init(|| matches!(std::env::var("OBUNTU_MAC_ROSETTA_MODE").ok().as_deref(), Some("interp" | "interpreter")))
}

// ------------------------------------------------------------------ Main guest execution loop

pub struct GuestReturn {
    pub x0: u64,
    pub x1: u64,
    pub v0: [u64; 2],
    pub v1: [u64; 2],
}

/// Invoke an arm64 guest function at `entry_pc` with GP args `x0..x7`, FP/SIMD args `v0..v7`,
/// and stack args. Supports arbitrary re-entrant host->guest->host->guest nesting and multi-threading.
pub fn call_guest_full(entry_pc: u64, x_args: &[u64; 8], v_args: &[[u64; 2]; 8], stack_args: &[u64]) -> GuestReturn {
    // Ensure thread has macOS TSD before entering guest code
    let tsd_ptr = crate::frameworks::tsd::ensure() as u64;

    // Extract/prepare CPU state (supporting re-entrancy by saving outer Cpu on the Rust stack)
    let (mut cpu, saved_outer, stack_bounds) = GUEST_THREAD.with(|cell| {
        let mut opt = cell.borrow_mut();
        let gt = opt.get_or_insert_with(GuestThread::new);
        let bounds = gt.stack_bounds();
        gt.active_depth += 1;
        if gt.active_depth == 1 {
            gt.cpu.tpidrro = tsd_ptr;
            let mut c = std::mem::take(&mut *gt.cpu);
            c.x[31] = bounds.1 - 256;
            c.tpidrro = tsd_ptr;
            jit::init_cpu_jit_fields(&mut c);
            (c, None, bounds)
        } else {
            // Re-entrant call: save outer Cpu, carve a fresh aligned stack frame below outer SP
            let outer = gt.cpu.clone();
            let mut c = Cpu::default();
            c.x[31] = (outer.x[31].saturating_sub(128)) & !15;
            c.tpidr = outer.tpidr;
            c.tpidrro = tsd_ptr;
            c.fpcr = outer.fpcr;
            c.fpsr = outer.fpsr;
            jit::init_cpu_jit_fields(&mut c);
            (c, Some(outer), bounds)
        }
    });

    // Push stack arguments onto guest stack (16-byte aligned)
    if !stack_args.is_empty() {
        let bytes = ((stack_args.len() * 8) + 15) & !15;
        cpu.x[31] -= bytes as u64;
        for (i, &w) in stack_args.iter().enumerate() {
            unsafe { ((cpu.x[31] + i as u64 * 8) as *mut u64).write_unaligned(w) };
        }
    }

    for i in 0..8 {
        cpu.x[i] = x_args[i];
        cpu.v[i] = v_args[i];
    }
    cpu.x[30] = RETURN_SENTINEL;
    cpu.pc = interp::strip_pac(entry_pc);

    // Sync active SP back before running so nested host->guest calls see current SP
    run_guest_loop(&mut cpu, stack_bounds);

    let ret = GuestReturn {
        x0: cpu.x[0],
        x1: cpu.x[1],
        v0: cpu.v[0],
        v1: cpu.v[1],
    };

    GUEST_THREAD.with(|cell| {
        let mut opt = cell.borrow_mut();
        if let Some(gt) = opt.as_mut() {
            gt.active_depth = gt.active_depth.saturating_sub(1);
            if let Some(outer) = saved_outer {
                *gt.cpu = *outer;
            } else {
                *gt.cpu = cpu;
            }
        }
    });

    ret
}

/// Invoke an arm64 guest Swift function using Apple arm64 `swiftcc` register mapping:
/// `x0..x5` = gpr, `x8` = indirect result, `x20` = swiftself, `x21` = swifterror,
/// `x22` = swiftasync, `v0..v7` = xmm.
pub fn call_guest_swift(c: &mut crate::frameworks::swift::abi::SwiftCall) {
    let tsd_ptr = crate::frameworks::tsd::ensure() as u64;
    let (mut cpu, saved_outer, stack_bounds) = GUEST_THREAD.with(|cell| {
        let mut opt = cell.borrow_mut();
        let gt = opt.get_or_insert_with(GuestThread::new);
        let bounds = gt.stack_bounds();
        gt.active_depth += 1;
        if gt.active_depth == 1 {
            gt.cpu.tpidrro = tsd_ptr;
            let mut cc = std::mem::take(&mut *gt.cpu);
            cc.x[31] = bounds.1 - 256;
            cc.tpidrro = tsd_ptr;
            jit::init_cpu_jit_fields(&mut cc);
            (cc, None, bounds)
        } else {
            let outer = gt.cpu.clone();
            let mut cc = Cpu::default();
            cc.x[31] = (outer.x[31].saturating_sub(128)) & !15;
            cc.tpidr = outer.tpidr;
            cc.tpidrro = tsd_ptr;
            cc.fpcr = outer.fpcr;
            cc.fpsr = outer.fpsr;
            jit::init_cpu_jit_fields(&mut cc);
            (cc, Some(outer), bounds)
        }
    });

    if c.nstack > 0 && c.stack != 0 {
        // Integer arguments 6 and 7 are on the x86_64 stack but in x6/x7 here; the rest are on both stacks.
        let words = unsafe { std::slice::from_raw_parts(c.stack as *const u64, c.nstack as usize) };
        for (i, &w) in words.iter().take(2).enumerate() {
            cpu.x[6 + i] = w;
        }
        let rest = words.get(2..).unwrap_or(&[]);
        cpu.x[31] -= ((rest.len() as u64 * 8) + 15) & !15;
        for (i, &w) in rest.iter().enumerate() {
            unsafe { ((cpu.x[31] + i as u64 * 8) as *mut u64).write_unaligned(w) };
        }
    }

    for i in 0..6 {
        cpu.x[i] = c.gpr[i];
    }
    cpu.x[8] = c.indirect;
    cpu.x[20] = c.self_;
    cpu.x[21] = c.error;
    cpu.x[22] = c.async_ctx;
    for i in 0..8 {
        cpu.v[i] = [c.xmm[i], 0];
    }
    cpu.x[30] = RETURN_SENTINEL;
    cpu.pc = interp::strip_pac(c.func);

    run_guest_loop(&mut cpu, stack_bounds);

    c.ret = [cpu.x[0], cpu.x[1], cpu.x[2], cpu.x[3]];
    c.fret = [cpu.v[0][0], cpu.v[1][0], cpu.v[2][0], cpu.v[3][0]];
    c.error = cpu.x[21];

    GUEST_THREAD.with(|cell| {
        let mut opt = cell.borrow_mut();
        if let Some(gt) = opt.as_mut() {
            gt.active_depth = gt.active_depth.saturating_sub(1);
            if let Some(outer) = saved_outer {
                *gt.cpu = *outer;
            } else {
                *gt.cpu = cpu;
            }
        }
    });
}

fn run_guest_loop(cpu: &mut Cpu, stack_bounds: (u64, u64)) {
    let prev_cpu = LAST_CPU_PTR.with(|c| c.replace(cpu as *const Cpu));
    struct CpuGuard(*const Cpu);
    impl Drop for CpuGuard {
        fn drop(&mut self) {
            LAST_CPU_PTR.with(|c| c.set(self.0));
        }
    }
    let _cpu_guard = CpuGuard(prev_cpu);
    let interp_only = use_interp_mode();
    loop {
        let pc = cpu.pc;
        if pc == RETURN_SENTINEL {
            break;
        }
        if !is_guest_code(pc) {
            // Keep thread-local SP up-to-date in case host calls back into guest!
            GUEST_THREAD.with(|cell| {
                if let Some(gt) = cell.borrow_mut().as_mut() {
                    gt.cpu.x[31] = cpu.x[31];
                    gt.cpu.tpidr = cpu.tpidr;
                    gt.cpu.fpcr = cpu.fpcr;
                }
            });
            bridge::dispatch_host_call(cpu, pc, stack_bounds);
            continue;
        }
        if interp_only {
            cpu.insns += 1;
            match interp::step(cpu) {
                interp::Flow::Next => {}
                interp::Flow::Jump(_) => {}
                interp::Flow::IcInval(a) => invalidate_range(a, 64),
                interp::Flow::Svc(imm) => handle_svc(cpu, imm),
                interp::Flow::Brk(imm) => {
                    eprintln!("obuntu-mac (rosetta interp): BRK #{imm:#x} at {} (pc={:#x})", crate::loader::describe(cpu.pc), cpu.pc);
                    unsafe { std::arch::asm!("ud2", options(noreturn)) };
                }
                interp::Flow::Udf(w) => {
                    eprintln!("obuntu-mac (rosetta interp): UDF {w:#010x} at {} (pc={:#x})", crate::loader::describe(cpu.pc), cpu.pc);
                    unsafe { std::arch::asm!("ud2", options(noreturn)) };
                }
            }
            continue;
        }

        let prev_exit = cpu.exit;
        let prev_slot = cpu.exit_slot;
        let entry = {
            let mut eng = jit::engine().lock().unwrap();
            let e = eng.get_or_compile(pc);
            if prev_exit == jit::EXIT_CHAIN && prev_slot != 0 {
                eng.link_slot(prev_slot, e);
            } else if prev_exit == jit::EXIT_INDIRECT {
                eng.stats.ibl_misses += 1;
            }
            e
        };
        jit::run_native(cpu, entry);
        match cpu.exit {
            jit::EXIT_CHAIN | jit::EXIT_INDIRECT => {}
            jit::EXIT_IC_INVAL => {
                invalidate_range(cpu.scratch[0], 64);
            }
            jit::EXIT_SVC => {
                handle_svc(cpu, cpu.scratch[0] as u16);
            }
            jit::EXIT_BRK => {
                eprintln!(
                    "obuntu-mac (rosetta): BRK #{:#x} at {} (pc={:#x})",
                    cpu.scratch[0],
                    crate::loader::describe(cpu.pc),
                    cpu.pc
                );
                unsafe { std::arch::asm!("ud2", options(noreturn)) };
            }
            jit::EXIT_UDF => {
                eprintln!(
                    "obuntu-mac (rosetta): UDF insn={:#010x} at {} (pc={:#x})",
                    cpu.scratch[0],
                    crate::loader::describe(cpu.pc),
                    cpu.pc
                );
                unsafe { std::arch::asm!("ud2", options(noreturn)) };
            }
            _ => {}
        }
    }
}

/// Handle raw Darwin arm64 `SVC #0x80` syscalls (syscall number in X16).
fn handle_svc(cpu: &mut Cpu, _imm: u16) {
    extern "C" {
        fn _exit(c: i32) -> !;
        fn read(fd: i32, buf: *mut u8, n: usize) -> isize;
        fn write(fd: i32, buf: *const u8, n: usize) -> isize;
        fn close(fd: i32) -> i32;
        fn getpid() -> i32;
        fn getuid() -> u32;
        fn geteuid() -> u32;
        fn getgid() -> u32;
        fn getegid() -> u32;
        fn gettid() -> i32;
    }
    let num = cpu.x[16] as i64;
    let mut err = false;
    let res: i64 = match num {
        1 => unsafe { _exit(cpu.x[0] as i32) },
        3 => {
            let r = unsafe { read(cpu.x[0] as i32, cpu.x[1] as *mut u8, cpu.x[2] as usize) } as i64;
            if r < 0 { err = true; }
            r
        }
        4 => {
            let r = unsafe { write(cpu.x[0] as i32, cpu.x[1] as *const u8, cpu.x[2] as usize) } as i64;
            if r < 0 { err = true; }
            r
        }
        6 => {
            let r = unsafe { close(cpu.x[0] as i32) } as i64;
            if r < 0 { err = true; }
            r
        }
        20 => unsafe { getpid() as i64 },
        24 => unsafe { getuid() as i64 },
        25 => unsafe { geteuid() as i64 },
        43 => unsafe { getegid() as i64 },
        47 => unsafe { getgid() as i64 },
        73 => {
            invalidate_range(cpu.x[0], cpu.x[1]);
            let r = unsafe { munmap(cpu.x[0] as *mut c_void, cpu.x[1] as usize) } as i64;
            if r < 0 { err = true; }
            r
        }
        74 => {
            let prot = cpu.x[2] as i32;
            let host_prot = if prot & 4 != 0 {
                register_dynamic_exec_range(cpu.x[0], cpu.x[0].saturating_add(cpu.x[1]));
                prot & !4
            } else {
                prot
            };
            invalidate_range(cpu.x[0], cpu.x[1]);
            let r = unsafe { mprotect(cpu.x[0] as *mut c_void, cpu.x[1] as usize, host_prot) } as i64;
            if r < 0 { err = true; }
            r
        }
        327 => 0, // issetugid
        372 => unsafe { gettid() as i64 }, // thread_selfid
        _ => {
            err = true;
            78 // MAC_ENOSYS
        }
    };
    if err {
        cpu.nzcv |= cpu::C;
        cpu.x[0] = res.unsigned_abs();
    } else {
        cpu.nzcv &= !cpu::C;
        cpu.x[0] = res as u64;
    }
}

// ------------------------------------------------------------------ Convenience entry points for loader.rs

pub fn call_guest_0(entry: u64) -> u64 {
    call_guest_full(entry, &[0; 8], &[[0; 2]; 8], &[]).x0
}

pub fn call_guest_2(entry: u64, a0: u64, a1: u64) -> u64 {
    call_guest_full(entry, &[a0, a1, 0, 0, 0, 0, 0, 0], &[[0; 2]; 8], &[]).x0
}

pub fn call_guest_init(entry: u64, argc: i32, argv: u64, envp: u64, apple: u64, progvars: u64) {
    call_guest_full(entry, &[argc as u64, argv, envp, apple, progvars, 0, 0, 0], &[[0; 2]; 8], &[]);
}

pub fn call_guest_main(entry: u64, argc: i32, argv: u64, envp: u64, apple: u64) -> i32 {
    call_guest_full(entry, &[argc as u64, argv, envp, apple, 0, 0, 0, 0], &[[0; 2]; 8], &[]).x0 as i32
}
