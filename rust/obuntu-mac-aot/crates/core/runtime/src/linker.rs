//! Full recursive Mach-O multi-image dynamic linker & execution engine for BOTH
//! native Intel `x86_64` and AOT-translated Apple Silicon `arm64`.
//!
//! Handles:
//! - Contiguous virtual-address-faithful segment mapping (`__TEXT`, `__DATA_CONST`, `__DATA`, `.bss`)
//! - Strict W^X protection (`PROT_READ|PROT_EXEC` on executable code, never RWX)
//! - Recursive dependency loading (`@executable_path`, `@loader_path`, `@rpath`, `@@HOMEBREW_*@@`)
//! - Chained fixups + classic rebase/bind/weak_bind/lazy_bind across all loaded images
//! - Darwin TLV (`__thread_vars` + `pthread_key`) initialization
//! - `__mod_init_func` constructors in topological dependency order
//! - Cross-image ARM64 AOT calls & callbacks + Apple ARM64 variadic/FP C ABI bridge
//! - Real `LC_MAIN(argc, argv, envp, apple[])` execution + `dyld` runtime APIs

use crate::abi_host;
use obuntu_abi_darwin::posix::{darwin_tlv_get_addr, TlvDescriptor};
use obuntu_abi_darwin::xnu_syscall;
use obuntu_aot_arm64::context::Arm64Context;
use obuntu_aot_arm64::AOT_EXIT_SENTINEL;
use obuntu_macho::fat::{select_slice, ArchPreference};
use obuntu_macho::fixups::analyze_fixups_with;
use obuntu_macho::{Arch, MachOImage};
use obuntu_telemetry::TelemetrySink;
use crate::exports::{Exports, Library};
use crate::prelinked;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::{c_char, c_int, c_void, CString};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

extern "C" {
    fn mmap(addr: *mut u8, len: usize, prot: i32, flags: i32, fd: i32, off: i64) -> *mut u8;
    fn mprotect(addr: *mut u8, len: usize, prot: i32) -> i32;
    fn munmap(addr: *mut u8, len: usize) -> i32;
    fn pthread_key_create(key: *mut u32, dtor: *const c_void) -> c_int;
    fn sigaction(sig: c_int, act: *const u8, old: *mut u8) -> c_int;
}

/// Hint Linux transparent huge pages (2 MiB TLB entries) for large anonymous mappings.
#[inline]
/// Puts a part of a file where a segment is to be. Its pages are the file's own until they are
/// written to: all processes of an app have its code in memory once, and what is not used is not
/// read. False if it does not begin at a page of the file.
fn map_from_file(file: &fs::File, from: usize, to: *mut u8, len: usize) -> bool {
    use std::os::fd::AsRawFd;
    const PAGE: usize = 4096;
    if from % PAGE != 0 || to as usize % PAGE != 0 {
        return false;
    }
    const PRIVATE_FIXED: i32 = 0x02 | MAP_FIXED;
    // SAFETY: within the room that was set aside for the segment.
    let p = unsafe { mmap(to, len, PROT_READ | PROT_WRITE, PRIVATE_FIXED, file.as_raw_fd(), from as i64) };
    if p != to {
        return false;
    }
    let rest = page_align(len) - len;
    if rest > 0 {
        // What follows in the file is not the segment's.
        unsafe { std::ptr::write_bytes(to.add(len), 0, rest) };
    }
    true
}
extern "C" fn crash_sigsegv_handler(sig: c_int, info: *const u8, uctx: *const u8) {
    if crate::arm64_nest::answer_fault(sig, info, uctx.cast_mut()) {
        return;
    }
    let si_addr = if info.is_null() { 0u64 } else { unsafe { *(info.add(16) as *const u64) } };
    let rip = if uctx.is_null() { 0u64 } else { unsafe { *(uctx.add(40 + 16 * 8) as *const u64) } };
    let rsp = if uctx.is_null() { 0u64 } else { unsafe { *(uctx.add(40 + 15 * 8) as *const u64) } };
    let r15 = if uctx.is_null() { 0u64 } else { unsafe { *(uctx.add(40 + 7 * 8) as *const u64) } };
    let r14 = if uctx.is_null() { 0u64 } else { unsafe { *(uctx.add(40 + 6 * 8) as *const u64) } };
    let ret0_imm = if rsp >= 0x1000 { unsafe { *(rsp as *const u64) } } else { 0 };
    {
        // Thread name first (no allocation): crashes during teardown are often on helpers.
        extern "C" {
            fn prctl(op: c_int, ...) -> c_int;
            fn write(fd: c_int, buf: *const c_void, n: usize) -> isize;
        }
        let mut name = [0u8; 16];
        unsafe { prctl(16 /* PR_GET_NAME */, name.as_mut_ptr()) };
        let len = name.iter().position(|&b| b == 0).unwrap_or(16);
        let pre = b"[obuntu-mac-aot] crashing thread: ";
        unsafe {
            write(2, pre.as_ptr().cast(), pre.len());
            write(2, name.as_ptr().cast(), len);
            write(2, b"\n".as_ptr().cast(), 1);
        }
    }
    if sig == 6 {
        abort_report_without_malloc(rip, rsp);
        unsafe {
            extern "C" {
                fn _exit(code: c_int) -> !;
            }
            _exit(134);
        }
    }
    if std::env::var_os("OBUNTU_MAC_TRACE_ABORT").is_some() {
        abort_report_without_malloc(rip, rsp);
    }
    eprintln!("[obuntu-mac-aot] CRASH sig={sig} rip={rip:#018x} ret0={ret0_imm:#018x} si_addr={si_addr:#018x} rsp={rsp:#018x} r14={r14:#018x} r15={r15:#018x}");
    if let Ok(imgs) = loaded_img_info().try_lock() {
        crate::diag::emit_crash_diagnostics(sig, si_addr, uctx, &imgs);
    }
    // Return addresses into this program on the stack, as offsets `addr2line` takes.
    if rsp >= 0x1000 {
        extern "C" {
            static __executable_start: u8;
            static etext: u8;
        }
        let (start, end) = (&raw const __executable_start as u64, &raw const etext as u64);
        // Values of nested types are copied by functions that call each other deep down.
        let found = (0..1536usize)
            .map(|k| unsafe { *((rsp as *const u64).add(k)) })
            .filter(|w| (start..end).contains(w))
            .take(120)
            .map(|w| format!("{:#x}", w - start))
            .collect::<Vec<_>>();
        eprintln!("[obuntu-mac-aot]   host stack: {}", found.join(" "));
    }
    if rsp >= 0x1000 {
        if let Ok(imgs) = loaded_img_info().try_lock() {
            for k in 0..if rip == 0 { 32usize } else { 96 } {
                let w = unsafe { *((rsp as *const u64).add(k)) };
                for (name, base, span, slide) in imgs.iter() {
                    let b = *base as u64;
                    if w >= b && w < b + (*span as u64) {
                        let unslid = w.wrapping_sub(*slide as u64);
                        eprintln!("[obuntu-mac-aot]   stk[+{:#x}]={w:#018x} -> {name} unslid_va={unslid:#018x}", k * 8);
                    }
                }
            }
        }
    }
    let in_mapped = |addr: u64, len: u64| -> bool {
        loaded_img_info()
            .try_lock()
            .ok()
            .map(|imgs| imgs.iter().any(|(_, base, span, _)| addr >= *base as u64 && addr.saturating_add(len) <= (*base + *span) as u64))
            .unwrap_or(false)
    };
    let check_got_slot = |got_slot: u64| {
        if let Ok(map) = unresolved_slots().try_lock() {
            if let Some(sym) = map.get(&got_slot) {
                eprintln!("[obuntu-mac-aot]   UNRESOLVED STUB CALL: {sym} (slot={got_slot:#x})");
            }
        }
    };
    if rip == 0 && rsp > 0x1000 {
        let ret_pc = unsafe { *(rsp as *const u64) };
        if ret_pc > 6 && in_mapped(ret_pc - 6, 6) {
            let b6 = unsafe { std::slice::from_raw_parts((ret_pc - 6) as *const u8, 6) };
            if b6[0] == 0xff && b6[1] == 0x15 {
                let disp = i32::from_le_bytes([b6[2], b6[3], b6[4], b6[5]]) as i64;
                check_got_slot((ret_pc as i64).wrapping_add(disp) as u64);
            } else if b6[1] == 0xe8 {
                let rel = i32::from_le_bytes([b6[2], b6[3], b6[4], b6[5]]) as i64;
                let stub = (ret_pc as i64).wrapping_add(rel) as u64;
                if in_mapped(stub, 6) {
                    let sb = unsafe { std::slice::from_raw_parts(stub as *const u8, 6) };
                    if sb[0] == 0xff && sb[1] == 0x25 {
                        let disp = i32::from_le_bytes([sb[2], sb[3], sb[4], sb[5]]) as i64;
                        check_got_slot((stub as i64).wrapping_add(6).wrapping_add(disp) as u64);
                    }
                }
            }
        }
    }
    if let Ok(imgs) = loaded_img_info().try_lock() {
        let ret0 = if rsp >= 0x1000 { unsafe { *(rsp as *const u64) } } else { 0 };
        for (lbl, pc) in [("rip", rip), ("ret", ret0)] {
            for (name, base, span, slide) in imgs.iter() {
                let b = *base as u64;
                if pc >= b && pc < b + (*span as u64) {
                    let unslid = pc.wrapping_sub(*slide as u64);
                    eprintln!("[obuntu-mac-aot]   {lbl} in image {name} base={b:#018x} unslid_va={unslid:#018x} off={:#x}", pc - b);
                }
            }
        }
    }
    #[repr(C)]
    struct HostDlInfo { fname: *const c_char, fbase: *mut c_void, sname: *const c_char, saddr: *mut c_void }
    extern "C" { fn dladdr(addr: *const c_void, info: *mut HostDlInfo) -> c_int; }
    let rbp = if uctx.is_null() { 0u64 } else { unsafe { *(uctx.add(40 + 10 * 8) as *const u64) } };
    let mut pcs = vec![("rip", rip)];
    if rsp >= 0x1000 { pcs.push(("ret0", unsafe { *(rsp as *const u64) })); }
    let mut fp = rbp;
    for depth in 1..=14 {
        if fp < 0x1000 || (fp & 7) != 0 { break; }
        let ret = unsafe { *((fp + 8) as *const u64) };
        let next = unsafe { *(fp as *const u64) };
        if ret == 0 { break; }
        pcs.push((match depth {
            1 => "bt1", 2 => "bt2", 3 => "bt3", 4 => "bt4", 5 => "bt5", 6 => "bt6", 7 => "bt7",
            8 => "bt8", 9 => "bt9", 10 => "bt10", 11 => "bt11", 12 => "bt12", 13 => "bt13", _ => "bt14",
        }, ret));
        if next <= fp || next - fp > 1024 * 1024 { break; }
        fp = next;
    }
    // Decode x86_64 Mach-O `__stubs` (`ff 25 <disp32>`) or indirect `call *disp(%rip)` (`ff 15 <disp32>`) -> exact unresolved symbol name!
    let in_mapped = |addr: u64, len: u64| -> bool {
        loaded_img_info()
            .try_lock()
            .ok()
            .map(|imgs| imgs.iter().any(|(_, base, span, _)| addr >= *base as u64 && addr.saturating_add(len) <= (*base + *span) as u64))
            .unwrap_or(false)
    };
    let check_got_slot = |got_slot: u64| {
        if let Ok(map) = unresolved_slots().try_lock() {
            if let Some(sym) = map.get(&got_slot) {
                eprintln!("[obuntu-mac-aot]   UNRESOLVED STUB CALL: {sym} (slot={got_slot:#x})");
            }
        }
    };
    if in_mapped(rip, 6) {
        let bytes = unsafe { std::slice::from_raw_parts(rip as *const u8, 6) };
        if bytes[0] == 0xff && bytes[1] == 0x25 {
            let disp = i32::from_le_bytes([bytes[2], bytes[3], bytes[4], bytes[5]]) as i64;
            check_got_slot((rip as i64).wrapping_add(6).wrapping_add(disp) as u64);
        }
    } else if rip == 0 && rsp > 0x1000 {
        let ret_pc = unsafe { *(rsp as *const u64) };
        if ret_pc > 6 && in_mapped(ret_pc - 6, 6) {
            let b6 = unsafe { std::slice::from_raw_parts((ret_pc - 6) as *const u8, 6) };
            if b6[0] == 0xff && b6[1] == 0x15 {
                let disp = i32::from_le_bytes([b6[2], b6[3], b6[4], b6[5]]) as i64;
                check_got_slot((ret_pc as i64).wrapping_add(disp) as u64);
            } else if b6[1] == 0xe8 {
                let rel = i32::from_le_bytes([b6[2], b6[3], b6[4], b6[5]]) as i64;
                let stub = (ret_pc as i64).wrapping_add(rel) as u64;
                if in_mapped(stub, 6) {
                    let sb = unsafe { std::slice::from_raw_parts(stub as *const u8, 6) };
                    if sb[0] == 0xff && sb[1] == 0x25 {
                        let disp = i32::from_le_bytes([sb[2], sb[3], sb[4], sb[5]]) as i64;
                        check_got_slot((stub as i64).wrapping_add(6).wrapping_add(disp) as u64);
                    }
                }
            }
        }
    }
    for (lbl, pc) in &pcs {
        if let Ok(imgs) = loaded_img_info().try_lock() {
            for (name, base, span, slide) in imgs.iter() {
                let b = *base as u64;
                if *pc >= b && *pc < b + (*span as u64) {
                    let unslid = pc.wrapping_sub(*slide as u64);
                    eprintln!("[obuntu-mac-aot]   {lbl}: {name} unslid_va={unslid:#018x}");
                }
            }
        }
        let mut dli = HostDlInfo { fname: std::ptr::null(), fbase: std::ptr::null_mut(), sname: std::ptr::null(), saddr: std::ptr::null_mut() };
        if unsafe { dladdr(*pc as *const c_void, &mut dli) } != 0 {
            let fn_s = if dli.fname.is_null() { "?" } else { unsafe { std::ffi::CStr::from_ptr(dli.fname).to_str().unwrap_or("?") } };
            let sn_s = if dli.sname.is_null() { "?" } else { unsafe { std::ffi::CStr::from_ptr(dli.sname).to_str().unwrap_or("?") } };
            let off = pc.saturating_sub(dli.fbase as u64);
            eprintln!("[obuntu-mac-aot]   {lbl}: {fn_s}+{off:#x} ({sn_s})");
        }
    }
    if let Some(x) = crate::arm64_nest::registers() {
        for (row, v) in x.chunks(4).enumerate() {
            let v: Vec<String> = v.iter().enumerate().map(|(i, v)| format!("x{:<2} {v:#018x}", row * 4 + i)).collect();
            eprintln!("[obuntu-mac-aot]   {}", v.join("  "));
        }
        eprintln!("[obuntu-mac-aot]   called from {}", describe_pc(x[30]));
        tell_last_calls();
    }
    if let Ok(reg) = arm64_reg().try_lock() {
        for r in reg.iter() {
            let nt = r.native_text as u64;
            if rip >= nt && rip < nt + r.native_len as u64 {
                let off = (rip - nt) as u32;
                let table = r.pcmap.as_slice();
                let gva = table
                    .partition_point(|&o| o <= off)
                    .checked_sub(1)
                    .map(|i| r.pcmap_base_va.wrapping_add((i as u64) * 4).wrapping_sub(r.guest_base));
                eprintln!("[obuntu-mac-aot]   in ARM64 image {} native_off={off:#x} guest_rel_va={:#x}", r.image_id, gva.unwrap_or(0));
            }
        }
    }
    if sig == 6 {
        unsafe { extern "C" { fn _exit(code: c_int) -> !; } _exit(134); }
    }
    std::process::abort();
}

/// Fixed-buffer formatter: abort() from inside malloc (heap corruption) holds the arena
/// lock, so this report must not allocate.
struct StackFmt {
    buf: [u8; 512],
    len: usize,
}

impl std::fmt::Write for StackFmt {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        let n = s.len().min(self.buf.len() - self.len);
        self.buf[self.len..self.len + n].copy_from_slice(&s.as_bytes()[..n]);
        self.len += n;
        Ok(())
    }
}

/// Prints the aborting thread's host stack frames and recent ARM64 library calls without
/// touching the heap (glibc holds the arena lock during `free()` corruption aborts).
fn abort_report_without_malloc(rip: u64, rsp: u64) {
    use std::fmt::Write as _;
    extern "C" {
        static __executable_start: u8;
        static etext: u8;
        fn write(fd: c_int, buf: *const c_void, n: usize) -> isize;
    }
    let emit = |f: &StackFmt| unsafe {
        let _ = write(2, f.buf.as_ptr().cast(), f.len);
    };
    let mut f = StackFmt { buf: [0; 512], len: 0 };
    let _ = writeln!(f, "[obuntu-mac-aot] ABORT sig=6 rip={rip:#018x} rsp={rsp:#018x}");
    emit(&f);
    if rsp >= 0x1000 {
        let (start, end) = (&raw const __executable_start as u64, &raw const etext as u64);
        let mut f = StackFmt { buf: [0; 512], len: 0 };
        let _ = write!(f, "[obuntu-mac-aot]   host stack:");
        let mut found = 0usize;
        for k in 0..512usize {
            let w = unsafe { *((rsp as *const u64).add(k)) };
            if (start..end).contains(&w) {
                let _ = write!(f, " {:#x}", w - start);
                found += 1;
                if found >= 24 {
                    break;
                }
            }
        }
        let _ = f.write_str("\n");
        emit(&f);
    }
    if let Some(x) = crate::arm64_nest::registers() {
        let mut f = StackFmt { buf: [0; 512], len: 0 };
        let _ = writeln!(f, "[obuntu-mac-aot]   arm64 lr={:#x} x0={:#x} x1={:#x} x2={:#x}", x[30], x[0], x[1], x[2]);
        emit(&f);
        tell_last_calls_no_malloc();
    }
}

