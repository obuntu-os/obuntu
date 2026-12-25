//! Minimal `x86_64` `swiftcc` inbound trampoline for Swift overlay methods that receive
//! `swiftself` in `r13`, indirect resilient results (`sret`) in `rax`, floating-point args
//! in `xmm0..xmm3`, and return up to 4 GPR words (`rax`, `rdx`, `rcx`, `r8`).

#[repr(C)]
#[derive(Default, Clone, Copy, Debug)]
pub struct SwiftFrame {
    /// Integer argument registers: `rdi, rsi, rdx, rcx, r8, r9` (x86_64) or `x0..x5` (arm64).
    pub gpr: [u64; 6],
    /// Indirect result pointer (`rax` / `x8`).
    pub indirect: u64,
    /// `swiftself` (`r13` / `x20`).
    pub self_: u64,
    /// `swifterror` (`r12` / `x21`).
    pub error: u64,
    /// `swiftasync` (`r14` / `x22`).
    pub async_ctx: u64,
    /// Integer return values: `rax, rdx, rcx, r8` / `x0..x3`.
    pub ret: [u64; 4],
    /// Floating-point arguments (`xmm0..xmm7` / `v0..v7`, raw bits).
    pub xmm: [u64; 8],
    /// Floating-point return values (`xmm0..xmm3` / `v0..v3`, raw bits).
    pub fret: [u64; 4],
    /// Address of the first stack-passed argument.
    pub stack: u64,
    /// arm64's 7th and 8th integer argument registers (`x6`, `x7`).
    pub gpr_ext: [u64; 2],
    /// Calling architecture: 0 = x86_64, 1 = arm64.
    pub arch: u64,
}

impl SwiftFrame {
    /// Integer argument `idx`, including those passed in arm64's extra registers or on the
    /// stack.
    #[inline]
    pub fn arg(&self, idx: usize) -> u64 {
        if idx < 6 {
            return self.gpr[idx];
        }
        let regs = if self.arch == 1 { 8 } else { 6 };
        if idx < regs {
            return self.gpr_ext[idx - 6];
        }
        if self.stack < 0x1000 {
            return 0;
        }
        unsafe { *((self.stack as *const u64).add(idx - regs)) }
    }

    #[inline]
    pub fn f64_arg(&self, idx: usize) -> f64 {
        f64::from_bits(self.xmm.get(idx).copied().unwrap_or(0))
    }

    /// Returns floating-point values in the first FP return registers.
    #[inline]
    pub fn ret_f64(&mut self, vals: &[f64]) {
        for (i, v) in vals.iter().take(4).enumerate() {
            self.fret[i] = v.to_bits();
        }
    }

    #[inline]
    pub fn ret1(&mut self, r0: u64) {
        self.ret[0] = r0;
    }

    #[inline]
    pub fn ret2(&mut self, r0: u64, r1: u64) {
        self.ret[0] = r0;
        self.ret[1] = r1;
    }

    #[inline]
    pub fn ret4(&mut self, r0: u64, r1: u64, r2: u64, r3: u64) {
        self.ret[0] = r0;
        self.ret[1] = r1;
        self.ret[2] = r2;
        self.ret[3] = r3;
    }

    #[inline]
    pub fn write_indirect_u64(&mut self, val: u64) {
        let p = self.indirect as usize;
        if p >= 0x1000 && p < 0x0000_8000_0000_0000 && (p & 7) == 0 {
            unsafe {
                *(p as *mut u64) = val;
            }
        }
        self.ret[0] = val;
    }
}

