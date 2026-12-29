//! Objective-C ARC reference counting, autorelease pools, and message dispatch.

use crate::runtime::{
    canonicalize_class_ptr, class_createInstance, class_getMethodImplementation,
    class_getSuperclass, class_respondsToSelector, is_tagged_pointer, ns_object_class,
    ns_object_metaclass, nsobject_dealloc, nsobject_new, object_getClass, side_table_begin_release,
    side_table_can_autorelease, side_table_remove, side_table_retain, ObjcClass, ObjcObject,
    ObjcSuper,
};
use crate::selector::intern_sel;
use crate::weak::clear_weak_refs_for;
use std::cell::{Cell, RefCell};
use std::ffi::{c_char, c_void};
use std::sync::atomic::{AtomicUsize, Ordering};

/// Optional hook installed by `obuntu-mac-runtime` to invoke ARM64 AOT guest ObjC IMPs cleanly.
pub type GuestImpHook = fn(
    imp: usize,
    target: *mut c_void,
    sel: *const c_char,
    a0: usize,
    a1: usize,
    a2: usize,
    a3: usize,
) -> Option<*mut c_void>;

static GUEST_IMP_HOOK: AtomicUsize = AtomicUsize::new(0);

/// Whether apps' methods run through a hook instead of being called directly (arm64 code).
pub fn guest_imps_are_hooked() -> bool {
    GUEST_IMP_HOOK.load(Ordering::Acquire) != 0
}

pub fn register_guest_imp_hook(hook: GuestImpHook) {
    GUEST_IMP_HOOK.store(hook as usize, Ordering::Release);
}

thread_local! {
    static MSG_FP_ARGS: Cell<[f64; 4]> = const { Cell::new([0.0; 4]) };
    static MSG_RECT_ARGS: Cell<[f64; 4]> = const { Cell::new([0.0; 4]) };
    /// The message being handled came from app code, so its floating-point arguments are in
    /// the captured registers. A message sent by the runtime itself passes their bits in
    /// the integer arguments instead.
    static MSG_FROM_APP: Cell<bool> = const { Cell::new(false) };
    /// See [`msg_has_stack_args`].
    static MSG_STACK_ARGS: Cell<bool> = const { Cell::new(false) };
    /// The next `objc_msgSend` carries an app's message (set by the arm64 host-call bridge).
    static MSG_APP_PENDING: Cell<bool> = const { Cell::new(false) };
}

/// Records the floating-point arguments of an app's message about to be sent.
pub fn set_app_msg_fp_and_rect(fp: [f64; 4], rect: [f64; 4]) {
    set_msg_fp_and_rect(fp, rect);
    MSG_APP_PENDING.with(|c| c.set(true));
}

/// Whether an app sent the message, so its floating-point and rectangle arguments are the
/// captured ones, zeros included.
pub fn msg_from_app() -> bool {
    MSG_FROM_APP.with(|c| c.get())
}

/// Whether structures the sender passed by value are on the stack (x86_64 app code). Arm64
/// code and the runtime itself pass large ones by reference.
pub fn msg_has_stack_args() -> bool {
    MSG_STACK_ARGS.with(|c| c.get())
}

/// A `double`/`CGFloat` argument: the `fp_index`th floating-point argument, whose bits are
/// `reg` when the runtime sent the message.
pub fn msg_f64(fp_index: usize, reg: usize) -> f64 {
    if MSG_FROM_APP.with(|c| c.get()) {
        msg_fp_args()[fp_index]
    } else if reg <= u32::MAX as usize {
        f32::from_bits(reg as u32) as f64
    } else {
        f64::from_bits(reg as u64)
    }
}

/// A `float` argument (the low half of its register), as [`msg_f64`].
pub fn msg_f32(fp_index: usize, reg: usize) -> f32 {
    if MSG_FROM_APP.with(|c| c.get()) {
        f32::from_bits(msg_fp_args()[fp_index].to_bits() as u32)
    } else {
        msg_f64(fp_index, reg) as f32
    }
}

/// A `CGRect` argument (passed on the stack), as [`msg_f64`].
pub fn msg_rect(regs: [usize; 4]) -> [f64; 4] {
    if MSG_FROM_APP.with(|c| c.get()) {
        msg_rect_arg()
    } else {
        regs.map(|r| f64::from_bits(r as u64))
    }
}

pub fn set_msg_fp_and_rect(fp: [f64; 4], rect: [f64; 4]) {
    MSG_FP_ARGS.with(|c| c.set(fp));
    MSG_RECT_ARGS.with(|c| c.set(rect));
}

pub fn msg_fp_args() -> [f64; 4] {
    MSG_FP_ARGS.with(|c| c.get())
}

pub fn msg_rect_arg() -> [f64; 4] {
    MSG_RECT_ARGS.with(|c| c.get())
}

/// Where a message sent by arm64 code goes.
pub struct Destination {
    pub receiver: *mut c_void,
    /// Null if nothing answers it.
    pub imp: *const c_void,
}
/// Finds the method for a message to `target`; `None` if it is to nil.
pub fn destination(target: *mut c_void, sel: *const c_char) -> Option<Destination> {
    if target.is_null() || sel.is_null() {
        return None;
    }
    let (receiver, cls, imp) = crate::cache::resolve(target, sel);
    record_objc_send(receiver, cls, sel, imp);
    trace_super_send("objc", cls, cls, receiver, sel, imp);
    Some(Destination { receiver, imp })
}
/// The same for a message to `super`; `current` if the class in it is the one that sends.
pub fn super_destination(sup: *const ObjcSuper, current: bool, sel: *const c_char) -> Option<Destination> {
    if sup.is_null() || sel.is_null() {
        return None;
    }
    let (receiver, from, start) = resolve_super_target(sup, current);
    if receiver.is_null() || start.is_null() {
        return None;
    }
    let imp = class_getMethodImplementation(start, sel);
    record_objc_send(receiver, start, sel, imp);
    trace_super_send("objc-super", from, start, receiver, sel, imp);
    Some(Destination { receiver, imp })
}
/// Has the engine's methods find an app's message as it was sent, until it is dropped.
pub struct AppMessage([f64; 4], [f64; 4], bool, bool);
impl AppMessage {
    pub fn new(fp: [f64; 4]) -> Self {
        let before = AppMessage(msg_fp_args(), msg_rect_arg(), MSG_FROM_APP.with(|c| c.replace(true)), MSG_STACK_ARGS.with(|c| c.replace(false)));
        set_msg_fp_and_rect(fp, fp);
        before
    }
}
impl Drop for AppMessage {
    fn drop(&mut self) {
        set_msg_fp_and_rect(self.0, self.1);
        MSG_FROM_APP.with(|c| c.set(self.2));
        MSG_STACK_ARGS.with(|c| c.set(self.3));
    }
}

#[inline]
pub(crate) fn dispatch_imp(
    imp: *const c_void,
    target: *mut c_void,
    sel: *const c_char,
    a0: usize,
    a1: usize,
    a2: usize,
    a3: usize,
) -> *mut c_void {
    if imp.is_null() {
        report_unrecognized(target, sel);
        return crate::forward::forward_from_host(target, sel, [a0, a1, a2, a3]);
    }
    let hook_ptr = GUEST_IMP_HOOK.load(Ordering::Acquire);
    if hook_ptr != 0 {
        let hook: GuestImpHook = unsafe { std::mem::transmute(hook_ptr) };
        if let Some(ret) = hook(imp as usize, target, sel, a0, a1, a2, a3) {
            return ret;
        }
    }
    let func: extern "C-unwind" fn(*mut c_void, *const c_char, usize, usize, usize, usize) -> *mut c_void =
        unsafe { std::mem::transmute(imp) };
    func(target, sel, a0, a1, a2, a3)
}

#[derive(Clone, Copy, Default)]
struct ObjcSendRecord {
    target: usize,
    cls: usize,
    sel: usize,
    imp: usize,
}

const OBJC_RING_CAP: usize = 24;

struct ObjcSendRing {
    buf: [ObjcSendRecord; OBJC_RING_CAP],
    head: usize,
    count: usize,
}

impl ObjcSendRing {
    const fn new() -> Self {
        Self {
            buf: [ObjcSendRecord { target: 0, cls: 0, sel: 0, imp: 0 }; OBJC_RING_CAP],
            head: 0,
            count: 0,
        }
    }

