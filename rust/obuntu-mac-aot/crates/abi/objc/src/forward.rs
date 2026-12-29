//! Calls with a full set of argument registers, and what happens to a message its receiver
//! has no method for: `forwardingTargetForSelector:` may name another receiver, otherwise
//! `forwardInvocation:` gets the whole message as an object (built by Foundation).

use crate::dispatch::objc_msgSend;
use crate::runtime::{class_getMethodImplementation, object_getClass, ObjcClass};
use crate::selector::intern_sel;
use std::ffi::{c_char, c_void};
use std::sync::OnceLock;

/// The registers and stack of one call, before and after it.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct CallFrame {
    /// `rdi, rsi, rdx, rcx, r8, r9`.
    pub ints: [u64; 6],
    /// `xmm0..xmm7`.
    pub vectors: [[u64; 2]; 8],
    pub stack: *const u64,
    pub stack_words: usize,
    /// `rax, rdx`.
    pub int_result: [u64; 2],
    /// `xmm0, xmm1`.
    pub vector_result: [[u64; 2]; 2],
    /// `st(0)`, for `long double`.
    pub x87_result: [u64; 2],
    pub returns_x87: u64,
}

impl CallFrame {
    pub const fn new() -> Self {
        Self {
            ints: [0; 6],
            vectors: [[0; 2]; 8],
            stack: std::ptr::null(),
            stack_words: 0,
            int_result: [0; 2],
            vector_result: [[0; 2]; 2],
            x87_result: [0; 2],
            returns_x87: 0,
        }
    }
}

impl Default for CallFrame {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(target_arch = "x86_64")]
macro_rules! load_arguments {
    ($base:literal) => {
        concat!(
            "movups xmm0, [", $base, " + 48]\n", "movups xmm1, [", $base, " + 64]\n",
            "movups xmm2, [", $base, " + 80]\n", "movups xmm3, [", $base, " + 96]\n",
            "movups xmm4, [", $base, " + 112]\n", "movups xmm5, [", $base, " + 128]\n",
            "movups xmm6, [", $base, " + 144]\n", "movups xmm7, [", $base, " + 160]\n",
            "mov rdi, [", $base, " + 0]\n", "mov rsi, [", $base, " + 8]\n",
            "mov rdx, [", $base, " + 16]\n", "mov rcx, [", $base, " + 24]\n",
            "mov r8, [", $base, " + 32]\n", "mov r9, [", $base, " + 40]"
        )
    };
}

#[cfg(target_arch = "x86_64")]
macro_rules! forward_entry {
    ($name:literal, $stret:literal) => {
        concat!(
            ".globl ", $name, "\n.type ", $name, ",@function\n", $name, ":\n",
            ".cfi_startproc\n",
            "push rbp\n.cfi_def_cfa_offset 16\n.cfi_offset rbp, -16\n",
            "mov rbp, rsp\n.cfi_def_cfa_register rbp\n",
            "sub rsp, 272\n",
            "mov [rsp + 0], rdi\nmov [rsp + 8], rsi\nmov [rsp + 16], rdx\n",
            "mov [rsp + 24], rcx\nmov [rsp + 32], r8\nmov [rsp + 40], r9\n",
            "movups [rsp + 48], xmm0\nmovups [rsp + 64], xmm1\nmovups [rsp + 80], xmm2\n",
            "movups [rsp + 96], xmm3\nmovups [rsp + 112], xmm4\nmovups [rsp + 128], xmm5\n",
            "movups [rsp + 144], xmm6\nmovups [rsp + 160], xmm7\n",
            "lea rax, [rbp + 16]\nmov [rsp + 176], rax\n",
            "xor eax, eax\nmov [rsp + 184], rax\nmov [rsp + 192], rax\nmov [rsp + 200], rax\n",
            "mov [rsp + 208], rax\nmov [rsp + 216], rax\nmov [rsp + 224], rax\nmov [rsp + 232], rax\n",
            "mov [rsp + 256], rax\n",
            "mov rdi, rsp\nmov esi, ", $stret, "\ncall {handler}\n",
            "test rax, rax\njnz 3f\n",
            "cmp qword ptr [rsp + 256], 0\nje 2f\nfld tbyte ptr [rsp + 240]\n2:\n",
            "mov rax, [rsp + 192]\nmov rdx, [rsp + 200]\n",
            "movups xmm0, [rsp + 208]\nmovups xmm1, [rsp + 224]\n",
            "leave\n.cfi_remember_state\n.cfi_def_cfa rsp, 8\nret\n.cfi_restore_state\n",
            "3:\nmov r11, rax\n", load_arguments!("rsp"), "\n",
            "leave\n.cfi_def_cfa rsp, 8\njmp r11\n",
            ".cfi_endproc\n.size ", $name, ", . - ", $name
        )
    };
}