fn tell_last_calls_no_malloc() {
    use std::fmt::Write as _;
    extern "C" {
        fn write(fd: c_int, buf: *const c_void, n: usize) -> isize;
    }
    let _ = LAST_CALLS.try_with(|l| {
        let n = l.at.get();
        let regs = arm64_reg().try_lock().ok();
        for k in n.saturating_sub(LAST)..n {
            let (name, x) = unsafe { (*l.calls.get())[k % LAST] };
            let mut f = StackFmt { buf: [0; 512], len: 0 };
            let _ = write!(f, "[obuntu-mac-aot]   called {name}({:#x}, {:#x}, {:#x}, {:#x}) from ", x[0], x[1], x[2], x[3]);
            if let Some(r) = regs.as_ref().and_then(|v| v.iter().find(|r| (r.va_start..r.va_end).contains(&x[4]))) {
                let _ = writeln!(f, "img{} + {:#x}", r.image_id, x[4] - r.guest_base);
            } else {
                let _ = writeln!(f, "{:#x}", x[4]);
            }
            unsafe { write(2, f.buf.as_ptr().cast(), f.len) };
        }
    });
}

/// `OBUNTU_MAC_SAMPLE_MAIN_AT=<secs>[,<secs>...]`: at each time, prints where the main thread
/// is (PC and frame-pointer chain, guest images by unslid address) and lets it continue.
/// Uses a real-time signal, which Chromium-based apps leave alone (they take SIGALRM etc.).
extern "C" fn sample_main_handler(_sig: c_int, _info: *const u8, uctx: *const u8) {
    sample_arm64_guest(uctx);
    #[repr(C)]
    struct DlInfo { fname: *const c_char, fbase: *mut c_void, sname: *const c_char, saddr: *mut c_void }
    extern "C" {
        fn backtrace(buf: *mut *mut c_void, size: c_int) -> c_int;
        fn dladdr(addr: *const c_void, info: *mut DlInfo) -> c_int;
    }
    let mut frames = [std::ptr::null_mut::<c_void>(); 48];
    let n = unsafe { backtrace(frames.as_mut_ptr(), frames.len() as c_int) }.max(0) as usize;
    let mut own = DlInfo { fname: std::ptr::null(), fbase: std::ptr::null_mut(), sname: std::ptr::null(), saddr: std::ptr::null_mut() };
    unsafe { dladdr(sample_main_handler as *const c_void, &mut own) };
    let mut tname = [0u8; 16];
    extern "C" {
        fn prctl(op: c_int, ...) -> c_int;
    }
    unsafe { prctl(16, tname.as_mut_ptr()) };
    let len = tname.iter().position(|&b| b == 0).unwrap_or(16);
    eprintln!("[sample] thread {}:", String::from_utf8_lossy(&tname[..len]));
    for ev in obuntu_abi_objc::dispatch::recent_objc_sends(24) {
        eprintln!("[sample]   sent {ev}");
    }
    for (i, pc) in frames.iter().take(n).enumerate().skip(1) {
        let pc = *pc as u64;
        let mut d = DlInfo { fname: std::ptr::null(), fbase: std::ptr::null_mut(), sname: std::ptr::null(), saddr: std::ptr::null_mut() };
        let in_self = unsafe { dladdr(pc as *const c_void, &mut d) } != 0 && d.fbase == own.fbase;
        if in_self {
            eprintln!("[sample]   #{i} runtime+{:#x}", pc - own.fbase as u64);
        } else {
            eprintln!("[sample]   #{i} {}", describe_pc(pc));
        }
    }
}

/// When the sampled thread is inside AOT-translated ARM64 code, prints the guest PC (mapped
/// back through the image's pc map), guest LR and the guest x29 frame chain. Linux x86_64
/// `ucontext_t`: `uc_mcontext.gregs` starts at byte 40; `REG_R15` = 7, `REG_RIP` = 16.
fn sample_arm64_guest(uctx: *const u8) {
    if uctx.is_null() {
        return;
    }
    let greg = |i: usize| unsafe { std::ptr::read_unaligned(uctx.add(40 + i * 8) as *const u64) };
    let (rip, r15) = (greg(16), greg(7));
    let Ok(reg) = arm64_reg().try_lock() else { return };
    let Some(rt) = reg.iter().find(|r| rip >= r.native_text as u64 && rip < (r.native_text + r.native_len) as u64) else {
        return;
    };
    let off = (rip - rt.native_text as u64) as u32;
    let table = rt.pcmap.as_slice();
    let guest = table
        .partition_point(|&o| o <= off)
        .checked_sub(1)
        .map(|i| rt.pcmap_base_va.wrapping_add((i as u64) * 4));
    drop(reg);
    let ctx = r15 as *const Arm64Context;
    let (lr, mut fp) = unsafe { ((*ctx).x[30], (*ctx).x[29]) };
    eprintln!("[sample]   guest pc {}", guest.map(describe_pc).unwrap_or_else(|| "?".into()));
    eprintln!("[sample]   guest lr {}", describe_pc(lr));
    for depth in 1..=24 {
        if fp < 0x1000 || (fp & 7) != 0 {
            break;
        }
        let (next, ret) = unsafe { (*(fp as *const u64), *((fp + 8) as *const u64)) };
        if ret == 0 {
            break;
        }
        eprintln!("[sample]   guest #{depth} {}", describe_pc(ret));
        if next <= fp || next - fp > 8 * 1024 * 1024 {
            break;
        }
        fp = next;
    }
}

fn install_main_sampler() {
    let Ok(spec) = std::env::var("OBUNTU_MAC_SAMPLE_MAIN_AT") else { return };
    let times: Vec<f64> = spec.split(',').filter_map(|t| t.trim().parse().ok()).collect();
    extern "C" {
        fn gettid() -> c_int;
        fn getpid() -> c_int;
        fn tgkill(tgid: c_int, tid: c_int, sig: c_int) -> c_int;
        fn __libc_current_sigrtmin() -> c_int;
    }
    let sig = unsafe { __libc_current_sigrtmin() } + 7;
    let mut sa = [0u8; 152];
    sa[0..8].copy_from_slice(&(sample_main_handler as *const () as usize as u64).to_le_bytes());
    let flags: i32 = 4 | 0x1000_0000; // SA_SIGINFO | SA_RESTART
    sa[136..140].copy_from_slice(&flags.to_le_bytes());
    unsafe { sigaction(sig, sa.as_ptr(), std::ptr::null_mut()) };
    let (pid, tid) = unsafe { (getpid(), gettid()) };
    let start = std::time::Instant::now();
    let _ = std::thread::Builder::new().name("main-sampler".into()).spawn(move || {
        for t in times {
            let at = std::time::Duration::from_secs_f64(t);
            if let Some(wait) = at.checked_sub(start.elapsed()) {
                std::thread::sleep(wait);
            }
            if std::env::var_os("OBUNTU_MAC_SAMPLE_ALL_THREADS").is_some() {
                let me = unsafe { gettid() };
                if let Ok(rd) = std::fs::read_dir("/proc/self/task") {
                    for t in rd.flatten().filter_map(|e| e.file_name().to_str().and_then(|n| n.parse::<c_int>().ok())) {
                        if t != me {
                            unsafe { tgkill(pid, t, sig) };
                            std::thread::sleep(std::time::Duration::from_millis(20));
                        }
                    }
                }
            } else {
                unsafe { tgkill(pid, tid, sig) };
            }
        }
    });
}

fn install_crash_reporter() {
    #[repr(C)]
    struct StackT { ss_sp: *mut c_void, ss_flags: c_int, ss_size: usize }
    extern "C" {
        fn alarm(seconds: u32) -> u32;
        fn sigaltstack(ss: *const StackT, old_ss: *mut StackT) -> c_int;
    }
    static ALT_STACK: OnceLock<usize> = OnceLock::new();
    let alt_ptr = *ALT_STACK.get_or_init(|| {
        let mut buf = vec![0u8; 64 * 1024].into_boxed_slice();
        let p = buf.as_mut_ptr() as usize;
        std::mem::forget(buf);
        p
    });
    let ss = StackT { ss_sp: alt_ptr as *mut c_void, ss_flags: 0, ss_size: 64 * 1024 };
    unsafe { sigaltstack(&ss, std::ptr::null_mut()); }
    let mut sa = [0u8; 152];
    let handler = crash_sigsegv_handler as *const () as usize as u64;
    sa[0..8].copy_from_slice(&handler.to_le_bytes());
    let flags: i32 = 4 | 0x0800_0000 | 0x4000_0000; // SA_SIGINFO | SA_ONSTACK | SA_NODEFER (Linux x86_64 glibc sigaction.sa_flags is at offset 136!)
    sa[136..140].copy_from_slice(&flags.to_le_bytes());
    unsafe {
        sigaction(11, sa.as_ptr(), std::ptr::null_mut());
        if std::env::var_os("OBUNTU_MAC_KEEP_CRASH_HANDLER").is_some() {
            sigaction(5, sa.as_ptr(), std::ptr::null_mut()); // SIGTRAP -> Chromium CHECK()/IMMEDIATE_CRASH
            sigaction(4, sa.as_ptr(), std::ptr::null_mut()); // SIGILL  -> ud2 traps
        }
        if std::env::var_os("OBUNTU_MAC_TRACE_ABORT").is_some() {
            // The first backtrace() loads libgcc_s (allocates): do it now, not in the handler.
            extern "C" { fn backtrace(buf: *mut *mut c_void, size: c_int) -> c_int; }
            let mut warm = [std::ptr::null_mut::<c_void>(); 4];
            backtrace(warm.as_mut_ptr(), 4);
            sigaction(6, sa.as_ptr(), std::ptr::null_mut()); // SIGABRT -> dump exact C++ exception caller!
        }
        if let Some(secs) = std::env::var("OBUNTU_MAC_ALARM_SECS").ok().and_then(|s| s.parse::<u32>().ok()) {
            sigaction(14, sa.as_ptr(), std::ptr::null_mut()); // SIGALRM -> dump exact hung RIP + image!
            alarm(secs);
        }
    }
}

const PROT_NONE: i32 = 0;
const PROT_READ: i32 = 1;
const PROT_WRITE: i32 = 2;
const PROT_EXEC: i32 = 4;
const MAP_PRIVATE_ANON: i32 = 0x22;
const MAP_NORESERVE: i32 = 0x4000;
const MAP_FIXED: i32 = 0x10;

#[inline]
fn page_align(n: usize) -> usize {
    (n.max(1) + 4095) & !4095
}

#[derive(Clone, Debug)]
enum ResolvedTarget {
    HostNative { addr: usize, symbol: String },
    GuestX64 { live_addr: usize },
    GuestArm64 { image_id: usize, live_va: u64 },
}

#[derive(Clone)]
struct Arm64SlotTarget {
    symbol: String,
    target: Option<ResolvedTarget>,
}

struct Arm64ImageRuntime {
    image_id: usize,
    guest_base: u64,
    va_start: u64,
    va_end: u64,
    native_text: usize,
    native_len: usize,
    pcmap_base_va: u64,
    pcmap: crate::arm64_cache::PcOffsets,
    got_slots: Vec<Arm64SlotTarget>,
}

static ARM64_REGISTRY: OnceLock<Mutex<Vec<Arm64ImageRuntime>>> = OnceLock::new();
static NEXT_IMAGE_ID: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

#[derive(Clone, Copy)]
enum FastResolvedTarget {
    Missing,
    HostNative { addr: usize, symbol: &'static str },
    GuestX64 { live_addr: usize },
    GuestArm64 { image_id: usize, live_va: u64 },
}

#[derive(Clone, Copy)]
struct FastArm64Slot {
    symbol: &'static str,
    target: FastResolvedTarget,
}

struct FastArm64SlotTable {
    slots: Box<[FastArm64Slot]>,
}

const FAST_ARM64_MAX_IMAGES: usize = 512;
static FAST_ARM64_SLOTS: [std::sync::atomic::AtomicPtr<FastArm64SlotTable>; FAST_ARM64_MAX_IMAGES] =
    [const { std::sync::atomic::AtomicPtr::new(std::ptr::null_mut()) }; FAST_ARM64_MAX_IMAGES];

fn publish_fast_arm64_slots(image_id: usize, got_slots: &[Arm64SlotTarget]) {
    if image_id >= FAST_ARM64_MAX_IMAGES {
        return;
    }
    let slots: Vec<FastArm64Slot> = got_slots
        .iter()
        .map(|s| {
            let sym: &'static str = Box::leak(s.symbol.clone().into_boxed_str());
            let target = match &s.target {
                None => FastResolvedTarget::Missing,
                Some(ResolvedTarget::HostNative { addr, symbol }) => {
                    let tsym: &'static str = if symbol == sym {
                        sym
                    } else {
                        Box::leak(symbol.clone().into_boxed_str())
                    };
                    FastResolvedTarget::HostNative { addr: *addr, symbol: tsym }
                }
                Some(ResolvedTarget::GuestX64 { live_addr }) => FastResolvedTarget::GuestX64 { live_addr: *live_addr },
                Some(ResolvedTarget::GuestArm64 { image_id, live_va }) => {
                    FastResolvedTarget::GuestArm64 { image_id: *image_id, live_va: *live_va }
                }
            };
            FastArm64Slot { symbol: sym, target }
        })
        .collect();
    let tbl = Box::into_raw(Box::new(FastArm64SlotTable { slots: slots.into_boxed_slice() }));
    FAST_ARM64_SLOTS[image_id].store(tbl, std::sync::atomic::Ordering::Release);
}

#[inline]
fn fast_arm64_slot(image_id: usize, import_idx: usize) -> Option<FastArm64Slot> {
    if image_id >= FAST_ARM64_MAX_IMAGES {
        return None;
    }
    let ptr = FAST_ARM64_SLOTS[image_id].load(std::sync::atomic::Ordering::Acquire);
    if ptr.is_null() {
        return None;
    }
    // SAFETY: published tables are immutable and never freed for the process lifetime.
    unsafe { (&*ptr).slots.get(import_idx).copied() }
}

struct FastArm64Range {
    va_start: u64,
    va_end: u64,
    image_id: usize,
    next: *mut FastArm64Range,
}

static FAST_ARM64_RANGES: std::sync::atomic::AtomicPtr<FastArm64Range> =
    std::sync::atomic::AtomicPtr::new(std::ptr::null_mut());

fn publish_fast_arm64_range(va_start: u64, va_end: u64, image_id: usize) {
    use std::sync::atomic::Ordering;
    let node = Box::into_raw(Box::new(FastArm64Range {
        va_start,
        va_end,
        image_id,
        next: FAST_ARM64_RANGES.load(Ordering::Acquire),
    }));
    while let Err(head) = FAST_ARM64_RANGES.compare_exchange(
        unsafe { (*node).next },
        node,
        Ordering::AcqRel,
        Ordering::Acquire,
    ) {
        unsafe { (*node).next = head };
    }
}
static EXEC_PATH_GLOBAL: OnceLock<Mutex<String>> = OnceLock::new();
static LOADED_IMAGE_NAMES: OnceLock<Mutex<Vec<CString>>> = OnceLock::new();
static LOADED_IMAGE_INFO: OnceLock<Mutex<Vec<(String, usize, usize, i64)>>> = OnceLock::new();
/// What was opened, and first of it the library that was asked for.
static DLOPEN_HANDLES: Mutex<BTreeMap<usize, Exports>> = Mutex::new(BTreeMap::new());
static DLOPEN_KEEPALIVE: OnceLock<Mutex<Vec<MappedImage>>> = OnceLock::new();
static MAIN_ARCH_GLOBAL: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
static MAIN_EXEC_HEADER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static OBJC_LOAD_IMAGE_FUNCS: OnceLock<Mutex<Vec<usize>>> = OnceLock::new();
static GUEST_ARGC: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(1);
static GUEST_ARGV: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

pub extern "C" fn swift_command_line_argc() -> i32 {
    GUEST_ARGC.load(std::sync::atomic::Ordering::Acquire)
}

pub extern "C" fn swift_command_line_unsafe_argv() -> *const *const c_char {
    GUEST_ARGV.load(std::sync::atomic::Ordering::Acquire) as *const *const c_char
}

/// Describes a code address as `image unslid_va` (guest Mach-O) or `host symbol+off`.
pub fn describe_pc(pc: u64) -> String {
    if let Ok(imgs) = loaded_img_info().try_lock() {
        for (name, base, span, slide) in imgs.iter() {
            let b = *base as u64;
            if pc >= b && pc < b + (*span as u64) {
                let short = name.rsplit('/').next().unwrap_or(name);
                return format!("{short} unslid_va={:#x}", pc.wrapping_sub(*slide as u64));
            }
        }
    }
    #[repr(C)]
    struct DlInfo {
        fname: *const c_char,
        fbase: *mut c_void,
        sname: *const c_char,
        saddr: *mut c_void,
    }
    extern "C" {
        fn dladdr(addr: *const c_void, info: *mut DlInfo) -> c_int;
    }
    let mut info = DlInfo { fname: std::ptr::null(), fbase: std::ptr::null_mut(), sname: std::ptr::null(), saddr: std::ptr::null_mut() };
    if unsafe { dladdr(pc as *const c_void, &mut info) } != 0 && !info.sname.is_null() {
        let sym = unsafe { std::ffi::CStr::from_ptr(info.sname) }.to_string_lossy();
        return format!("{sym}+{:#x}", pc.wrapping_sub(info.saddr as u64));
    }
    format!("{pc:#x}")
}

pub fn dump_guest_frames(tag: &str, mut fp: u64) {
    eprintln!("[obuntu-mac-aot] {tag}:");
    for depth in 1..=10 {
        if fp < 0x1000 || (fp & 7) != 0 { break; }
        let ret = unsafe { *((fp + 8) as *const u64) };
        let next = unsafe { *(fp as *const u64) };
        if ret == 0 { break; }
        if let Ok(imgs) = loaded_img_info().try_lock() {
            for (name, base, span, slide) in imgs.iter() {
                let b = *base as u64;
                if ret >= b && ret < b + (*span as u64) {
                    let unslid = ret.wrapping_sub(*slide as u64);
                    eprintln!("[obuntu-mac-aot]   #{depth}: {name} unslid_va={unslid:#018x}");
                }
            }
        }
        if next <= fp || next - fp > 1024 * 1024 { break; }
        fp = next;
    }
}

static UNRESOLVED_SLOTS: OnceLock<Mutex<HashMap<u64, String>>> = OnceLock::new();

fn import_name(slot: usize) -> Option<String> {
    unresolved_slots().lock().unwrap().get(&(slot as u64)).cloned()
}