    #[inline]
    fn push(&mut self, rec: ObjcSendRecord) {
        self.buf[self.head] = rec;
        self.head = (self.head + 1) % OBJC_RING_CAP;
        if self.count < OBJC_RING_CAP {
            self.count += 1;
        }
    }
}

thread_local! {
    static OBJC_SEND_RING: std::cell::RefCell<ObjcSendRing> = const { std::cell::RefCell::new(ObjcSendRing::new()) };
}

#[inline]
fn record_objc_send(target: *mut c_void, cls: *const ObjcClass, sel: *const c_char, imp: *const c_void) {
    static RING_ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if *RING_ON.get_or_init(|| cfg!(debug_assertions) || std::env::var_os("OBUNTU_MAC_DIAG").is_some()) {
        let _ = OBJC_SEND_RING.try_with(|r| {
            if let Ok(mut b) = r.try_borrow_mut() {
                b.push(ObjcSendRecord {
                    target: target as usize,
                    cls: cls as usize,
                    sel: sel as usize,
                    imp: imp as usize,
                });
            }
        });
    }
}

/// Format the most recent Objective-C message sends on the current thread (zero-alloc capture!).
pub fn recent_objc_sends(max: usize) -> Vec<String> {
    OBJC_SEND_RING
        .try_with(|r| {
            let Ok(b) = r.try_borrow() else { return Vec::new(); };
            let n = b.count.min(max);
            let start = (b.head + OBJC_RING_CAP - n) % OBJC_RING_CAP;
            let mut out = Vec::with_capacity(n);
            for i in 0..n {
                let rec = b.buf[(start + i) % OBJC_RING_CAP];
                let cname = if rec.cls != 0 {
                    unsafe { std::ffi::CStr::from_ptr(crate::runtime::class_getName(rec.cls as *const ObjcClass)).to_string_lossy() }
                } else {
                    std::borrow::Cow::Borrowed("nil")
                };
                let sname = if rec.sel != 0 {
                    unsafe { std::ffi::CStr::from_ptr(rec.sel as *const c_char).to_string_lossy() }
                } else {
                    std::borrow::Cow::Borrowed("?")
                };
                out.push(format!("[{cname} {sname}] target={:#x} imp={:#x}", rec.target, rec.imp));
            }
            out
        })
        .unwrap_or_default()
}

pub extern "C-unwind" fn objc_msgSend(
    target: *mut c_void,
    sel: *const c_char,
    a0: usize,
    a1: usize,
    a2: usize,
    a3: usize,
) -> *mut c_void {
    if target.is_null() || sel.is_null() {
        if !sel.is_null() {
            record_objc_send(target, std::ptr::null(), sel, std::ptr::null());
        }
        return std::ptr::null_mut();
    }
    let (target, cls, imp) = crate::cache::resolve(target, sel);
    record_objc_send(target, cls, sel, imp);
    static TRACE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if *TRACE.get_or_init(|| std::env::var_os("OBUNTU_MAC_TRACE_OBJC").is_some()) {
        let cname = unsafe { std::ffi::CStr::from_ptr(crate::runtime::class_getName(cls)).to_string_lossy() };
        let sname = unsafe { std::ffi::CStr::from_ptr(sel).to_string_lossy() };
        eprintln!("[objc] [{cname} {sname}] imp={imp:p}");
    }
    // The handler reads its arguments by who sent the message; restore that for a handler
    // that is itself in the middle of an app's message.
    let app = MSG_APP_PENDING.with(|c| c.replace(false));
    // Also when it ends by throwing.
    struct Before(bool, bool);
    impl Drop for Before {
        fn drop(&mut self) {
            MSG_FROM_APP.with(|c| c.set(self.0));
            MSG_STACK_ARGS.with(|c| c.set(self.1));
        }
    }
    let _before = Before(MSG_FROM_APP.with(|c| c.replace(app)), MSG_STACK_ARGS.with(|c| c.replace(false)));
    dispatch_imp(imp, target, sel, a0, a1, a2, a3)
}

/// Capture x86_64 caller `xmm0..xmm3` and stack `[rsp+8..+40]` into TLS for legacy host IMPs
/// that read `msg_fp_args()` / `msg_rect_arg()`.
#[cfg(target_arch = "x86_64")]
#[inline]
fn capture_x64_fp_and_rect(stack_args: *const u64, fp_args: *const [u64; 2]) {
    let rect = if !stack_args.is_null() {
        unsafe {
            [
                f64::from_bits(*stack_args.add(0)),
                f64::from_bits(*stack_args.add(1)),
                f64::from_bits(*stack_args.add(2)),
                f64::from_bits(*stack_args.add(3)),
            ]
        }
    } else {
        [0.0; 4]
    };
    let fp = if !fp_args.is_null() {
        unsafe {
            [
                f64::from_bits((*fp_args.add(0))[0]),
                f64::from_bits((*fp_args.add(1))[0]),
                f64::from_bits((*fp_args.add(2))[0]),
                f64::from_bits((*fp_args.add(3))[0]),
            ]
        }
    } else {
        [0.0; 4]
    };
    set_msg_fp_and_rect(fp, rect);
    MSG_FROM_APP.with(|c| c.set(true));
    MSG_STACK_ARGS.with(|c| c.set(true));
}

/// Helper called by `objc_msgSend_x64_trampoline` / `objc_msgSend_fpret_x64_trampoline` /
/// `objc_msgSend_stret_x64_trampoline` to canonicalize target, capture floating-point & stack-rect
/// args into TLS, record diagnostics, and return the resolved IMP for direct tail-call (`jmp rax`).
#[cfg(target_arch = "x86_64")]
extern "C-unwind" fn resolve_objc_imp_x64_tagged(
    target_slot: *mut *mut c_void,
    sel: *const c_char,
    stack_args: *const u64,
    fp_args: *const [u64; 2],
    is_stret: u32,
) -> *const c_void {
    let mut target = if target_slot.is_null() {
        std::ptr::null_mut()
    } else {
        unsafe { *target_slot }
    };
    if target.is_null() || sel.is_null() {
        if !sel.is_null() {
            record_objc_send(target, std::ptr::null(), sel, std::ptr::null());
        }
        return std::ptr::null();
    }
    let (receiver, cls, imp) = crate::cache::resolve(target, sel);
    if receiver != target {
        target = receiver;
        unsafe { *target_slot = target; }
    }
    // After what a class may have done to set itself up.
    capture_x64_fp_and_rect(stack_args, fp_args);
    record_objc_send(target, cls, sel, imp);
    static TRACE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if *TRACE.get_or_init(|| std::env::var_os("OBUNTU_MAC_TRACE_OBJC").is_some()) {
        let cname = unsafe { std::ffi::CStr::from_ptr(crate::runtime::class_getName(cls)).to_string_lossy() };
        let sname = unsafe { std::ffi::CStr::from_ptr(sel).to_string_lossy() };
        let tag = if is_stret != 0 { "objc-stret" } else { "objc" };
        eprintln!("[{tag}] [{cname} {sname}] imp={imp:p}");
    }
    if imp.is_null() {
        let forward = crate::forward::forwarding_imp(cls, is_stret != 0);
        if forward.is_null() {
            report_unrecognized(target, sel);
        }
        return forward;
    }
    imp
}

