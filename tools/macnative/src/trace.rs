//! OBUNTU_MAC_TRACE=1: log every macOS function a Mac program calls through its
//! imports (name + thread), in order. Generic debugging aid for any app.
//! OBUNTU_MAC_TRACE=<text> logs only calls whose name contains <text>.
//! Data imports (constants, classes) are never wrapped: only addresses in
//! executable memory get a trampoline.

use std::sync::{Mutex, OnceLock};

extern "C" {
    fn gettid() -> i32;
}

static FILTER: OnceLock<Option<String>> = OnceLock::new();
static ENTRIES: Mutex<Vec<(String, u64)>> = Mutex::new(Vec::new());
static AREA: crate::wx::CodeArea = crate::wx::CodeArea::new((STUB * MAX) as usize);
static EXEC: Mutex<Vec<(u64, u64)>> = Mutex::new(Vec::new());
const STUB: u64 = 32;
const MAX: u64 = 65536;

fn filter() -> &'static Option<String> {
    FILTER.get_or_init(|| std::env::var("OBUNTU_MAC_TRACE").ok().filter(|v| !v.is_empty() && v != "0"))
}

fn is_exec(a: u64) -> bool {
    let hit = |v: &Vec<(u64, u64)>| v.iter().any(|&(s, e)| a >= s && a < e);
    let mut v = EXEC.lock().unwrap();
    if hit(&v) {
        return true;
    }
    // refresh from /proc/self/maps (new images may have been mapped)
    v.clear();
    if let Ok(m) = std::fs::read_to_string("/proc/self/maps") {
        for l in m.lines() {
            let mut it = l.split_whitespace();
            let (Some(r), Some(p)) = (it.next(), it.next()) else { continue };
            if p.as_bytes().get(2) != Some(&b'x') {
                continue;
            }
            if let Some((s, e)) = r.split_once('-') {
                if let (Ok(s), Ok(e)) = (u64::from_str_radix(s, 16), u64::from_str_radix(e, 16)) {
                    v.push((s, e));
                }
            }
        }
    }
    hit(&v)
}

#[no_mangle]
extern "C" fn obuntu_trace_hit(idx: u64) -> u64 {
    let e = ENTRIES.lock().unwrap();
    let (name, target) = &e[idx as usize];
    let show = match filter() {
        Some(f) if f != "1" => name.contains(f.as_str()),
        _ => true,
    };
    if show {
        eprintln!("[mac {}] {}", unsafe { gettid() }, name);
    }
    *target
}

std::arch::global_asm!(
    ".globl obuntu_trace_common",
    "obuntu_trace_common:",
    "push rbp", "mov rbp, rsp",
    "push rax", "push rdi", "push rsi", "push rdx", "push rcx", "push r8", "push r9", "push r10",
    "sub rsp, 128",
    "movdqu [rsp], xmm0", "movdqu [rsp+16], xmm1", "movdqu [rsp+32], xmm2", "movdqu [rsp+48], xmm3",
    "movdqu [rsp+64], xmm4", "movdqu [rsp+80], xmm5", "movdqu [rsp+96], xmm6", "movdqu [rsp+112], xmm7",
    "mov rdi, r11",
    "call obuntu_trace_hit",
    "mov r11, rax",
    "movdqu xmm0, [rsp]", "movdqu xmm1, [rsp+16]", "movdqu xmm2, [rsp+32]", "movdqu xmm3, [rsp+48]",
    "movdqu xmm4, [rsp+64]", "movdqu xmm5, [rsp+80]", "movdqu xmm6, [rsp+96]", "movdqu xmm7, [rsp+112]",
    "add rsp, 128",
    "pop r10", "pop r9", "pop r8", "pop rcx", "pop rdx", "pop rsi", "pop rdi", "pop rax",
    "pop rbp",
    "jmp r11",
);
extern "C" {
    fn obuntu_trace_common();
}

/// Wrap a resolved import in a logging trampoline when tracing is on.
pub fn wrap(name: &str, target: u64) -> u64 {
    // objc_msgSend* are hand-written dispatchers called on every message: leave them direct
    if filter().is_none() || target == 0 || name.starts_with("_objc_msgSend") || !is_exec(target) {
        return target;
    }
    let mut e = ENTRIES.lock().unwrap();
    let idx = e.len() as u64;
    if idx >= MAX {
        return target;
    }
    if std::env::var_os("OBUNTU_MAC_TRACE_WRAPS").is_some() {
        eprintln!("[mac-trace] wrap {name} -> {target:#x}");
    }
    e.push((name.to_string(), target));
    let mut code = Vec::with_capacity(24);
    code.extend([0x49, 0xbb]);
    code.extend(idx.to_le_bytes()); // mov r11, idx
    code.extend([0xff, 0x25, 0, 0, 0, 0]); // jmp [rip+0]
    code.extend((obuntu_trace_common as u64).to_le_bytes());
    drop(e);
    AREA.write(idx * STUB, &code)
}
