//! Where arm64 code is running on each thread, and ways into it other than an ordinary call:
//! an address of it that x86_64 code calls as if it were its own, `longjmp`, and landing in a
//! handler after an exception.
//!
//! x86_64 code that has a pointer to an arm64 function (a comparison for `qsort`, a thread's
//! start, a handler to run at exit) calls it like any other. Those pages are never executable,
//! so the call faults on its first instruction with everything the caller passed still in place.
//! The fault is answered by sending the thread to [`from_x86`] instead, which makes the call.

use obuntu_aot_arm64::context::{Arm64Context, OFF_GUEST_BASE};
use obuntu_aot_arm64::AOT_EXIT_SENTINEL;
use std::cell::Cell;
use std::sync::atomic::{AtomicPtr, AtomicU64, Ordering};

/// One stretch of arm64 code on a thread's stack, started by x86_64 code.
#[derive(Clone, Copy)]
pub struct Nest {
    pub id: u64,
    pub ctx: *mut Arm64Context,
    /// Where the PC's stack was when it began.
    pub base: u64,
    /// The link register before, which `call_arm64_in_image` puts back when it returns.
    pub caller: u64,
}

thread_local! {
    /// Null when the thread runs no arm64 code. Without a destructor of its own, because arm64
    /// code still runs while the thread's other values are being taken down.
    static NESTS: Cell<*mut Vec<Nest>> = const { Cell::new(std::ptr::null_mut()) };
}

/// The stretches on this thread. Not to be kept: any call into arm64 code changes them.
fn nests<'a>() -> Option<&'a mut Vec<Nest>> {
    // SAFETY: made by `enter` on this thread, and only taken away when the last one has ended.
    unsafe { NESTS.with(Cell::get).as_mut() }
}

/// Runs `f` as a new stretch of arm64 code.
pub fn enter(ctx: &mut Arm64Context, caller: u64, f: impl FnOnce(&mut Arm64Context)) {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    if nests().is_none() {
        NESTS.with(|n| n.set(Box::into_raw(Box::default())));
    }
    let depth = nests().map_or(0, |n| {
        if let Some(last) = n.last_mut() {
            // SAFETY: the context of a stretch that is still on this thread's stack.
            last.base = unsafe { (*last.ctx).host_base };
        }
        n.push(Nest { id, ctx, base: 0, caller });
        n.len() - 1
    });
    f(ctx);
    if let Some(n) = nests() {
        n.truncate(depth);
        if depth == 0 {
            // SAFETY: made above, and nothing on this thread uses it any more.
            drop(unsafe { Box::from_raw(NESTS.with(|n| n.replace(std::ptr::null_mut()))) });
        }
    }
}

/// The stretches on this thread, outermost first.
pub fn all() -> Vec<Nest> {
    let mut all = nests().cloned().unwrap_or_default();
    if let Some(last) = all.last_mut() {
        // SAFETY: as above.
        last.base = unsafe { (*last.ctx).host_base };
    }
    all
}

/// This thread's arm64 registers, if it runs such code.
pub fn registers() -> Option<[u64; 32]> {
    // SAFETY: as above.
    nests()?.last().map(|n| unsafe { (*n.ctx).x })
}

/// Goes on at `pc` in one of the stretches on this thread, whose registers are already set.
/// Everything that began after it is given up.
pub fn go_on(nest: usize, pc: u64) -> ! {
    let n = all()[nest];
    if let Some(n) = nests() {
        n.truncate(nest + 1);
    }
    // SAFETY: see `all`.
    let ctx = unsafe { &mut *n.ctx };
    let native = crate::linker::select_arm64_image(ctx, pc).unwrap_or_else(|| {
        eprintln!("[obuntu-mac-aot] no arm64 code at {pc:#x} to go on with");
        std::process::abort()
    });
    // Stretches in other images share these registers, and what they return through has been
    // skipped: a return that is not predicted would go to where the last of them was.
    ctx.host_base = n.base;
    // SAFETY: `base` is where that stretch's stack begins, and it has not returned.
    unsafe { land(ctx, n.base, native) }
}

#[unsafe(naked)]
pub(crate) unsafe extern "C" fn land(ctx: *mut Arm64Context, base: u64, native: u64) -> ! {
    std::arch::naked_asm!(
        "mov r15, rdi",
        "mov r14, [r15 + {guest_base}]",
        // As at the start of a function that the trampoline has just called.
        "lea rsp, [rsi - 8]",
        "jmp rdx",
        guest_base = const OFF_GUEST_BASE,
    );
}

// ---------------------------------------------------------------- setjmp

/// The registers a call must preserve, in the buffer of 192 bytes a program keeps them in.
#[repr(C)]
struct JumpBuffer {
    x19_to_x30: [u64; 12],
    sp: u64,
    d8_to_d15: [u64; 8],
    nest: u64,
    mask: u32,
    has_mask: u32,
}
const _: () = assert!(std::mem::size_of::<JumpBuffer>() <= 192);
const SIG_SETMASK: i32 = 3;