/// Helper called by `objc_msgSendSuper*_x64_trampoline` to resolve `ObjcSuper`, overwrite
/// `*sup_slot` with `super->receiver`, capture FP/stack-rect args, and return the superclass IMP.
#[cfg(target_arch = "x86_64")]
extern "C-unwind" fn resolve_objc_super_imp_x64(
    sup_slot: *mut *mut c_void,
    sel: *const c_char,
    stack_args: *const u64,
    fp_args: *const [u64; 2],
    is_super2: u32,
    is_stret: u32,
) -> *const c_void {
    if sup_slot.is_null() || sel.is_null() {
        return std::ptr::null();
    }
    let sup = unsafe { *sup_slot as *const ObjcSuper };
    let is_s2 = is_super2 != 0;
    let (receiver, cur_cls, mut start_cls) = resolve_super_target(sup, is_s2);
    if receiver.is_null() || start_cls.is_null() {
        return std::ptr::null();
    }
    unsafe { *sup_slot = receiver; }
    capture_x64_fp_and_rect(stack_args, fp_args);
    let mut imp = class_getMethodImplementation(start_cls, sel);
    if is_s2 && !imp.is_null() && !cur_cls.is_null() && cur_cls != start_cls {
        if crate::runtime::is_known_objc_class(cur_cls as usize) {
            let direct_cur = unsafe {
                (*cur_cls).methods.read().unwrap().get(&(sel as usize)).copied().unwrap_or(0)
            };
            if direct_cur == imp as usize && imp != nsobject_dealloc as *const c_void {
                let next_cls = class_getSuperclass(start_cls);
                if !next_cls.is_null() && next_cls != start_cls {
                    start_cls = next_cls;
                    imp = class_getMethodImplementation(start_cls, sel);
                }
            }
        }
    }
    record_objc_send(receiver, start_cls, sel, imp);
    let tag = match (is_s2, is_stret != 0) {
        (false, false) => "objc-super",
        (true, false) => "objc-super2",
        (false, true) => "objc-super-stret",
        (true, true) => "objc-super2-stret",
    };
    trace_super_send(tag, cur_cls, start_cls, receiver, sel, imp);
    imp
}

/// Spec-accurate x86_64 `objc_msgSend` tail-call trampoline: preserves ALL caller integer
/// (`rdi..r9`), XMM (`xmm0..xmm7`), variadic, and stack arguments (`CGRect` / 8+ args at `[rsp+8..]`)
/// and tail-jumps directly into `IMP` so return registers (`rax`, `rdx`, `xmm0`, `xmm1`) are never clobbered!
#[cfg(target_arch = "x86_64")]
#[unsafe(naked)]
pub unsafe extern "C-unwind" fn objc_msgSend_x64_trampoline() {
    std::arch::naked_asm!(
        "test rdi, rdi",
        "jz 2f",
        "test rsi, rsi",
        "jz 2f",
        "sub rsp, 184",
        "mov [rsp + 0], rdi",
        "mov [rsp + 8], rsi",
        "mov [rsp + 16], rdx",
        "mov [rsp + 24], rcx",
        "mov [rsp + 32], r8",
        "mov [rsp + 40], r9",
        "movdqu [rsp + 48], xmm0",
        "movdqu [rsp + 64], xmm1",
        "movdqu [rsp + 80], xmm2",
        "movdqu [rsp + 96], xmm3",
        "movdqu [rsp + 112], xmm4",
        "movdqu [rsp + 128], xmm5",
        "movdqu [rsp + 144], xmm6",
        "movdqu [rsp + 160], xmm7",
        "lea rdi, [rsp + 0]",
        "lea rdx, [rsp + 192]",
        "lea rcx, [rsp + 48]",
        "xor r8d, r8d",
        "call {resolver}",
        "movdqu xmm0, [rsp + 48]",
        "movdqu xmm1, [rsp + 64]",
        "movdqu xmm2, [rsp + 80]",
        "movdqu xmm3, [rsp + 96]",
        "movdqu xmm4, [rsp + 112]",
        "movdqu xmm5, [rsp + 128]",
        "movdqu xmm6, [rsp + 144]",
        "movdqu xmm7, [rsp + 160]",
        "mov rdi, [rsp + 0]",
        "mov rsi, [rsp + 8]",
        "mov rdx, [rsp + 16]",
        "mov rcx, [rsp + 24]",
        "mov r8,  [rsp + 32]",
        "mov r9,  [rsp + 40]",
        "add rsp, 184",
        "test rax, rax",
        "jz 2f",
        "jmp rax",
        "2:",
        "xor eax, eax",
        "xor edx, edx",
        "pxor xmm0, xmm0",
        "pxor xmm1, xmm1",
        "ret",
        resolver = sym resolve_objc_imp_x64_tagged,
    );
}

/// Spec-accurate x86_64 `objc_msgSend_fpret` tail-call trampoline: identical to `objc_msgSend`
/// except nil/missing IMP returns `0.0` in `xmm0`, `xmm1`, AND x87 `st(0)` (`fldz`).
#[cfg(target_arch = "x86_64")]
#[unsafe(naked)]
pub unsafe extern "C-unwind" fn objc_msgSend_fpret_x64_trampoline() {
    std::arch::naked_asm!(
        "test rdi, rdi",
        "jz 2f",
        "test rsi, rsi",
        "jz 2f",
        "sub rsp, 184",
        "mov [rsp + 0], rdi",
        "mov [rsp + 8], rsi",
        "mov [rsp + 16], rdx",
        "mov [rsp + 24], rcx",
        "mov [rsp + 32], r8",
        "mov [rsp + 40], r9",
        "movdqu [rsp + 48], xmm0",
        "movdqu [rsp + 64], xmm1",
        "movdqu [rsp + 80], xmm2",
        "movdqu [rsp + 96], xmm3",
        "movdqu [rsp + 112], xmm4",
        "movdqu [rsp + 128], xmm5",
        "movdqu [rsp + 144], xmm6",
        "movdqu [rsp + 160], xmm7",
        "lea rdi, [rsp + 0]",
        "lea rdx, [rsp + 192]",
        "lea rcx, [rsp + 48]",
        "xor r8d, r8d",
        "call {resolver}",
        "movdqu xmm0, [rsp + 48]",
        "movdqu xmm1, [rsp + 64]",
        "movdqu xmm2, [rsp + 80]",
        "movdqu xmm3, [rsp + 96]",
        "movdqu xmm4, [rsp + 112]",
        "movdqu xmm5, [rsp + 128]",
        "movdqu xmm6, [rsp + 144]",
        "movdqu xmm7, [rsp + 160]",
        "mov rdi, [rsp + 0]",
        "mov rsi, [rsp + 8]",
        "mov rdx, [rsp + 16]",
        "mov rcx, [rsp + 24]",
        "mov r8,  [rsp + 32]",
        "mov r9,  [rsp + 40]",
        "add rsp, 184",
        "test rax, rax",
        "jz 2f",
        "jmp rax",
        "2:",
        "xor eax, eax",
        "xor edx, edx",
        "pxor xmm0, xmm0",
        "pxor xmm1, xmm1",
        "fldz",
        "ret",
        resolver = sym resolve_objc_imp_x64_tagged,
    );
}

/// Spec-accurate x86_64 `objc_msgSend_stret` tail-call trampoline (`rdi = sret`, `rsi = target`,
/// `rdx = sel`, `rcx/r8/r9`, `xmm0..xmm7`, caller stack args like `CGRect` at exact `[rsp+8..]`).
/// Zeroes 32 bytes at `[rdi]` and returns `rax = rdi` on nil target or missing IMP.
#[cfg(target_arch = "x86_64")]
#[unsafe(naked)]
pub unsafe extern "C-unwind" fn objc_msgSend_stret_x64_trampoline() {
    std::arch::naked_asm!(
        "test rsi, rsi",
        "jz 2f",
        "test rdx, rdx",
        "jz 2f",
        "sub rsp, 184",
        "mov [rsp + 0], rdi",
        "mov [rsp + 8], rsi",
        "mov [rsp + 16], rdx",
        "mov [rsp + 24], rcx",
        "mov [rsp + 32], r8",
        "mov [rsp + 40], r9",
        "movdqu [rsp + 48], xmm0",
        "movdqu [rsp + 64], xmm1",
        "movdqu [rsp + 80], xmm2",
        "movdqu [rsp + 96], xmm3",
        "movdqu [rsp + 112], xmm4",
        "movdqu [rsp + 128], xmm5",
        "movdqu [rsp + 144], xmm6",
        "movdqu [rsp + 160], xmm7",
        "lea rdi, [rsp + 8]",
        "mov rsi, rdx",
        "lea rdx, [rsp + 192]",
        "lea rcx, [rsp + 48]",
        "mov r8d, 1",
        "call {resolver}",
        "movdqu xmm0, [rsp + 48]",
        "movdqu xmm1, [rsp + 64]",
        "movdqu xmm2, [rsp + 80]",
        "movdqu xmm3, [rsp + 96]",
        "movdqu xmm4, [rsp + 112]",
        "movdqu xmm5, [rsp + 128]",
        "movdqu xmm6, [rsp + 144]",
        "movdqu xmm7, [rsp + 160]",
        "mov rdi, [rsp + 0]",
        "mov rsi, [rsp + 8]",
        "mov rdx, [rsp + 16]",
        "mov rcx, [rsp + 24]",
        "mov r8,  [rsp + 32]",
        "mov r9,  [rsp + 40]",
        "add rsp, 184",
        "test rax, rax",
        "jz 2f",
        "jmp rax",
        "2:",
        "mov rax, rdi",
        "test rdi, rdi",
        "jz 3f",
        "pxor xmm0, xmm0",
        "movdqu [rdi], xmm0",
        "movdqu [rdi + 16], xmm0",
        "3:",
        "ret",
        resolver = sym resolve_objc_imp_x64_tagged,
    );
}

