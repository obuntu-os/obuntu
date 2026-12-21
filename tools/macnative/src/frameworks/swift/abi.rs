//! Low-level helpers for the Swift Darwin ABI: raw memory access, relative
//! pointers (the encoding every Swift metadata record uses), fatal errors, and
//! the two calling-convention bridges between Rust and `swiftcc`:
//!
//! * [`SwiftCall`] / [`invoke`]: call any Swift function (self in r13, error in
//!   r12, async context in r14, indirect result in rax, up to four integer and
//!   four SSE results, arbitrary stack arguments).
//! * [`Frame`] and the `swift_entry!` macro: implement a `swiftcc` entry point in
//!   Rust. The generated assembly entry saves every argument register into a
//!   `Frame`, calls the Rust body, then loads the result registers (and r12, the
//!   error register) back from the frame.
//!
//! x86_64 swiftcc (System V based): integer arguments rdi rsi rdx rcx r8 r9,
//! then the stack; SSE arguments xmm0-xmm7; results rax rdx rcx r8 / xmm0-xmm3;
//! `swiftself` r13, `swifterror` r12, `swiftasync` r14, indirect result rax.

#![allow(dead_code)]

use std::sync::atomic::AtomicU64;

#[inline]
pub fn rd64(a: u64) -> u64 {
    unsafe { (a as *const u64).read_unaligned() }
}
#[inline]
pub fn rd32(a: u64) -> u32 {
    unsafe { (a as *const u32).read_unaligned() }
}
#[inline]
pub fn rdi32(a: u64) -> i32 {
    rd32(a) as i32
}
#[inline]
pub fn rd16(a: u64) -> u16 {
    unsafe { (a as *const u16).read_unaligned() }
}
#[inline]
pub fn rd8(a: u64) -> u8 {
    unsafe { (a as *const u8).read() }
}
#[inline]
pub fn wr64(a: u64, v: u64) {
    unsafe { (a as *mut u64).write_unaligned(v) }
}
#[inline]
pub fn wr32(a: u64, v: u32) {
    unsafe { (a as *mut u32).write_unaligned(v) }
}
#[inline]
pub fn wr16(a: u64, v: u16) {
    unsafe { (a as *mut u16).write_unaligned(v) }
}
#[inline]
pub fn wr8(a: u64, v: u8) {
    unsafe { (a as *mut u8).write(v) }
}
#[inline]
pub fn atomic64<'a>(a: u64) -> &'a AtomicU64 {
    unsafe { &*(a as *const AtomicU64) }
}

/// Safely read a `u64` from `a` without risking SIGSEGV on unmapped or `PROT_NONE` memory.
pub fn try_rd64(a: u64) -> Option<u64> {
    if a < 0x10000 || a >= 0x0000_8000_0000_0000 {
        return None;
    }
    #[repr(C)]
    struct IoVec {
        base: *mut std::ffi::c_void,
        len: usize,
    }
    extern "C" {
        fn getpid() -> i32;
        fn process_vm_readv(pid: i32, local: *const IoVec, liovcnt: usize, remote: *const IoVec, riovcnt: usize, flags: usize) -> isize;
    }
    let mut val = 0u64;
    let local = IoVec { base: &mut val as *mut u64 as *mut std::ffi::c_void, len: 8 };
    let remote = IoVec { base: a as *mut std::ffi::c_void, len: 8 };
    let n = unsafe { process_vm_readv(getpid(), &local, 1, &remote, 1, 0) };
    if n == 8 { Some(val) } else { None }
}

/// Safely read a `u32` from `a` without risking SIGSEGV on unmapped or `PROT_NONE` memory.
pub fn try_rd32(a: u64) -> Option<u32> {
    if a < 0x10000 || a >= 0x0000_8000_0000_0000 {
        return None;
    }
    #[repr(C)]
    struct IoVec {
        base: *mut std::ffi::c_void,
        len: usize,
    }
    extern "C" {
        fn getpid() -> i32;
        fn process_vm_readv(pid: i32, local: *const IoVec, liovcnt: usize, remote: *const IoVec, riovcnt: usize, flags: usize) -> isize;
    }
    let mut val = 0u32;
    let local = IoVec { base: &mut val as *mut u32 as *mut std::ffi::c_void, len: 4 };
    let remote = IoVec { base: a as *mut std::ffi::c_void, len: 4 };
    let n = unsafe { process_vm_readv(getpid(), &local, 1, &remote, 1, 0) };
    if n == 4 { Some(val) } else { None }
}

