//! The Apple block runtime (`_Block_*`, `_NSConcrete*Block`).
//! A block is a small header followed by captured values. Copying a stack block
//! moves it to the heap and runs the compiler-generated copy helper.

use super::abi::fp;

extern "C" {
    fn malloc(n: usize) -> *mut u8;
    fn free(p: *mut u8);
}

const HAS_COPY_DISPOSE: i32 = 1 << 25;
const IS_GLOBAL: i32 = 1 << 28;
const NEEDS_FREE: i32 = 1 << 24;
const FIELD_OBJECT: i32 = 3;
const FIELD_BLOCK: i32 = 7;
const FIELD_BYREF: i32 = 8;
const FIELD_BYREF_CALLER: i32 = 128;
const BYREF_HAS_COPY: i32 = 1 << 25;

pub static NS_GLOBAL: u8 = 1;
pub static NS_STACK: u8 = 2;
pub static NS_MALLOC: u8 = 3;

fn flags_of(b: *const u8) -> i32 {
    unsafe { (b.add(8) as *const i32).read_unaligned() }
}
fn set_flags(b: *mut u8, f: i32) {
    unsafe { (b.add(8) as *mut i32).write_unaligned(f) }
}
fn desc_of(b: *const u8) -> *const u8 {
    unsafe { (b.add(24) as *const *const u8).read_unaligned() }
}
fn size_of(b: *const u8) -> usize {
    let d = desc_of(b);
    if d.is_null() {
        return 0;
    }
    unsafe { (d.add(8) as *const u64).read_unaligned() as usize }
}

pub fn invoke_ptr(block: *const u8) -> u64 {
    if block.is_null() {
        return 0;
    }
    let fp = unsafe { (block.add(16) as *const u64).read_unaligned() };
    if fp == 0 { 0 } else { crate::rosetta::bridge::ensure_host_callable(fp) }
}

pub fn invoke(block: *mut u8) {
    invoke_args(block, &[]);
}

/// Invoke a block with extra pointer-sized arguments after the block pointer.
pub fn invoke_args(block: *mut u8, args: &[u64]) {
    if block.is_null() {
        return;
    }
    let fp = unsafe { (block.add(16) as *const u64).read_unaligned() };
    if fp == 0 {
        return;
    }
    // Retain heap blocks across invocation so a self-removing observer/timer
    // block cannot free itself while still executing.
    let flags = unsafe { (block.add(8) as *const u32).read_unaligned() };
    let is_heap = (flags & (1 << 24)) != 0;
    let held = if is_heap { copy(block as *const u8) } else { block };
    let fp = crate::rosetta::bridge::ensure_host_callable(fp);
    match args.len() {
        0 => {
            let f: extern "C" fn(*mut u8) = unsafe { std::mem::transmute(fp) };
            f(held);
        }
        1 => {
            let f: extern "C" fn(*mut u8, u64) = unsafe { std::mem::transmute(fp) };
            f(held, args[0]);
        }
        _ => {
            let f: extern "C" fn(*mut u8, u64, u64, u64, u64) = unsafe { std::mem::transmute(fp) };
            f(held, args.first().copied().unwrap_or(0), args.get(1).copied().unwrap_or(0), args.get(2).copied().unwrap_or(0), args.get(3).copied().unwrap_or(0));
        }
    }
    if is_heap {
        release(held);
    }
}

use std::sync::atomic::{AtomicI32, Ordering};

pub fn copy(src: *const u8) -> *mut u8 {
    if src.is_null() {
        return std::ptr::null_mut();
    }
    let flags_atom = unsafe { &*(src.add(8) as *const AtomicI32) };
    let mut flags = flags_atom.load(Ordering::Acquire);
    if flags & NEEDS_FREE != 0 {
        loop {
            let rc = (flags & 0xfffe) as u32;
            if rc >= 0xfffe {
                return src as *mut u8;
            }
            let next = (flags & !0xfffe) | ((rc + 2) as i32);
            match flags_atom.compare_exchange_weak(flags, next, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => return src as *mut u8,
                Err(cur) => flags = cur,
            }
        }
    }
    if flags & IS_GLOBAL != 0 {
        return src as *mut u8;
    }
    let size = size_of(src);
    if size < 32 || size > 1 << 20 {
        return src as *mut u8;
    }
    let dst = unsafe { malloc(size) };
    if dst.is_null() {
        return std::ptr::null_mut();
    }
    unsafe { std::ptr::copy_nonoverlapping(src, dst, size) };
    unsafe { (dst as *mut u64).write_unaligned(super::objc::malloc_block_class()) };
    set_flags(dst, (flags & !0xfffe) | NEEDS_FREE | 2);
    if flags & HAS_COPY_DISPOSE != 0 {
        let d = desc_of(src);
        let helper = unsafe { (d.add(16) as *const u64).read_unaligned() };
        if helper != 0 {
            let helper = crate::rosetta::bridge::ensure_host_callable(helper);
            let f: extern "C" fn(*mut u8, *const u8) = unsafe { std::mem::transmute(helper) };
            f(dst, src);
        }
    }
    dst
}