/// Spec-accurate x86_64 `objc_msgSendSuper` tail-call trampoline (`rdi = *const ObjcSuper`, `rsi = sel`).
#[cfg(target_arch = "x86_64")]
#[unsafe(naked)]
pub unsafe extern "C-unwind" fn objc_msgSendSuper_x64_trampoline() {
    std::arch::naked_asm!(
        "test rdi, rdi",
        "jz 2f",
        "test rsi, rsi",
        "jz 2f",
        "sub rsp, 184",
        "mov [rsp + 0], rdi",
        "mov [rsp + 8], rsi",
        "mov [rsp + 16], rdx",
        "mov [rsp + 24], rcx",
        "mov [rsp + 32], r8",
        "mov [rsp + 40], r9",
        "movdqu [rsp + 48], xmm0",
        "movdqu [rsp + 64], xmm1",
        "movdqu [rsp + 80], xmm2",
        "movdqu [rsp + 96], xmm3",
        "movdqu [rsp + 112], xmm4",
        "movdqu [rsp + 128], xmm5",
        "movdqu [rsp + 144], xmm6",
        "movdqu [rsp + 160], xmm7",
        "lea rdi, [rsp + 0]",
        "lea rdx, [rsp + 192]",
        "lea rcx, [rsp + 48]",
        "xor r8d, r8d",
        "xor r9d, r9d",
        "call {resolver}",
        "movdqu xmm0, [rsp + 48]",
        "movdqu xmm1, [rsp + 64]",
        "movdqu xmm2, [rsp + 80]",
        "movdqu xmm3, [rsp + 96]",
        "movdqu xmm4, [rsp + 112]",
        "movdqu xmm5, [rsp + 128]",
        "movdqu xmm6, [rsp + 144]",
        "movdqu xmm7, [rsp + 160]",
        "mov rdi, [rsp + 0]",
        "mov rsi, [rsp + 8]",
        "mov rdx, [rsp + 16]",
        "mov rcx, [rsp + 24]",
        "mov r8,  [rsp + 32]",
        "mov r9,  [rsp + 40]",
        "add rsp, 184",
        "test rax, rax",
        "jz 2f",
        "jmp rax",
        "2:",
        "xor eax, eax",
        "xor edx, edx",
        "pxor xmm0, xmm0",
        "pxor xmm1, xmm1",
        "ret",
        resolver = sym resolve_objc_super_imp_x64,
    );
}

/// Spec-accurate x86_64 `objc_msgSendSuper2` tail-call trampoline (`rdi = *const ObjcSuper`, `rsi = sel`).
#[cfg(target_arch = "x86_64")]
#[unsafe(naked)]
pub unsafe extern "C-unwind" fn objc_msgSendSuper2_x64_trampoline() {
    std::arch::naked_asm!(
        "test rdi, rdi",
        "jz 2f",
        "test rsi, rsi",
        "jz 2f",
        "sub rsp, 184",
        "mov [rsp + 0], rdi",
        "mov [rsp + 8], rsi",
        "mov [rsp + 16], rdx",
        "mov [rsp + 24], rcx",
        "mov [rsp + 32], r8",
        "mov [rsp + 40], r9",
        "movdqu [rsp + 48], xmm0",
        "movdqu [rsp + 64], xmm1",
        "movdqu [rsp + 80], xmm2",
        "movdqu [rsp + 96], xmm3",
        "movdqu [rsp + 112], xmm4",
        "movdqu [rsp + 128], xmm5",
        "movdqu [rsp + 144], xmm6",
        "movdqu [rsp + 160], xmm7",
        "lea rdi, [rsp + 0]",
        "lea rdx, [rsp + 192]",
        "lea rcx, [rsp + 48]",
        "mov r8d, 1",
        "xor r9d, r9d",
        "call {resolver}",
        "movdqu xmm0, [rsp + 48]",
        "movdqu xmm1, [rsp + 64]",
        "movdqu xmm2, [rsp + 80]",
        "movdqu xmm3, [rsp + 96]",
        "movdqu xmm4, [rsp + 112]",
        "movdqu xmm5, [rsp + 128]",
        "movdqu xmm6, [rsp + 144]",
        "movdqu xmm7, [rsp + 160]",
        "mov rdi, [rsp + 0]",
        "mov rsi, [rsp + 8]",
        "mov rdx, [rsp + 16]",
        "mov rcx, [rsp + 24]",
        "mov r8,  [rsp + 32]",
        "mov r9,  [rsp + 40]",
        "add rsp, 184",
        "test rax, rax",
        "jz 2f",
        "jmp rax",
        "2:",
        "xor eax, eax",
        "xor edx, edx",
        "pxor xmm0, xmm0",
        "pxor xmm1, xmm1",
        "ret",
        resolver = sym resolve_objc_super_imp_x64,
    );
}

/// Spec-accurate x86_64 `objc_msgSendSuper_stret` tail-call trampoline
/// (`rdi = sret`, `rsi = *const ObjcSuper`, `rdx = sel`, stack args preserved intact).
#[cfg(target_arch = "x86_64")]
#[unsafe(naked)]
pub unsafe extern "C-unwind" fn objc_msgSendSuper_stret_x64_trampoline() {
    std::arch::naked_asm!(
        "test rsi, rsi",
        "jz 2f",
        "test rdx, rdx",
        "jz 2f",
        "sub rsp, 184",
        "mov [rsp + 0], rdi",
        "mov [rsp + 8], rsi",
        "mov [rsp + 16], rdx",
        "mov [rsp + 24], rcx",
        "mov [rsp + 32], r8",
        "mov [rsp + 40], r9",
        "movdqu [rsp + 48], xmm0",
        "movdqu [rsp + 64], xmm1",
        "movdqu [rsp + 80], xmm2",
        "movdqu [rsp + 96], xmm3",
        "movdqu [rsp + 112], xmm4",
        "movdqu [rsp + 128], xmm5",
        "movdqu [rsp + 144], xmm6",
        "movdqu [rsp + 160], xmm7",
        "lea rdi, [rsp + 8]",
        "mov rsi, rdx",
        "lea rdx, [rsp + 192]",
        "lea rcx, [rsp + 48]",
        "xor r8d, r8d",
        "mov r9d, 1",
        "call {resolver}",
        "movdqu xmm0, [rsp + 48]",
        "movdqu xmm1, [rsp + 64]",
        "movdqu xmm2, [rsp + 80]",
        "movdqu xmm3, [rsp + 96]",
        "movdqu xmm4, [rsp + 112]",
        "movdqu xmm5, [rsp + 128]",
        "movdqu xmm6, [rsp + 144]",
        "movdqu xmm7, [rsp + 160]",
        "mov rdi, [rsp + 0]",
        "mov rsi, [rsp + 8]",
        "mov rdx, [rsp + 16]",
        "mov rcx, [rsp + 24]",
        "mov r8,  [rsp + 32]",
        "mov r9,  [rsp + 40]",
        "add rsp, 184",
        "test rax, rax",
        "jz 2f",
        "jmp rax",
        "2:",
        "mov rax, rdi",
        "test rdi, rdi",
        "jz 3f",
        "pxor xmm0, xmm0",
        "movdqu [rdi], xmm0",
        "movdqu [rdi + 16], xmm0",
        "3:",
        "ret",
        resolver = sym resolve_objc_super_imp_x64,
    );
}