/// Safe version of [`rel_indirectable`] that uses `try_rd32`/`try_rd64` so probing
/// unvalidated candidate pointers can never SIGSEGV (even on `PROT_NONE` pages).
pub fn rel_indirectable_safe(field: u64) -> u64 {
    let Some(raw) = try_rd32(field) else {
        return 0;
    };
    let off = raw as i32;
    if off == 0 {
        return 0;
    }
    let target = field.wrapping_add((off & !1) as i64 as u64);
    if off & 1 == 0 {
        target
    } else {
        try_rd64(target).unwrap_or(0)
    }
}

/// `RelativeDirectPointer<T>`: a 32-bit signed offset from the field itself; 0 is null.
pub fn rel(field: u64) -> u64 {
    let off = rdi32(field);
    if off == 0 {
        0
    } else {
        field.wrapping_add(off as i64 as u64)
    }
}

/// `RelativeIndirectablePointer<T>`: low bit set means the target is a pointer
/// to the real pointer (a GOT slot the loader bound).
pub fn rel_indirectable(field: u64) -> u64 {
    let off = rdi32(field);
    if off == 0 {
        return 0;
    }
    let target = field.wrapping_add((off & !1) as i64 as u64);
    if off & 1 != 0 {
        rd64(target)
    } else {
        target
    }
}

/// Target of the relative indirectable pointer at `field`, or 0 if it would read memory for which
/// `readable` is false (for probing words that may not be what they look like).
pub fn rel_indirectable_checked(field: u64, readable: fn(u64) -> bool) -> u64 {
    let off = rdi32(field);
    let target = field.wrapping_add((off & !1) as i64 as u64);
    if off & 1 == 0 {
        target
    } else if readable(target) {
        rd64(target)
    } else {
        0
    }
}

/// `RelativeDirectPointerIntPair` with `bits` low tag bits (pointer target 4-byte aligned).
pub fn rel_int_pair(field: u64, mask: i32) -> (u64, u32) {
    let raw = rdi32(field);
    let tag = (raw & mask) as u32;
    let off = raw & !mask;
    if off == 0 {
        (0, tag)
    } else {
        (field.wrapping_add(off as i64 as u64), tag)
    }
}

/// `RelativeIndirectablePointerIntPair`: bit 0 = indirect, `mask` (excluding bit 0) = tag.
pub fn rel_indirectable_int_pair(field: u64, mask: i32) -> (u64, u32) {
    let raw = rdi32(field);
    let tag = ((raw & mask) >> 1) as u32;
    let off = raw & !mask & !1;
    if off == 0 {
        return (0, tag);
    }
    let target = field.wrapping_add(off as i64 as u64);
    if raw & 1 != 0 {
        (rd64(target), tag)
    } else {
        (target, tag)
    }
}

pub fn cstr(p: u64) -> String {
    if p == 0 {
        return String::new();
    }
    unsafe { std::ffi::CStr::from_ptr(p as *const std::ffi::c_char) }.to_string_lossy().into_owned()
}

pub fn cstr_bytes<'a>(p: u64) -> &'a [u8] {
    if p == 0 {
        return &[];
    }
    unsafe { std::ffi::CStr::from_ptr(p as *const std::ffi::c_char) }.to_bytes()
}

extern "C" {
    fn malloc(n: usize) -> *mut u8;
    fn calloc(n: usize, s: usize) -> *mut u8;
    fn free(p: *mut u8);
    fn posix_memalign(out: *mut *mut u8, align: usize, size: usize) -> i32;
    fn abort() -> !;
    fn write(fd: i32, b: *const u8, n: usize) -> isize;
}