#[cfg(target_arch = "x86_64")]
std::arch::global_asm!(
    ".text",
    ".globl obuntu_call_frame",
    ".type obuntu_call_frame,@function",
    "obuntu_call_frame:",
    ".cfi_startproc",
    "push rbp",
    ".cfi_def_cfa_offset 16",
    ".cfi_offset rbp, -16",
    "mov rbp, rsp",
    ".cfi_def_cfa_register rbp",
    "push rbx",
    ".cfi_offset rbx, -24",
    "sub rsp, 8",
    "mov rbx, rdi",
    "mov r11, rsi",
    "mov rcx, [rbx + 184]",
    "lea rax, [rcx + 1]",
    "and rax, -2",
    "shl rax, 3",
    "sub rsp, rax",
    "mov rsi, [rbx + 176]",
    "mov rdi, rsp",
    "cld",
    "rep movsq",
    load_arguments!("rbx"),
    "mov eax, 8",
    "call r11",
    "mov [rbx + 192], rax",
    "mov [rbx + 200], rdx",
    "movups [rbx + 208], xmm0",
    "movups [rbx + 224], xmm1",
    "cmp qword ptr [rbx + 256], 0",
    "je 2f",
    "fstp tbyte ptr [rbx + 240]",
    "2:",
    "mov rbx, [rbp - 8]",
    "leave",
    ".cfi_def_cfa rsp, 8",
    "ret",
    ".cfi_endproc",
    ".size obuntu_call_frame, . - obuntu_call_frame",
    forward_entry!("obuntu_msg_forward", "0"),
    forward_entry!("obuntu_msg_forward_stret", "1"),
    handler = sym forward_message,
);

#[cfg(target_arch = "x86_64")]
unsafe extern "C-unwind" {
    fn obuntu_call_frame(frame: *mut CallFrame, imp: *const c_void);
    fn obuntu_msg_forward();
    fn obuntu_msg_forward_stret();
}

/// Calls `imp` with the frame's arguments and stores what it returns in the frame.
///
/// # Safety
/// `imp` must be code taking arguments laid out as the frame's are.
#[cfg(target_arch = "x86_64")]
pub unsafe fn call_frame(frame: &mut CallFrame, imp: *const c_void) {
    unsafe { obuntu_call_frame(frame, imp) }
}

/// Builds the `NSInvocation` for a frame, sends `forwardInvocation:`, and leaves the result
/// in the frame. False when the receiver has no signature for the message.
pub type InvocationHandler = fn(frame: &mut CallFrame, stret: bool) -> bool;

static INVOCATION_HANDLER: OnceLock<InvocationHandler> = OnceLock::new();

pub fn set_invocation_handler(h: InvocationHandler) {
    let _ = INVOCATION_HANDLER.set(h);
}

fn implements(cls: *const ObjcClass, sel: &str) -> bool {
    !class_getMethodImplementation(cls, intern_sel(sel)).is_null()
}