/// Spec-accurate x86_64 `objc_msgSendSuper2_stret` tail-call trampoline
/// (`rdi = sret`, `rsi = *const ObjcSuper`, `rdx = sel`, stack args preserved intact).
#[cfg(target_arch = "x86_64")]
#[unsafe(naked)]
pub unsafe extern "C-unwind" fn objc_msgSendSuper2_stret_x64_trampoline() {
    std::arch::naked_asm!(
        "test rsi, rsi",
        "jz 2f",
        "test rdx, rdx",
        "jz 2f",
        "sub rsp, 184",
        "mov [rsp + 0], rdi",
        "mov [rsp + 8], rsi",
        "mov [rsp + 16], rdx",
        "mov [rsp + 24], rcx",
        "mov [rsp + 32], r8",
        "mov [rsp + 40], r9",
        "movdqu [rsp + 48], xmm0",
        "movdqu [rsp + 64], xmm1",
        "movdqu [rsp + 80], xmm2",
        "movdqu [rsp + 96], xmm3",
        "movdqu [rsp + 112], xmm4",
        "movdqu [rsp + 128], xmm5",
        "movdqu [rsp + 144], xmm6",
        "movdqu [rsp + 160], xmm7",
        "lea rdi, [rsp + 8]",
        "mov rsi, rdx",
        "lea rdx, [rsp + 192]",
        "lea rcx, [rsp + 48]",
        "mov r8d, 1",
        "mov r9d, 1",
        "call {resolver}",
        "movdqu xmm0, [rsp + 48]",
        "movdqu xmm1, [rsp + 64]",
        "movdqu xmm2, [rsp + 80]",
        "movdqu xmm3, [rsp + 96]",
        "movdqu xmm4, [rsp + 112]",
        "movdqu xmm5, [rsp + 128]",
        "movdqu xmm6, [rsp + 144]",
        "movdqu xmm7, [rsp + 160]",
        "mov rdi, [rsp + 0]",
        "mov rsi, [rsp + 8]",
        "mov rdx, [rsp + 16]",
        "mov rcx, [rsp + 24]",
        "mov r8,  [rsp + 32]",
        "mov r9,  [rsp + 40]",
        "add rsp, 184",
        "test rax, rax",
        "jz 2f",
        "jmp rax",
        "2:",
        "mov rax, rdi",
        "test rdi, rdi",
        "jz 3f",
        "pxor xmm0, xmm0",
        "movdqu [rdi], xmm0",
        "movdqu [rdi + 16], xmm0",
        "3:",
        "ret",
        resolver = sym resolve_objc_super_imp_x64,
    );
}

/// Full ABI `objc_msgSend` entry point for compiled x86_64/arm64 Mach-O callers.
/// Captures `xmm0..xmm3` (CGFloat/CGPoint/CGSize/RGBA) AND stack slots `[rsp+8..+40]`
/// (32-byte `CGRect`/`NSRect` passed by value in x86_64 SysV ABI) before dispatching.
pub extern "C-unwind" fn objc_msgSend_abi(
    target: *mut c_void,
    sel: *const c_char,
    a0: usize,
    a1: usize,
    a2: usize,
    a3: usize,
    s0: u64,
    s1: u64,
    s2: u64,
    s3: u64,
    f0: f64,
    f1: f64,
    f2: f64,
    f3: f64,
) -> *mut c_void {
    let rect = [f64::from_bits(s0), f64::from_bits(s1), f64::from_bits(s2), f64::from_bits(s3)];
    let prev_fp = msg_fp_args();
    let prev_rect = msg_rect_arg();
    set_app_msg_fp_and_rect([f0, f1, f2, f3], rect);
    let ret = objc_msgSend(target, sel, a0, a1, a2, a3);
    set_msg_fp_and_rect(prev_fp, prev_rect);
    ret
}

/// x86_64 struct-return `objc_msgSend_stret(out_sret, target, sel, a0, a1, a2)`.
pub extern "C-unwind" fn objc_msgSend_stret(
    sret: *mut c_void,
    target: *mut c_void,
    sel: *const c_char,
    a0: usize,
    a1: usize,
    a2: usize,
) -> *mut c_void {
    if !target.is_null() && !sel.is_null() {
        let (target, cls, imp) = crate::cache::resolve(target, sel);
        record_objc_send(target, cls, sel, imp);
        static TRACE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if *TRACE.get_or_init(|| std::env::var_os("OBUNTU_MAC_TRACE_OBJC").is_some()) {
            let cname = unsafe { std::ffi::CStr::from_ptr(crate::runtime::class_getName(cls)).to_string_lossy() };
            let sname = unsafe { std::ffi::CStr::from_ptr(sel).to_string_lossy() };
            eprintln!("[objc-stret] [{cname} {sname}] imp={imp:p}");
        }
        if !imp.is_null() {
            let f: extern "C-unwind" fn(*mut c_void, *mut c_void, *const c_char, usize, usize, usize) -> *mut c_void =
                unsafe { std::mem::transmute(imp) };
            return f(sret, target, sel, a0, a1, a2);
        }
    } else if !sel.is_null() {
        record_objc_send(target, std::ptr::null(), sel, std::ptr::null());
    }
    // x86_64 SysV ABI only uses sret for structs > 16 bytes (minimum 24 bytes, e.g. NSOperatingSystemVersion)
    if !sret.is_null() {
        unsafe { std::ptr::write_bytes(sret as *mut u8, 0, 24); }
    }
    sret
}

const MAX_SUPER_SEND_DEPTH: usize = 64;

thread_local! {
    /// Active `(receiver, start_cls, sel, imp)` frames inside `objc_msgSendSuper` / `objc_msgSendSuper2`
    /// to detect and break re-entrant super-send cycles before they can overflow the stack.
    static SUPER_SEND_STACK: RefCell<Vec<(usize, usize, usize, usize)>> = const { RefCell::new(Vec::new()) };
}

struct SuperSendGuard;

impl Drop for SuperSendGuard {
    fn drop(&mut self) {
        SUPER_SEND_STACK.with(|s| {
            let _ = s.borrow_mut().pop();
        });
    }
}

fn try_enter_super_send(
    receiver: *mut c_void,
    start_cls: *const ObjcClass,
    sel: *const c_char,
    imp: *const c_void,
) -> Option<SuperSendGuard> {
    let key = (receiver as usize, start_cls as usize, sel as usize, imp as usize);
    let ok = SUPER_SEND_STACK.with(|s| {
        let mut stack = s.borrow_mut();
        if stack.len() >= MAX_SUPER_SEND_DEPTH || stack.contains(&key) {
            return false;
        }
        stack.push(key);
        true
    });
    if ok { Some(SuperSendGuard) } else { None }
}

fn trace_super_send(
    tag: &str,
    cur_cls: *const ObjcClass,
    start_cls: *const ObjcClass,
    receiver: *mut c_void,
    sel: *const c_char,
    imp: *const c_void,
) {
    static TRACE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if *TRACE.get_or_init(|| std::env::var_os("OBUNTU_MAC_TRACE_OBJC").is_some()) {
        let cur_name = unsafe { std::ffi::CStr::from_ptr(crate::runtime::class_getName(cur_cls)).to_string_lossy() };
        let start_name = unsafe { std::ffi::CStr::from_ptr(crate::runtime::class_getName(start_cls)).to_string_lossy() };
        let sname = unsafe { std::ffi::CStr::from_ptr(sel).to_string_lossy() };
        eprintln!("[{tag}] [{cur_name} -> {start_name} {sname}] receiver={receiver:p} imp={imp:p}");
    }
}