#[cfg(target_arch = "x86_64")]
std::arch::global_asm!(
    ".text",
    ".globl obuntu_aot_swift_inbound",
    "obuntu_aot_swift_inbound:",
    "push rbp",
    "mov rbp, rsp",
    "sub rsp, 240",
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
    "xor eax, eax",
    "mov [rsp + 80], rax",
    "mov [rsp + 88], rax",
    "mov [rsp + 96], rax",
    "mov [rsp + 104], rax",
    "movq [rsp + 112], xmm0",
    "movq [rsp + 120], xmm1",
    "movq [rsp + 128], xmm2",
    "movq [rsp + 136], xmm3",
    "movq [rsp + 144], xmm4",
    "movq [rsp + 152], xmm5",
    "movq [rsp + 160], xmm6",
    "movq [rsp + 168], xmm7",
    "mov [rsp + 176], rax",
    "mov [rsp + 184], rax",
    "mov [rsp + 192], rax",
    "mov [rsp + 200], rax",
    "lea r10, [rbp + 16]",
    "mov [rsp + 208], r10",
    "mov [rsp + 216], rax",
    "mov [rsp + 224], rax",
    "mov [rsp + 232], rax",
    "mov rdi, rsp",
    "call r11",
    "mov rax, [rsp + 80]",
    "mov rdx, [rsp + 88]",
    "mov rcx, [rsp + 96]",
    "mov r8, [rsp + 104]",
    "movq xmm0, [rsp + 176]",
    "movq xmm1, [rsp + 184]",
    "movq xmm2, [rsp + 192]",
    "movq xmm3, [rsp + 200]",
    "mov r12, [rsp + 64]",
    "leave",
    "ret",

    ".globl obuntu_aot_swift_async_inbound",
    "obuntu_aot_swift_async_inbound:",
    "push rbp",
    "mov rbp, rsp",
    "sub rsp, 320",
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
    "xor eax, eax",
    "mov [rsp + 80], rax",
    "mov [rsp + 88], rax",
    "mov [rsp + 96], rax",
    "mov [rsp + 104], rax",
    "movq [rsp + 112], xmm0",
    "movq [rsp + 120], xmm1",
    "movq [rsp + 128], xmm2",
    "movq [rsp + 136], xmm3",
    "movq [rsp + 144], xmm4",
    "movq [rsp + 152], xmm5",
    "movq [rsp + 160], xmm6",
    "movq [rsp + 168], xmm7",
    "mov [rsp + 176], rax",
    "mov [rsp + 184], rax",
    "mov [rsp + 192], rax",
    "mov [rsp + 200], rax",
    "lea r10, [rbp + 16]",
    "mov [rsp + 208], r10",
    "mov [rsp + 216], rax",
    "mov [rsp + 224], rax",
    "mov [rsp + 232], rax",
    "mov [rsp + 304], r11",
    "call obuntu_aot_enter_async_entry",
    "mov rdi, rsp",
    "mov r11, [rsp + 304]",
    "call r11",
    "lea rdi, [rsp + 240]",
    "call obuntu_aot_take_async_tail",
    "cmp rax, 1",
    "je 2f",
    "cmp rax, 2",
    "je 3f",
    "mov rax, [rsp + 80]",
    "mov rdx, [rsp + 88]",
    "mov rcx, [rsp + 96]",
    "mov r8, [rsp + 104]",
    "movq xmm0, [rsp + 176]",
    "movq xmm1, [rsp + 184]",
    "movq xmm2, [rsp + 192]",
    "movq xmm3, [rsp + 200]",
    "mov r12, [rsp + 64]",
    "leave",
    "ret",
    "2:",
    "mov r11, [rsp + 240]",
    "mov rdi, [rsp + 248]",
    "mov rsi, [rsp + 256]",
    "mov rdx, [rsp + 264]",
    "mov rcx, [rsp + 272]",
    "mov r13, [rsp + 280]",
    "mov r14, [rsp + 288]",
    "leave",
    "jmp r11",
    "3:",
    "leave",
    "ret 8",

    ".globl obuntu_aot_swift_tail_call",
    "obuntu_aot_swift_tail_call:",
    "push rbp",
    "mov rbp, rsp",
    "push rbx",
    "push r12",
    "push r13",
    "push r14",
    "push r15",
    "sub rsp, 8",
    "mov r11, [rdi + 0]",
    "mov rsi, [rdi + 16]",
    "mov rdx, [rdi + 24]",
    "mov rcx, [rdi + 32]",
    "mov r13, [rdi + 40]",
    "mov r14, [rdi + 48]",
    "mov rdi, [rdi + 8]",
    "call r11",
    "lea rsp, [rbp - 40]",
    "pop r15",
    "pop r14",
    "pop r13",
    "pop r12",
    "pop rbx",
    "pop rbp",
    "ret",
);

