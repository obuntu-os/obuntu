//! Signals as a Mac program sees them: its own numbers and codes, and a record of the registers
//! laid out as a Mac lays it out, which a handler may change before the program goes on.
//!
//! The kernel here calls [`arrive`] for every signal the program handles, and that calls the
//! program's handler.

use crate::dir_sig::{darwin_to_linux_sig, darwin_to_linux_sigmask, linux_to_darwin_sig, linux_to_darwin_sigmask, DarwinSigaction};
use crate::guest_call;
use std::ffi::{c_int, c_void};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicUsize, Ordering};
use std::sync::Mutex;

const DEFAULT: usize = 0;
const IGNORE: usize = 1;
const FAILED: usize = usize::MAX;

const SIGBUS: c_int = 10;
const SIGSEGV: c_int = 11;
const LINUX_SIGBUS: c_int = 7;

const LINUX_SIGINFO: c_int = 4;
const LINUX_NODEFER: c_int = 0x4000_0000;
const LINUX_RESTART: c_int = 0x1000_0000;
const LINUX_ONSTACK: c_int = 0x0800_0000;
const RESETHAND: c_int = 4;
const NODEFER: c_int = 0x10;

/// What the program asked for, by Mac number.
struct Handler {
    function: AtomicUsize,
    mask: AtomicU32,
    flags: AtomicI32,
}
static HANDLERS: [Handler; 32] = [const { Handler { function: AtomicUsize::new(0), mask: AtomicU32::new(0), flags: AtomicI32::new(0) } }; 32];

#[repr(C)]
#[derive(Clone, Copy)]
struct LinuxAction {
    function: usize,
    mask: [u64; 16],
    flags: c_int,
    restorer: usize,
}
const _: () = assert!(std::mem::size_of::<LinuxAction>() == 152);
const NO_ACTION: LinuxAction = LinuxAction { function: 0, mask: [0; 16], flags: 0, restorer: 0 };

/// What was there before the program's first handler: the engine's own crash report.
static BEFORE: Mutex<[Option<LinuxAction>; 65]> = Mutex::new([None; 65]);
static BEFORE_FUNCTION: [AtomicUsize; 65] = [const { AtomicUsize::new(0) }; 65];

extern "C" {
    fn __sigaction(sig: c_int, new: *const LinuxAction, old: *mut LinuxAction) -> c_int;
}

/// Lets the engine have a fault that is none to the program; true if it dealt with it.
pub type FaultHook = fn(c_int, *const u8, *mut u8) -> bool;
static FAULT_HOOK: AtomicUsize = AtomicUsize::new(0);

/// The state of interrupted arm64 code: its registers and where it was.
pub struct Interrupted {
    pub x: *mut [u64; 32],
    pub v: *mut [[u64; 2]; 32],
    pub nzcv: *mut u64,
    /// What an exclusive load remembered, which a signal makes it forget.
    pub exclusive: *mut u64,
    pub fpcr: u64,
    pub fpsr: u64,
    pub pc: u64,
}
pub struct Arm64Hooks {
    pub fault: FaultHook,
    pub interrupted: fn(uctx: *const u8, fault: bool) -> Option<Interrupted>,
    /// Calls arm64 code with its stack pointer here.
    pub run: fn(function: usize, arguments: &[u64], sp: u64),
    /// Goes on somewhere else than where it was.
    pub go_on: fn(uctx: *mut u8, pc: u64),
}
static ARM64: AtomicUsize = AtomicUsize::new(0);
static KEEP_FAULTS: AtomicBool = AtomicBool::new(false);

pub fn set_arm64(hooks: &'static Arm64Hooks) {
    FAULT_HOOK.store(hooks.fault as usize, Ordering::Release);
    ARM64.store(hooks as *const Arm64Hooks as usize, Ordering::Release);
    KEEP_FAULTS.store(true, Ordering::Release);
}

/// A signal that must stay deliverable whatever the program blocks: arm64 code is called by way
/// of a fault, and one that is blocked ends the program.
pub(crate) fn never_blocked() -> u64 {
    if KEEP_FAULTS.load(Ordering::Relaxed) { 1 << (SIGSEGV - 1) } else { 0 }
}

fn fault_hook(sig: c_int, info: *const u8, uctx: *mut u8) -> bool {
    let f = FAULT_HOOK.load(Ordering::Acquire);
    // SAFETY: only ever set to such a function.
    f != 0 && unsafe { std::mem::transmute::<usize, FaultHook>(f) }(sig, info, uctx)
}