fn forwards(cls: *const ObjcClass) -> bool {
    implements(cls, "forwardInvocation:") || implements(cls, "forwardingTargetForSelector:")
}

/// The code that forwards a message `cls` has no method for, or null if it cannot.
#[cfg(target_arch = "x86_64")]
pub(crate) fn forwarding_imp(cls: *const ObjcClass, stret: bool) -> *const c_void {
    match (forwards(cls), stret) {
        (false, _) => std::ptr::null(),
        (true, false) => obuntu_msg_forward as *const c_void,
        (true, true) => obuntu_msg_forward_stret as *const c_void,
    }
}

/// Exported addresses for `__objc_msgForward` and `__objc_msgForward_stret`.
pub fn msg_forward_addr() -> usize {
    #[cfg(target_arch = "x86_64")]
    { obuntu_msg_forward as *const () as usize }
    #[cfg(not(target_arch = "x86_64"))]
    { 0 }
}

pub fn msg_forward_stret_addr() -> usize {
    #[cfg(target_arch = "x86_64")]
    { obuntu_msg_forward_stret as *const () as usize }
    #[cfg(not(target_arch = "x86_64"))]
    { 0 }
}

/// Another receiver the class offers for the message.
fn forwarding_target(target: *mut c_void, sel: *const c_char) -> *mut c_void {
    let cls = object_getClass(target);
    if !implements(cls, "forwardingTargetForSelector:") {
        return std::ptr::null_mut();
    }
    let t = objc_msgSend(target, intern_sel("forwardingTargetForSelector:"), sel as usize, 0, 0, 0);
    if t == target { std::ptr::null_mut() } else { t }
}

/// Returns the code to continue at with the frame's arguments, or 0 when the frame holds
/// the result.
#[cfg(target_arch = "x86_64")]
extern "C-unwind" fn forward_message(frame: *mut CallFrame, stret: u32) -> usize {
    let frame = unsafe { &mut *frame };
    let at = stret as usize;
    let (target, sel) = (frame.ints[at] as *mut c_void, frame.ints[at + 1] as *const c_char);
    let other = forwarding_target(target, sel);
    if !other.is_null() {
        frame.ints[at] = other as u64;
        return if stret != 0 {
            crate::dispatch::objc_msgSend_stret_x64_trampoline as *const () as usize
        } else {
            crate::dispatch::objc_msgSend_x64_trampoline as *const () as usize
        };
    }
    if stret != 0 {
        frame.int_result[0] = frame.ints[0];
    }
    if implements(object_getClass(target), "forwardInvocation:") {
        if let Some(h) = INVOCATION_HANDLER.get() {
            h(frame, stret != 0);
        }
    }
    0
}

/// Forwards a message the runtime itself sent, or an arm64 app through the runtime: its
/// integer arguments, and the floating-point ones and rectangle that came with it.
pub(crate) fn forward_from_host(target: *mut c_void, sel: *const c_char, args: [usize; 4]) -> *mut c_void {
    if !forwards(object_getClass(target)) {
        return std::ptr::null_mut();
    }
    let other = forwarding_target(target, sel);
    if !other.is_null() {
        return objc_msgSend(other, sel, args[0], args[1], args[2], args[3]);
    }
    let mut frame = CallFrame::new();
    frame.ints = [target as u64, sel as u64, args[0] as u64, args[1] as u64, args[2] as u64, args[3] as u64];
    let rect = crate::dispatch::msg_rect_arg().map(f64::to_bits);
    if crate::dispatch::msg_from_app() {
        for (v, f) in frame.vectors.iter_mut().zip(crate::dispatch::msg_fp_args()) {
            v[0] = f.to_bits();
        }
    }
    (frame.stack, frame.stack_words) = (rect.as_ptr(), rect.len());
    if let Some(h) = INVOCATION_HANDLER.get() {
        h(&mut frame, false);
    }
    frame.int_result[0] as *mut c_void
}