fn unresolved_slots() -> &'static Mutex<HashMap<u64, String>> {
    UNRESOLVED_SLOTS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn loaded_img_info() -> &'static Mutex<Vec<(String, usize, usize, i64)>> {
    LOADED_IMAGE_INFO.get_or_init(|| Mutex::new(Vec::new()))
}

fn global_exports() -> &'static Mutex<Exports> {
    static ALL: Mutex<Exports> = Mutex::new(Exports::new());
    &ALL
}
fn target_of(l: &Library, at: usize) -> ResolvedTarget {
    match l.arch {
        Arch::X86_64 => ResolvedTarget::GuestX64 { live_addr: at },
        Arch::Arm64 => ResolvedTarget::GuestArm64 { image_id: l.image, live_va: at as u64 },
    }
}
fn exported(all: &Exports, name: &str) -> Option<ResolvedTarget> {
    all.find(name).map(|(l, at)| target_of(l, at))
}

/// Every image that is loaded, by its path.
fn loaded_at() -> &'static Mutex<HashSet<PathBuf>> {
    static ALL: OnceLock<Mutex<HashSet<PathBuf>>> = OnceLock::new();
    ALL.get_or_init(Default::default)
}
/// The program's own folder and where it says its libraries are, which hold for what it loads
/// later too.
fn main_places() -> &'static Mutex<(PathBuf, Vec<String>)> {
    static PLACES: OnceLock<Mutex<(PathBuf, Vec<String>)>> = OnceLock::new();
    PLACES.get_or_init(Default::default)
}

/// One thread loads at a time, and what begins as a library is loaded may load more. Another that
/// wants the same library waits until it is all there and has begun, as with dyld.
struct Loading;
static LOADING: (Mutex<(Option<std::thread::ThreadId>, u32)>, std::sync::Condvar) = (Mutex::new((None, 0)), std::sync::Condvar::new());
impl Loading {
    fn begin() -> Loading {
        let me = std::thread::current().id();
        let mut now = LOADING.0.lock().unwrap_or_else(|e| e.into_inner());
        while now.0.is_some_and(|t| t != me) {
            now = LOADING.1.wait(now).unwrap_or_else(|e| e.into_inner());
        }
        *now = (Some(me), now.1 + 1);
        Loading
    }
}
impl Drop for Loading {
    fn drop(&mut self) {
        let mut now = LOADING.0.lock().unwrap_or_else(|e| e.into_inner());
        now.1 -= 1;
        if now.1 == 0 {
            now.0 = None;
            LOADING.1.notify_one();
        }
    }
}