fn is_fault(linux: c_int) -> bool {
    matches!(linux, 4 | 5 | 7 | 8 | 11)
}

// ---------------------------------------------------------------- Layouts

#[repr(C)]
#[derive(Default)]
struct MacInfo {
    signo: c_int,
    errno: c_int,
    code: c_int,
    pid: c_int,
    uid: u32,
    status: c_int,
    address: u64,
    value: u64,
    band: i64,
    pad: [u64; 7],
}
const _: () = assert!(std::mem::size_of::<MacInfo>() == 104);

#[repr(C)]
#[derive(Default)]
struct MacContext {
    on_stack: c_int,
    mask: u32,
    stack_at: u64,
    stack_size: u64,
    stack_flags: c_int,
    link: u64,
    size: u64,
    registers: u64,
}
const _: () = assert!(std::mem::size_of::<MacContext>() == 56);

#[repr(C)]
struct IntelRegisters {
    trap: u16,
    cpu: u16,
    error: u32,
    fault: u64,
    /// rax rbx rcx rdx rdi rsi rbp rsp r8-r15 rip rflags cs fs gs
    all: [u64; 21],
    float_head: [u32; 2],
    float: [u8; 512],
    float_tail: u32,
}
const _: () = assert!(std::mem::offset_of!(IntelRegisters, float) == 192);

#[repr(C, align(16))]
struct ArmRegisters {
    fault: u64,
    syndrome: u32,
    exception: u32,
    /// x0-x30, sp, pc
    x: [u64; 33],
    cpsr: u32,
    pad: u32,
    v: [[u64; 2]; 32],
    fpsr: u32,
    fpcr: u32,
}
const _: () = assert!(std::mem::offset_of!(ArmRegisters, v) == 288);

/// Where Linux keeps each register of `IntelRegisters::all`, up to the flags.
const GREGS: [usize; 18] = [13, 11, 14, 12, 8, 9, 10, 15, 0, 1, 2, 3, 4, 5, 6, 7, 16, 17];
const GREGS_AT: usize = 40;
const FLOATS_AT: usize = 224;
const MASK_AT: usize = 296;

fn mac_code(linux: c_int, code: c_int) -> c_int {
    match code {
        0 | -6 => 0x10001, // sent by a program
        -1 => 0x10002,
        -2 => 0x10003,
        -3 => 0x10005,
        -4 => 0x10004,
        _ => match (linux, code) {
            (8, 1) => 7, // whole number divided by zero
            (8, 2) => 8,
            (8, 3..=8) => code - 2,
            (4, 2) => 4,
            (4, 3) => 5,
            (4, 4) => 2,
            (4, 5) => 3,
            (4, 0x80) | (11, 0x80) => 0,
            _ => code,
        },
    }
}

/// # Safety
/// `at` must be what the kernel gave a handler.
unsafe fn mac_info(linux: c_int, signo: c_int, at: *const u8) -> MacInfo {
    let word = |o: usize| unsafe { at.add(o).cast::<c_int>().read() };
    let long = |o: usize| unsafe { at.add(o).cast::<u64>().read() };
    let mut i = MacInfo { signo, errno: word(4), code: mac_code(linux, word(8)), ..Default::default() };
    if is_fault(linux) && word(8) > 0 {
        i.address = long(16);
    } else if linux == 29 {
        i.band = long(16) as i64;
    } else {
        (i.pid, i.uid) = (word(16), word(20) as u32);
        if linux == 17 {
            // An exit code, or the signal that stopped or ended the child.
            const EXITED: c_int = 1;
            i.status = if word(8) == EXITED { word(24) } else { linux_to_darwin_sig(word(24)) };
        } else {
            i.value = long(24);
        }
    }
    i
}

/// Which Mac signal this is. Touching memory in a way it does not allow is another one than
/// touching where there is none.
unsafe fn mac_signal(linux: c_int, info: *const u8) -> c_int {
    const NOT_ALLOWED: c_int = 2;
    if linux == SIGSEGV && unsafe { info.add(8).cast::<c_int>().read() } == NOT_ALLOWED {
        return SIGBUS;
    }
    linux_to_darwin_sig(linux)
}

// ---------------------------------------------------------------- Arriving

