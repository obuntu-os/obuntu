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