/// Define a `swifttailcc` x86_64 assembly entry `$entry` for host-implemented Swift async
/// functions. When invoked from Apple's `libswift_Concurrency.dylib`, synchronously completed
/// continuations musttail-jump directly to `ctx->resume` and suspensions return with `ret 8`;
/// when invoked from our Rust `run_chain`, returns normally so `run_chain` drains `NEXT`.
#[cfg(target_arch = "x86_64")]
#[macro_export]
macro_rules! swift_async_entry {
    ($entry:ident, $body:path) => {
        std::arch::global_asm!(
            ".text",
            concat!(".globl ", stringify!($entry)),
            concat!(stringify!($entry), ":"),
            "lea r11, [rip + {f}]",
            "jmp obuntu_aot_swift_async_inbound",
            f = sym $body,
        );
    };
}

/// Define a `swiftcc` x86_64 assembly entry `$entry` forwarding into `extern "C" fn(&mut SwiftFrame)`.
#[cfg(target_arch = "x86_64")]
#[macro_export]
macro_rules! swift_entry {
    ($entry:ident, $body:path) => {
        std::arch::global_asm!(
            ".text",
            concat!(".globl ", stringify!($entry)),
            concat!(stringify!($entry), ":"),
            "lea r11, [rip + {f}]",
            "jmp obuntu_aot_swift_inbound",
            f = sym $body,
        );
    };
}

#[cfg(target_arch = "x86_64")]
#[macro_export]
macro_rules! swift_entry_addr {
    ($entry:ident) => {{
        extern "C" {
            fn $entry();
        }
        $entry as *const () as usize
    }};
}

/// Optional host hook for invoking foreign-architecture (e.g. ARM64) Swift closures
/// (`fn_addr`, `context` in `x20`, `indirect` in `x8`, `arg0` in `x0`), returning
/// `Some((r0, r1, swifterror))` when handled.
pub type SwiftClosureInvoker = fn(
    fn_addr: usize,
    context: usize,
    indirect: usize,
    arg0: usize,
) -> Option<(u64, u64, u64)>;

static SWIFT_CLOSURE_INVOKER: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

pub fn set_swift_closure_invoker(invoker: SwiftClosureInvoker) {
    SWIFT_CLOSURE_INVOKER.store(invoker as usize, std::sync::atomic::Ordering::Release);
}

/// Invoke a compiled `swiftcc` closure (`func`, `context` in `r13`/`x20`, `indirect` in `rax`/`x8`,
/// `arg0` in `rdi`/`x0`), returning `(r0, r1, swifterror)`. Uses the registered foreign closure
/// invoker if present, otherwise executes native x86_64 code only if the prologue validates.
#[cfg(target_arch = "x86_64")]
pub fn call_swift_closure(func: u64, context: u64, indirect: u64, arg0: u64) -> (u64, u64, u64) {
    if func < 0x1000 {
        return (0, 0, 0);
    }
    let hook_ptr = SWIFT_CLOSURE_INVOKER.load(std::sync::atomic::Ordering::Acquire);
    if hook_ptr != 0 {
        let hook: SwiftClosureInvoker = unsafe { std::mem::transmute(hook_ptr) };
        if let Some(res) = hook(func as usize, context as usize, indirect as usize, arg0 as usize) {
            return res;
        }
    }
    if !crate::metadata::is_native_code(func as usize) {
        return (0, 0, 0);
    }
    let mut r0: u64;
    let mut r1: u64;
    let mut err: u64;
    unsafe {
        std::arch::asm!(
            "push r13",
            "push r12",
            "mov r13, {ctx}",
            "xor r12d, r12d",
            "call {f}",
            "mov rcx, r12",
            "pop r12",
            "pop r13",
            f = in(reg) func,
            ctx = in(reg) context,
            inout("rax") indirect => r0,
            in("rdi") arg0,
            out("rdx") r1,
            out("rcx") err,
            out("r8") _,
            out("r9") _,
            out("r10") _,
            out("r11") _,
            clobber_abi("C"),
        );
    }
    (r0, r1, err)
}