extern "C" fn arrive(linux: c_int, info: *const u8, uctx: *mut u8) {
    if fault_hook(linux, info, uctx) {
        return;
    }
    if (is_fault(linux) || linux == 6) && std::env::var_os("OBUNTU_MAC_TRACE_CRASH").is_some() {
        return unsafe { leave_to_engine(linux, info, uctx) };
    }
    let errno = crate::darwin_error();
    // SAFETY: `info` and `uctx` are what the kernel gives a handler.
    unsafe {
        let kept = *errno;
        let signal = mac_signal(linux, info);
        let h = &HANDLERS[signal as usize & 31];
        let function = h.function.load(Ordering::Acquire);
        if function == DEFAULT || function == IGNORE && is_fault(linux) {
            return leave_to_engine(linux, info, uctx);
        }
        if h.flags.load(Ordering::Acquire) & RESETHAND != 0 {
            h.function.store(DEFAULT, Ordering::Release);
        }
        let mut i = mac_info(linux, signal, info);
        let mut c = MacContext {
            mask: linux_to_darwin_sigmask(&[uctx.add(MASK_AT).cast::<u64>().read(), 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]),
            stack_at: uctx.add(16).cast::<u64>().read(),
            on_stack: uctx.add(24).cast::<c_int>().read() & 1,
            stack_flags: match uctx.add(24).cast::<c_int>().read() { 2 => 4, f => f & 1 },
            stack_size: uctx.add(32).cast::<u64>().read(),
            ..Default::default()
        };
        let before = c.mask;
        match (ARM64.load(Ordering::Acquire) as *const Arm64Hooks).as_ref() {
            Some(hooks) => arm64(hooks, linux, function, &mut i, &mut c, uctx),
            None => intel(function, &mut i, &mut c, uctx),
        }
        if c.mask != before {
            uctx.add(MASK_AT).cast::<u64>().write(darwin_to_linux_sigmask(c.mask)[0]);
        }
        *errno = kept;
    }
}

/// The program has no handler for it, though it does for the other kind of fault.
unsafe fn leave_to_engine(linux: c_int, info: *const u8, uctx: *mut u8) {
    let f = BEFORE_FUNCTION[linux as usize & 63].load(Ordering::Acquire);
    if f > IGNORE {
        let f: extern "C" fn(c_int, *const u8, *mut u8) = unsafe { std::mem::transmute(f) };
        return f(linux, info, uctx);
    }
    // Without a handler the same instruction faults again, and that ends the program.
    unsafe { __sigaction(linux, &NO_ACTION, std::ptr::null_mut()) };
}

unsafe fn intel(function: usize, i: &mut MacInfo, c: &mut MacContext, uctx: *mut u8) {
    unsafe {
        let register = |k: usize| uctx.add(GREGS_AT + 8 * k).cast::<u64>();
        let floats = uctx.add(FLOATS_AT).cast::<*mut u8>().read();
        let segments = register(18).read();
        let mut r = IntelRegisters {
            trap: register(20).read() as u16,
            cpu: 0,
            error: register(19).read() as u32,
            fault: register(22).read(),
            all: [0; 21],
            float_head: [0; 2],
            float: [0; 512],
            float_tail: 0,
        };
        GREGS.iter().enumerate().for_each(|(k, &g)| r.all[k] = register(g).read());
        r.all[18..].copy_from_slice(&[segments & 0xffff, segments >> 32 & 0xffff, segments >> 16 & 0xffff]);
        if !floats.is_null() {
            std::ptr::copy_nonoverlapping(floats, r.float.as_mut_ptr(), 512);
        }
        (c.size, c.registers) = (std::mem::size_of::<IntelRegisters>() as u64, &raw mut r as u64);
        let f: extern "C" fn(c_int, *mut MacInfo, *mut MacContext) = std::mem::transmute(function);
        f(i.signo, i, c);
        let r = &*(c.registers as *const IntelRegisters);
        GREGS.iter().enumerate().for_each(|(k, &g)| register(g).write(r.all[k]));
        if !floats.is_null() {
            // Up to the last register; what follows says which of the processor's others are saved.
            std::ptr::copy_nonoverlapping(r.float.as_ptr(), floats, 416);
        }
    }
}