/// Dynamically load a Mach-O `.so`/`.dylib`/bundle at runtime via `dlopen(path, mode)`
/// (e.g., Blender's embedded Python `math.cpython-311-darwin.so`, `numpy`, Cycles, AudioUnits).
///
/// One thread loads at a time, and what it loads may load more: another that wants the same
/// waits until that is ready to be used, as with dyld.
pub fn dlopen_macho_image(path: &Path) -> Option<usize> {
    let canon = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let ready = || opened().lock().unwrap().get(&canon).copied();
    ready().or_else(|| {
        let _turn = Loading::begin();
        ready().or_else(|| load_image(&canon))
    })
}
/// Whether a library is loaded already.
pub fn is_loaded(path: &Path) -> bool {
    let canon = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    opened().lock().unwrap().contains_key(&canon) || loaded_at().lock().unwrap().contains(&canon)
}
/// The handles of all that was opened and is ready.
fn opened() -> &'static Mutex<HashMap<PathBuf, usize>> {
    static ALL: OnceLock<Mutex<HashMap<PathBuf, usize>>> = OnceLock::new();
    ALL.get_or_init(Default::default)
}
fn load_image(canon: &Path) -> Option<usize> {
    let canon = canon.to_path_buf();
    let path = canon.as_path();
    // A library the program was started with, or that came with another, is there already.
    let there = loaded_at().lock().unwrap().contains(&canon);
    // Looked at where it is: a browser's library is hundreds of megabytes.
    let file = MmapFile::open(&canon).ok()?;
    let raw = file.as_slice();
    if raw.len() < 4 {
        return None;
    }
    let m = u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]);
    let is_macho = m == 0xfeed_facf || m == 0xfeed_face || m == 0xbeba_feca || m == 0xcafe_babe;
    if !is_macho {
        return None;
    }
    let pref = match MAIN_ARCH_GLOBAL.load(std::sync::atomic::Ordering::Relaxed) {
        1 => ArchPreference::Arm64,
        2 => ArchPreference::X86_64,
        _ => ArchPreference::Auto,
    };
    if there {
        let mut own = Exports::new();
        let l = global_exports().lock().unwrap().at(&canon).cloned()?;
        own.share(l);
        // Handles count from here by their images; those without a new one count down.
        static ALREADY: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0x4f42_444c_0000_ffff);
        let handle = ALREADY.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
        DLOPEN_HANDLES.lock().unwrap().insert(handle, own);
        opened().lock().unwrap().insert(canon.clone(), handle);
        return Some(handle);
    }
    let (main_dir, main_rpaths) = main_places().lock().unwrap().clone();
    let tel = TelemetrySink::new();
    // Never clone the 150k+ global_exports table! Only track newly loaded exports here and query global_exports by ref.
    let mut loader = RecursiveLinker {
        pref,
        exec_dir: main_dir,
        search_dirs: Vec::new(),
        rpaths: main_rpaths,
        visited: HashSet::new(),
        images: Vec::new(),
        exports: Exports::new(),
        telemetry: &tel,
    };
    loader.load_recursive(&canon).ok()?;
    {
        let gexp = global_exports().lock().unwrap();
        for img in &mut loader.images {
            for r in &img.rebases {
                let live_addr = r.address.wrapping_add(img.slide as u64);
                let live_target = prelinked::moved(r.target_va, img.slide as u64);
                if in_image_bounds(img, live_addr) {
                    unsafe { std::ptr::write_unaligned(live_addr as *mut u64, live_target); }
                }
            }
            for b in &img.binds {
                let slot_addr = b.address.wrapping_add(img.slide as u64);
                let target = exported(&loader.exports, &b.symbol)
                    .or_else(|| exported(&gexp, &b.symbol))
                    .or_else(|| {
                        abi_host::resolve_symbol(&b.symbol).map(|addr| ResolvedTarget::HostNative {
                            addr,
                            symbol: b.symbol.clone(),
                        })
                    });
                if let Some(target) = target {
                    if in_image_bounds(img, slot_addr) {
                        let raw_val = match &target {
                            ResolvedTarget::HostNative { addr, .. } => (*addr as u64).wrapping_add(b.addend as u64),
                            ResolvedTarget::GuestX64 { live_addr } => (*live_addr as u64).wrapping_add(b.addend as u64),
                            ResolvedTarget::GuestArm64 { live_va, .. } => live_va.wrapping_add(b.addend as u64),
                        };
                        unsafe { std::ptr::write_unaligned(slot_addr as *mut u64, raw_val); }
                    }
                } else {
                    if in_image_bounds(img, slot_addr) {
                        unsafe { std::ptr::write_unaligned(slot_addr as *mut u64, 0); }
                    }
                    obuntu_abi_swift::metadata::set_import_name_lookup(import_name);
                    unresolved_slots().lock().unwrap().insert(slot_addr, b.symbol.clone());
                    if std::env::var_os("OBUNTU_MAC_TRACE_UNRESOLVED").is_some() {
                        eprintln!("[link] unresolved {} ({})", b.symbol, path.file_name().map(|n| n.to_string_lossy()).unwrap_or_default());
                    }
                }
            }
            if img.arch == Arch::Arm64 {
                for entry in &mut img.arm64_got_slots {
                    if entry.target.is_none() {
                        entry.target = resolve_linked_symbol(&entry.symbol, &loader.exports)
                            .or_else(|| resolve_linked_symbol(&entry.symbol, &gexp));
                    }
                }
                let mut reg = arm64_reg().lock().unwrap();
                if let Some(rt) = reg.iter_mut().find(|r| r.image_id == img.image_id) {
                    rt.got_slots = img.arm64_got_slots.clone();
                }
                drop(reg);
                publish_fast_arm64_slots(img.image_id, &img.arm64_got_slots);
            }
            let img_path_str = img.path.display().to_string();
            obuntu_abi_foundation::system::register_image_range(
                img.base_ptr as usize,
                img.base_ptr as usize + img.span_size,
                &img_path_str,
            );
            loaded_img_info().lock().unwrap().push((
                img_path_str,
                img.base_ptr as usize,
                img.span_size,
                img.slide,
            ));
            if let Some((tlv_va, tlv_sz)) = img.thread_vars {
                let mut key = 0u32;
                unsafe { pthread_key_create(&mut key, std::ptr::null()); }
                let live_init = img.tlv_data_va
                    .filter(|&(va, len)| len > 0 && in_image_bounds(img, va.wrapping_add(img.slide as u64)))
                    .map(|(va, len)| unsafe {
                        std::slice::from_raw_parts(va.wrapping_add(img.slide as u64) as *const u8, len).to_vec()
                    })
                    .unwrap_or_else(|| img.tlv_init_data.clone());
                obuntu_abi_darwin::posix::register_tlv_template(key, img.tlv_template_size, live_init);
                let live_tlv = tlv_va.wrapping_add(img.slide as u64);
                let count = (tlv_sz / 24) as usize;
                let get_addr = obuntu_abi_darwin::posix::darwin_tlv_get_addr as *const () as usize as u64;
                for i in 0..count {
                    let desc = (live_tlv + (i * 24) as u64) as *mut u64;
                    if in_image_bounds(img, desc as u64) {
                        unsafe {
                            *desc = get_addr;
                            *desc.add(1) = key as u64;
                        }
                    }
                }
            }
            if !img.objc_sections.is_empty() {
                let lo = img.base_ptr as usize;
                let hi = lo + img.span_size;
                obuntu_abi_objc::introspection::register_image_path(lo, hi, &img.path.display().to_string());
                let _ = obuntu_abi_objc::macho_init::register_macho_objc_sections(lo, hi, &img.objc_sections);
            }
            notify_objc_load_image_funcs(img.base_ptr as usize);
            if img.arch == Arch::X86_64 {
                if let Ok(spec) = std::env::var("OBUNTU_MAC_BREAK_VA") {
                    for entry in spec.split(',') {
                        if let Some((pat, hex_va)) = entry.split_once(':') {
                            if img.path.to_string_lossy().contains(pat) {
                                let hex = hex_va.trim().trim_start_matches("0x").trim_start_matches("0X");
                                if let Ok(va) = u64::from_str_radix(hex, 16) {
                                    let addr = (img.base_ptr as u64).wrapping_add(va);
                                    if in_image_bounds(img, addr) {
                                        unsafe { *(addr as *mut u8) = 0xcc; }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            if let Some((start, len)) = img.text_seg_range {
                let prot = if img.arch == Arch::X86_64 { PROT_READ | PROT_EXEC } else { PROT_READ };
                unsafe { mprotect(start as *mut u8, len, prot); }
            }
            crate::unwind_mac::register_sections(img.arch, img.base_ptr as u64, img.span_size, img.unwind_info, img.eh_frame);
            // Done with: a browser has a million of these.
            img.let_go_of_tables();
        }
    }
    for img in &loader.images {
        if img.arch == Arch::X86_64 {
            for &(sec_va, sec_sz) in &img.mod_init_spans {
                let count = (sec_sz / 8) as usize;
                let live = sec_va.wrapping_add(img.slide as u64);
                for i in 0..count {
                    let fn_ptr = unsafe { std::ptr::read_unaligned((live + (i * 8) as u64) as *const usize) };
                    if fn_ptr != 0 {
                        let init: extern "C" fn(c_int, *const *const c_char, *const *const c_char, *const *const c_char) =
                            unsafe { std::mem::transmute(fn_ptr) };
                        init(0, std::ptr::null(), std::ptr::null(), std::ptr::null());
                    }
                }
            }
            for &(sec_va, sec_sz) in &img.init_offset_spans {
                let count = (sec_sz / 4) as usize;
                let live = sec_va.wrapping_add(img.slide as u64);
                for i in 0..count {
                    let rel = unsafe { std::ptr::read_unaligned((live + (i * 4) as u64) as *const u32) } as usize;
                    if rel != 0 {
                        let fn_ptr = (img.base_ptr as usize).wrapping_add(rel);
                        let init: extern "C" fn(c_int, *const *const c_char, *const *const c_char, *const *const c_char) =
                            unsafe { std::mem::transmute(fn_ptr) };
                        init(0, std::ptr::null(), std::ptr::null(), std::ptr::null());
                    }
                }
            }
        }
    }
    for img in loader.images.iter().filter(|i| i.arch == Arch::Arm64) {
        let at = |va: u64| va.wrapping_add(img.slide as u64);
        // SAFETY: tables of the image just loaded.
        let pointers = img.mod_init_spans.iter().flat_map(|&(va, size)| (0..size / 8).map(move |i| unsafe { *((at(va) + i * 8) as *const u64) }));
        let offsets = img.init_offset_spans.iter().flat_map(|&(va, size)| {
            (0..size / 4).map(move |i| unsafe { *((at(va) + i * 4) as *const u32) } as u64).filter(|&o| o != 0).map(|o| img.base_ptr as u64 + o)
        });
        for f in pointers.chain(offsets).filter(|&f| f != 0) {
            obuntu_abi_darwin::guest_call::call_c(f as usize, &[0, 0, 0, 0]);
        }
    }
    global_exports().lock().unwrap().add_all(&loader.exports);
    let mut own = Exports::new();
    let asked = loader.exports.at(&canon).cloned();
    asked.into_iter().chain(loader.exports.all().iter().filter(|l| l.path != canon).cloned()).for_each(|l| own.share(l));
    let mut keep = DLOPEN_KEEPALIVE.get_or_init(|| Mutex::new(Vec::new())).lock().unwrap();
    let handle = 0x4f42_444c_0001_0000usize + keep.len() + 1;
    keep.extend(loader.images);
    DLOPEN_HANDLES.lock().unwrap().insert(handle, own);
    opened().lock().unwrap().insert(canon.clone(), handle);
    Some(handle)
}

pub fn dlsym_macho_handle(handle: usize, sym: &str) -> Option<usize> {
    let names = [&format!("_{sym}"), sym];
    let own = DLOPEN_HANDLES.lock().unwrap().get(&handle).cloned().unwrap_or_default();
    let in_own = names.iter().find_map(|n| Some(own.find(n)?.1));
    in_own.or_else(|| names.iter().find_map(|n| own.all().first()?.symbol(n))).or_else(|| {
        let all = global_exports().lock().unwrap();
        names.iter().find_map(|n| Some(all.find(n)?.1))
    })
}

fn arm64_reg() -> &'static Mutex<Vec<Arm64ImageRuntime>> {
    ARM64_REGISTRY.get_or_init(|| Mutex::new(Vec::new()))
}

fn arm64_tables_of() -> &'static Mutex<Vec<crate::arm64_unwind::Tables>> {
    static ALL: OnceLock<Mutex<Vec<crate::arm64_unwind::Tables>>> = OnceLock::new();
    ALL.get_or_init(Default::default)
}

/// What describes the frames of the arm64 image that `pc` is in.
pub(crate) fn arm64_tables(pc: u64) -> Option<crate::arm64_unwind::Tables> {
    arm64_tables_of().lock().unwrap().iter().find(|t| (t.base..t.end).contains(&pc)).copied()
}

/// O(1) direct index lookup into a zero-copy 4-byte-stride ARM64 `u32` offset table.
#[inline(always)]
fn pcmap_lookup(base_va: u64, table: &[u32], target_va: u64) -> Option<u32> {
    let diff = target_va.checked_sub(base_va)?;
    if (diff & 3) != 0 {
        return None;
    }
    table.get((diff >> 2) as usize).copied()
}

/// Makes the image that `pc` is in the one `ctx` runs; gives back the translated code for `pc`.
pub(crate) fn select_arm64_image(ctx: &mut Arm64Context, pc: u64) -> Option<u64> {
    let reg = arm64_reg().lock().unwrap();
    let Some(r) = reg.iter().find(|r| (r.va_start..r.va_end).contains(&pc)) else {
        drop(reg);
        return crate::arm64_jit::select(ctx, pc);
    };
    let off = pcmap_lookup(r.pcmap_base_va, r.pcmap.as_slice(), pc)?;
    ctx.guest_base = r.guest_base;
    ctx.native_text = r.native_text as u64;
    ctx.pcmap_ptr = r.pcmap.as_ptr() as u64;
    ctx.pcmap_len = r.pcmap.len() as u64;
    ctx.pcmap_base_va = r.pcmap_base_va;
    ctx.got_ptr = r.image_id as u64;
    Some((r.native_text + off as usize) as u64)
}

/// Which arm64 instruction translated code is at, and whether it is at its start.
pub(crate) fn arm64_pc(native: u64) -> Option<(u64, bool)> {
    let reg = arm64_reg().try_lock().ok()?;
    let Some(r) = reg.iter().find(|r| (r.native_text as u64..(r.native_text + r.native_len) as u64).contains(&native)) else {
        return crate::arm64_jit::pc(native);
    };
    let off = (native - r.native_text as u64) as u32;
    let table = r.pcmap.as_slice();
    let i = table.partition_point(|&o| o <= off).checked_sub(1)?;
    Some((r.pcmap_base_va.wrapping_add((i as u64) * 4), table[i] == off))
}

/// Calls an arm64 function on a stack of the program's.
pub(crate) fn run_arm64_on(function: usize, whole: &[u64], sp: u64) {
    let Some(image) = arm64_image_of(function as u64) else { return };
    let mut ctx = arm64_context();
    ctx.x[31] = sp;
    ctx.x[..whole.len()].copy_from_slice(whole);
    drop(call_arm64_in_image(&mut ctx, image, function as u64));
}

/// Registers for a new stretch of arm64 code.
fn arm64_context() -> Arm64Context {
    Arm64Context {
        svc_dispatch: xnu_syscall::dispatch_arm64_svc as *const () as usize as u64,
        abi_call: linker_arm64_abi_call as *const () as usize as u64,
        ibr_dispatch: linker_arm64_ibr_dispatch as *const () as usize as u64,
        simd_exec: obuntu_aot_arm64::simd_exec::obuntu_a64_simd_exec as *const () as usize as u64,
        ..Default::default()
    }
}

/// Calls an arm64 function with these registers, whole numbers past the eighth on the stack.
pub(crate) fn call_arm64_ext(
    function: u64,
    whole: &[u64],
    real: &[[u64; 2]; 8],
    indirect_x8: u64,
    self_x20: u64,
    error_x21: u64,
    async_x22: u64,
) -> Option<([u64; 4], [[u64; 2]; 4], u64)> {
    let image = arm64_image_of(function)?;
    let stack = GuestStack::take();
    let mut ctx = Arm64Context::default();
    ctx.x[31] = with_the_rest(stack.top(), whole);
    ctx.x[..whole.len().min(8)].copy_from_slice(&whole[..whole.len().min(8)]);
    ctx.x[8] = indirect_x8;
    ctx.x[20] = self_x20;
    ctx.x[21] = error_x21;
    ctx.x[22] = async_x22;
    ctx.v[..8].copy_from_slice(real);
    ctx.svc_dispatch = xnu_syscall::dispatch_arm64_svc as *const () as usize as u64;
    ctx.abi_call = linker_arm64_abi_call as *const () as usize as u64;
    ctx.ibr_dispatch = linker_arm64_ibr_dispatch as *const () as usize as u64;
    ctx.simd_exec = obuntu_aot_arm64::simd_exec::obuntu_a64_simd_exec as *const () as usize as u64;
    call_arm64_in_image(&mut ctx, image, function).ok()?;
    Some((
        [ctx.x[0], ctx.x[1], ctx.x[2], ctx.x[3]],
        [ctx.v[0], ctx.v[1], ctx.v[2], ctx.v[3]],
        ctx.x[21],
    ))
}

/// Exported dyld API: `_NSGetExecutablePath(buf, bufsize)`.
pub extern "C" fn dyld_ns_get_executable_path(buf: *mut c_char, bufsize: *mut u32) -> c_int {
    if bufsize.is_null() {
        return -1;
    }
    let path = EXEC_PATH_GLOBAL
        .get()
        .and_then(|m| m.lock().ok())
        .map(|s| s.clone())
        .unwrap_or_else(|| "/usr/bin/obuntu-mac-aot".into());
    let need = (path.len() + 1) as u32;
    let avail = unsafe { *bufsize };
    if avail < need || buf.is_null() {
        unsafe { *bufsize = need; }
        return -1;
    }
    unsafe {
        std::ptr::copy_nonoverlapping(path.as_ptr(), buf as *mut u8, path.len());
        *buf.add(path.len()) = 0;
    }
    0
}

/// `dladdr` for guest images: the containing image's path and header, and the nearest
/// exported symbol at or below `addr` in that image.
pub fn guest_dladdr(addr: usize) -> Option<(*const c_char, usize, *const c_char, usize)> {
    let (name, base, span) = {
        let imgs = loaded_img_info().lock().ok()?;
        imgs.iter().find(|(_, b, s, _)| addr >= *b && addr < b + s).map(|(n, b, s, _)| (n.clone(), *b, *s))?
    };
    static NAMES: OnceLock<Mutex<HashMap<String, CString>>> = OnceLock::new();
    let fname = {
        let mut m = NAMES.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap();
        m.entry(name.clone()).or_insert_with(|| CString::new(name).unwrap_or_default()).as_ptr()
    };
    let near = global_exports().lock().unwrap().nearest(base, addr).filter(|n| n.0 < base + span);
    let (saddr, sname) = near.map_or((0, std::ptr::null()), |(at, name)| (at, name.as_ptr()));
    Some((fname, base, sname, saddr))
}

/// Directory of the main executable (`@executable_path`).
pub fn main_executable_dir() -> Option<PathBuf> {
    let p = EXEC_PATH_GLOBAL.get()?.lock().ok()?.clone();
    Path::new(&p).parent().map(|d| d.to_path_buf())
}

pub extern "C" fn dyld_image_count() -> u32 {
    LOADED_IMAGE_NAMES
        .get()
        .and_then(|m| m.lock().ok())
        .map(|v| v.len() as u32)
        .unwrap_or(1)
}

pub extern "C" fn dyld_get_image_name(idx: u32) -> *const c_char {
    LOADED_IMAGE_NAMES
        .get()
        .and_then(|m| m.lock().ok())
        .and_then(|v| v.get(idx as usize).map(|s| s.as_ptr()))
        .unwrap_or(std::ptr::null())
}

pub extern "C" fn dyld_get_image_header(idx: u32) -> *const c_void {
    loaded_img_info()
        .lock()
        .ok()
        .and_then(|v| v.get(idx as usize).map(|x| x.1 as *const c_void))
        .unwrap_or(std::ptr::null())
}

pub extern "C" fn dyld_get_image_vmaddr_slide(idx: u32) -> isize {
    loaded_img_info()
        .lock()
        .ok()
        .and_then(|v| v.get(idx as usize).map(|x| x.3 as isize))
        .unwrap_or(0)
}

pub extern "C" fn dyld_register_func_for_add_image(cb: Option<extern "C" fn(*const c_void, isize)>) {
    if let Some(f) = cb {
        let snap: Vec<(usize, i64)> = loaded_img_info()
            .lock()
            .map(|v| v.iter().map(|x| (x.1, x.3)).collect())
            .unwrap_or_default();
        for (base, slide) in snap {
            f(base as *const c_void, slide as isize);
        }
    }
}

pub extern "C" fn dyld_register_func_for_remove_image(_cb: *const c_void) {}

pub extern "C" fn dyld_ns_get_mach_execute_header() -> *const c_void {
    let h = MAIN_EXEC_HEADER.load(std::sync::atomic::Ordering::Acquire);
    if h != 0 {
        return h as *const c_void;
    }
    dyld_get_image_header(0)
}

pub extern "C" fn dyld_is_objc_constant(addr: *const c_void) -> bool {
    let a = addr as usize;
    if a < 0x1000 {
        return false;
    }
    loaded_img_info()
        .lock()
        .ok()
        .map(|imgs| imgs.iter().any(|(_, base, span, _)| a >= *base && a < base.saturating_add(*span)))
        .unwrap_or(false)
}

pub extern "C" fn objc_add_load_image_func(cb: *const c_void) {
    let f = cb as usize;
    if f < 0x1000 {
        return;
    }
    {
        let mut funcs = OBJC_LOAD_IMAGE_FUNCS.get_or_init(|| Mutex::new(Vec::new())).lock().unwrap();
        if !funcs.contains(&f) {
            funcs.push(f);
        }
    }
    let headers: Vec<usize> = loaded_img_info()
        .lock()
        .map(|v| v.iter().map(|x| x.1).collect())
        .unwrap_or_default();
    for mh in headers {
        let _ = obuntu_abi_darwin::guest_call::call_c(f, &[mh as u64]);
    }
}

fn notify_objc_load_image_funcs(mh: usize) {
    if mh < 0x1000 {
        return;
    }
    let funcs: Vec<usize> = OBJC_LOAD_IMAGE_FUNCS
        .get()
        .and_then(|m| m.lock().ok())
        .map(|v| v.clone())
        .unwrap_or_default();
    for f in funcs {
        let _ = obuntu_abi_darwin::guest_call::call_c(f, &[mh as u64]);
    }
}

fn adopt_external_swift_stdlib() {
    #[cfg(target_arch = "x86_64")]
    {
        let gexp = global_exports().lock().unwrap();
        obuntu_abi_swift::stdlib::adopt_external_stdlib(|sym| {
            gexp.find(sym).map(|(_, at)| at as u64)
        });
    }
}

struct MappedImage {
    image_id: usize,
    path: PathBuf,
    arch: Arch,
    base_ptr: *mut u8,
    span_size: usize,
    slide: i64,
    entry_va: Option<u64>,
    /// Its start is given as registers (`LC_UNIXTHREAD`) and not as a `main`.
    starts_on_stack: bool,
    text_seg_range: Option<(usize, usize)>,
    unwind_info: Option<(u64, usize)>,
    eh_frame: Option<(u64, usize)>,
    objc_sections: Vec<obuntu_abi_objc::macho_init::MachoSection>,
    mod_init_spans: Vec<(u64, u64)>,
    init_offset_spans: Vec<(u64, u64)>,
    thread_vars: Option<(u64, u64)>,
    tlv_data_va: Option<(u64, usize)>,
    tlv_template_size: usize,
    tlv_init_data: Vec<u8>,
    has_raw_x64_syscalls: bool,
    arm64_native_ptr: *mut u8,
    arm64_native_len: usize,
    arm64_got_slots: Vec<Arm64SlotTarget>,
    binds: Vec<obuntu_macho::BindEntry>,
    rebases: Vec<obuntu_macho::RebaseEntry>,
    sym_to_slot: HashMap<String, u32>,
}

unsafe impl Send for MappedImage {}

impl Drop for MappedImage {
    fn drop(&mut self) {
        unsafe {
            if !self.base_ptr.is_null() && self.span_size > 0 {
                munmap(self.base_ptr, self.span_size);
            }
            if !self.arm64_native_ptr.is_null() && self.arm64_native_len > 0 {
                munmap(self.arm64_native_ptr, self.arm64_native_len);
            }
        }
    }
}

pub struct LinkedProgram {
    pub arch: Arch,
    pub main_path: PathBuf,
    pub loaded_images: usize,
    pub total_binds_resolved: usize,
    pub total_binds_unresolved: usize,
    pub unresolved_symbols: Vec<String>,
    pub rebases_applied: usize,
    pub load_ms: f64,
    images: Vec<MappedImage>,
    main_idx: usize,
}

/// Recursively load, AOT-translate (for arm64) or pre-bind (for x86_64), link, rebase,
/// and initialize a Mach-O executable and all of its non-system dylib dependencies.
pub fn load_macho_program(
    main_path: &Path,
    pref: ArchPreference,
    extra_search_dirs: &[PathBuf],
    telemetry: &TelemetrySink,
) -> Result<LinkedProgram, String> {
    let t_all = telemetry.start_phase("linker", "load_macho_program");

    // Reset ARM64 image registry for this execution session
    arm64_reg().lock().unwrap().clear();
    let exec_str = main_path.to_string_lossy().into_owned();
    *EXEC_PATH_GLOBAL.get_or_init(|| Mutex::new(String::new())).lock().unwrap() = exec_str;
    obuntu_abi_foundation::system::set_main_bundle_executable(main_path);
    obuntu_abi_darwin::cf::set_cf_main_bundle_executable(main_path);
    LOADED_IMAGE_NAMES.get_or_init(|| Mutex::new(Vec::new())).lock().unwrap().clear();
    OBJC_LOAD_IMAGE_FUNCS.get_or_init(|| Mutex::new(Vec::new())).lock().unwrap().clear();
    MAIN_EXEC_HEADER.store(0, std::sync::atomic::Ordering::Release);
    loaded_at().lock().unwrap().clear();

    let mut loader = RecursiveLinker {
        pref,
        exec_dir: main_path.parent().unwrap_or(Path::new(".")).to_path_buf(),
        search_dirs: extra_search_dirs.to_vec(),
        rpaths: Vec::new(),
        visited: HashSet::new(),
        images: Vec::new(),
        exports: Exports::new(),
        telemetry,
    };

    // Add standard sibling lib/Frameworks dirs relative to the executable
    if let Some(parent) = loader.exec_dir.parent() {
        let lib_dir = parent.join("lib");
        if lib_dir.is_dir() {
            loader.search_dirs.push(lib_dir);
        }
        let fw_dir = parent.join("Frameworks");
        if fw_dir.is_dir() {
            loader.search_dirs.push(fw_dir);
        }
        // Auto-discover sibling Homebrew Cellar / Obuntu staging dependencies (`.../staging/<pkg>/<ver>/bin/<exe>`)
        if let Some(cellar) = parent.parent().and_then(|p| p.parent()) {
            let cname = cellar.file_name().and_then(|s| s.to_str()).unwrap_or("");
            if (cname == "staging" || cname == "Cellar") && cellar.is_dir() {
                loader.search_dirs.push(cellar.to_path_buf());
            }
        }
    }

    let main_idx = loader.load_recursive(main_path)?;
    *main_places().lock().unwrap() = (loader.exec_dir.clone(), loader.rpaths.clone());
    MAIN_EXEC_HEADER.store(loader.images[main_idx].base_ptr as usize, std::sync::atomic::Ordering::Release);
    let arch = loader.images[main_idx].arch;
    MAIN_ARCH_GLOBAL.store(if arch == Arch::Arm64 { 1 } else { 2 }, std::sync::atomic::Ordering::Relaxed);
    {
        let mut info = loaded_img_info().lock().unwrap();
        info.clear();
        let trace = std::env::var_os("OBUNTU_MAC_TRACE_IMAGES").is_some();
        for img in &loader.images {
            if trace {
                eprintln!(
                    "[image] {:#x}-{:#x} slide={:#x} {}",
                    img.base_ptr as usize,
                    img.base_ptr as usize + img.span_size,
                    img.slide,
                    img.path.display()
                );
            }
            info.push((img.path.display().to_string(), img.base_ptr as usize, img.span_size, img.slide));
        }
        let mut gexp = global_exports().lock().unwrap();
        *gexp = loader.exports.clone();
    }

    // Bind, rebase, TLV-init, and lock down W^X across all images (bottom-up: deps first!)
    let mut total_resolved = 0usize;
    let mut total_unresolved = 0usize;
    let mut unresolved_set = HashSet::<String>::new();
    let mut rebases_applied = 0usize;

    // Images ask for much the same names.
    let mut known: HashMap<String, Option<ResolvedTarget>> = HashMap::new();
    for img in &mut loader.images {
        // 1. Apply internal pointer rebases
        for r in &img.rebases {
            let live_addr = r.address.wrapping_add(img.slide as u64);
            let live_target = prelinked::moved(r.target_va, img.slide as u64);
            if in_image_bounds(img, live_addr) {
                unsafe { std::ptr::write_unaligned(live_addr as *mut u64, live_target); }
                rebases_applied += 1;
            }
        }

        // 2. Resolve and write all symbol binds (data/GOT slots + ARM64 slot table)
        for b in &img.binds {
            let resolved = match known.get(&b.symbol) {
                Some(k) => k.clone(),
                None => {
                    let new = resolve_linked_symbol(&b.symbol, &loader.exports);
                    // What is not there yet may be made by looking for another.
                    if new.is_some() {
                        known.insert(b.symbol.clone(), new.clone());
                    }
                    new
                }
            };
            if let Some(ref target) = resolved {
                let raw_val: u64 = match target {
                    ResolvedTarget::HostNative { addr, .. } => (*addr as isize).wrapping_add(b.addend as isize) as u64,
                    ResolvedTarget::GuestX64 { live_addr } => (*live_addr as isize).wrapping_add(b.addend as isize) as u64,
                    ResolvedTarget::GuestArm64 { live_va, .. } => live_va.wrapping_add(b.addend as u64),
                };
                let slot_addr = b.address.wrapping_add(img.slide as u64);
                if in_image_bounds(img, slot_addr) {
                    unsafe { std::ptr::write_unaligned(slot_addr as *mut u64, raw_val); }
                }
                if let Some(&slot_idx) = img.sym_to_slot.get(&b.symbol) {
                    if let Some(entry) = img.arm64_got_slots.get_mut(slot_idx as usize) {
                        entry.target = Some(target.clone());
                    }
                }
                telemetry.record_abi_hit(&b.symbol);
                total_resolved += 1;
            } else {
                let slot_addr = b.address.wrapping_add(img.slide as u64);
                // Never the raw link entry: nothing would tell it from an address.
                if in_image_bounds(img, slot_addr) {
                    unsafe { std::ptr::write_unaligned(slot_addr as *mut u64, 0); }
                }
                obuntu_abi_swift::metadata::set_import_name_lookup(import_name);
                unresolved_slots().lock().unwrap().insert(slot_addr, b.symbol.clone());
                if std::env::var_os("OBUNTU_MAC_TRACE_UNRESOLVED").is_some() && !unresolved_set.contains(&b.symbol) {
                    eprintln!("[link] unresolved {} ({})", b.symbol, img.path.file_name().map(|n| n.to_string_lossy()).unwrap_or_default());
                }
                telemetry.record_abi_miss(&b.symbol);
                total_unresolved += 1;
                unresolved_set.insert(b.symbol.clone());
            }
        }
        // Also populate any stub-only ARM64 slots
        for entry in &mut img.arm64_got_slots {
            if entry.target.is_none() {
                if let Some(target) = resolve_linked_symbol(&entry.symbol, &loader.exports) {
                    entry.target = Some(target);
                }
            }
        }

        // Sync finalized ARM64 GOT slots into the global runtime registry & lock-free dispatch table
        if img.arch == Arch::Arm64 {
            let mut reg = arm64_reg().lock().unwrap();
            if let Some(rt) = reg.iter_mut().find(|r| r.image_id == img.image_id) {
                rt.got_slots = img.arm64_got_slots.clone();
            }
            drop(reg);
            publish_fast_arm64_slots(img.image_id, &img.arm64_got_slots);
        }

        // 3. Initialize Darwin TLV (`__thread_vars`) descriptors with exact `__thread_data + __thread_bss` template
        if let Some((tlv_va, tlv_sz)) = img.thread_vars {
            let mut key = 0u32;
            unsafe { pthread_key_create(&mut key, std::ptr::null()); }
            let live_init = img.tlv_data_va
                .filter(|&(va, len)| len > 0 && in_image_bounds(img, va.wrapping_add(img.slide as u64)))
                .map(|(va, len)| unsafe {
                    std::slice::from_raw_parts(va.wrapping_add(img.slide as u64) as *const u8, len).to_vec()
                })
                .unwrap_or_else(|| img.tlv_init_data.clone());
            obuntu_abi_darwin::posix::register_tlv_template(key, img.tlv_template_size, live_init);
            let count = (tlv_sz / 24) as usize;
            let live = tlv_va.wrapping_add(img.slide as u64);
            for i in 0..count {
                let d_addr = live + (i * 24) as u64;
                if in_image_bounds(img, d_addr) {
                    unsafe {
                        let d = &mut *(d_addr as *mut TlvDescriptor);
                        d.thunk = darwin_tlv_get_addr as *const () as usize;
                        d.key = key as usize;
                    }
                }
            }
        }

        // 4. Register Objective-C 2.0 metadata sections (__objc_selrefs, __objc_classlist, __objc_catlist, __objc_protolist)
        let lo = img.base_ptr as usize;
        let hi = lo + img.span_size;
        obuntu_abi_foundation::system::register_image_range(lo, hi, &img.path.display().to_string());
        obuntu_abi_objc::introspection::register_image_path(lo, hi, &img.path.display().to_string());
        if !img.objc_sections.is_empty() {
            let _rep = obuntu_abi_objc::macho_init::register_macho_objc_sections(lo, hi, &img.objc_sections);
        }

        // 4b. Re-patch any bound `_OBJC_CLASS_$_*` / `_OBJC_METACLASS_$_*` slots that pointed to raw Mach-O
        // structs in previously loaded frameworks so they point to the canonical realized `ObjcClass*`!
        for b in &img.binds {
            if b.symbol.starts_with("_OBJC_CLASS_$_") || b.symbol.starts_with("_OBJC_METACLASS_$_") {
                let slot_va = b.address.wrapping_add(img.slide as u64);
                if in_image_bounds(img, slot_va) {
                    let cur = unsafe { std::ptr::read_unaligned(slot_va as *const usize) };
                    if let Some(canon) = obuntu_abi_objc::macho_init::canonical_non_swift_objc_class(cur) {
                        unsafe { std::ptr::write_unaligned(slot_va as *mut usize, canon); }
                    }
                }
            }
        }

        // 4b. Optional AI-diagnostic guest VA breakpoint (`OBUNTU_MAC_BREAK_VA=ImageSub:0xVA,...`),
        // applied before W^X lockdown so `__TEXT` remains strictly R+X at runtime.
        if img.arch == Arch::X86_64 {
            if let Ok(spec) = std::env::var("OBUNTU_MAC_BREAK_VA") {
                for entry in spec.split(',') {
                    if let Some((pat, hex_va)) = entry.split_once(':') {
                        if img.path.to_string_lossy().contains(pat) {
                            let hex = hex_va.trim().trim_start_matches("0x").trim_start_matches("0X");
                            if let Ok(va) = u64::from_str_radix(hex, 16) {
                                let addr = (img.base_ptr as u64).wrapping_add(va);
                                if in_image_bounds(img, addr) {
                                    unsafe { *(addr as *mut u8) = 0xcc; }
                                }
                            }
                        }
                    }
                }
            }
        }

        // 5. Lock down `__TEXT` strictly W^X (`PROT_READ | PROT_EXEC` for x86_64, `PROT_READ` for arm64 rodata)
        if let Some((start, len)) = img.text_seg_range {
            let prot = if img.arch == Arch::X86_64 { PROT_READ | PROT_EXEC } else { PROT_READ };
            unsafe { mprotect(start as *mut u8, len, prot); }
        }
        // 6. Register Mach-O `__TEXT,__unwind_info` + `__TEXT,__eh_frame` with `libgcc_s` so C++ try/catch works!
        crate::unwind_mac::register_sections(img.arch, img.base_ptr as u64, img.span_size, img.unwind_info, img.eh_frame);
    }

    let mut unresolved_symbols: Vec<String> = unresolved_set.into_iter().collect();
    unresolved_symbols.sort();

    // Done with: a browser has a million of these.
    for img in &mut loader.images {
        img.let_go_of_tables();
    }

    let load_ms = t_all.elapsed_ns() as f64 / 1_000_000.0;
    Ok(LinkedProgram {
        arch,
        main_path: main_path.to_path_buf(),
        loaded_images: loader.images.len(),
        total_binds_resolved: total_resolved,
        total_binds_unresolved: total_unresolved,
        unresolved_symbols,
        rebases_applied,
        load_ms,
        images: loader.images,
        main_idx,
    })
}

impl LinkedProgram {
    /// Run all `__mod_init_func` constructors in dependency order, then invoke `LC_MAIN(argc, argv, envp, apple[])`!
    pub fn run_main(&self, program_args: &[String]) -> Result<i32, String> {
        // What tells this desktop's own programs how to draw is not for a Mac program, whose copy
        // of the same toolkit would look for a part it was not built with.
        const TOOLKITS: [&str; 12] = ["QT_", "SDL_", "GDK_", "GTK_", "GSK_", "CLUTTER_", "MOZ_", "ELECTRON_", "OZONE_", "NIXOS_OZONE", "_JAVA_AWT", "WINIT_"];
        for (name, _) in std::env::vars_os() {
            if name.to_str().is_some_and(|n| TOOLKITS.iter().any(|t| n.starts_with(t))) {
                // SAFETY: before the program and its threads start.
                unsafe { std::env::remove_var(&name) };
            }
        }
        let _ = obuntu_abi_darwin::gs_tls::ensure_darwin_gs_tls();
        obuntu_abi_darwin::os_identity::set_guest_arm64(self.arch == Arch::Arm64);
        obuntu_abi_darwin::commpage::map(self.arch == Arch::Arm64);
        // x86_64 frames have unwind tables registered with the host unwinder; `arm64_unwind` reads
        // those of arm64 code.
        obuntu_abi_objc::exceptions::set_unwinding_enabled(true);
        obuntu_abi_darwin::runloop::mark_main_thread();
        obuntu_abi_foundation::system::set_guest_process_args(
            &self.main_path.to_string_lossy(),
            program_args,
        );
        let mut guest_argv = vec![self.main_path.to_string_lossy().into_owned()];
        guest_argv.extend(program_args.iter().cloned());
        obuntu_abi_darwin::posix::set_guest_argv(&guest_argv);
        let mut c_args: Vec<CString> = Vec::with_capacity(program_args.len() + 1);
        c_args.push(CString::new(self.main_path.to_string_lossy().as_ref()).unwrap_or_else(|_| CString::new("app").unwrap()));
        for a in program_args {
            c_args.push(CString::new(a.as_str()).unwrap_or_else(|_| CString::new("").unwrap()));
        }
        let c_envs: Vec<CString> = std::env::vars()
            .filter_map(|(k, v)| CString::new(format!("{k}={v}")).ok())
            .collect();
        let exec_apple = CString::new(format!("executable_path={}", self.main_path.display())).unwrap();
        // The number of arguments, the arguments, the environment and the loader's own words lie
        // one after the other: programs find each from the one before.
        let mut words: Vec<*const c_char> = vec![c_args.len() as *const c_char];
        words.extend(c_args.iter().map(|s| s.as_ptr()));
        words.push(std::ptr::null());
        words.extend(c_envs.iter().map(|s| s.as_ptr()));
        words.extend([std::ptr::null(), exec_apple.as_ptr(), std::ptr::null()]);
        let argv = &words[1..];
        let envp = &argv[c_args.len() + 1..];
        let apple = &envp[c_envs.len() + 1..];
        let argc = c_args.len() as i32;
        GUEST_ARGC.store(argc, std::sync::atomic::Ordering::Release);
        GUEST_ARGV.store(argv.as_ptr() as usize, std::sync::atomic::Ordering::Release);
        obuntu_abi_darwin::posix::set_darwin_argc_argv(argc, argv.as_ptr() as *mut *mut c_char);

        let main_img = &self.images[self.main_idx];
        let entry_va = main_img.entry_va.ok_or("main Mach-O has no LC_MAIN / entry point")?;

        match self.arch {
            Arch::X86_64 => {
                install_crash_reporter();
                install_main_sampler();
                if self.images.iter().any(|i| i.has_raw_x64_syscalls) {
                    xnu_syscall::install_x64_xnu_seccomp_filter();
                }
                let trace_init = std::env::var_os("OBUNTU_MAC_TRACE_INIT").is_some();
                // Run __mod_init_func initializers in topological order
                for img in &self.images {
                    for &(sec_va, sec_sz) in &img.mod_init_spans {
                        let count = (sec_sz / 8) as usize;
                        if trace_init {
                            eprintln!("[init] {} ({count} ctors)", img.path.display());
                        }
                        let live = sec_va.wrapping_add(img.slide as u64);
                        for i in 0..count {
                            let fn_ptr = unsafe { std::ptr::read_unaligned((live + (i * 8) as u64) as *const usize) };
                            if fn_ptr != 0 {
                                if trace_init {
                                    eprintln!("[init]   ctor[{i}] va={:#x}", fn_ptr.wrapping_sub(img.slide as usize));
                                }
                                let init: extern "C" fn(c_int, *const *const c_char, *const *const c_char, *const *const c_char) =
                                    unsafe { std::mem::transmute(fn_ptr) };
                                init(argc, argv.as_ptr(), envp.as_ptr(), apple.as_ptr());
                            }
                        }
                    }
                    for &(sec_va, sec_sz) in &img.init_offset_spans {
                        let count = (sec_sz / 4) as usize;
                        if trace_init {
                            eprintln!("[init] {} ({count} init_offsets)", img.path.display());
                        }
                        let live = sec_va.wrapping_add(img.slide as u64);
                        for i in 0..count {
                            let rel = unsafe { std::ptr::read_unaligned((live + (i * 4) as u64) as *const u32) } as usize;
                            if rel != 0 {
                                let fn_ptr = (img.base_ptr as usize).wrapping_add(rel);
                                if trace_init {
                                    eprintln!("[init]   init_off[{i}] rel={rel:#x}");
                                }
                                let init: extern "C" fn(c_int, *const *const c_char, *const *const c_char, *const *const c_char) =
                                    unsafe { std::mem::transmute(fn_ptr) };
                                init(argc, argv.as_ptr(), envp.as_ptr(), apple.as_ptr());
                            }
                        }
                    }
                    if img.path.file_name().and_then(|s| s.to_str()) == Some("libswiftCore.dylib") {
                        adopt_external_swift_stdlib();
                        obuntu_abi_swift::from_objc::register_external_objc_bridgeable_conformances();
                    }
                }
                if trace_init {
                    eprintln!("[init] entering LC_MAIN va={entry_va:#x}");
                }
                let entry_live = entry_va.wrapping_add(main_img.slide as u64) as usize;
                if main_img.starts_on_stack {
                    // SAFETY: the program's first instruction, which finds its arguments there.
                    unsafe { start_on_stack(words.as_ptr().cast(), words.len(), entry_live) }
                }
                let main_fn: extern "C" fn(c_int, *const *const c_char, *const *const c_char, *const *const c_char) -> c_int =
                    unsafe { std::mem::transmute(entry_live) };
                Ok(main_fn(argc, argv.as_ptr(), envp.as_ptr(), apple.as_ptr()))
            }
            Arch::Arm64 => {
                install_crash_reporter();
                install_main_sampler();
                let mut guest_stack = vec![0u8; 8 * 1024 * 1024]; // as large as a Mac gives the main thread
                let _guest_stack_scope = obuntu_abi_darwin::mach_sys::enter_guest_stack(
                    guest_stack.as_ptr() as usize + guest_stack.len(),
                    guest_stack.len(),
                );
                let sp = (guest_stack.as_mut_ptr() as u64 + guest_stack.len() as u64 - 128) & !15;
                // Run __mod_init_func initializers in dependency order
                for img in &self.images {
                    for &(sec_va, sec_sz) in &img.mod_init_spans {
                        let count = (sec_sz / 8) as usize;
                        let live = sec_va.wrapping_add(img.slide as u64);
                        for i in 0..count {
                            let fn_va = unsafe { *((live + (i * 8) as u64) as *const u64) };
                            if fn_va != 0 {
                                let _ = run_arm64_guest_fn(
                                    img.image_id,
                                    fn_va,
                                    sp,
                                    &[argc as u64, argv.as_ptr() as u64, envp.as_ptr() as u64, apple.as_ptr() as u64],
                                );
                            }
                        }
                    }
                    for &(sec_va, sec_sz) in &img.init_offset_spans {
                        let count = (sec_sz / 4) as usize;
                        let live = sec_va.wrapping_add(img.slide as u64);
                        for i in 0..count {
                            let rel = unsafe { *((live + (i * 4) as u64) as *const u32) } as u64;
                            if rel != 0 {
                                let fn_va = (img.base_ptr as u64).wrapping_add(rel);
                                let _ = run_arm64_guest_fn(
                                    img.image_id,
                                    fn_va,
                                    sp,
                                    &[argc as u64, argv.as_ptr() as u64, envp.as_ptr() as u64, apple.as_ptr() as u64],
                                );
                            }
                        }
                    }
                    if img.path.file_name().and_then(|s| s.to_str()) == Some("libswiftCore.dylib") {
                        adopt_external_swift_stdlib();
                        obuntu_abi_swift::from_objc::register_external_objc_bridgeable_conformances();
                    }
                }
                let entry_live = entry_va.wrapping_add(main_img.slide as u64);
                let ret = run_arm64_guest_fn(
                    main_img.image_id,
                    entry_live,
                    sp,
                    &[argc as u64, argv.as_ptr() as u64, envp.as_ptr() as u64, apple.as_ptr() as u64],
                )?;
                Ok(ret as i32)
            }
        }
    }
}

/// Starts a program that has no `main` for the loader to call: it finds the number of arguments,
/// the arguments, the environment and the loader's own words on the stack, and never returns.
#[unsafe(naked)]
unsafe extern "C" fn start_on_stack(words: *const usize, count: usize, entry: usize) -> ! {
    std::arch::naked_asm!(
        "mov rcx, rsi",
        "lea rax, [rsi * 8 + 15]",
        "and rax, -16",
        "and rsp, -16",
        "sub rsp, rax",
        "mov rsi, rdi",
        "mov rdi, rsp",
        "cld",
        "rep movsq",
        "xor ebp, ebp",
        "jmp rdx",
    );
}

struct RecursiveLinker<'a> {
    pref: ArchPreference,
    exec_dir: PathBuf,
    search_dirs: Vec<PathBuf>,
    rpaths: Vec<String>,
    visited: HashSet<PathBuf>,
    images: Vec<MappedImage>,
    exports: Exports,
    telemetry: &'a TelemetrySink,
}

/// Read-only zero-copy `mmap` of a Mach-O file on disk so universal (fat) binaries never read
/// or heap-copy the unused CPU slice into RAM during recursive dylib loading.
struct MmapFile {
    ptr: *mut u8,
    len: usize,
    file: fs::File,
}

impl MmapFile {
    fn open(path: &Path) -> Result<Self, String> {
        use std::os::unix::io::AsRawFd;
        let file = fs::File::open(path).map_err(|e| format!("read {}: {e}", path.display()))?;
        let len = file
            .metadata()
            .map_err(|e| format!("stat {}: {e}", path.display()))?
            .len() as usize;
        if len == 0 {
            return Ok(Self { ptr: std::ptr::null_mut(), len: 0, file });
        }
        const MAP_PRIVATE: i32 = 0x02;
        let ptr = unsafe { mmap(std::ptr::null_mut(), len, PROT_READ, MAP_PRIVATE, file.as_raw_fd(), 0) };
        if ptr.is_null() || ptr as isize == -1 {
            return Err(format!("mmap {}: failed", path.display()));
        }
        Ok(Self { ptr, len, file })
    }

    fn as_slice(&self) -> &[u8] {
        if self.len == 0 || self.ptr.is_null() {
            &[]
        } else {
            unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
        }
    }
}

impl Drop for MmapFile {
    fn drop(&mut self) {
        if self.len > 0 && !self.ptr.is_null() {
            unsafe { munmap(self.ptr, self.len); }
        }
    }
}

impl<'a> RecursiveLinker<'a> {
    fn load_recursive(&mut self, path: &Path) -> Result<usize, String> {
        let canon = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        if let Some(idx) = self.images.iter().position(|i| i.path == canon) {
            return Ok(idx);
        }
        if !self.visited.insert(canon.clone()) || loaded_at().lock().unwrap().contains(&canon) {
            return Ok(0);
        }

        let mapped_file = MmapFile::open(&canon)?;
        let raw = mapped_file.as_slice();
        let sel = select_slice(&raw, self.pref).map_err(|e| format!("{}: {e}", canon.display()))?;
        let slice = &raw[sel.offset..sel.offset + sel.size];
        let macho = MachOImage::parse(slice).map_err(|e| format!("{}: {e}", canon.display()))?;
        macho
            .check_not_fairplay_encrypted()
            .map_err(|e| format!("{}: {e}", canon.display()))?;
        let loader_dir = canon.parent().unwrap_or(Path::new(".")).to_path_buf();

        for rp in &macho.rpaths {
            let expanded = rp
                .replace("@executable_path", &self.exec_dir.to_string_lossy())
                .replace("@loader_path", &loader_dir.to_string_lossy());
            if !self.rpaths.contains(&expanded) {
                self.rpaths.push(expanded);
            }
        }

        // Recursively load non-system dylib dependencies FIRST (topological order!)
        for dep in &macho.dylibs {
            // Only an app for this processor can run Apple's library: one for ARM would be given
            // functions it cannot call. It has the engine's own.
            if cfg!(target_arch = "x86_64") && macho.arch == Arch::X86_64 {
                if let Some(swift_path) = find_swift_runtime_dylib(&dep.path) {
                    let _ = self.load_recursive(&swift_path)?;
                    continue;
                }
            }
            if is_system_apple_dylib(&dep.path) {
                if is_extractable_private_framework(&dep.path) {
                    if let Some(extracted_path) = extract_from_shared_cache(&dep.path, macho.arch) {
                        let _ = self.load_recursive(&extracted_path)?;
                    }
                }
                continue;
            }
            if let Some(resolved_path) = self.resolve_dylib_path(&dep.path, &loader_dir) {
                let _ = self.load_recursive(&resolved_path)?;
            }
        }

        // Now map this image contiguously!
        let mapped = self.map_single_image(&canon, &macho, slice, (&mapped_file.file, sel.offset))?;
        let idx = self.images.len();
        if let Ok(mut names) = LOADED_IMAGE_NAMES.get_or_init(|| Mutex::new(Vec::new())).lock() {
            if let Ok(cs) = CString::new(canon.to_string_lossy().as_ref()) {
                names.push(cs);
            }
        }
        if std::env::var_os("OBUNTU_MAC_TRACE").is_some() {
            eprintln!(
                "[map] {} base={:#018x} span={:#x} entry={:?}",
                canon.file_name().unwrap_or_default().to_string_lossy(),
                mapped.base_ptr as u64,
                mapped.span_size,
                mapped.entry_va
            );
        }
        loaded_at().lock().unwrap().insert(canon);
        self.images.push(mapped);
        Ok(idx)
    }

    fn resolve_dylib_path(&self, dep_path: &str, loader_dir: &Path) -> Option<PathBuf> {
        let base_name = Path::new(dep_path).file_name()?.to_string_lossy();
        let mut candidates = Vec::<PathBuf>::new();

        if dep_path.starts_with("@executable_path/") {
            candidates.push(self.exec_dir.join(dep_path.trim_start_matches("@executable_path/")));
        } else if dep_path.starts_with("@loader_path/") {
            candidates.push(loader_dir.join(dep_path.trim_start_matches("@loader_path/")));
        } else if dep_path.starts_with("@rpath/") {
            let rel = dep_path.trim_start_matches("@rpath/");
            for rp in &self.rpaths {
                candidates.push(PathBuf::from(rp).join(rel));
            }
        } else if Path::new(dep_path).is_file() {
            candidates.push(PathBuf::from(dep_path));
        }

        // Search sibling & explicit library directories (handles @@HOMEBREW_PREFIX@@ / @@HOMEBREW_CELLAR@@!)
        candidates.push(loader_dir.join(base_name.as_ref()));
        // Folders are only gone through for what is not where it should be.
        candidates.into_iter().find(|p| p.is_file()).or_else(|| {
            self.search_dirs.iter().find_map(|dir| Some(dir.join(base_name.as_ref())).filter(|p| p.is_file()).or_else(|| find_file_recursive(dir, &base_name, 4)))
        })
    }

    fn map_single_image(
        &mut self,
        path: &Path,
        macho: &MachOImage,
        slice: &[u8],
        (file, slice_at): (&fs::File, usize),
    ) -> Result<MappedImage, String> {
        let preferred_base = macho.preferred_base();

        // Compute contiguous VM span across all non-PAGEZERO segments
        let mut min_vm = u64::MAX;
        let mut max_vm = 0u64;
        for seg in &macho.segments {
            if seg.name == "__PAGEZERO" || seg.vmsize == 0 {
                continue;
            }
            min_vm = min_vm.min(seg.vmaddr);
            max_vm = max_vm.max(seg.vmaddr.saturating_add(seg.vmsize));
        }
        if min_vm >= max_vm {
            return Err(format!("{}: no loadable segments", path.display()));
        }
        let span = page_align((max_vm - min_vm) as usize);
        let place = |r: prelinked::Ready| r.reserve(span).map(|at| (r, at));
        let before = prelinked::find(path, file, slice_at);
        // One that is there but has no room here is not made again.
        let known = before.is_some();
        let mut ready = before.and_then(place);
        let mut fixups = analyze_fixups_with(macho, slice, ready.is_none()).map_err(|e| e.to_string())?;
        if !known {
            ready = prelinked::make(path, file, slice_at, macho, slice, &fixups.rebases, min_vm).and_then(place);
            if ready.is_some() {
                fixups.rebases = Vec::new();
            }
        }
        abi_host::note_called(fixups.stubs.iter().map(|s| s.symbol.as_str()));
        let base_ptr = ready.as_ref().map_or_else(|| unsafe { mmap(std::ptr::null_mut(), span, PROT_NONE, MAP_PRIVATE_ANON, -1, 0) }, |r| r.1);
        if base_ptr.is_null() || base_ptr as isize == -1 {
            return Err(format!("mmap reserve({span}) failed for {}", path.display()));
        }
        let slide = (base_ptr as u64).wrapping_sub(min_vm) as i64;
        let mut text_seg_range = None;

        for seg in &macho.segments {
            if seg.name == "__PAGEZERO" || seg.vmsize == 0 {
                continue;
            }
            let seg_off = (seg.vmaddr - min_vm) as usize;
            let seg_len = page_align(seg.vmsize as usize);
            let seg_ptr = unsafe { base_ptr.add(seg_off) };
            let m = unsafe {
                mmap(seg_ptr, seg_len, PROT_READ | PROT_WRITE, MAP_PRIVATE_ANON | MAP_FIXED, -1, 0)
            };
            if m != seg_ptr {
                unsafe { munmap(base_ptr, span); }
                return Err(format!("mmap(MAP_FIXED) failed for segment {}", seg.name));
            }
            if let Some((from, at, len)) = ready.as_ref().and_then(|r| r.0.part(seg.vmaddr)) {
                if !map_from_file(from, at, seg_ptr, len.min(seg_len)) {
                    unsafe { munmap(base_ptr, span); }
                    return Err(format!("{}: segment {} could not be shown", path.display(), seg.name));
                }
                continue;
            }
            let foff = seg.fileoff as usize;
            let flen = (seg.filesize as usize).min(slice.len().saturating_sub(foff)).min(seg_len);
            if flen > 0 && !map_from_file(file, slice_at + foff, seg_ptr, flen) {
                unsafe { std::ptr::copy_nonoverlapping(slice.as_ptr().add(foff), seg_ptr, flen); }
            }
            if seg.name == "__TEXT" {
                text_seg_range = Some((seg_ptr as usize, seg_len));
            }
        }

        let image_id = NEXT_IMAGE_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);

        self.exports.add(Library::new(path, macho, slice, image_id, base_ptr as usize, slide));

        // Build ARM64 AOT code + stub table if arm64, or check raw x86_64 syscalls
        let mut sym_to_slot = HashMap::<String, u32>::new();
        let mut arm64_got_slots = Vec::<Arm64SlotTarget>::new();
        let mut stub_targets = HashMap::<u64, u32>::new();
        let mut arm64_native_ptr = std::ptr::null_mut();
        let mut arm64_native_len = 0usize;
        let mut has_raw_x64_syscalls = false;

        if macho.arch == Arch::Arm64 {
            for b in &fixups.binds {
                if !sym_to_slot.contains_key(&b.symbol) {
                    let idx = arm64_got_slots.len() as u32;
                    sym_to_slot.insert(b.symbol.clone(), idx);
                    arm64_got_slots.push(Arm64SlotTarget { symbol: b.symbol.clone(), target: None });
                }
            }
            for st in &fixups.stubs {
                let idx = if let Some(&existing) = sym_to_slot.get(&st.symbol) {
                    existing
                } else {
                    let i = arm64_got_slots.len() as u32;
                    sym_to_slot.insert(st.symbol.clone(), i);
                    arm64_got_slots.push(Arm64SlotTarget { symbol: st.symbol.clone(), target: None });
                    i
                };
                stub_targets.insert(st.stub_va, idx);
            }

            let text_sec = macho.section("__TEXT", "__text");
            if let Some(sec) = text_sec {
                let start = sec.offset as usize;
                // Include contiguous __stubs / __auth_stubs / __objc_stubs in the translated ARM64 code span
                // so Apple Silicon `objc_msgSend$selector` stubs execute natively inside the same pcmap!
                let mut end = start.saturating_add(sec.size as usize).min(slice.len());
                for extra_name in ["__stubs", "__auth_stubs", "__objc_stubs", "__stub_helper"] {
                    if let Some(es) = macho.section("__TEXT", extra_name) {
                        let es_off = es.offset as usize;
                        let es_end = es_off.saturating_add(es.size as usize).min(slice.len());
                        // Include stub sections contiguous with `__text` regardless of how large
                        // `__text` is (>128 MiB frameworks use linker branch islands into `__stubs`!).
                        if es_off >= start && es_end > end && es_off.saturating_sub(end) <= 16 * 1024 * 1024 {
                            end = es_end;
                        }
                    }
                }
                let aot = crate::arm64_cache::load_or_translate_mapped(
                    &slice[start..end],
                    sec.addr,
                    preferred_base,
                    &stub_targets,
                )?;
                self.telemetry.record_aot_stats(aot.total_insns, aot.emitted_bytes);

                let nptr = aot.native_ptr;
                let nlen = aot.native_len;
                arm64_native_ptr = nptr;
                arm64_native_len = nlen;

                let first_live_va = aot.first_guest_va.wrapping_add(slide as u64);

                let at = base_ptr as u64;
                let spread = |segment: &str, section: &str| {
                    macho.section(segment, section).map_or((0, 0), |s| (s.addr.wrapping_add(slide as u64), s.size as usize))
                };
                arm64_tables_of().lock().unwrap().push(crate::arm64_unwind::Tables {
                    base: at,
                    end: at + span as u64,
                    info: spread("__TEXT", "__unwind_info"),
                    frames: spread("__TEXT", "__eh_frame"),
                });
                crate::arm64_nest::add_image(at, at + span as u64);
                crate::arm64_unwind::adopt_cxx_library();
                crate::arm64_nest::take_signals();
                crate::arm64_jit::watch();
                arm64_reg().lock().unwrap().push(Arm64ImageRuntime {
                    image_id,
                    guest_base: preferred_base.wrapping_add(slide as u64),
                    va_start: base_ptr as u64,
                    va_end: (base_ptr as u64) + (span as u64),
                    native_text: nptr as usize,
                    native_len: nlen,
                    pcmap_base_va: first_live_va,
                    pcmap: aot.pc_offsets,
                    got_slots: arm64_got_slots.clone(),
                });
                publish_fast_arm64_range(base_ptr as u64, (base_ptr as u64) + (span as u64), image_id);
            }
        } else if let Some(sec) = macho.section("__TEXT", "__text") {
            let start = sec.offset as usize;
            let end = start.saturating_add(sec.size as usize).min(slice.len());
            has_raw_x64_syscalls = obuntu_aot_arm64::may_have_raw_syscalls(&slice[start..end]);
        }

        let mut objc_sections = Vec::new();
        let mut unwind_info = None;
        let mut eh_frame = None;
        let mut tlv_data_end = 0u64;
        let mut tlv_data_start = u64::MAX;
        let mut tlv_data_va = None;
        let mut tlv_init_data = Vec::new();
        for seg in &macho.segments {
            for sec in &seg.sections {
                if seg.name == "__TEXT" && sec.sectname == "__unwind_info" && sec.size > 0 {
                    unwind_info = Some((sec.addr.wrapping_add(slide as u64), sec.size as usize));
                } else if seg.name == "__TEXT" && sec.sectname == "__eh_frame" && sec.size > 0 {
                    eh_frame = Some((sec.addr.wrapping_add(slide as u64), sec.size as usize));
                }
                if seg.name == "__TEXT" && sec.size > 0 {
                    // Swift reflection records: conformances, type descriptors, protocols.
                    let begin = sec.addr.wrapping_add(slide as u64) as *const c_void;
                    let end = sec.addr.wrapping_add(slide as u64).wrapping_add(sec.size) as *const c_void;
                    match sec.sectname.as_str() {
                        "__swift5_proto" => obuntu_abi_swift::metadata::swift_registerProtocolConformances(begin, end),
                        "__swift5_types" => obuntu_abi_swift::metadata::swift_registerTypeMetadataRecords(begin, end),
                        "__swift5_protos" => obuntu_abi_swift::metadata::swift_registerProtocols(begin, end),
                        _ => {}
                    }
                }
                if sec.sectname.starts_with("__objc_") && sec.size > 0 {
                    objc_sections.push(obuntu_abi_objc::macho_init::MachoSection {
                        segname: seg.name.clone(),
                        sectname: sec.sectname.clone(),
                        addr: sec.addr.wrapping_add(slide as u64) as usize,
                        size: sec.size as usize,
                    });
                }
                let stype = sec.section_type();
                if stype == 0x11 || stype == 0x12 {
                    // S_THREAD_LOCAL_REGULAR (0x11) / S_THREAD_LOCAL_ZEROFILL (0x12)
                    tlv_data_start = tlv_data_start.min(sec.addr);
                    tlv_data_end = tlv_data_end.max(sec.addr.saturating_add(sec.size));
                    if stype == 0x11 && sec.size > 0 {
                        tlv_data_va = Some((sec.addr, sec.size as usize));
                        let fo = sec.offset as usize;
                        let fe = fo.saturating_add(sec.size as usize).min(slice.len());
                        if fe > fo {
                            tlv_init_data = slice[fo..fe].to_vec();
                        }
                    }
                }
            }
        }
        let tlv_template_size = if tlv_data_start < tlv_data_end {
            (tlv_data_end - tlv_data_start) as usize
        } else {
            65536
        };

        Ok(MappedImage {
            image_id,
            path: path.to_path_buf(),
            arch: macho.arch,
            base_ptr,
            span_size: span,
            slide,
            entry_va: macho.entry_va,
            starts_on_stack: macho.entryoff.is_none(),
            text_seg_range,
            unwind_info,
            eh_frame,
            objc_sections,
            mod_init_spans: macho.objc.mod_init_funcs.clone(),
            init_offset_spans: macho.objc.init_offsets.clone(),
            thread_vars: macho.objc.thread_vars,
            tlv_data_va,
            tlv_template_size,
            tlv_init_data,
            has_raw_x64_syscalls,
            arm64_native_ptr,
            arm64_native_len,
            arm64_got_slots,
            binds: fixups.binds,
            rebases: fixups.rebases,
            sym_to_slot,
        })
    }
}

impl MappedImage {
    /// Once it is linked: a browser has a million of these.
    fn let_go_of_tables(&mut self) {
        (self.rebases, self.binds, self.sym_to_slot, self.arm64_got_slots) = Default::default();
        if self.image_id < FAST_ARM64_MAX_IMAGES {
            // Its imports are in the table that calls go by.
            if let Some(rt) = arm64_reg().lock().unwrap().iter_mut().find(|r| r.image_id == self.image_id) {
                rt.got_slots = Vec::new();
            }
        }
    }
}
fn in_image_bounds(img: &MappedImage, addr: u64) -> bool {
    let lo = img.base_ptr as u64;
    let hi = lo + img.span_size as u64;
    addr >= lo && addr + 8 <= hi
}

fn swift_runtime_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(env_dir) = std::env::var("OBUNTU_MAC_SWIFT_RUNTIME_DIR") {
        let t = env_dir.trim();
        if t == "0" || t.eq_ignore_ascii_case("none") || t.eq_ignore_ascii_case("off") {
            return dirs;
        }
        if !t.is_empty() {
            dirs.push(PathBuf::from(t));
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            dirs.push(parent.join("swift"));
        }
    }
    dirs.push(PathBuf::from("/usr/share/obuntu/mac-aot/swift"));
    dirs.push(PathBuf::from("/usr/local/share/obuntu/mac-aot/swift"));
    if let Ok(xdg) = std::env::var("XDG_DATA_HOME") {
        let t = xdg.trim();
        if !t.is_empty() {
            dirs.push(PathBuf::from(t).join("obuntu/mac-aot/swift"));
        }
    } else if let Ok(home) = std::env::var("HOME") {
        dirs.push(PathBuf::from(home).join(".local/share/obuntu/mac-aot/swift"));
    }
    dirs
}

fn find_swift_runtime_dylib(dep_path: &str) -> Option<PathBuf> {
    let name = Path::new(dep_path).file_name()?.to_str()?;
    if !name.starts_with("libswift") || !name.ends_with(".dylib") {
        return None;
    }
    for dir in swift_runtime_dirs() {
        let cand = dir.join(name);
        if cand.is_file() {
            return Some(cand);
        }
    }
    None
}

fn is_system_apple_dylib(p: &str) -> bool {
    p.starts_with("/usr/lib/")
        || p.starts_with("/System/Library/")
        || p.contains("libswift")
}

/// Apple private frameworks (e.g. `AppStoreKit`, `CommerceKit`, `AppleMediaServices`, `JetEngine`,
/// `AuthKit`, `StoreFoundation`) can be loaded directly from a user-supplied macOS
/// `dyld_shared_cache` without shadowing Obuntu's Linux-native core system bridges.
fn is_extractable_private_framework(p: &str) -> bool {
    p.starts_with("/System/Library/PrivateFrameworks/")
}

fn shared_cache_for(arch: Arch) -> Option<std::sync::Arc<obuntu_macho::dsc::DyldSharedCache>> {
    static CACHES: OnceLock<Mutex<HashMap<u8, Option<std::sync::Arc<obuntu_macho::dsc::DyldSharedCache>>>>> =
        OnceLock::new();
    let key = match arch {
        Arch::Arm64 => 1u8,
        Arch::X86_64 => 2u8,
    };
    let mut map = CACHES.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap();
    if let Some(entry) = map.get(&key) {
        return entry.clone();
    }
    let loaded = obuntu_macho::dsc::discover_shared_cache_paths(arch)
        .into_iter()
        .find_map(|p| obuntu_macho::dsc::DyldSharedCache::open(&p).ok())
        .map(std::sync::Arc::new);
    map.insert(key, loaded.clone());
    loaded
}

fn extract_from_shared_cache(install_path: &str, arch: Arch) -> Option<PathBuf> {
    let dsc = shared_cache_for(arch)?;
    dsc.find_image(install_path)?;
    let base_dir = std::env::var("XDG_CACHE_HOME")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var("HOME").ok().map(|h| PathBuf::from(h).join(".cache")))?
        .join("obuntu-mac-aot")
        .join("dsc-extracted")
        .join(match arch {
            Arch::Arm64 => "arm64",
            Arch::X86_64 => "x86_64",
        });
    let rel = install_path.trim_start_matches('/');
    let out_path = base_dir.join(rel);
    if out_path.is_file() {
        return Some(out_path);
    }
    let bytes = dsc.extract_macho(install_path).ok()?;
    if let Some(parent) = out_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let tmp_path = out_path.with_extension("tmp");
    if fs::write(&tmp_path, &bytes).is_ok() && fs::rename(&tmp_path, &out_path).is_ok() {
        Some(out_path)
    } else {
        let _ = fs::remove_file(&tmp_path);
        None
    }
}