fn set_jump(c: &mut Arm64Context, with_mask: bool) {
    let mut mask = 0u32;
    if with_mask {
        obuntu_abi_darwin::dir_sig::darwin_sigprocmask(SIG_SETMASK, std::ptr::null(), &mut mask);
    }
    let saved = JumpBuffer {
        x19_to_x30: std::array::from_fn(|i| c.x[19 + i]),
        sp: c.x[31],
        d8_to_d15: std::array::from_fn(|i| c.v[8 + i][0]),
        nest: all().last().map_or(0, |n| n.id),
        mask,
        has_mask: with_mask as u32,
    };
    // SAFETY: the program's own buffer.
    unsafe { (c.x[0] as *mut JumpBuffer).write_unaligned(saved) };
    c.x[0] = 0;
}

fn long_jump(c: &mut Arm64Context) -> ! {
    // SAFETY: a buffer that `set_jump` filled.
    let saved = unsafe { (c.x[0] as *const JumpBuffer).read_unaligned() };
    let value = if c.x[1] as i32 == 0 { 1 } else { c.x[1] as i32 };
    if saved.has_mask != 0 {
        obuntu_abi_darwin::dir_sig::darwin_sigprocmask(SIG_SETMASK, &saved.mask, std::ptr::null_mut());
    }
    let Some(nest) = all().iter().position(|n| n.id == saved.nest) else {
        eprintln!("[obuntu-mac-aot] longjmp to a function that has returned");
        std::process::abort();
    };
    // SAFETY: see `all`.
    let to = unsafe { &mut *all()[nest].ctx };
    to.x[19..31].copy_from_slice(&saved.x19_to_x30);
    to.x[31] = saved.sp;
    (0..8).for_each(|i| to.v[8 + i] = [saved.d8_to_d15[i], 0]);
    to.x[0] = value as u32 as u64;
    go_on(nest, saved.x19_to_x30[11])
}

/// The jumps, which have to be done where the arm64 registers are; false for other functions.
pub fn jump(c: &mut Arm64Context, symbol: &str) -> bool {
    match symbol {
        "_setjmp" => set_jump(c, true),
        "__setjmp" => set_jump(c, false),
        "_sigsetjmp" => set_jump(c, c.x[1] as i32 != 0),
        "_longjmp" | "__longjmp" | "_siglongjmp" => long_jump(c),
        _ => return false,
    }
    true
}

// ---------------------------------------------------------------- Calls from x86_64 code

/// Where arm64 images are, readable from a signal handler.
struct Span {
    start: u64,
    end: u64,
    next: *mut Span,
}
static SPANS: AtomicPtr<Span> = AtomicPtr::new(std::ptr::null_mut());

pub fn add_image(start: u64, end: u64) {
    let new = Box::into_raw(Box::new(Span { start, end, next: SPANS.load(Ordering::Acquire) }));
    // SAFETY: `new` is only shared once it is complete.
    while let Err(first) = SPANS.compare_exchange(unsafe { (*new).next }, new, Ordering::AcqRel, Ordering::Acquire) {
        unsafe { (*new).next = first };
    }
}

/// Whether this is an arm64 program.
pub fn any_image() -> bool {
    !SPANS.load(Ordering::Acquire).is_null()
}

pub fn is_code(at: u64) -> bool {
    let mut s = SPANS.load(Ordering::Acquire);
    // SAFETY: spans are never freed.
    while let Some(span) = unsafe { s.as_ref() } {
        if (span.start..span.end).contains(&at) {
            return true;
        }
        s = span.next;
    }
    false
}

const REG_R11: usize = 3;
const REG_RIP: usize = 16;

/// Answers a fault from calling arm64 code as x86_64. False if it was another fault.
pub fn answer_fault(signal: i32, info: *const u8, uctx: *mut u8) -> bool {
    const SIGSEGV: i32 = 11;
    if signal != SIGSEGV || info.is_null() || uctx.is_null() {
        return false;
    }
    let register = |i: usize| unsafe { uctx.add(40 + i * 8).cast::<u64>() };
    // SAFETY: what the kernel passes a handler.
    unsafe {
        let at = register(REG_RIP).read();
        if info.add(16).cast::<u64>().read() != at || !is_code(at) {
            return false;
        }
        // Calls leave this register to whoever is called.
        register(REG_R11).write(at);
        register(REG_RIP).write(from_x86 as *const () as u64);
    }
    true
}

#[repr(C)]
struct Passed {
    whole: [u64; 6],
    function: u64,
    stack: *const u64,
    real: [[u64; 2]; 8],
    rax: u64,
    r13: u64,
    r12: u64,
    r14: u64,
}