pub fn release(block: *mut u8) {
    if block.is_null() {
        return;
    }
    let flags_atom = unsafe { &*(block.add(8) as *const AtomicI32) };
    let mut flags = flags_atom.load(Ordering::Acquire);
    if flags & NEEDS_FREE == 0 {
        return;
    }
    loop {
        let rc = (flags & 0xfffe) as u32;
        if rc == 0 {
            return;
        }
        if rc == 0xfffe {
            // Saturated refcount (immortal).
            return;
        }
        let next = (flags & !0xfffe) | ((rc - 2) as i32);
        match flags_atom.compare_exchange_weak(flags, next, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => {
                if rc > 2 {
                    return;
                }
                break;
            }
            Err(cur) => flags = cur,
        }
    }
    if flags & HAS_COPY_DISPOSE != 0 {
        let d = desc_of(block);
        let helper = unsafe { (d.add(24) as *const u64).read_unaligned() };
        if helper != 0 {
            let helper = crate::rosetta::bridge::ensure_host_callable(helper);
            let f: extern "C" fn(*mut u8) = unsafe { std::mem::transmute(helper) };
            f(block);
        }
    }
    super::dispatch::forget_cancelled_block(block as usize);
    unsafe { free(block) };
}

fn copy_byref(mut src: *mut u8) -> *mut u8 {
    if src.is_null() {
        return std::ptr::null_mut();
    }
    let forwarding = unsafe { (src.add(8) as *const *mut u8).read_unaligned() };
    if !forwarding.is_null() && forwarding != src {
        src = forwarding;
    }
    let flags_atom = unsafe { &*(src.add(16) as *const AtomicI32) };
    let mut flags = flags_atom.load(Ordering::Acquire);
    if flags & NEEDS_FREE != 0 {
        loop {
            let rc = (flags & 0xfffe) as u32;
            if rc >= 0xfffe {
                return src;
            }
            let next = (flags & !0xfffe) | ((rc + 2) as i32);
            match flags_atom.compare_exchange_weak(flags, next, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => return src,
                Err(cur) => flags = cur,
            }
        }
    }
    let size = unsafe { (src.add(20) as *const u32).read_unaligned() } as usize;
    if size < 24 || size > 1 << 20 {
        return src;
    }
    let dst = unsafe { malloc(size) };
    if dst.is_null() {
        return src;
    }
    unsafe { std::ptr::copy_nonoverlapping(src, dst, size) };
    unsafe {
        (src.add(8) as *mut *mut u8).write_unaligned(dst);
        (dst.add(8) as *mut *mut u8).write_unaligned(dst);
        (dst.add(16) as *mut i32).write_unaligned((flags & !0xfffe) | NEEDS_FREE | 4);
    }
    if flags & BYREF_HAS_COPY != 0 {
        let helper = unsafe { (src.add(24) as *const u64).read_unaligned() };
        if helper != 0 {
            let helper = crate::rosetta::bridge::ensure_host_callable(helper);
            let f: extern "C" fn(*mut u8, *mut u8) = unsafe { std::mem::transmute(helper) };
            f(dst, src);
        }
    }
    dst
}

fn release_byref(mut obj: *mut u8) {
    if obj.is_null() {
        return;
    }
    let forwarding = unsafe { (obj.add(8) as *const *mut u8).read_unaligned() };
    if !forwarding.is_null() && forwarding != obj {
        obj = forwarding;
    }
    let flags_atom = unsafe { &*(obj.add(16) as *const AtomicI32) };
    let mut flags = flags_atom.load(Ordering::Acquire);
    if flags & NEEDS_FREE == 0 {
        return;
    }
    loop {
        let rc = (flags & 0xfffe) as u32;
        if rc == 0 || rc == 0xfffe {
            return;
        }
        let next = (flags & !0xfffe) | ((rc - 2) as i32);
        match flags_atom.compare_exchange_weak(flags, next, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => {
                if rc > 2 {
                    return;
                }
                break;
            }
            Err(cur) => flags = cur,
        }
    }
    if flags & BYREF_HAS_COPY != 0 {
        let helper = unsafe { (obj.add(32) as *const u64).read_unaligned() };
        if helper != 0 {
            let helper = crate::rosetta::bridge::ensure_host_callable(helper);
            let f: extern "C" fn(*mut u8) = unsafe { std::mem::transmute(helper) };
            f(obj);
        }
    }
    unsafe { free(obj) };
}

extern "C" fn block_object_assign(dest: *mut *mut u8, object: *const u8, flags: i32) {
    if dest.is_null() {
        return;
    }
    if flags & FIELD_BYREF_CALLER != 0 {
        unsafe { *dest = object as *mut u8 };
        return;
    }
    let stored = match flags & 0x1f {
        FIELD_OBJECT => super::objc::retain_object(object as u64) as *mut u8,
        FIELD_BLOCK => copy(object),
        FIELD_BYREF => copy_byref(object as *mut u8),
        _ => object as *mut u8,
    };
    unsafe { *dest = stored };
}