unsafe fn arm64(hooks: &Arm64Hooks, linux: c_int, function: usize, i: &mut MacInfo, c: &mut MacContext, uctx: *mut u8) {
    // SAFETY: a register block of zeros, which is what it is when nothing is known.
    let mut r: ArmRegisters = unsafe { std::mem::zeroed() };
    r.fault = i.address;
    let was = (hooks.interrupted)(uctx, is_fault(linux));
    if let Some(s) = &was {
        // SAFETY: the registers of this thread's arm64 code, which waits for this handler.
        unsafe {
            r.x[..32].copy_from_slice(&*s.x);
            r.v = *s.v;
            r.cpsr = *s.nzcv as u32;
        }
        (r.x[32], r.fpcr, r.fpsr) = (s.pc, s.fpcr as u32, s.fpsr as u32);
        if is_fault(linux) && matches!(linux, 4 | 5) {
            i.address = s.pc;
        }
    }
    (c.size, c.registers) = (std::mem::size_of::<ArmRegisters>() as u64, &raw mut r as u64);
    // On the stack set aside for handlers if this one asked for it, else below what is in use.
    const ONSTACK: c_int = 1;
    const RED_ZONE: u64 = 128;
    let aside = ALTERNATE.with(|a| a.get());
    let sp = was.as_ref().map_or(0, |s| unsafe { (*s.x)[31] });
    let on_it = aside.holds(sp);
    let asked = HANDLERS[i.signo as usize & 31].flags.load(Ordering::Acquire) & ONSTACK != 0;
    let from = if asked && aside.size != 0 && !on_it { aside.at + aside.size as u64 } else { sp.saturating_sub(RED_ZONE) };
    (c.on_stack, c.stack_at, c.stack_size) = (on_it as c_int, aside.at, aside.size as u64);
    c.stack_flags = if aside.size == 0 { DISABLED } else { on_it as c_int };
    let arguments = [i.signo as u64, i as *mut MacInfo as u64, c as *mut MacContext as u64];
    if from == 0 {
        guest_call::call_c(function, &arguments);
    } else {
        (hooks.run)(function, &arguments, from & !15);
    }
    let Some(s) = was else { return };
    // SAFETY: as above; the handler may have pointed at a block of its own.
    unsafe {
        let r = &*(c.registers as *const ArmRegisters);
        (*s.x).copy_from_slice(&r.x[..32]);
        *s.v = r.v;
        *s.nzcv = (r.cpsr & 0xf000_0000) as u64;
        *s.exclusive = u64::MAX;
        if r.x[32] != s.pc {
            (hooks.go_on)(uctx, r.x[32]);
        }
    }
}

// ---------------------------------------------------------------- The stack for handlers

/// The stack an arm64 program set aside for its handlers on this thread. It is only for its own
/// code: the engine's part of a handler runs on a stack of the engine.
#[derive(Clone, Copy)]
struct Aside {
    at: u64,
    size: usize,
}
impl Aside {
    fn holds(self, sp: u64) -> bool {
        self.size != 0 && sp > self.at && sp <= self.at + self.size as u64
    }
}
thread_local! {
    static ALTERNATE: std::cell::Cell<Aside> = const { std::cell::Cell::new(Aside { at: 0, size: 0 }) };
}
const DISABLED: c_int = 4;

/// `sigaltstack` for arm64 programs: as (address, size, flags). None if this is none.
pub(crate) fn set_aside(new: Option<(u64, usize, c_int)>) -> Option<(u64, usize, c_int)> {
    let hooks = unsafe { (ARM64.load(Ordering::Acquire) as *const Arm64Hooks).as_ref() }?;
    let was = ALTERNATE.with(|a| a.get());
    let sp = (hooks.interrupted)(std::ptr::null(), false).map_or(0, |s| unsafe { (*s.x)[31] });
    if let Some((at, size, flags)) = new {
        let size = if flags & DISABLED != 0 { 0 } else { size };
        ALTERNATE.with(|a| a.set(Aside { at, size }));
    }
    Some((was.at, was.size, if was.size == 0 { DISABLED } else { was.holds(sp) as c_int }))
}

// ---------------------------------------------------------------- Asking for them