/// Resolve `(receiver, canon_cur_cls, start_cls)` for `objc_msgSendSuper` (`is_super2 = false`) or
/// `objc_msgSendSuper2` (`is_super2 = true`), canonicalizing raw Mach-O / Swift class pointers
/// so superclass lookup always lands on a realized `ObjcClass*` with populated methods and
/// never cycles back to `canon_cur_cls`.
fn resolve_super_target(
    sup: *const ObjcSuper,
    is_super2: bool,
) -> (*mut c_void, *const ObjcClass, *const ObjcClass) {
    if sup.is_null() {
        return (std::ptr::null_mut(), std::ptr::null(), std::ptr::null());
    }
    let (receiver, raw_cls) = unsafe { ((*sup).receiver, (*sup).super_class) };
    if receiver.is_null() || raw_cls.is_null() {
        return (std::ptr::null_mut(), std::ptr::null(), std::ptr::null());
    }
    let canon_cls = canonicalize_class_ptr(raw_cls);
    let mut start_cls = if !is_super2 {
        if !canon_cls.is_null() {
            canon_cls
        } else {
            walk_raw_super_to_canonical(raw_cls as usize)
        }
    } else if !canon_cls.is_null() {
        class_getSuperclass(canon_cls)
    } else {
        // Dynamically allocated Swift class metadata: `+0x08` holds its raw superclass pointer.
        let addr = raw_cls as usize;
        if addr >= 0x1000 && (addr & 7) == 0 {
            let raw_sup = unsafe { *(addr as *const usize).add(1) };
            let c = canonicalize_class_ptr(raw_sup as *const ObjcClass);
            if !c.is_null() { c } else { walk_raw_super_to_canonical(raw_sup) }
        } else {
            std::ptr::null()
        }
    };
    if !start_cls.is_null() {
        start_cls = canonicalize_class_ptr(start_cls);
    }
    // Cycle guard: for `objc_msgSendSuper2`, `start_cls` must strictly advance past `canon_cls`.
    if is_super2 && !canon_cls.is_null() && start_cls == canon_cls {
        let next = class_getSuperclass(start_cls);
        start_cls = if next == canon_cls { std::ptr::null() } else { canonicalize_class_ptr(next) };
    }
    // Guarantee non-root subclasses (including Swift subclasses of ObjC classes) reach NSObject.
    if start_cls.is_null() && canon_cls != ns_object_class() && canon_cls != ns_object_metaclass() {
        start_cls = ns_object_class();
    }
    let display_cur = if !canon_cls.is_null() { canon_cls } else { raw_cls };
    (receiver, display_cur, start_cls)
}

/// Walk raw Mach-O / Swift class metadata `+0x08` superclass pointers up to the first known canonical class.
fn walk_raw_super_to_canonical(mut raw: usize) -> *const ObjcClass {
    for _ in 0..16 {
        if raw < 0x1000 || (raw & 7) != 0 {
            return std::ptr::null();
        }
        let c = canonicalize_class_ptr(raw as *const ObjcClass);
        if !c.is_null() {
            return c;
        }
        let next = unsafe { *(raw as *const usize).add(1) };
        if next == raw {
            return std::ptr::null();
        }
        raw = next;
    }
    std::ptr::null()
}

pub extern "C-unwind" fn objc_msgSendSuper(
    sup: *const ObjcSuper,
    sel: *const c_char,
    a0: usize,
    a1: usize,
    a2: usize,
    a3: usize,
) -> *mut c_void {
    if sup.is_null() || sel.is_null() {
        return std::ptr::null_mut();
    }
    let (receiver, cur_cls, start_cls) = resolve_super_target(sup, false);
    if receiver.is_null() || start_cls.is_null() {
        return std::ptr::null_mut();
    }
    let imp = class_getMethodImplementation(start_cls, sel);
    record_objc_send(receiver, start_cls, sel, imp);
    trace_super_send("objc-super", cur_cls, start_cls, receiver, sel, imp);
    if imp.is_null() {
        return std::ptr::null_mut();
    }
    let Some(_guard) = try_enter_super_send(receiver, start_cls, sel, imp) else {
        return if sel == intern_sel("init") { receiver } else { std::ptr::null_mut() };
    };
    dispatch_imp(imp, receiver, sel, a0, a1, a2, a3)
}

/// Apple ObjC 2.0 `objc_msgSendSuper2`: `sup.super_class` holds the *current* class,
/// so lookup begins at `sup.super_class->superclass`.
pub extern "C-unwind" fn objc_msgSendSuper2(
    sup: *const ObjcSuper,
    sel: *const c_char,
    a0: usize,
    a1: usize,
    a2: usize,
    a3: usize,
) -> *mut c_void {
    if sup.is_null() || sel.is_null() {
        return std::ptr::null_mut();
    }
    let (receiver, cur_cls, start_cls) = resolve_super_target(sup, true);
    if receiver.is_null() || start_cls.is_null() {
        return std::ptr::null_mut();
    }
    let imp = class_getMethodImplementation(start_cls, sel);
    record_objc_send(receiver, start_cls, sel, imp);
    trace_super_send("objc-super2", cur_cls, start_cls, receiver, sel, imp);
    if imp.is_null() {
        return std::ptr::null_mut();
    }
    let Some(_guard) = try_enter_super_send(receiver, start_cls, sel, imp) else {
        return if sel == intern_sel("init") { receiver } else { std::ptr::null_mut() };
    };
    dispatch_imp(imp, receiver, sel, a0, a1, a2, a3)
}

fn dispatch_super_stret(
    sret: *mut c_void,
    sup: *const ObjcSuper,
    sel: *const c_char,
    a0: usize,
    a1: usize,
    a2: usize,
    is_super2: bool,
) -> *mut c_void {
    if !sup.is_null() && !sel.is_null() {
        let (receiver, cur_cls, start_cls) = resolve_super_target(sup, is_super2);
        if !receiver.is_null() && !start_cls.is_null() {
            let imp = class_getMethodImplementation(start_cls, sel);
            record_objc_send(receiver, start_cls, sel, imp);
            trace_super_send(
                if is_super2 { "objc-super2-stret" } else { "objc-super-stret" },
                cur_cls,
                start_cls,
                receiver,
                sel,
                imp,
            );
            if !imp.is_null() {
                if let Some(_guard) = try_enter_super_send(receiver, start_cls, sel, imp) {
                    let f: extern "C-unwind" fn(*mut c_void, *mut c_void, *const c_char, usize, usize, usize) -> *mut c_void =
                        unsafe { std::mem::transmute(imp) };
                    return f(sret, receiver, sel, a0, a1, a2);
                }
            }
        }
    }
    if !sret.is_null() {
        unsafe { std::ptr::write_bytes(sret as *mut u8, 0, 24); }
    }
    sret
}

pub extern "C-unwind" fn objc_msgSendSuper_stret(
    sret: *mut c_void,
    sup: *const ObjcSuper,
    sel: *const c_char,
    a0: usize,
    a1: usize,
    a2: usize,
) -> *mut c_void {
    dispatch_super_stret(sret, sup, sel, a0, a1, a2, false)
}

pub extern "C-unwind" fn objc_msgSendSuper2_stret(
    sret: *mut c_void,
    sup: *const ObjcSuper,
    sel: *const c_char,
    a0: usize,
    a1: usize,
    a2: usize,
) -> *mut c_void {
    dispatch_super_stret(sret, sup, sel, a0, a1, a2, true)
}

thread_local! {
    static AUTORELEASE_STACK: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
}

fn retain_sel_ptr() -> *const c_char {
    static SEL: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *SEL.get_or_init(|| intern_sel("retain") as usize) as *const c_char
}

fn release_sel_ptr() -> *const c_char {
    static SEL: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *SEL.get_or_init(|| intern_sel("release") as usize) as *const c_char
}

#[inline]
fn is_instance_for_custom_rr(obj: *const c_void) -> bool {
    let addr = obj as usize;
    addr >= 0x1000
        && (addr & 7) == 0
        && !is_tagged_pointer(obj)
        && !crate::runtime::is_known_objc_class(addr)
        && crate::macho_init::canonical_objc_class(addr).is_none()
}

#[inline]
fn cached_custom_rr_imp(
    obj: *const c_void,
    sel: *const c_char,
    default_imp: *const c_void,
    runtime_imp: *const c_void,
) -> Option<*const c_void> {
    let addr = obj as usize;
    if addr < 0x1000 || (addr & 7) != 0 || (addr >> 63) != 0 {
        return None;
    }
    // Fast path: check thread-local method cache directly using the object's isa word.
    // Only non-metaclass instances are stored in the cache for `retain`/`release`, so a
    // hit is guaranteed to be a live instance and avoids `RwLock` superclass walks.
    let isa = unsafe { *(addr as *const usize) };
    if let Some(imp) = crate::cache::recall(isa, sel as usize) {
        return (imp != default_imp && imp != runtime_imp).then_some(imp);
    }
    custom_rr_imp_slow(obj, isa, sel, default_imp, runtime_imp)
}