/// Permanent zeroed allocation (metadata, caches: never freed, like the Swift runtime's
/// metadata allocator).
pub fn alloc_permanent(size: usize, align: usize) -> u64 {
    let size = size.max(8);
    if align <= 16 {
        unsafe { calloc(1, size) as u64 }
    } else {
        let mut p = std::ptr::null_mut();
        unsafe {
            posix_memalign(&mut p, align, size);
            std::ptr::write_bytes(p, 0, size);
        }
        p as u64
    }
}

pub fn leak_cstr(s: &str) -> u64 {
    let mut v = s.as_bytes().to_vec();
    v.push(0);
    let p = v.as_ptr() as u64;
    std::mem::forget(v);
    p
}

/// Swift runtime fatal error: message on stderr, then a crash (like `swift::fatalError`).
pub fn fatal(msg: &str) -> ! {
    let m = format!("Fatal error: {msg}\n");
    unsafe {
        write(2, m.as_ptr(), m.len());
        abort()
    }
}

// ---------------------------------------------------------------- calling Swift code

/// Everything needed to call a Swift function. Fill the inputs, call [`invoke`],
/// read `ret`/`fret`/`error`.
#[repr(C)]
#[derive(Default, Clone, Copy)]
pub struct SwiftCall {
    pub func: u64,       // 0
    pub self_: u64,      // 8   r13
    pub error: u64,      // 16  r12 in/out
    pub async_ctx: u64,  // 24  r14
    pub indirect: u64,   // 32  rax
    pub gpr: [u64; 6],   // 40  rdi rsi rdx rcx r8 r9
    pub xmm: [u64; 8],   // 88  xmm0-7 (low 64 bits)
    pub nstack: u64,     // 152
    pub stack: u64,      // 160 pointer to nstack words
    pub ret: [u64; 4],   // 168 rax rdx rcx r8
    pub fret: [u64; 4],  // 200 xmm0-3
}

std::arch::global_asm!(
    ".globl obuntu_swift_invoke",
    "obuntu_swift_invoke:",
    "push rbp",
    "mov rbp, rsp",
    "push rbx",
    "push r12",
    "push r13",
    "push r14",
    "push r15",
    "sub rsp, 8",
    "mov rbx, rdi",
    "mov rcx, [rbx + 152]",
    "test rcx, 1",
    "jz 2f",
    "sub rsp, 8",
    "2:",
    "test rcx, rcx",
    "jz 3f",
    "mov r10, [rbx + 160]",
    "4:",
    "dec rcx",
    "push qword ptr [r10 + rcx*8]",
    "test rcx, rcx",
    "jnz 4b",
    "3:",
    "movq xmm0, [rbx + 88]",
    "movq xmm1, [rbx + 96]",
    "movq xmm2, [rbx + 104]",
    "movq xmm3, [rbx + 112]",
    "movq xmm4, [rbx + 120]",
    "movq xmm5, [rbx + 128]",
    "movq xmm6, [rbx + 136]",
    "movq xmm7, [rbx + 144]",
    "mov rdi, [rbx + 40]",
    "mov rsi, [rbx + 48]",
    "mov rdx, [rbx + 56]",
    "mov rcx, [rbx + 64]",
    "mov r8, [rbx + 72]",
    "mov r9, [rbx + 80]",
    "mov r13, [rbx + 8]",
    "mov r12, [rbx + 16]",
    "mov r14, [rbx + 24]",
    "mov rax, [rbx + 32]",
    "call qword ptr [rbx]",
    "mov [rbx + 168], rax",
    "mov [rbx + 176], rdx",
    "mov [rbx + 184], rcx",
    "mov [rbx + 192], r8",
    "movq [rbx + 200], xmm0",
    "movq [rbx + 208], xmm1",
    "movq [rbx + 216], xmm2",
    "movq [rbx + 224], xmm3",
    "mov [rbx + 16], r12",
    "lea rsp, [rbp - 40]",
    "pop r15",
    "pop r14",
    "pop r13",
    "pop r12",
    "pop rbx",
    "pop rbp",
    "ret",
);

extern "C" {
    fn obuntu_swift_invoke(c: *mut SwiftCall);
}