fn find_file_recursive(dir: &Path, filename: &str, max_depth: usize) -> Option<PathBuf> {
    if max_depth == 0 {
        return None;
    }
    let entries = fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        // The folder says what most entries are; only where a link leads has to be looked up.
        let kind = entry.file_type().ok().filter(|t| !t.is_symlink());
        let is = |of_kind: fn(&fs::FileType) -> bool, of_path: fn(&Path) -> bool| kind.map_or_else(|| of_path(&entry.path()), |k| of_kind(&k));
        if entry.file_name().to_str() == Some(filename) && is(fs::FileType::is_file, Path::is_file) {
            return Some(entry.path());
        }
        if is(fs::FileType::is_dir, Path::is_dir) {
            let p = entry.path();
            if let Some(found) = find_file_recursive(&p, filename, max_depth - 1) {
                return Some(found);
            }
        }
    }
    None
}

fn resolve_linked_symbol(sym: &str, exports: &Exports) -> Option<ResolvedTarget> {
    // Route opaque-type metadata/conformance queries through our host dispatcher first so
    // host-synthesized SwiftUI `QOMQ` descriptors resolve through our opaque resolvers while
    // guest opaque descriptors forward to `libswiftCore.dylib`.
    if matches!(
        sym,
        "_swift_getOpaqueTypeMetadata"
            | "_swift_getOpaqueTypeMetadata2"
            | "_swift_getOpaqueTypeConformance"
            | "_swift_getOpaqueTypeConformance2"
    ) {
        if let Some(addr) = abi_host::resolve_symbol(sym) {
            return Some(ResolvedTarget::HostNative { addr, symbol: sym.to_owned() });
        }
    }
    if let Some(t) = exported(exports, sym) {
        return Some(t);
    }
    if let Some(addr) = abi_host::resolve_symbol(sym) {
        return Some(ResolvedTarget::HostNative { addr, symbol: sym.to_owned() });
    }
    None
}