/// Tells the kernel what now applies to a Linux signal.
fn apply(linux: c_int) -> c_int {
    let mac = linux_to_darwin_sig(linux);
    // A fault may turn out to be either of these two, so a handler for one needs both.
    let both = [SIGSEGV, SIGBUS];
    let ours = if both.contains(&mac) { &both[..] } else { &[mac][..] };
    let handled: Vec<&Handler> = ours.iter().map(|&s| &HANDLERS[s as usize]).filter(|h| h.function.load(Ordering::Acquire) > IGNORE).collect();
    let mut before = BEFORE.lock().unwrap_or_else(|e| e.into_inner());
    let slot = &mut before[linux as usize];
    if slot.is_none() {
        let mut now = NO_ACTION;
        // SAFETY: fills in `now`.
        if unsafe { __sigaction(linux, std::ptr::null(), &mut now) } != 0 {
            return -1;
        }
        BEFORE_FUNCTION[linux as usize].store(now.function, Ordering::Release);
        *slot = Some(now);
    }
    let action = if handled.is_empty() {
        match HANDLERS[mac as usize].function.load(Ordering::Acquire) {
            IGNORE if !is_fault(linux) => LinuxAction { function: IGNORE, ..NO_ACTION },
            // The report of a crash stays; for the rest the default is the kernel's.
            _ if is_fault(linux) => slot.unwrap_or(NO_ACTION),
            _ => NO_ACTION,
        }
    } else {
        let (mut mask, mut flags) = (0u32, LINUX_SIGINFO);
        for h in &handled {
            mask |= h.mask.load(Ordering::Acquire);
            let f = h.flags.load(Ordering::Acquire);
            flags |= if f & 1 != 0 { LINUX_ONSTACK } else { 0 } | if f & 2 != 0 { LINUX_RESTART } else { 0 };
            flags |= if f & NODEFER != 0 { LINUX_NODEFER } else { 0 };
            if linux == 17 {
                flags |= f >> 3 & 1 | f >> 4 & 2;
            }
        }
        if linux == SIGSEGV && never_blocked() != 0 {
            flags |= LINUX_NODEFER;
        }
        LinuxAction { function: arrive as *const () as usize, mask: darwin_to_linux_sigmask(mask), flags, restorer: 0 }
    };
    // SAFETY: a complete action.
    unsafe { __sigaction(linux, &action, std::ptr::null_mut()) }
}

/// Whether the engine was told to keep reporting this signal itself, to look into a crash.
fn is_kept(linux: c_int) -> bool {
    matches!(linux, 4 | 5 | 11) && std::env::var_os("OBUNTU_MAC_KEEP_CRASH_HANDLER").is_some()
        || linux == 6 && std::env::var_os("OBUNTU_MAC_TRACE_ABORT").is_some()
}

pub extern "C" fn darwin_sigaction(sig: c_int, new: *const DarwinSigaction, old: *mut DarwinSigaction) -> c_int {
    const SIGKILL: c_int = 9;
    const SIGSTOP: c_int = 17;
    const EINVAL: c_int = 22;
    if !(1..32).contains(&sig) || !new.is_null() && (sig == SIGKILL || sig == SIGSTOP) {
        // SAFETY: this thread's error number.
        unsafe { *crate::darwin_error() = EINVAL };
        return -1;
    }
    let h = &HANDLERS[sig as usize];
    let was = DarwinSigaction {
        sa_handler: h.function.load(Ordering::Acquire),
        sa_mask: h.mask.load(Ordering::Acquire),
        sa_flags: h.flags.load(Ordering::Acquire),
    };
    if !new.is_null() {
        // SAFETY: the program's own structure.
        let new = unsafe { *new };
        h.mask.store(new.sa_mask, Ordering::Release);
        h.flags.store(new.sa_flags, Ordering::Release);
        h.function.store(new.sa_handler, Ordering::Release);
        let linux = darwin_to_linux_sig(sig);
        if !is_kept(linux) {
            let done = apply(linux);
            if [SIGSEGV, SIGBUS].contains(&sig) {
                apply(if linux == SIGSEGV { LINUX_SIGBUS } else { SIGSEGV });
            }
            if done != 0 {
                return done;
            }
        }
    }
    if !old.is_null() {
        // SAFETY: the program's own structure.
        unsafe { *old = was };
    }
    0
}

pub extern "C" fn darwin_signal(sig: c_int, function: usize) -> usize {
    const SA_RESTART: c_int = 2;
    let new = DarwinSigaction { sa_handler: function, sa_mask: 0, sa_flags: SA_RESTART };
    let mut old = DarwinSigaction { sa_handler: 0, sa_mask: 0, sa_flags: 0 };
    if darwin_sigaction(sig, &new, &mut old) != 0 { FAILED } else { old.sa_handler }
}

