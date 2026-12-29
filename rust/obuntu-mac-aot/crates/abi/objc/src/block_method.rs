//! `imp_implementationWithBlock`: blocks as methods.
//!
//! A method is given the object and the selector before its arguments, a block itself and then the
//! object. Each block that is a method has a few instructions of its own that put them right and go
//! to the block's code. They cannot be written to once they run; the block is on the page after.

use crate::blocks::{block_copy, block_release, BlockLiteral};
use std::ffi::{c_int, c_void};
use std::sync::atomic::{AtomicPtr, AtomicUsize, Ordering};
use std::sync::Mutex;

const PAGE: usize = 4096;
/// The room for one.
const SLOT: usize = 32;
const PER_PAGE: usize = PAGE / SLOT;
const BLOCK_USES_STRET: i32 = 1 << 29;
const BLOCK_HAS_SIGNATURE: i32 = 1 << 30;

extern "C" {
    fn mmap(at: *mut c_void, size: usize, prot: c_int, flags: c_int, fd: c_int, from: i64) -> *mut c_void;
    fn mprotect(at: *mut c_void, size: usize, prot: c_int) -> c_int;
}

/// The code of one: loads the block from a page further, puts it before the object and goes to its
/// code. A large result's address comes before both.
fn code(large_result: bool) -> [u8; 17] {
    let mut c = [0u8; 17];
    // mov r10, [rip + a page, less these 7 bytes]
    c[..3].copy_from_slice(&[0x4c, 0x8b, 0x15]);
    c[3..7].copy_from_slice(&((PAGE - 7) as u32).to_le_bytes());
    c[7..13].copy_from_slice(if large_result {
        &[0x48, 0x89, 0xf2, 0x4c, 0x89, 0xd6] // mov rdx, rsi; mov rsi, r10
    } else {
        &[0x48, 0x89, 0xfe, 0x4c, 0x89, 0xd7] // mov rsi, rdi; mov rdi, r10
    });
    c[13..].copy_from_slice(&[0x41, 0xff, 0x62, 0x10]); // jmp [r10 + 16]
    c
}

/// Pages of code, each with a page of blocks after it.
struct Pages {
    /// Of ordinary ones, and of those with a large result.
    all: [Vec<usize>; 2],
    free: [Vec<usize>; 2],
}
static PAGES: Mutex<Pages> = Mutex::new(Pages { all: [Vec::new(), Vec::new()], free: [Vec::new(), Vec::new()] });
/// Between which addresses they all are, so that others are told apart at once.
static LOW: AtomicUsize = AtomicUsize::new(usize::MAX);
static HIGH: AtomicUsize = AtomicUsize::new(0);

fn pages() -> std::sync::MutexGuard<'static, Pages> {
    PAGES.lock().unwrap_or_else(|e| e.into_inner())
}
fn new_page(large: bool) -> Option<usize> {
    let at = unsafe { mmap(std::ptr::null_mut(), PAGE * 2, 3, 0x22, -1, 0) };
    if at as isize == -1 {
        return None;
    }
    let code = code(large);
    for i in 0..PER_PAGE {
        unsafe { std::ptr::copy_nonoverlapping(code.as_ptr(), (at as *mut u8).add(i * SLOT), code.len()) };
    }
    if unsafe { mprotect(at, PAGE, 5) } != 0 {
        return None;
    }
    let at = at as usize;
    LOW.fetch_min(at, Ordering::Release);
    HIGH.fetch_max(at + PAGE, Ordering::Release);
    Some(at)
}
/// Where the block of a method is kept, if a block is what it is.
fn slot(imp: usize) -> Option<(&'static AtomicPtr<c_void>, usize)> {
    if imp < LOW.load(Ordering::Acquire) || imp >= HIGH.load(Ordering::Acquire) || imp % SLOT != 0 {
        return None;
    }
    let page = imp & !(PAGE - 1);
    let kind = pages().all.iter().position(|a| a.contains(&page))?;
    Some((unsafe { &*((imp + PAGE) as *const AtomicPtr<c_void>) }, kind))
}

/// The block that a method is.
pub fn block_of(imp: usize) -> Option<*mut c_void> {
    slot(imp).map(|s| s.0.load(Ordering::Acquire)).filter(|b| !b.is_null())
}
/// The code of a block.
pub fn code_of(block: *const c_void) -> usize {
    unsafe { (*(block as *const BlockLiteral)).invoke as usize }
}