// --- Multi-Image ARM64 AOT Execution & Cross-Image Call / Apple Variadic ABI Bridge ---

fn arm64_objc_imp_hook(
    imp: usize,
    target: *mut c_void,
    sel: *const std::ffi::c_char,
    a0: usize,
    a1: usize,
    a2: usize,
    a3: usize,
) -> Option<*mut c_void> {
    if let Some(r) = with_block_method(imp, &[target as u64, sel as u64, a0 as u64, a1 as u64, a2 as u64, a3 as u64], arm64_guest_c_invoker) {
        return Some(r as *mut c_void);
    }
    let img_id = arm64_image_of(imp as u64)?;
    // Allocate a clean 256 KiB stack for re-entrant ARM64 ObjC delegate/IMP callbacks
    let stack = GuestStack::take();
    let sp = stack.top();
    let args = [target as u64, sel as u64, a0 as u64, a1 as u64, a2 as u64, a3 as u64];
    let ret = run_arm64_guest_fn(img_id, imp as u64, sp, &args).unwrap_or(0);
    Some(ret as *mut c_void)
}

/// Calls a method that is an arm64 block (`imp_implementationWithBlock`), if that is what `f` is:
/// it gets the block where the object was and the object where the selector was.
fn with_block_method<R>(f: usize, ints: &[u64], call: impl FnOnce(usize, &[u64]) -> Option<R>) -> Option<R> {
    let block = obuntu_abi_objc::block_method::block_of(f)?;
    let code = obuntu_abi_objc::block_method::code_of(block);
    if !is_arm64_code(code) || ints.len() < 2 {
        return None;
    }
    let mut a = ints.to_vec();
    (a[1], a[0]) = (a[0], block as u64);
    call(code, &a)
}
/// The same for a call from arm64 code, whose registers are as it left them.
fn call_block_method(c: &mut Arm64Context, f: usize) -> bool {
    let Some(block) = obuntu_abi_objc::block_method::block_of(f) else { return false };
    let code = obuntu_abi_objc::block_method::code_of(block);
    (c.x[1], c.x[0]) = (c.x[0], block as u64);
    match arm64_image_of(code as u64) {
        Some(image) => drop(call_arm64_in_image(c, image, code as u64)),
        None => crate::arm64_bridge::call_function(c, code, ""),
    }
    true
}