// ---------------------------------------------------------------- Exit handlers

extern "C" {
    fn __cxa_atexit(f: extern "C" fn(*mut c_void), argument: *mut c_void, library: *mut c_void) -> c_int;
}

struct AtExit {
    function: usize,
    argument: Option<u64>,
    library: u64,
}
/// Those of libraries that are closed before the program ends run then, and not again.
static AT_EXIT: Mutex<Vec<Option<AtExit>>> = Mutex::new(Vec::new());

fn take(i: usize) -> Option<AtExit> {
    AT_EXIT.lock().unwrap_or_else(|e| e.into_inner())[i].take()
}
fn run(e: AtExit) {
    match e.argument {
        Some(a) => guest_call::call_c(e.function, &[a]),
        None => guest_call::call_c(e.function, &[]),
    };
}
extern "C" fn at_exit(i: *mut c_void) {
    if let Some(e) = take(i as usize) {
        run(e);
    }
}
fn add(e: AtExit) -> c_int {
    let i = {
        let mut all = AT_EXIT.lock().unwrap_or_else(|e| e.into_inner());
        all.push(Some(e));
        all.len() - 1
    };
    // SAFETY: `at_exit` takes a number.
    unsafe { __cxa_atexit(at_exit, i as *mut c_void, std::ptr::null_mut()) }
}

pub extern "C" fn darwin_atexit(f: usize) -> c_int {
    add(AtExit { function: f, argument: None, library: 0 })
}
pub extern "C" fn darwin_cxa_atexit(f: usize, argument: u64, library: u64) -> c_int {
    add(AtExit { function: f, argument: Some(argument), library })
}
/// Runs a library's handlers now, or everything's.
pub extern "C" fn darwin_cxa_finalize(library: u64) {
    let n = AT_EXIT.lock().unwrap_or_else(|e| e.into_inner()).len();
    for i in (0..n).rev() {
        let e = {
            let mut all = AT_EXIT.lock().unwrap_or_else(|e| e.into_inner());
            if library != 0 && all[i].as_ref().is_none_or(|e| e.library != library) {
                continue;
            }
            all[i].take()
        };
        if let Some(e) = e {
            run(e);
        }
    }
}