#[unsafe(naked)]
unsafe extern "C" fn from_x86() {
    std::arch::naked_asm!(
        "push rbp",
        "mov rbp, rsp",
        "sub rsp, {size}",
        "mov [rsp], rdi",
        "mov [rsp + 8], rsi",
        "mov [rsp + 16], rdx",
        "mov [rsp + 24], rcx",
        "mov [rsp + 32], r8",
        "mov [rsp + 40], r9",
        "mov [rsp + 48], r11",
        "lea r10, [rbp + 16]",
        "mov [rsp + 56], r10",
        "movups [rsp + 64], xmm0",
        "movups [rsp + 80], xmm1",
        "movups [rsp + 96], xmm2",
        "movups [rsp + 112], xmm3",
        "movups [rsp + 128], xmm4",
        "movups [rsp + 144], xmm5",
        "movups [rsp + 160], xmm6",
        "movups [rsp + 176], xmm7",
        "mov [rsp + 192], rax",
        "mov [rsp + 200], r13",
        "mov [rsp + 208], r12",
        "mov [rsp + 216], r14",
        "mov rdi, rsp",
        "call {call}",
        "mov rax, [rsp]",
        "mov rdx, [rsp + 8]",
        "mov rcx, [rsp + 16]",
        "mov r8, [rsp + 24]",
        "mov r12, [rsp + 208]",
        "movups xmm0, [rsp + 64]",
        "movups xmm1, [rsp + 80]",
        "movups xmm2, [rsp + 96]",
        "movups xmm3, [rsp + 112]",
        "leave",
        "ret",
        size = const std::mem::size_of::<Passed>(),
        call = sym call_passed,
    );
}
const _: () = assert!(std::mem::size_of::<Passed>() == 224);

unsafe extern "C" fn call_passed(p: *mut Passed) {
    let p = unsafe { &mut *p };
    /// How many arguments past the registers are handed on.
    const MORE: usize = 8;
    // SAFETY: the caller's own stack frame lies there.
    let stack: [u64; 2 + MORE] = std::array::from_fn(|i| unsafe { p.stack.add(i).read() });
    let mut whole = [0; 8 + MORE];
    whole[..6].copy_from_slice(&p.whole);
    whole[6..].copy_from_slice(&stack);
    match crate::linker::call_arm64_ext(p.function, &whole, &p.real, p.rax, p.r13, p.r12, p.r14) {
        Some((x, v, err)) => {
            p.whole[..4].copy_from_slice(&x);
            p.real[..4].copy_from_slice(&v);
            p.r12 = err;
        }
        None => {
            eprintln!("[obuntu-mac-aot] no arm64 function starts at {:#x}", p.function);
            std::process::abort();
        }
    }
}

pub fn is_end(pc: u64) -> bool {
    pc == AOT_EXIT_SENTINEL || pc == 0
}

// ---------------------------------------------------------------- Signals

const REG_R15: usize = 7;

/// What arm64 code a signal came to: that in progress, or that which called the function that is.
fn interrupted(uctx: *const u8, fault: bool) -> Option<obuntu_abi_darwin::signals::Interrupted> {
    // SAFETY: what the kernel passes a handler.
    let register = |i: usize| unsafe { uctx.add(40 + i * 8).cast::<u64>().read() };
    let at = if uctx.is_null() { None } else { crate::linker::arm64_pc(register(REG_RIP)) };
    let (ctx, pc) = match at {
        // Between two instructions, or at a fault, this is where it is. In the middle of one, a
        // handler that makes the program go on elsewhere would leave it half done: say that this
        // is no place for that.
        Some((pc, whole)) => (register(REG_R15) as *mut Arm64Context, if whole || fault { pc } else { 1 }),
        None => {
            let ctx = nests()?.last()?.ctx;
            // SAFETY: a stretch that is still on this thread's stack.
            (ctx, unsafe { (*ctx).x[30] })
        }
    };
    // SAFETY: as above.
    let c = unsafe { &mut *ctx };
    Some(obuntu_abi_darwin::signals::Interrupted { x: &mut c.x, v: &mut c.v, nzcv: &mut c.nzcv, exclusive: &mut c.excl_addr, fpcr: c.fpcr, fpsr: c.fpsr, pc })
}

/// Makes interrupted arm64 code go on at `pc`.
fn go_on_at(uctx: *mut u8, pc: u64) {
    // SAFETY: as in `interrupted`.
    let register = |i: usize| unsafe { uctx.add(40 + i * 8).cast::<u64>() };
    unsafe {
        if crate::linker::arm64_pc(register(REG_RIP).read()).is_none() {
            return; // it goes on by itself when the function it is in returns
        }
        let c = &mut *(register(REG_R15).read() as *mut Arm64Context);
        if let Some(native) = crate::linker::select_arm64_image(c, pc) {
            register(REG_RIP).write(native);
        }
    }
}

/// Lets the program's own signal handlers see arm64 registers.
pub fn take_signals() {
    static HOOKS: obuntu_abi_darwin::signals::Arm64Hooks =
        obuntu_abi_darwin::signals::Arm64Hooks { fault: answer_fault, interrupted, run: crate::linker::run_arm64_on, go_on: go_on_at };
    obuntu_abi_darwin::signals::set_arm64(&HOOKS);
}