/// Whether `addr` is in the code of a loaded arm64 image.
fn is_arm64_code(addr: usize) -> bool {
    arm64_reg().lock().unwrap().iter().any(|r| (r.va_start..r.va_end).contains(&(addr as u64)))
}

fn arm64_swift_generic_invoker(
    fn_addr: usize,
    a0: usize,
    a1: usize,
    a2: usize,
    a3: usize,
) -> Option<(usize, usize)> {
    let img_id = arm64_image_of(fn_addr as u64)?;
    let stack = GuestStack::take();
    let sp = stack.top();
    let mut ctx = Arm64Context::default();
    ctx.x[31] = sp;
    ctx.x[0] = a0 as u64;
    ctx.x[1] = a1 as u64;
    ctx.x[2] = a2 as u64;
    ctx.x[3] = a3 as u64;
    ctx.svc_dispatch = xnu_syscall::dispatch_arm64_svc as *const () as usize as u64;
    ctx.abi_call = linker_arm64_abi_call as *const () as usize as u64;
    ctx.ibr_dispatch = linker_arm64_ibr_dispatch as *const () as usize as u64;
    ctx.simd_exec = obuntu_aot_arm64::simd_exec::obuntu_a64_simd_exec as *const () as usize as u64;
    call_arm64_in_image(&mut ctx, img_id, fn_addr as u64).ok()?;
    Some((ctx.x[0] as usize, ctx.x[1] as usize))
}

/// Runs an arm64 guest C callback (`x0..x5` = `args`) for libSystem APIs such as `funopen`.
/// Puts the arguments that have no register on the stack; gives back where it ends then.
fn with_the_rest(top: u64, ints: &[u64]) -> u64 {
    let rest = ints.get(8..).unwrap_or_default();
    let sp = top - (rest.len() as u64 * 8).next_multiple_of(16);
    for (i, &a) in rest.iter().enumerate() {
        unsafe { ((sp + i as u64 * 8) as *mut u64).write(a) };
    }
    sp
}
fn arm64_guest_c_invoker(fn_addr: usize, args: &[u64]) -> Option<u64> {
    if let Some(r) = with_block_method(fn_addr, args, arm64_guest_c_invoker) {
        return Some(r);
    }
    let img_id = arm64_image_of(fn_addr as u64)?;
    let stack = GuestStack::take();
    let sp = with_the_rest(stack.top(), args);
    let mut ctx = Arm64Context::default();
    ctx.x[31] = sp;
    for (i, &a) in args.iter().take(8).enumerate() {
        ctx.x[i] = a;
    }
    ctx.svc_dispatch = xnu_syscall::dispatch_arm64_svc as *const () as usize as u64;
    ctx.abi_call = linker_arm64_abi_call as *const () as usize as u64;
    ctx.ibr_dispatch = linker_arm64_ibr_dispatch as *const () as usize as u64;
    ctx.simd_exec = obuntu_aot_arm64::simd_exec::obuntu_a64_simd_exec as *const () as usize as u64;
    call_arm64_in_image(&mut ctx, img_id, fn_addr as u64).ok()?;
    Some(ctx.x[0])
}

fn arm64_guest_c_fp_invoker(fn_addr: usize, ints: &[u64], fps: &[f64]) -> Option<(u64, [f64; 4])> {
    if let Some(r) = with_block_method(fn_addr, ints, |f, a| arm64_guest_c_fp_invoker(f, a, fps)) {
        return Some(r);
    }
    let img_id = arm64_image_of(fn_addr as u64)?;
    let stack = GuestStack::take();
    let sp = with_the_rest(stack.top(), ints);
    let mut ctx = Arm64Context::default();
    ctx.x[31] = sp;
    for (i, &a) in ints.iter().take(8).enumerate() {
        ctx.x[i] = a;
    }
    for (i, &f) in fps.iter().take(8).enumerate() {
        ctx.v[i] = [f.to_bits(), 0];
    }
    ctx.svc_dispatch = xnu_syscall::dispatch_arm64_svc as *const () as usize as u64;
    ctx.abi_call = linker_arm64_abi_call as *const () as usize as u64;
    ctx.ibr_dispatch = linker_arm64_ibr_dispatch as *const () as usize as u64;
    ctx.simd_exec = obuntu_aot_arm64::simd_exec::obuntu_a64_simd_exec as *const () as usize as u64;
    call_arm64_in_image(&mut ctx, img_id, fn_addr as u64).ok()?;
    Some((ctx.x[0], [0, 1, 2, 3].map(|i| f64::from_bits(ctx.v[i][0]))))
}

/// A stack for arm64 code the runtime calls. Reserved, and committed as it is used; a page
/// below it catches overflow. Threads keep theirs for the next call.
struct GuestStack {
    base: usize,
    _scope: obuntu_abi_darwin::mach_sys::GuestStackScope,
}

const GUEST_STACK_BYTES: usize = 4 << 20;

thread_local! {
    static FREE_STACKS: std::cell::RefCell<FreeStacks> = const { std::cell::RefCell::new(FreeStacks(Vec::new())) };
}

struct FreeStacks(Vec<usize>);

impl Drop for FreeStacks {
    fn drop(&mut self) {
        for base in self.0.drain(..) {
            unsafe { munmap(base as *mut u8, GUEST_STACK_BYTES) };
        }
    }
}

impl GuestStack {
    fn take() -> GuestStack {
        let base = if let Ok(Some(base)) = FREE_STACKS.try_with(|f| f.borrow_mut().0.pop()) {
            base
        } else {
            let flags = MAP_PRIVATE_ANON | MAP_NORESERVE;
            let b = unsafe { mmap(std::ptr::null_mut(), GUEST_STACK_BYTES, PROT_READ | PROT_WRITE, flags, -1, 0) };
            assert!(b as isize != -1, "no memory for an arm64 stack");
            unsafe { mprotect(b, 4096, 0) };
            b as usize
        };
        let scope = obuntu_abi_darwin::mach_sys::enter_guest_stack(
            base + GUEST_STACK_BYTES,
            GUEST_STACK_BYTES - 4096,
        );
        GuestStack { base, _scope: scope }
    }

    /// Where the stack pointer starts: room above it for arguments passed on the stack.
    fn top(&self) -> u64 {
        (self.base + GUEST_STACK_BYTES - 256) as u64
    }
}

impl Drop for GuestStack {
    fn drop(&mut self) {
        if FREE_STACKS.try_with(|f| f.borrow_mut().0.push(self.base)).is_err() {
            // The thread is ending.
            unsafe { munmap(self.base as *mut u8, GUEST_STACK_BYTES) };
        }
    }
}

fn arm64_swift_closure_invoker(
    fn_addr: usize,
    context: usize,
    indirect: usize,
    arg0: usize,
) -> Option<(u64, u64, u64)> {
    let img_id = arm64_image_of(fn_addr as u64)?;
    let stack = GuestStack::take();
    let sp = stack.top();
    let mut ctx = Arm64Context::default();
    ctx.x[31] = sp;
    ctx.x[0] = arg0 as u64;
    ctx.x[8] = indirect as u64;
    ctx.x[20] = context as u64;
    ctx.x[21] = 0;
    ctx.svc_dispatch = xnu_syscall::dispatch_arm64_svc as *const () as usize as u64;
    ctx.abi_call = linker_arm64_abi_call as *const () as usize as u64;
    ctx.ibr_dispatch = linker_arm64_ibr_dispatch as *const () as usize as u64;
    ctx.simd_exec = obuntu_aot_arm64::simd_exec::obuntu_a64_simd_exec as *const () as usize as u64;
    call_arm64_in_image(&mut ctx, img_id, fn_addr as u64).ok()?;
    Some((ctx.x[0], ctx.x[1], ctx.x[21]))
}

fn arm64_swift_call_invoker(c: &obuntu_abi_swift::swiftcc::SwiftCall) -> Option<obuntu_abi_swift::swiftcc::SwiftReturn> {
    let img_id = {
        let reg = arm64_reg().lock().unwrap();
        reg.iter().find(|r| c.func >= r.va_start && c.func < r.va_end).map(|r| r.image_id)
    }?;
    let stack = GuestStack::take();
    let sp = stack.top();
    let mut ctx = Arm64Context::default();
    ctx.x[31] = sp;
    ctx.x[..6].copy_from_slice(&c.ints);
    for (i, &f) in c.fps.iter().enumerate() {
        ctx.v[i] = [f.to_bits(), 0];
    }
    // Arguments seven and eight are in registers, the rest on the stack.
    ctx.x[6] = c.more[0];
    ctx.x[7] = c.more[1];
    unsafe { std::ptr::copy_nonoverlapping(c.more[2..].as_ptr(), sp as *mut u64, c.more.len() - 2) };
    ctx.x[8] = c.indirect;
    ctx.x[20] = c.self_;
    ctx.x[21] = 0;
    ctx.x[22] = c.async_ctx;
    ctx.svc_dispatch = xnu_syscall::dispatch_arm64_svc as *const () as usize as u64;
    ctx.abi_call = linker_arm64_abi_call as *const () as usize as u64;
    ctx.ibr_dispatch = linker_arm64_ibr_dispatch as *const () as usize as u64;
    ctx.simd_exec = obuntu_aot_arm64::simd_exec::obuntu_a64_simd_exec as *const () as usize as u64;
    call_arm64_in_image(&mut ctx, img_id, c.func).ok()?;
    Some(obuntu_abi_swift::swiftcc::SwiftReturn {
        ints: [ctx.x[0], ctx.x[1], ctx.x[2], ctx.x[3]],
        fps: [0, 1, 2, 3].map(|i| f64::from_bits(ctx.v[i][0])),
        error: ctx.x[21],
    })
}

fn run_arm64_guest_fn(image_id: usize, target_live_va: u64, sp: u64, args: &[u64]) -> Result<u64, String> {
    obuntu_abi_objc::dispatch::register_guest_imp_hook(arm64_objc_imp_hook);
    obuntu_abi_swift::metadata::set_swift_generic_invoker(arm64_swift_generic_invoker);
    obuntu_abi_swift::metadata::set_arm64_code_test(is_arm64_code);
    obuntu_abi_swift::swiftcc::set_swift_closure_invoker(arm64_swift_closure_invoker);

    obuntu_abi_swift::swiftcc::set_swift_call_invoker(arm64_swift_call_invoker);
    obuntu_abi_darwin::guest_call::set_guest_c_invoker(arm64_guest_c_invoker);
    obuntu_abi_darwin::guest_call::set_guest_c_fp_invoker(arm64_guest_c_fp_invoker);
    let mut ctx = Arm64Context::default();
    ctx.x[31] = sp;
    for (i, &a) in args.iter().take(8).enumerate() {
        ctx.x[i] = a;
    }
    ctx.svc_dispatch = xnu_syscall::dispatch_arm64_svc as *const () as usize as u64;
    ctx.abi_call = linker_arm64_abi_call as *const () as usize as u64;
    ctx.ibr_dispatch = linker_arm64_ibr_dispatch as *const () as usize as u64;
    ctx.simd_exec = obuntu_aot_arm64::simd_exec::obuntu_a64_simd_exec as *const () as usize as u64;

    call_arm64_in_image(&mut ctx, image_id, target_live_va)?;
    Ok(ctx.x[0])
}

fn call_arm64_in_image(ctx: &mut Arm64Context, image_id: usize, target_live_va: u64) -> Result<(), String> {
    if image_id == crate::arm64_jit::IMAGE {
        let saved = (ctx.guest_base, ctx.native_text, ctx.pcmap_ptr, ctx.pcmap_len, ctx.pcmap_base_va, ctx.got_ptr, ctx.x[30]);
        let native = crate::arm64_jit::select(ctx, target_live_va).ok_or("no arm64 code there")?;
        ctx.tpidrro = obuntu_abi_darwin::gs_tls::ensure_darwin_gs_tls() as u64;
        crate::arm64_nest::enter(ctx, saved.6, |ctx| invoke_arm64_trampoline(ctx, native as *const u8));
        (ctx.guest_base, ctx.native_text, ctx.pcmap_ptr, ctx.pcmap_len, ctx.pcmap_base_va, ctx.got_ptr, ctx.x[30]) = saved;
        return Ok(());
    }
    let (guest_base, native_text, pcmap_ptr, pcmap_len, pcmap_base_va, entry_ptr) = {
        let reg = arm64_reg().lock().unwrap();
        let rt = reg.iter().find(|r| r.image_id == image_id).ok_or("ARM64 image not found")?;
        let off = pcmap_lookup(rt.pcmap_base_va, rt.pcmap.as_slice(), target_live_va)
            .ok_or_else(|| format!("ARM64 entry {target_live_va:#x} not found in image {image_id}"))? as usize;
        (
            rt.guest_base,
            rt.native_text as u64,
            rt.pcmap.as_ptr() as u64,
            rt.pcmap.len() as u64,
            rt.pcmap_base_va,
            (rt.native_text + off) as *const u8,
        )
    };

    // Save caller image state on host Rust stack so nested cross-image calls restore cleanly!
    let saved = (ctx.guest_base, ctx.native_text, ctx.pcmap_ptr, ctx.pcmap_len, ctx.pcmap_base_va, ctx.got_ptr, ctx.x[30]);
    ctx.guest_base = guest_base;
    ctx.native_text = native_text;
    ctx.pcmap_ptr = pcmap_ptr;
    ctx.pcmap_len = pcmap_len;
    ctx.pcmap_base_va = pcmap_base_va;
    ctx.got_ptr = image_id as u64; // identify active image_id in ctx.got_ptr

    // Where programs look for this thread's keys by themselves.
    ctx.tpidrro = obuntu_abi_darwin::gs_tls::ensure_darwin_gs_tls() as u64;
    let caller = ctx.x[30];
    crate::arm64_nest::enter(ctx, caller, |ctx| invoke_arm64_trampoline(ctx, entry_ptr));

    ctx.guest_base = saved.0;
    ctx.native_text = saved.1;
    ctx.pcmap_ptr = saved.2;
    ctx.pcmap_len = saved.3;
    ctx.pcmap_base_va = saved.4;
    ctx.got_ptr = saved.5;
    ctx.x[30] = saved.6;
    Ok(())
}

/// Whether every call from arm64 code is traced (read once: this is on the path of each call).
fn trace_arm64_calls() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("OBUNTU_MAC_TRACE").is_some())
}