/// What the engine itself still has to do when a program ends.
static OURS: Mutex<Vec<extern "C" fn()>> = Mutex::new(Vec::new());
extern "C" fn end_ours() {
    while let Some(f) = { OURS.lock().unwrap_or_else(|e| e.into_inner()).pop() } {
        f();
    }
}
/// Has something done when the program ends, after its own handlers.
pub fn at_end(f: extern "C" fn()) {
    unsafe extern "C" {
        fn atexit(f: extern "C" fn()) -> c_int;
    }
    static ONCE: std::sync::Once = std::sync::Once::new();
    // For ends that do not come by `end`.
    ONCE.call_once(|| unsafe {
        atexit(end_ours);
    });
    OURS.lock().unwrap_or_else(|e| e.into_inner()).push(f);
}
/// Ends the program: its own handlers run, and what the engine has to save is saved. The
/// libraries of the system are not taken down, as other threads are still in the middle of them:
/// one that loads a page would find that OpenSSL has let go of its settings.
pub fn end(code: c_int) -> ! {
    unsafe extern "C" {
        fn fflush(file: *mut c_void) -> c_int;
        fn _exit(code: c_int) -> !;
    }
    static BY: Mutex<Option<std::thread::ThreadId>> = Mutex::new(None);
    let me = std::thread::current().id();
    let first = *BY.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert(me);
    while first != me {
        // Another ends it already.
        std::thread::park();
    }
    // Threads that end meanwhile do so as ever: a handler may wait for what they do last.
    // A handler may ask for another.
    const ROUNDS: usize = 16;
    for _ in 0..ROUNDS {
        if AT_EXIT.lock().unwrap_or_else(|e| e.into_inner()).iter().all(Option::is_none) {
            break;
        }
        darwin_cxa_finalize(0);
    }
    end_ours();
    crate::gs_tls::mark_process_exiting();
    let _ = std::io::Write::flush(&mut std::io::stdout());
    // SAFETY: writes out what waits, and ends.
    unsafe {
        fflush(std::ptr::null_mut());
        _exit(code)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    static SEEN: [AtomicUsize; 4] = [const { AtomicUsize::new(0) }; 4];

    extern "C" fn on_usr1(sig: c_int, info: *const MacInfo, context: *const MacContext) {
        // SAFETY: what a handler is passed.
        let (i, c) = unsafe { (&*info, &*context) };
        let r = unsafe { &*(c.registers as *const IntelRegisters) };
        SEEN[0].store(sig as usize, Ordering::SeqCst);
        SEEN[1].store(i.code as usize, Ordering::SeqCst);
        SEEN[2].store(i.pid as usize, Ordering::SeqCst);
        SEEN[3].store((r.all[7] != 0 && r.all[16] != 0) as usize, Ordering::SeqCst);
    }

    #[test]
    fn a_handler_gets_a_macs_number_and_layout() {
        const MAC_SIGUSR1: c_int = 30;
        const SIGINFO: c_int = 0x40;
        let new = DarwinSigaction { sa_handler: on_usr1 as *const () as usize, sa_mask: 0, sa_flags: SIGINFO };
        let mut old = DarwinSigaction { sa_handler: 9, sa_mask: 9, sa_flags: 9 };
        assert_eq!(darwin_sigaction(MAC_SIGUSR1, &new, &mut old), 0);
        assert_eq!((old.sa_handler, old.sa_mask, old.sa_flags), (0, 0, 0));
        assert_eq!(crate::dir_sig::darwin_raise(MAC_SIGUSR1), 0);
        assert_eq!(SEEN[0].load(Ordering::SeqCst), MAC_SIGUSR1 as usize);
        assert_eq!(SEEN[1].load(Ordering::SeqCst), 0x10001);
        assert_eq!(SEEN[2].load(Ordering::SeqCst), std::process::id() as usize);
        assert_eq!(SEEN[3].load(Ordering::SeqCst), 1);
        assert_eq!(darwin_signal(MAC_SIGUSR1, IGNORE), on_usr1 as *const () as usize);
        assert_eq!(crate::dir_sig::darwin_raise(MAC_SIGUSR1), 0);
        assert_eq!(darwin_signal(MAC_SIGUSR1, DEFAULT), IGNORE);
        assert_eq!(darwin_sigaction(9, &new, std::ptr::null_mut()), -1);
    }

    static PAGE: AtomicUsize = AtomicUsize::new(0);
    extern "C" fn on_bus(sig: c_int, info: *const MacInfo, _: *mut MacContext) {
        extern "C" {
            fn mprotect(at: *mut c_void, len: usize, prot: c_int) -> c_int;
        }
        // SAFETY: the test's own page.
        unsafe {
            assert_eq!((sig, (*info).address as usize), (SIGBUS, PAGE.load(Ordering::SeqCst)));
            mprotect(PAGE.load(Ordering::SeqCst) as *mut c_void, 4096, 3);
        }
    }

    #[test]
    fn writing_where_it_is_not_allowed_is_a_bus_error_and_can_go_on() {
        extern "C" {
            fn mmap(at: *mut c_void, len: usize, prot: c_int, flags: c_int, fd: c_int, off: i64) -> *mut c_void;
        }
        // SAFETY: a page of its own, for reading only.
        let page = unsafe { mmap(std::ptr::null_mut(), 4096, 1, 0x22, -1, 0) };
        PAGE.store(page as usize, Ordering::SeqCst);
        darwin_signal(SIGBUS, on_bus as *const () as usize);
        // SAFETY: the handler makes the page writable, and the write is done again.
        unsafe { page.cast::<u32>().write_volatile(7) };
        assert_eq!(unsafe { page.cast::<u32>().read_volatile() }, 7);
        darwin_signal(SIGBUS, DEFAULT);
    }

    static ORDER: Mutex<Vec<u64>> = Mutex::new(Vec::new());
    extern "C" fn note(n: u64) {
        ORDER.lock().unwrap().push(n);
    }

    #[test]
    fn a_closed_library_runs_its_exit_handlers_once_last_first() {
        let f = note as *const () as usize;
        for (n, library) in [(1, 77), (2, 78), (3, 77)] {
            assert_eq!(darwin_cxa_atexit(f, n, library), 0);
        }
        darwin_cxa_finalize(77);
        assert_eq!(*ORDER.lock().unwrap(), [3, 1]);
        darwin_cxa_finalize(77);
        assert_eq!(*ORDER.lock().unwrap(), [3, 1]);
    }
}