/// Invoke a compiled x86_64 `swiftcc` protocol witness function with `self` in `r13`,
/// `indirect` in `rax`, and 4 integer args in `(rdi, rsi, rdx, rcx)`, returning `(rax, rdx, r12_err)`.
#[cfg(target_arch = "x86_64")]
pub fn call_swift_thunk(
    func: u64,
    self_reg: u64,
    indirect: u64,
    a0: u64,
    a1: u64,
    a2: u64,
    a3: u64,
) -> (u64, u64, u64) {
    if func < 0x1000 {
        return (0, 0, 0);
    }
    let r = crate::rt::call(func, self_reg, indirect, &[a0, a1, a2, a3]);
    (r.ints[0], r.ints[1], r.error)
}

/// Test helper that invokes a `swiftcc` x86_64 entry point with explicit `r13` (`self_`),
/// `rax` (`indirect`), and `(rdi, rsi, rdx)` arguments, returning `(rax, rdx)`.
#[cfg(all(test, target_arch = "x86_64"))]
pub fn test_invoke_swiftcc(
    func_addr: usize,
    self_reg: u64,
    indirect_reg: u64,
    a0: u64,
    a1: u64,
    a2: u64,
) -> (u64, u64) {
    let mut r0: u64;
    let mut r1: u64;
    unsafe {
        std::arch::asm!(
            "push r13",
            "push r12",
            "mov r13, {self_in}",
            "xor r12d, r12d",
            "call {func}",
            "pop r12",
            "pop r13",
            func = in(reg) func_addr,
            self_in = in(reg) self_reg,
            inout("rax") indirect_reg => r0,
            in("rdi") a0,
            in("rsi") a1,
            inout("rdx") a2 => r1,
            out("rcx") _,
            out("r8") _,
            out("r9") _,
            out("r10") _,
            out("r11") _,
            clobber_abi("C"),
        );
    }
    (r0, r1)
}

/// Invoke a compiled x86_64 `swiftcc` function with 5 integer arguments `(rdi..r8)` and
/// `r13` (`swiftself`), returning all 4 integer return registers `(rax, rdx, rcx, r8)`.
#[cfg(target_arch = "x86_64")]
#[allow(clippy::too_many_arguments)]
pub fn call_swift_thunk_ret4(
    func: u64,
    self_reg: u64,
    indirect: u64,
    a0: u64,
    a1: u64,
    a2: u64,
    a3: u64,
    a4: u64,
) -> (u64, u64, u64, u64) {
    if func < 0x1000 {
        return (0, 0, 0, 0);
    }
    let r = crate::rt::call(func, self_reg, indirect, &[a0, a1, a2, a3, a4]);
    (r.ints[0], r.ints[1], r.ints[2], r.ints[3])
}

/// A complete outbound `swiftcc` call: `swiftself`, the indirect-result pointer, six
/// integer argument registers and the integer arguments after those, and four
/// floating-point argument registers. `more` goes on the stack of an Intel callee; an arm64
/// callee expects the first two in `x6` and `x7`. `async_ctx` is the context of an async
/// function (`r14` / `x22`).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct SwiftCall {
    pub func: u64,
    pub self_: u64,
    pub indirect: u64,
    pub ints: [u64; 6],
    pub more: [u64; 8],
    pub fps: [f64; 4],
    pub async_ctx: u64,
}

/// The registers a `swiftcc` callee returns: four integer words, four floating-point
/// values and `swifterror`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct SwiftReturn {
    pub ints: [u64; 4],
    pub fps: [f64; 4],
    pub error: u64,
}

/// Runs a `swiftcc` call in a foreign-architecture image (arm64: `x20` self, `x8`
/// indirect, `x0..x5`, `v0..v3`, `x21` error); `None` when `func` is not in such an image.
pub type SwiftCallInvoker = fn(&SwiftCall) -> Option<SwiftReturn>;

static SWIFT_CALL_INVOKER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

pub fn set_swift_call_invoker(invoker: SwiftCallInvoker) {
    SWIFT_CALL_INVOKER.store(invoker as usize, std::sync::atomic::Ordering::Release);
}