pub fn invoke(c: &mut SwiftCall) {
    if c.func < 0x1000 {
        fatal(&format!("the runtime was about to call a missing Swift function ({:#x})\n{}", c.func, std::backtrace::Backtrace::force_capture()));
    }
    if crate::rosetta::is_guest_code(c.func) {
        crate::rosetta::call_guest_swift(c);
        return;
    }
    thread_local! {
        static DEPTH: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    }
    let d = DEPTH.with(|x| { let v = x.get() + 1; x.set(v); v });
    if d > 128 {
        eprintln!("obuntu-mac: swift::abi::invoke recursion depth {d} func={:#x} self={:#x}", c.func, c.self_);
        DEPTH.with(|x| x.set(d - 1));
        return;
    }
    unsafe { obuntu_swift_invoke(c) };
    DEPTH.with(|x| x.set(d - 1));
}

/// Call `f(args...)` with `self_` in r13 (a Swift method or a heap destroyer).
pub fn call_self(f: u64, self_: u64, args: &[u64]) -> (u64, u64) {
    let mut c = SwiftCall { func: f, self_, ..Default::default() };
    put_args(&mut c, args);
    let stack: Vec<u64>;
    if args.len() > 6 {
        stack = args[6..].to_vec();
        c.nstack = stack.len() as u64;
        c.stack = stack.as_ptr() as u64;
        invoke(&mut c);
    } else {
        invoke(&mut c);
    }
    (c.ret[0], c.ret[1])
}

/// Call a plain swiftcc function with integer arguments; returns rax, rdx.
pub fn call(f: u64, args: &[u64]) -> (u64, u64) {
    call_self(f, 0, args)
}

fn put_args(c: &mut SwiftCall, args: &[u64]) {
    for (i, a) in args.iter().take(6).enumerate() {
        c.gpr[i] = *a;
    }
}

// ---------------------------------------------------------------- Swift code calling Rust

/// Register state of a `swiftcc` call into Rust (see `swift_entry!`).
#[repr(C)]
pub struct Frame {
    pub gpr: [u64; 6],   // 0
    pub indirect: u64,   // 48  rax
    pub self_: u64,      // 56  r13
    pub error: u64,      // 64  r12 (in and out)
    pub async_ctx: u64,  // 72  r14
    pub xmm: [u64; 8],   // 80
    pub stack: u64,      // 144 first stack argument
    pub ret: [u64; 4],   // 152 rax rdx rcx r8
    pub fret: [u64; 4],  // 184 xmm0-3
}

impl Frame {
    /// The n-th integer-class argument (registers, then the caller's stack).
    pub fn arg(&self, n: usize) -> u64 {
        if n < 6 {
            self.gpr[n]
        } else if self.stack >= 0x1000 {
            rd64(self.stack + (n as u64 - 6) * 8)
        } else {
            0
        }
    }
    pub fn ret1(&mut self, a: u64) {
        self.ret[0] = a;
    }
    pub fn ret2(&mut self, a: u64, b: u64) {
        self.ret[0] = a;
        self.ret[1] = b;
    }
    pub fn ret3(&mut self, a: u64, b: u64, c: u64) {
        self.ret[0] = a;
        self.ret[1] = b;
        self.ret[2] = c;
    }
    pub fn ret4(&mut self, a: u64, b: u64, c: u64, d: u64) {
        self.ret[0] = a;
        self.ret[1] = b;
        self.ret[2] = c;
        self.ret[3] = d;
    }
}