#[cold]
fn custom_rr_imp_slow(
    obj: *const c_void,
    isa: usize,
    sel: *const c_char,
    default_imp: *const c_void,
    runtime_imp: *const c_void,
) -> Option<*const c_void> {
    if !is_instance_for_custom_rr(obj) {
        return None;
    }
    let cls = crate::runtime::object_getClass(obj);
    if cls.is_null() {
        return None;
    }
    let now = crate::cache::age();
    let imp = class_getMethodImplementation(cls, sel);
    if !imp.is_null()
        && unsafe { !(*cls).is_meta }
        && (isa == cls as usize || crate::macho_init::canonical_objc_class(isa) == Some(cls as usize))
    {
        crate::cache::remember(isa, sel as usize, now, imp);
    }
    if !imp.is_null() && imp != default_imp && imp != runtime_imp {
        Some(imp)
    } else {
        None
    }
}

#[inline]
fn custom_retain_imp(obj: *const c_void) -> Option<*const c_void> {
    cached_custom_rr_imp(
        obj,
        retain_sel_ptr(),
        nsobject_retain as *const c_void,
        objc_retain as *const c_void,
    )
}

#[inline]
fn custom_release_imp(obj: *const c_void) -> Option<*const c_void> {
    cached_custom_rr_imp(
        obj,
        release_sel_ptr(),
        nsobject_release as *const c_void,
        objc_release as *const c_void,
    )
}

pub(crate) extern "C-unwind" fn nsobject_retain(obj: *mut c_void, _sel: *const c_char) -> *mut c_void {
    if crate::blocks::block_kind(obj).is_some() {
        return crate::blocks::block_retain(obj);
    }
    if obuntu_abi_darwin::sync::dispatch_object_class_name(obj).is_some() {
        obuntu_abi_darwin::sync::dispatch_retain(obj);
        return obj;
    }
    if obuntu_abi_darwin::bridging::is_ours(obj) {
        return obuntu_abi_darwin::sysctl::cf_retain(obj);
    }
    if let Some(k) = obuntu_abi_darwin::counted::kind_of(obj) {
        return (k.retain)(obj);
    }
    side_table_retain(obj);
    obj
}

pub extern "C" fn objc_retain(obj: *mut c_void) -> *mut c_void {
    if obj.is_null() || is_tagged_pointer(obj) {
        return obj;
    }
    if crate::blocks::block_kind(obj).is_some() {
        return crate::blocks::block_retain(obj);
    }
    if obuntu_abi_darwin::sync::dispatch_object_class_name(obj).is_some() {
        obuntu_abi_darwin::sync::dispatch_retain(obj);
        return obj;
    }
    if obuntu_abi_darwin::bridging::is_ours(obj) {
        return obuntu_abi_darwin::sysctl::cf_retain(obj);
    }
    if let Some(k) = obuntu_abi_darwin::counted::kind_of(obj) {
        return (k.retain)(obj);
    }
    if let Some(imp) = custom_retain_imp(obj) {
        return dispatch_imp(imp, obj, retain_sel_ptr(), 0, 0, 0, 0);
    }
    side_table_retain(obj);
    obj
}

/// Weak-load helper: retains `obj` only if it is not currently deallocating.
/// Returns `null_mut()` if `obj` is already `FLAG_DEALLOCATING` so concurrent weak loads
/// never resurrect a dying Objective-C instance.
pub fn objc_try_retain(obj: *mut c_void) -> *mut c_void {
    if obj.is_null() || is_tagged_pointer(obj) {
        return obj;
    }
    if crate::blocks::block_kind(obj).is_some() {
        return crate::blocks::block_retain(obj);
    }
    if obuntu_abi_darwin::bridging::is_ours(obj) {
        return obuntu_abi_darwin::sysctl::cf_retain(obj);
    }
    if let Some(k) = obuntu_abi_darwin::counted::kind_of(obj) {
        return (k.retain)(obj);
    }
    if let Some(imp) = custom_retain_imp(obj) {
        return dispatch_imp(imp, obj, retain_sel_ptr(), 0, 0, 0, 0);
    }
    match crate::runtime::side_table_try_retain(obj) {
        Some(true) | None => obj,
        Some(false) => std::ptr::null_mut(),
    }
}

pub(crate) extern "C-unwind" fn nsobject_release(obj: *mut c_void, _sel: *const c_char) {
    if crate::blocks::block_kind(obj).is_some() {
        crate::blocks::block_release(obj);
        return;
    }
    if obuntu_abi_darwin::sync::dispatch_object_class_name(obj).is_some() {
        obuntu_abi_darwin::sync::dispatch_release(obj);
        return;
    }
    if obuntu_abi_darwin::bridging::is_ours(obj) {
        return obuntu_abi_darwin::sysctl::cf_release(obj);
    }
    if let Some(k) = obuntu_abi_darwin::counted::kind_of(obj) {
        return (k.release)(obj);
    }
    let Some(should_free) = side_table_begin_release(obj) else {
        return;
    };
    // From here on nobody may take hold of it again.
    clear_weak_refs_for(obj);
    let cls = crate::runtime::object_getClass(obj);
    let dealloc_sel = intern_sel("dealloc");
    let dealloc_imp = class_getMethodImplementation(cls, dealloc_sel);
    let has_custom_dealloc = !dealloc_imp.is_null() && dealloc_imp != nsobject_dealloc as *const c_void;
    if has_custom_dealloc {
        dispatch_imp(dealloc_imp, obj, dealloc_sel, 0, 0, 0, 0);
    }
    if should_free {
        // What its variables hold is let go of, and the weak ones among them forgotten.
        crate::runtime::objc_destructInstance(obj);
        let removed_flags = side_table_remove(obj);
        if let Some(flags) = removed_flags {
            let inst_size = crate::runtime::class_getInstanceSize(cls).max(std::mem::size_of::<ObjcObject>());
            crate::weak::notify_objc_range_freed(obj as usize, inst_size);
            // Clear `isa` BEFORE `free` so stale pointers can never be misidentified as live objects.
            unsafe { (*(obj as *mut ObjcObject)).isa = std::ptr::null(); }
            std::sync::atomic::fence(Ordering::Release);
            if (flags & crate::runtime::FLAG_ALLOCATED) != 0 && (flags & crate::runtime::FLAG_IMMORTAL) == 0 {
                extern "C" { fn free(ptr: *mut c_void); }
                unsafe { free(obj); }
            }
        }
    } else {
        // Constructed in caller-managed memory (`objc_constructInstance`, e.g. Swift's
        // `__SwiftValue` or `__SwiftNativeNSError`). A custom `dealloc` may have already
        // called `objc_destructInstance` and freed `obj`, so never dereference `*obj`
        // after a custom `dealloc` returns.
        if !has_custom_dealloc {
            crate::runtime::objc_destructInstance(obj);
            unsafe { (*(obj as *mut ObjcObject)).isa = std::ptr::null(); }
            std::sync::atomic::fence(Ordering::Release);
        }
        if crate::runtime::side_table_remove_deallocating(obj) && has_custom_dealloc {
            crate::assoc::objc_removeAssociatedObjects(obj);
            clear_weak_refs_for(obj);
        }
    }
}

pub extern "C" fn objc_release(obj: *mut c_void) {
    if obj.is_null() || is_tagged_pointer(obj) {
        return;
    }
    if crate::blocks::block_kind(obj).is_some() {
        crate::blocks::block_release(obj);
        return;
    }
    if obuntu_abi_darwin::sync::dispatch_object_class_name(obj).is_some() {
        obuntu_abi_darwin::sync::dispatch_release(obj);
        return;
    }
    if obuntu_abi_darwin::bridging::is_ours(obj) {
        return obuntu_abi_darwin::sysctl::cf_release(obj);
    }
    if let Some(k) = obuntu_abi_darwin::counted::kind_of(obj) {
        return (k.release)(obj);
    }
    if let Some(imp) = custom_release_imp(obj) {
        let _ = dispatch_imp(imp, obj, release_sel_ptr(), 0, 0, 0, 0);
        return;
    }
    nsobject_release(obj, release_sel_ptr());
}