/// Cross-image & Host ABI call bridge for ARM64 AOT binaries.
/// Handles:
/// 1. Cross-image ARM64 -> ARM64 dylib calls (e.g., `jq` -> `libjq.1.dylib` -> `libonig.5.dylib`)
/// 2. Apple ARM64 variadic C functions (`printf`, `fprintf`, `snprintf`, `sprintf`) where `...` lives on `[SP]`
/// 3. General 6-int + 4-float SysV x86_64 host C/Rust ABI calls (`libSystem`/`libm`/`objc`/`swift`/bridges)
extern "C" fn linker_arm64_abi_call(ctx: *mut Arm64Context, import_idx: u32) {
    if ctx.is_null() {
        return;
    }
    let c = unsafe { &mut *ctx };
    let cur_image_id = c.got_ptr as usize;
    if let Some(fast) = fast_arm64_slot(cur_image_id, import_idx as usize) {
        match fast.target {
            FastResolvedTarget::Missing => {
                eprintln!("[obuntu-mac-aot] the app called {}, which this version does not provide (image {cur_image_id})", fast.symbol);
                std::process::abort();
            }
            FastResolvedTarget::GuestArm64 { image_id, live_va } => {
                crate::diag::record_event(|| {
                    format!("arm64_abi img={cur_image_id} arm64_dylib x0={:#x} x1={:#x} x2={:#x}", c.x[0], c.x[1], c.x[2])
                });
                if trace_arm64_calls() {
                    let sym = if image_id == 1 { "libjq" } else { "arm64_dylib" };
                    eprintln!("[abi] img={cur_image_id} -> {sym} x0={:#x} x1={:#x} x2={:#x}", c.x[0], c.x[1], c.x[2]);
                }
                let _ = call_arm64_in_image(c, image_id, live_va);
                return;
            }
            FastResolvedTarget::GuestX64 { live_addr } => {
                crate::diag::record_event(|| {
                    format!("arm64_abi img={cur_image_id} x64_dylib x0={:#x} x1={:#x} x2={:#x}", c.x[0], c.x[1], c.x[2])
                });
                if trace_arm64_calls() {
                    eprintln!("[abi] img={cur_image_id} -> x64_dylib x0={:#x} x1={:#x} x2={:#x}", c.x[0], c.x[1], c.x[2]);
                }
                invoke_host_c_from_arm64(c, live_addr, "");
                return;
            }
            FastResolvedTarget::HostNative { addr, symbol } => {
                crate::diag::record_event(|| {
                    format!("arm64_abi img={cur_image_id} {symbol} x0={:#x} x1={:#x} x2={:#x}", c.x[0], c.x[1], c.x[2])
                });
                if trace_arm64_calls() {
                    eprintln!("[abi] img={cur_image_id} -> {symbol} x0={:#x} x1={:#x} x2={:#x}", c.x[0], c.x[1], c.x[2]);
                }
                invoke_host_c_from_arm64(c, addr, symbol);
                return;
            }
        }
    }
    let slot = {
        let reg = arm64_reg().lock().unwrap();
        reg.iter()
            .find(|r| r.image_id == cur_image_id)
            .and_then(|r| r.got_slots.get(import_idx as usize))
            .map(|s| (s.symbol.clone(), s.target.clone()))
    };
    let target = match slot {
        Some((_, Some(target))) => target,
        missing => {
            let known = fast_arm64_slot(cur_image_id as usize, import_idx as usize).map(|s| s.symbol.to_owned());
            let symbol = missing.map(|m| m.0).or(known).unwrap_or_else(|| format!("import {import_idx}"));
            eprintln!("[obuntu-mac-aot] the app called {symbol}, which this version does not provide (image {cur_image_id})");
            std::process::abort();
        }
    };
    crate::diag::record_event(|| {
        let sym = match &target {
            ResolvedTarget::HostNative { symbol, .. } => symbol.as_str(),
            ResolvedTarget::GuestArm64 { .. } => "arm64_dylib",
            ResolvedTarget::GuestX64 { .. } => "x64_dylib",
        };
        format!("arm64_abi img={cur_image_id} {sym} x0={:#x} x1={:#x} x2={:#x}", c.x[0], c.x[1], c.x[2])
    });
    if trace_arm64_calls() {
        let sym = match &target {
            ResolvedTarget::HostNative { symbol, .. } => symbol.as_str(),
            ResolvedTarget::GuestArm64 { image_id, .. } => if *image_id == 1 { "libjq" } else { "arm64_dylib" },
            ResolvedTarget::GuestX64 { .. } => "x64_dylib",
        };
        eprintln!("[abi] img={cur_image_id} -> {sym} x0={:#x} x1={:#x} x2={:#x}", c.x[0], c.x[1], c.x[2]);
    }

    match target {
        ResolvedTarget::GuestArm64 { image_id, live_va } => {
            let _ = call_arm64_in_image(c, image_id, live_va);
        }
        ResolvedTarget::GuestX64 { live_addr } => {
            invoke_host_c_from_arm64(c, live_addr, "");
        }
        ResolvedTarget::HostNative { addr, symbol } => {
            invoke_host_c_from_arm64(c, addr, &symbol);
        }
    }
}

/// The last library functions arm64 code called, for when it crashes: name, first four
/// arguments and where from. A thread can be cut off at any point of writing one.
const LAST: usize = 32;
struct LastCalls {
    at: std::cell::Cell<usize>,
    calls: std::cell::UnsafeCell<[(&'static str, [u64; 5]); LAST]>,
}
thread_local! {
    static LAST_CALLS: LastCalls = const { LastCalls { at: std::cell::Cell::new(0), calls: std::cell::UnsafeCell::new([("", [0; 5]); LAST]) } };
}
fn remember_call(c: &Arm64Context, symbol: &str) {
    let _ = LAST_CALLS.try_with(|l| {
        let n = l.at.get();
        // SAFETY: only this thread's own code writes here; the name is only read as long as the
        // image it is in is loaded, which it is while its code runs.
        unsafe { (*l.calls.get())[n % LAST] = (std::mem::transmute::<&str, &'static str>(symbol), [c.x[0], c.x[1], c.x[2], c.x[3], c.x[30]]) };
        l.at.set(n + 1);
    });
}
fn tell_last_calls() {
    let _ = LAST_CALLS.try_with(|l| {
        let n = l.at.get();
        for k in n.saturating_sub(LAST)..n {
            let (name, x) = unsafe { (*l.calls.get())[k % LAST] };
            eprintln!("[obuntu-mac-aot]   called {name}({:#x}, {:#x}, {:#x}, {:#x}) from {}", x[0], x[1], x[2], x[3], describe_pc(x[4]));
        }
    });
}

fn invoke_host_c_from_arm64(c: &mut Arm64Context, fn_addr: usize, symbol: &str) {
    remember_call(c, symbol);
    if obuntu_abi_darwin::marks::is_on() {
        obuntu_abi_darwin::marks::caller(c.x[30]);
    }
    if symbol.is_empty() && call_block_method(c, fn_addr) {
        return;
    }
    // Variadic and va_list functions (Apple arm64 passes `...` on the stack).
    if crate::arm64_variadic::bridge(c, fn_addr, symbol) {
        return;
    }
    if crate::arm64_nest::jump(c, symbol) {
        return;
    }
    match symbol {
        "___chkstk_darwin" | "____chkstk_darwin" => {
            // Apple stack probe ABI preserves ALL registers (including x0..x8!)
            return;
        }
        "_pthread_once" => {
            use std::sync::atomic::{AtomicI64, Ordering};
            const DARWIN_ONCE_INIT: i64 = 0x30B1_BCBA;
            const DARWIN_ONCE_DONE: i64 = 0x4f42_4e54_444f_4e45;
            const DARWIN_ONCE_BUSY: i64 = 0x4f42_4e54_4255_5359;
            let once_ptr = c.x[0] as *mut AtomicI64;
            let init_va = c.x[1];
            if once_ptr.is_null() {
                c.x[0] = 22;
                return;
            }
            let cell = unsafe { &*once_ptr };
            loop {
                let v = cell.load(Ordering::Acquire);
                if v == DARWIN_ONCE_DONE {
                    c.x[0] = 0;
                    return;
                }
                if v == DARWIN_ONCE_INIT || v == 0 {
                    if cell.compare_exchange(v, DARWIN_ONCE_BUSY, Ordering::AcqRel, Ordering::Acquire).is_ok() {
                        let _ = call_arm64_va_anywhere(c, init_va);
                        cell.store(DARWIN_ONCE_DONE, Ordering::Release);
                        c.x[0] = 0;
                        return;
                    }
                } else {
                    std::hint::spin_loop();
                }
            }
        }
        "_qsort" => {
            let base = c.x[0] as *mut u8;
            let nmemb = c.x[1] as usize;
            let size = c.x[2] as usize;
            let cmp_va = c.x[3];
            if !base.is_null() && nmemb > 1 && size > 0 && cmp_va != 0 {
                // Insertion/shell sort invoking guest ARM64 comparator cleanly with saved ctx regs
                let mut tmp = vec![0u8; size];
                let mut gap = nmemb / 2;
                while gap > 0 {
                    for i in gap..nmemb {
                        unsafe { std::ptr::copy_nonoverlapping(base.add(i * size), tmp.as_mut_ptr(), size); }
                        let mut j = i;
                        while j >= gap {
                            let saved_x = c.x;
                            c.x[0] = unsafe { base.add((j - gap) * size) as u64 };
                            c.x[1] = tmp.as_ptr() as u64;
                            let _ = call_arm64_va_anywhere(c, cmp_va);
                            let cmp = c.x[0] as i32;
                            c.x = saved_x;
                            if cmp > 0 {
                                unsafe {
                                    std::ptr::copy_nonoverlapping(base.add((j - gap) * size), base.add(j * size), size);
                                }
                                j -= gap;
                            } else {
                                break;
                            }
                        }
                        unsafe { std::ptr::copy_nonoverlapping(tmp.as_ptr(), base.add(j * size), size); }
                    }
                    gap /= 2;
                }
            }
            return;
        }
        "_exit" | "__exit" if std::env::var_os("OBUNTU_MAC_TRACE_EXIT").is_some() => {
            eprintln!("[exit-trace] {symbol}(x0={:#x}) lr={}", c.x[0], describe_pc(c.x[30]));
            let mut fp = c.x[29];
            for d in 1..=16 {
                if fp < 0x1000 || (fp & 7) != 0 { break; }
                let (next, ret) = unsafe { (*(fp as *const u64), *((fp + 8) as *const u64)) };
                if ret == 0 { break; }
                eprintln!("[exit-trace]   #{d} {}", describe_pc(ret));
                if next <= fp || next - fp > 8 * 1024 * 1024 { break; }
                fp = next;
            }
            crate::arm64_bridge::call_function(c, fn_addr, symbol);
            return;
        }
        "_objc_msgSend" | "_objc_msgSendSuper" | "_objc_msgSendSuper2" => {
            let sel = c.x[1] as *const c_char;
            let to = match symbol {
                "_objc_msgSend" => obuntu_abi_objc::dispatch::destination(c.x[0] as *mut c_void, sel),
                _ => obuntu_abi_objc::dispatch::super_destination(c.x[0] as *const _, symbol == "_objc_msgSendSuper2", sel),
            };
            let Some(to) = to else {
                // A message to nil gives back nothing of every kind.
                c.x[..2].fill(0);
                c.v[..4].fill([0, 0]);
                return;
            };
            c.x[0] = to.receiver as u64;
            if to.imp.is_null() {
                let _message = obuntu_abi_objc::dispatch::AppMessage::new([0, 1, 2, 3].map(|i| f64::from_bits(c.v[i][0])));
                let a = [2, 3, 4, 5].map(|i| c.x[i] as usize);
                c.x[0] = obuntu_abi_objc::runtime::objc_msgSend(to.receiver, sel, a[0], a[1], a[2], a[3]) as u64;
                return;
            }
            // The app's own methods take the registers as they are.
            match arm64_image_of(to.imp as u64) {
                Some(image) => drop(call_arm64_in_image(c, image, to.imp as u64)),
                None if call_block_method(c, to.imp as usize) => {}
                None => crate::arm64_bridge::call_method(c, to.imp as usize),
            }
            return;
        }
        _ => {}
    }

    crate::arm64_bridge::call_function(c, fn_addr, symbol);
}

/// Indirect branch/call (`BR`/`BLR`) dispatcher supporting intra-image jump tables,
/// cross-image ARM64 function-pointer callbacks, AND host native function pointers!
extern "C" fn linker_arm64_ibr_dispatch(ctx: *mut Arm64Context, target_va: u64) -> *const c_void {
    if ctx.is_null() || target_va == 0 || target_va == AOT_EXIT_SENTINEL {
        return std::ptr::null();
    }
    let c = unsafe { &mut *ctx };

    // Fast path: check active image's zero-copy u32 offset table directly (no lock!)
    let len = c.pcmap_len as usize;
    let ptr = c.pcmap_ptr as *const u32;
    if !ptr.is_null() && len > 0 {
        let table = unsafe { std::slice::from_raw_parts(ptr, len) };
        if let Some(off) = pcmap_lookup(c.pcmap_base_va, table, target_va) {
            return unsafe { (c.native_text as *const u8).add(off as usize) as *const c_void };
        }
    }

    // Slow path: check if target_va belongs to another loaded ARM64 image (cross-image callback!)
    if c.got_ptr as usize == crate::arm64_jit::IMAGE {
        if let Some(native) = crate::arm64_jit::same_region(c, target_va) {
            return native as *const c_void;
        }
    }
    if let Some(img_id) = arm64_image_of(target_va) {
        // Between code the program makes while it runs and the rest it may go for good, as LuaJIT's
        // interpreter does when it enters what it made and when that is left. So this is no call
        // of ours: the thread goes on there, and what returns finds its way by its address.
        let made = crate::arm64_jit::IMAGE;
        if img_id == made || c.got_ptr as usize == made {
            if let Some(native) = select_arm64_image(c, target_va) {
                // SAFETY: the stretch of arm64 code this was called from, which nothing here holds.
                unsafe { crate::arm64_nest::land(c, c.host_base, native as u64) }
            }
        }
        let _ = call_arm64_in_image(c, img_id, target_va);
        return std::ptr::null(); // already executed cleanly; BLR skips `call rax` when null!
    }

    // The way to a thread's own variables, which leaves every other register as it is.
    if target_va as usize == darwin_tlv_get_addr as *const () as usize {
        // SAFETY: the descriptor the program names.
        c.x[0] = unsafe { darwin_tlv_get_addr(c.x[0] as *mut TlvDescriptor) } as u64;
        return std::ptr::null();
    }

    // Apple `___chkstk_darwin` called indirectly via GOT (`BLR x16`) preserves ALL registers (`x0..x30`)!
    if target_va as usize == obuntu_abi_darwin::posix::darwin_chkstk_addr() {
        return std::ptr::null();
    }

    // Reverse-resolve host symbol name so special ARM64 ABI wrappers (objc_msgSend, variadics, libm, etc.) fire on indirect GOT calls too!
    let sym = abi_host::symbol_name_for_addr(target_va as usize).unwrap_or("");
    crate::diag::record_event(|| {
        format!(
            "arm64_ibr target={target_va:#x} sym={sym} lr={:#x} x20={:#x} x0={:#x} x1={:#x}",
            c.x[30], c.x[20], c.x[0], c.x[1]
        )
    });
    if trace_arm64_calls() {
        let vma_hint = crate::diag::read_proc_maps()
            .into_iter()
            .find(|v| target_va >= v.start && target_va < v.end)
            .map(|v| format!("{} {}+{:#x}", v.perms, v.label, target_va - v.start))
            .unwrap_or_else(|| "UNMAPPED".into());
        eprintln!("[ibr] target={target_va:#x} ({vma_hint}) sym={sym} x0={:#x} x1={:#x}", c.x[0], c.x[1]);
    }
    // Otherwise target_va is a host native C/Rust function pointer loaded from GOT!
    invoke_host_c_from_arm64(c, target_va as usize, sym);
    std::ptr::null()
}

/// The loaded image whose code an address is in (lock-free fast path).
fn arm64_image_of(va: u64) -> Option<usize> {
    let mut node = FAST_ARM64_RANGES.load(std::sync::atomic::Ordering::Acquire);
    // SAFETY: nodes in FAST_ARM64_RANGES are append-only and live for the process lifetime.
    while let Some(r) = unsafe { node.as_ref() } {
        if (r.va_start..r.va_end).contains(&va) {
            return Some(r.image_id);
        }
        node = r.next;
    }
    crate::arm64_jit::is_code(va).then_some(crate::arm64_jit::IMAGE)
}
fn call_arm64_va_anywhere(c: &mut Arm64Context, target_va: u64) -> Result<(), String> {
    let img_id = {
        let reg = arm64_reg().lock().unwrap();
        reg.iter()
            .find(|r| target_va >= r.va_start && target_va < r.va_end)
            .map(|r| r.image_id)
    }
    .ok_or_else(|| format!("ARM64 callback VA {target_va:#x} not in any loaded image"))?;
    call_arm64_in_image(c, img_id, target_va)
}

/// Cached W^X entry trampoline shared across all ARM64 invocations (allocated once, zero per-call mmap!).
static ARM64_TRAMPOLINE: OnceLock<usize> = OnceLock::new();

fn invoke_arm64_trampoline(ctx: &mut Arm64Context, entry: *const u8) {
    let tptr = *ARM64_TRAMPOLINE.get_or_init(|| {
        let code = obuntu_aot_arm64::entry_trampoline();
        let p = unsafe { mmap(std::ptr::null_mut(), 4096, PROT_READ | PROT_WRITE, MAP_PRIVATE_ANON, -1, 0) };
        assert!(!p.is_null() && p as isize != -1);
        unsafe {
            std::ptr::copy_nonoverlapping(code.as_ptr(), p, code.len());
            assert_eq!(mprotect(p, 4096, PROT_READ | PROT_EXEC), 0);
        }
        p as usize
    });

    let func: extern "C" fn(*mut Arm64Context, *const u8) = unsafe { std::mem::transmute(tptr) };
    func(ctx as *mut Arm64Context, entry);
}

#[cfg(test)]
mod loading_tests {
    use super::Loading;
    use std::sync::atomic::{AtomicU32, Ordering::SeqCst};

    #[test]
    fn one_thread_loads_at_a_time_and_may_load_within() {
        static INSIDE: AtomicU32 = AtomicU32::new(0);
        let all: Vec<_> = (0..8)
            .map(|_| {
                std::thread::spawn(|| {
                    for _ in 0..200 {
                        let _a = Loading::begin();
                        let _b = Loading::begin();
                        assert_eq!(INSIDE.fetch_add(1, SeqCst), 0);
                        std::thread::yield_now();
                        INSIDE.fetch_sub(1, SeqCst);
                    }
                })
            })
            .collect();
        all.into_iter().for_each(|t| t.join().unwrap());
    }
}