std::arch::global_asm!(
    ".globl obuntu_swift_inbound",
    "obuntu_swift_inbound:",
    "push rbp",
    "mov rbp, rsp",
    "sub rsp, 224",
    "mov [rsp + 0], rdi",
    "mov [rsp + 8], rsi",
    "mov [rsp + 16], rdx",
    "mov [rsp + 24], rcx",
    "mov [rsp + 32], r8",
    "mov [rsp + 40], r9",
    "mov [rsp + 48], rax",
    "mov [rsp + 56], r13",
    "mov [rsp + 64], r12",
    "mov [rsp + 72], r14",
    "movq [rsp + 80], xmm0",
    "movq [rsp + 88], xmm1",
    "movq [rsp + 96], xmm2",
    "movq [rsp + 104], xmm3",
    "movq [rsp + 112], xmm4",
    "movq [rsp + 120], xmm5",
    "movq [rsp + 128], xmm6",
    "movq [rsp + 136], xmm7",
    "lea r10, [rbp + 16]",
    "mov [rsp + 144], r10",
    "xor eax, eax",
    "mov [rsp + 152], rax",
    "mov [rsp + 160], rax",
    "mov [rsp + 168], rax",
    "mov [rsp + 176], rax",
    "mov rdi, rsp",
    "call r11",
    "mov rax, [rsp + 152]",
    "mov rdx, [rsp + 160]",
    "mov rcx, [rsp + 168]",
    "mov r8, [rsp + 176]",
    "movq xmm0, [rsp + 184]",
    "movq xmm1, [rsp + 192]",
    "movq xmm2, [rsp + 200]",
    "movq xmm3, [rsp + 208]",
    "mov r12, [rsp + 64]",
    "leave",
    "ret",
);

/// Define a `swiftcc` entry point `$asm` whose body is `fn $body(&mut Frame)`.
/// `swift_entry!(entry_name, body_fn);` then `entry_name` is an `extern "C"`
/// symbol usable as a function address.
#[macro_export]
macro_rules! swift_entry {
    ($entry:ident, $body:path) => {
        std::arch::global_asm!(
            concat!(".globl ", stringify!($entry)),
            concat!(stringify!($entry), ":"),
            "lea r11, [rip + {f}]",
            "jmp obuntu_swift_inbound",
            f = sym $body,
        );
    };
}

/// Address of an assembly-level symbol declared through `swift_entry!`.
#[macro_export]
macro_rules! entry_addr {
    ($entry:ident) => {{
        extern "C" {
            fn $entry();
        }
        static NOTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        let address = $entry as *const () as u64;
        if !NOTED.swap(true, std::sync::atomic::Ordering::Relaxed) {
            $crate::rosetta::bridge::note_swift_entry(address);
        }
        address
    }};
}

#[cfg(test)]
mod tests {
    use super::*;

    extern "C" fn body_sum(f: &mut Frame) {
        // self + a0 + a7 (stack), error = a1, second result = indirect
        let s = f.self_ + f.arg(0) + f.arg(7);
        f.error = f.arg(1);
        f.ret2(s, f.indirect);
        f.fret[0] = f64::to_bits(f64::from_bits(f.xmm[0]) * 2.0);
    }
    crate::swift_entry!(obuntu_test_entry_sum, body_sum);

    #[test]
    fn swiftcc_round_trip() {
        let f = crate::entry_addr!(obuntu_test_entry_sum);
        let stack = [70u64, 80];
        let mut c = SwiftCall { func: f, self_: 1000, indirect: 0xabc, ..Default::default() };
        c.gpr = [1, 2, 3, 4, 5, 6];
        c.nstack = 2;
        c.stack = stack.as_ptr() as u64;
        c.xmm[0] = 1.5f64.to_bits();
        invoke(&mut c);
        assert_eq!(c.ret[0], 1000 + 1 + 80);
        assert_eq!(c.ret[1], 0xabc);
        assert_eq!(c.error, 2);
        assert_eq!(f64::from_bits(c.fret[0]), 3.0);
    }

    #[test]
    fn relative_pointers() {
        let mut buf = [0i32; 8];
        let base = buf.as_mut_ptr() as u64;
        buf[1] = 8; // field at +4 -> +12
        assert_eq!(rel(base + 4), base + 12);
        buf[2] = 0;
        assert_eq!(rel(base + 8), 0);
        // indirect: +16 points at a slot holding 0x1234
        let slot = Box::new(0x1234u64);
        let off = (&*slot as *const u64 as i64) - (base as i64 + 12);
        if off.abs() < i32::MAX as i64 {
            buf[3] = off as i32 | 1;
            assert_eq!(rel_indirectable(base + 12), 0x1234);
        }
    }
}