pub extern "C" fn imp_implementation_with_block(block: *mut c_void) -> *const c_void {
    if block.is_null() {
        return std::ptr::null();
    }
    let block = block_copy(block);
    let flags = unsafe { (*(block as *const BlockLiteral)).flags.load(Ordering::Relaxed) };
    let large = flags & (BLOCK_USES_STRET | BLOCK_HAS_SIGNATURE) == BLOCK_USES_STRET | BLOCK_HAS_SIGNATURE;
    let mut p = pages();
    if p.free[large as usize].is_empty() {
        let Some(page) = new_page(large) else {
            drop(p);
            block_release(block);
            return std::ptr::null();
        };
        p.all[large as usize].push(page);
        p.free[large as usize].extend((0..PER_PAGE).rev().map(|i| page + i * SLOT));
    }
    let Some(imp) = p.free[large as usize].pop() else { return std::ptr::null() };
    unsafe { &*((imp + PAGE) as *const AtomicPtr<c_void>) }.store(block, Ordering::Release);
    imp as *const c_void
}
pub extern "C" fn imp_get_block(imp: *const c_void) -> *mut c_void {
    block_of(imp as usize).unwrap_or(std::ptr::null_mut())
}
pub extern "C" fn imp_remove_block(imp: *const c_void) -> bool {
    let Some((at, kind)) = slot(imp as usize) else { return false };
    let block = at.swap(std::ptr::null_mut(), Ordering::AcqRel);
    if block.is_null() {
        return false;
    }
    pages().free[kind].push(imp as usize);
    block_release(block);
    true
}

#[cfg(all(test, target_arch = "x86_64"))]
mod tests {
    use super::*;
    use crate::runtime::*;
    use crate::selector::intern_sel;

    #[repr(C)]
    struct Block {
        head: BlockLiteral,
        add: f64,
    }
    static ABOUT: crate::blocks::BlockDescriptor = crate::blocks::BlockDescriptor { reserved: 0, size: std::mem::size_of::<Block>(), copy_helper: None, dispose_helper: None };
    fn block(code: *const c_void, flags: i32, add: f64) -> Block {
        let head = BlockLiteral { isa: crate::blocks::_NSConcreteStackBlock.as_ptr().cast(), flags: flags.into(), reserved: 0, invoke: code, descriptor: &ABOUT };
        Block { head, add }
    }

    #[test]
    fn a_block_is_a_method_with_all_it_is_given() {
        // Ten arguments: some of them are on the stack.
        extern "C" fn run(b: &Block, me: usize, a: u64, x: f64, c: u64, d: u64, e: u64, f: u64, g: u64, h: u64) -> f64 {
            b.add + x + (a + c * 10 + d * 100 + e * 1000 + f * 10_000 + g * 100_000 + h * 1_000_000) as f64 + (me % 2) as f64
        }
        let mut b = block(run as *const c_void, 0, 0.5);
        let imp = imp_implementation_with_block(&mut b as *mut Block as *mut c_void);
        b.add = 100.0; // The method has a copy.
        std::hint::black_box(&b);
        let f: extern "C" fn(usize, usize, u64, f64, u64, u64, u64, u64, u64, u64) -> f64 = unsafe { std::mem::transmute(imp) };
        assert_eq!(f(8, 0, 1, 0.25, 2, 3, 4, 5, 6, 7), 7654321.75);
        assert!(!imp_get_block(imp).is_null());
        assert!(imp_get_block(run as *const c_void).is_null());

        let c = objc_allocateClassPair(objc_getClass(c"NSObject".as_ptr()), c"BlockMethodTest".as_ptr(), 0);
        objc_registerClassPair(c);
        extern "C" fn plus(_: &Block, me: usize, a: usize) -> usize {
            me + a
        }
        let mut b = block(plus as *const c_void, 0, 0.0);
        class_addMethod(c, intern_sel("plus:"), imp_implementation_with_block(&mut b as *mut Block as *mut c_void), c"Q@:Q".as_ptr());
        let o = class_createInstance(c, 0);
        assert_eq!(objc_msgSend(o, intern_sel("plus:"), 5, 0, 0, 0) as usize, o as usize + 5);

        assert!(imp_remove_block(imp));
        assert!(!imp_remove_block(imp));
        assert_eq!(imp_implementation_with_block(&mut b as *mut Block as *mut c_void), imp, "the room is used again");
    }

    #[test]
    fn a_large_result_goes_where_it_is_wanted() {
        #[repr(C)]
        #[derive(Debug, PartialEq)]
        struct Large([u64; 4]);
        extern "C" fn run(_: &Block, me: usize, a: u64) -> Large {
            Large([me as u64, a, 3, 4])
        }
        let mut b = block(run as *const c_void, BLOCK_USES_STRET | BLOCK_HAS_SIGNATURE, 0.0);
        let imp = imp_implementation_with_block(&mut b as *mut Block as *mut c_void);
        let f: extern "C" fn(usize, usize, u64) -> Large = unsafe { std::mem::transmute(imp) };
        assert_eq!(f(8, 0, 2), Large([8, 2, 3, 4]));
    }
}