extern "C" fn block_object_dispose(object: *mut u8, flags: i32) {
    if flags & FIELD_BYREF_CALLER != 0 {
        return;
    }
    match flags & 0x1f {
        FIELD_OBJECT => super::objc::release_object(object as u64),
        FIELD_BLOCK => release(object),
        FIELD_BYREF => release_byref(object),
        _ => {}
    }
}

pub fn resolve(name: &str) -> Option<u64> {
    Some(match name {
        "__NSConcreteGlobalBlock" | "__NSConcreteStackBlock" | "__NSConcreteMallocBlock" => {
            return super::objc::resolve(name);
        }
        "__Block_object_assign" => fp(block_object_assign as *const ()),
        "__Block_object_dispose" => fp(block_object_dispose as *const ()),
        "__Block_copy" | "_Block_copy" => fp(block_copy_c as *const ()),
        "__Block_release" | "_Block_release" => fp(block_release_c as *const ()),
        _ => return None,
    })
}

extern "C" fn block_copy_c(b: *const u8) -> *mut u8 {
    copy(b)
}
extern "C" fn block_release_c(b: *mut u8) {
    release(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[repr(C)]
    struct TestDesc {
        reserved: u64,
        size: u64,
        copy: u64,
        dispose: u64,
    }

    #[repr(C)]
    struct TestBlock {
        isa: u64,
        flags: i32,
        reserved: i32,
        invoke: u64,
        desc: *const TestDesc,
        payload: u64,
    }

    static DISPOSE_COUNT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

    extern "C" fn test_copy(_dst: *mut u8, _src: *const u8) {}
    extern "C" fn test_dispose(_blk: *mut u8) {
        DISPOSE_COUNT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }
    extern "C" fn test_invoke(_blk: *mut u8) {}

    #[test]
    fn block_objc_retain_release_uses_block_refcount() {
        let malloc_cls = super::super::objc::malloc_block_class();
        assert!(!super::super::objc::class_has_default_rr(malloc_cls), "__NSMallocBlock__ must use custom block retain/release");

        let desc = TestDesc {
            reserved: 0,
            size: std::mem::size_of::<TestBlock>() as u64,
            copy: test_copy as *const () as u64,
            dispose: test_dispose as *const () as u64,
        };
        let stack = TestBlock {
            isa: super::super::objc::resolve("__NSConcreteStackBlock").unwrap(),
            flags: HAS_COPY_DISPOSE,
            reserved: 0,
            invoke: test_invoke as *const () as u64,
            desc: &desc,
            payload: 0x1234,
        };
        let before = DISPOSE_COUNT.load(std::sync::atomic::Ordering::SeqCst);
        let heap = copy(&stack as *const TestBlock as *const u8);
        assert!(!heap.is_null());
        // Retain via ObjC ARC path, then release via _Block_release, then release via ObjC ARC path.
        super::super::objc::retain_object(heap as u64);
        release(heap);
        assert_eq!(DISPOSE_COUNT.load(std::sync::atomic::Ordering::SeqCst), before, "still retained once by ObjC ARC");
        super::super::objc::release_object(heap as u64);
        assert_eq!(DISPOSE_COUNT.load(std::sync::atomic::Ordering::SeqCst), before + 1, "final ObjC release must run dispose helper");
    }
}

// ---------------------------------------------------------------- blocks made in Rust

#[repr(C)]
struct RustBlock {
    isa: u64,
    flags: i32,
    reserved: i32,
    invoke: u64,
    desc: *const RustBlockDesc,
    body: *const (dyn Fn(&[u64]) + Send + Sync),
}
#[repr(C)]
struct RustBlockDesc {
    reserved: u64,
    size: u64,
}
static RUST_BLOCK_DESC: RustBlockDesc = RustBlockDesc { reserved: 0, size: std::mem::size_of::<RustBlock>() as u64 };

unsafe extern "C" fn rust_block_invoke(b: *const RustBlock, a0: u64, a1: u64, a2: u64, a3: u64) {
    let body = (*b).body;
    (*body)(&[a0, a1, a2, a3]);
}

/// A long-lived (global-style) block that runs `f` with its first four integer arguments every
/// time it is called (observers, handlers that fire many times).
pub fn rust_block(f: impl Fn(&[u64]) + Send + Sync + 'static) -> u64 {
    let body: Box<dyn Fn(&[u64]) + Send + Sync> = Box::new(f);
    let b = Box::new(RustBlock {
        isa: &NS_GLOBAL as *const u8 as u64,
        flags: IS_GLOBAL,
        reserved: 0,
        invoke: rust_block_invoke as usize as u64,
        desc: &RUST_BLOCK_DESC,
        body: Box::into_raw(body),
    });
    Box::into_raw(b) as u64
}