/// Calls a compiled Swift function (an app's witness, accessor or closure) with the full
/// `swiftcc` register set, on whichever architecture the function was compiled for.
pub fn swift_call(c: &SwiftCall) -> SwiftReturn {
    if c.func < 0x1000 {
        return SwiftReturn::default();
    }
    let hook = SWIFT_CALL_INVOKER.load(std::sync::atomic::Ordering::Acquire);
    if hook != 0 {
        let hook: SwiftCallInvoker = unsafe { std::mem::transmute(hook) };
        if let Some(r) = hook(c) {
            return r;
        }
    }
    swift_call_native(c)
}

// The callee may be one that pops its own stack arguments (async functions do), so the stack
// pointer is recovered from the frame.
#[cfg(target_arch = "x86_64")]
std::arch::global_asm!(
    ".text",
    "obuntu_aot_swift_outbound:",
    "push rbp",
    "mov rbp, rsp",
    "push rbx",
    "push r12",
    "push r13",
    "push r14",
    "push r15",
    "push rsi",
    "push [rdi + 128]",
    "push [rdi + 120]",
    "push [rdi + 112]",
    "push [rdi + 104]",
    "push [rdi + 96]",
    "push [rdi + 88]",
    "push [rdi + 80]",
    "push [rdi + 72]",
    "movsd xmm0, [rdi + 136]",
    "movsd xmm1, [rdi + 144]",
    "movsd xmm2, [rdi + 152]",
    "movsd xmm3, [rdi + 160]",
    "mov r11, [rdi]",
    "mov r13, [rdi + 8]",
    "mov rax, [rdi + 16]",
    "mov rsi, [rdi + 32]",
    "mov rdx, [rdi + 40]",
    "mov rcx, [rdi + 48]",
    "mov r8, [rdi + 56]",
    "mov r9, [rdi + 64]",
    "mov r14, [rdi + 168]",
    "mov rdi, [rdi + 24]",
    "xor r12d, r12d",
    "call r11",
    "mov rsi, [rbp - 48]",
    "mov [rsi], rax",
    "mov [rsi + 8], rdx",
    "mov [rsi + 16], rcx",
    "mov [rsi + 24], r8",
    "movsd [rsi + 32], xmm0",
    "movsd [rsi + 40], xmm1",
    "movsd [rsi + 48], xmm2",
    "movsd [rsi + 56], xmm3",
    "mov [rsi + 64], r12",
    "lea rsp, [rbp - 40]",
    "pop r15",
    "pop r14",
    "pop r13",
    "pop r12",
    "pop rbx",
    "pop rbp",
    "ret",
);

#[cfg(target_arch = "x86_64")]
fn swift_call_native(c: &SwiftCall) -> SwiftReturn {
    unsafe extern "C" {
        fn obuntu_aot_swift_outbound(call: *const SwiftCall, out: *mut SwiftReturn);
    }
    let mut r = SwiftReturn::default();
    unsafe { obuntu_aot_swift_outbound(c, &mut r) };
    r
}

#[cfg(not(target_arch = "x86_64"))]
fn swift_call_native(_c: &SwiftCall) -> SwiftReturn {
    SwiftReturn::default()
}

/// The Rust body behind a [`swift_entry!`] trampoline at `addr` (`lea r11, [rip+body]`
/// followed by `jmp obuntu_aot_swift_inbound`), so callers on another architecture can build
/// the [`SwiftFrame`] themselves and call the body directly.
#[cfg(target_arch = "x86_64")]
pub fn swift_entry_body(addr: usize) -> Option<extern "C" fn(&mut SwiftFrame)> {
    if addr < 0x1000 {
        return None;
    }
    let code = unsafe { std::slice::from_raw_parts(addr as *const u8, 12) };
    if code[0..3] != [0x4c, 0x8d, 0x1d] || code[7] != 0xe9 {
        return None;
    }
    let lea_disp = i32::from_le_bytes(code[3..7].try_into().ok()?) as isize;
    let jmp_disp = i32::from_le_bytes(code[8..12].try_into().ok()?) as isize;
    let body = (addr + 7).wrapping_add_signed(lea_disp);
    let jmp_target = (addr + 12).wrapping_add_signed(jmp_disp);
    extern "C" {
        fn obuntu_aot_swift_inbound();
    }
    if jmp_target != obuntu_aot_swift_inbound as *const () as usize {
        return None;
    }
    Some(unsafe { std::mem::transmute::<usize, extern "C" fn(&mut SwiftFrame)>(body) })
}