pub extern "C" fn objc_autorelease(obj: *mut c_void) -> *mut c_void {
    if side_table_can_autorelease(obj)
        || crate::blocks::block_kind(obj) == Some(crate::blocks::BlockKind::Malloc)
        || obuntu_abi_darwin::sync::dispatch_object_class_name(obj).is_some()
        || obuntu_abi_darwin::bridging::is_ours(obj)
        || obuntu_abi_darwin::counted::kind_of(obj).is_some()
        || custom_release_imp(obj).is_some()
    {
        // Once the thread is ending there is no pool any more, and the object outlives it.
        let _ = AUTORELEASE_STACK.try_with(|s| s.borrow_mut().push(obj as usize));
    }
    obj
}

pub extern "C" fn objc_autoreleasePoolPush() -> *mut c_void {
    // Exit handlers push pools after the thread's own storage is gone.
    AUTORELEASE_STACK.try_with(|s| (s.borrow().len() + 1) as *mut c_void).unwrap_or(1 as *mut c_void)
}

pub extern "C" fn objc_autoreleasePoolPop(token: *mut c_void) {
    let mark = (token as usize).saturating_sub(1);
    let mut small = [0usize; 16];
    let mut small_len = 0usize;
    let mut overflow: Option<Vec<usize>> = None;
    let _ = AUTORELEASE_STACK.try_with(|s| {
        let mut v = s.borrow_mut();
        if mark >= v.len() {
            return;
        }
        let n = v.len() - mark;
        if n <= small.len() {
            small[..n].copy_from_slice(&v[mark..]);
            v.truncate(mark);
            small_len = n;
        } else {
            overflow = Some(v.drain(mark..).collect());
        }
    });
    if let Some(to_release) = overflow {
        for ptr in to_release.into_iter().rev() {
            objc_release(ptr as *mut c_void);
        }
    } else {
        for &ptr in small[..small_len].iter().rev() {
            objc_release(ptr as *mut c_void);
        }
    }
}

pub extern "C" fn objc_alloc(cls: *const ObjcClass) -> *mut c_void {
    class_createInstance(cls, 0)
}

pub extern "C" fn objc_alloc_init(cls: *const ObjcClass) -> *mut c_void {
    nsobject_new(cls, intern_sel("new"))
}

pub extern "C" fn objc_opt_class(obj: *const c_void) -> *const ObjcClass {
    if obj.is_null() || is_tagged_pointer(obj) {
        return std::ptr::null();
    }
    if let Some(canon) = crate::macho_init::canonical_objc_class(obj as usize) {
        return canon as *const ObjcClass;
    }
    if crate::runtime::is_known_objc_class(obj as usize) {
        obj as *const ObjcClass
    } else {
        object_getClass(obj)
    }
}

pub extern "C" fn objc_opt_isKindOfClass(obj: *const c_void, target_cls: *const ObjcClass) -> bool {
    if obj.is_null() || target_cls.is_null() {
        return false;
    }
    let target_cls = crate::macho_init::canonical_objc_class(target_cls as usize)
        .map(|c| c as *const ObjcClass)
        .unwrap_or(target_cls);
    let mut cur = object_getClass(obj);
    let mut depth = 0;
    while !cur.is_null() && depth < 64 {
        if cur == target_cls {
            return true;
        }
        cur = unsafe { (*cur).superclass };
        depth += 1;
    }
    false
}

pub extern "C-unwind" fn objc_opt_respondsToSelector(obj: *const c_void, sel: *const c_char) -> bool {
    if obj.is_null() {
        return false;
    }
    let cls = object_getClass(obj);
    // A proxy answers for the object behind it.
    let asked = intern_sel("respondsToSelector:");
    let imp = class_getMethodImplementation(cls, asked);
    if imp.is_null() || imp == crate::runtime::nsobject_responds_to as *const c_void {
        return class_respondsToSelector(cls, sel);
    }
    objc_msgSend(obj as *mut c_void, asked, sel as usize, 0, 0, 0) as usize & 0xff != 0
}

/// `OBUNTU_MAC_TRACE_UNRECOGNIZED=1`: reports each `-[Class selector]` with no implementation
/// once. Such sends return nil/0 here, where macOS raises `NSInvalidArgumentException`, so
/// they mark ABI gaps (an unimplemented Foundation/AppKit method silently doing nothing).
fn report_unrecognized(target: *mut c_void, sel: *const c_char) {
    use std::sync::{Mutex, OnceLock};
    static ON: OnceLock<bool> = OnceLock::new();
    static SEEN: OnceLock<Mutex<std::collections::HashSet<(usize, usize)>>> = OnceLock::new();
    if target.is_null() || sel.is_null() || !*ON.get_or_init(|| std::env::var_os("OBUNTU_MAC_TRACE_UNRECOGNIZED").is_some()) {
        return;
    }
    let cls = crate::runtime::object_getClass(target as *const c_void);
    let Ok(mut seen) = SEEN.get_or_init(|| Mutex::new(Default::default())).lock() else { return };
    if !seen.insert((cls as usize, sel as usize)) {
        return;
    }
    drop(seen);
    let name = |p: *const c_char| if p.is_null() { "?".into() } else { unsafe { std::ffi::CStr::from_ptr(p) }.to_string_lossy() };
    let cname = if cls.is_null() { std::ptr::null() } else { crate::runtime::class_getName(cls) };
    eprintln!("[objc] unrecognized selector -[{} {}]", name(cname), name(sel));
}

#[cfg(test)]
mod release_tests {
    use super::*;
    use crate::runtime::{class_addMethod, objc_allocateClassPair, objc_registerClassPair, ObjcClass};
    use std::sync::atomic::AtomicUsize;

    static DESTROYED: AtomicUsize = AtomicUsize::new(0);
    /// As compilers write it: lets go of a weak variable, 16 bytes in.
    extern "C-unwind" fn destroy(o: *mut c_void, _: *const c_char) {
        DESTROYED.fetch_add(1, Ordering::SeqCst);
        crate::weak::objc_destroyWeak(unsafe { (o as *mut *mut c_void).add(2) });
    }

    #[test]
    fn an_object_that_goes_lets_go_of_its_variables() {
        let root = crate::runtime::ns_object_class();
        let c = objc_allocateClassPair(root, c"TestWithVariables".as_ptr(), 0) as *mut ObjcClass;
        class_addMethod(c, intern_sel(".cxx_destruct"), destroy as *const c_void, std::ptr::null());
        objc_registerClassPair(c);
        let new = |c: *const ObjcClass| class_createInstance(c, 32);
        let (holder, other) = (new(c), new(root));
        let place = unsafe { (holder as *mut *mut c_void).add(2) };
        crate::weak::objc_initWeak(place, other);
        objc_release(holder);
        assert_eq!(DESTROYED.load(Ordering::SeqCst), 1);
        // Another has the memory now; what goes later must not write there.
        let mut own = [new(root), new(root)];
        let mut weak = std::ptr::null_mut();
        crate::weak::objc_initWeak(&mut weak, other);
        objc_release(other);
        assert!(weak.is_null());
        own.iter_mut().for_each(|o| objc_release(*o));
    }

    #[test]
    fn dispatch_objects_expose_objc_class_and_refcount() {
        let q = obuntu_abi_darwin::sync::dispatch_queue_create(c"org.obuntu.test.q".as_ptr(), std::ptr::null());
        assert!(!q.is_null());
        let cls = object_getClass(q);
        assert!(!cls.is_null());
        let name = unsafe { std::ffi::CStr::from_ptr(crate::runtime::class_getName(cls)) }.to_string_lossy();
        assert_eq!(name, "OS_dispatch_queue");
        let base = crate::runtime::objc_getClass(c"OS_dispatch_object".as_ptr());
        assert!(objc_opt_isKindOfClass(q, base));
        // Retain/release through ObjC ARC must stay balanced without crashing.
        objc_retain(q);
        objc_release(q);
        objc_release(q);

        let src = obuntu_abi_darwin::sync::dispatch_source_create(1usize as *const c_void, 0, 0, std::ptr::null_mut());
        assert!(!src.is_null());
        let scls = object_getClass(src);
        let sname = unsafe { std::ffi::CStr::from_ptr(crate::runtime::class_getName(scls)) }.to_string_lossy();
        assert_eq!(sname, "OS_dispatch_source");
        objc_retain(src);
        objc_release(src);
        objc_release(src);
    }
}
