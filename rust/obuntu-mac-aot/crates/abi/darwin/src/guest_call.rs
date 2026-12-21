//! Calling guest C callbacks (function pointers handed to libSystem by the app).
//!
//! x86_64 guest code is native and is called directly. Apple Silicon guest code runs through the
//! translator, so the runtime installs an invoker that recognises arm64 code addresses.

use std::sync::atomic::{AtomicUsize, Ordering};

/// Runs `fn_addr(args...)` if it is foreign-architecture guest code; `None` otherwise.
pub type GuestCInvoker = fn(fn_addr: usize, args: &[u64]) -> Option<u64>;

static INVOKER: AtomicUsize = AtomicUsize::new(0);

pub fn set_guest_c_invoker(invoker: GuestCInvoker) {
    INVOKER.store(invoker as usize, Ordering::Release);
}

/// Calls a guest C function with up to six integer/pointer arguments; returns `x0`/`rax`.
pub fn call_c(fn_addr: usize, args: &[u64]) -> u64 {
    let hook = INVOKER.load(Ordering::Acquire);
    if hook != 0 {
        let hook: GuestCInvoker = unsafe { std::mem::transmute(hook) };
        if let Some(r) = hook(fn_addr, args) {
            return r;
        }
    }
    let a = |i: usize| args.get(i).copied().unwrap_or(0);
    let f: extern "C" fn(u64, u64, u64, u64, u64, u64) -> u64 = unsafe { std::mem::transmute(fn_addr) };
    f(a(0), a(1), a(2), a(3), a(4), a(5))
}

/// Runs `fn_addr(ints..., fps...)` for foreign-architecture guest code with floating-point
/// arguments in `v0..v7` (an HFA such as `CGRect` occupies consecutive registers).
pub type GuestCFpInvoker = fn(fn_addr: usize, ints: &[u64], fps: &[f64]) -> Option<u64>;

static FP_INVOKER: AtomicUsize = AtomicUsize::new(0);

pub fn set_guest_c_fp_invoker(invoker: GuestCFpInvoker) {
    FP_INVOKER.store(invoker as usize, Ordering::Release);
}

/// `CGRect`/`NSRect` passed by value.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GuestRect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// Calls `fn(a0, a1, rect)` (two pointer arguments then a rect by value, as block
/// invokes like `BOOL (^)(NSRect)` receive it) and returns the integer result. arm64 passes
/// the rect in `d0..d3`; x86_64 passes it in memory on the stack.
pub fn call_c_with_rect(fn_addr: usize, ints: &[u64], rect: GuestRect) -> u64 {
    let hook = FP_INVOKER.load(Ordering::Acquire);
    if hook != 0 {
        let hook: GuestCFpInvoker = unsafe { std::mem::transmute(hook) };
        if let Some(r) = hook(fn_addr, ints, &[rect.x, rect.y, rect.w, rect.h]) {
            return r;
        }
    }
    let a = |i: usize| ints.get(i).copied().unwrap_or(0);
    match ints.len() {
        0 => {
            let f: extern "C" fn(GuestRect) -> u64 = unsafe { std::mem::transmute(fn_addr) };
            f(rect)
        }
        1 => {
            let f: extern "C" fn(u64, GuestRect) -> u64 = unsafe { std::mem::transmute(fn_addr) };
            f(a(0), rect)
        }
        _ => {
            let f: extern "C" fn(u64, u64, GuestRect) -> u64 = unsafe { std::mem::transmute(fn_addr) };
            f(a(0), a(1), rect)
        }
    }
}
