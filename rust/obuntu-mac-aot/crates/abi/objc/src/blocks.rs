//! Apple Blocks ABI runtime (`_Block_copy`, `_Block_release`, `_Block_object_assign`,
//! `_Block_object_dispose`, `_NSConcrete*Block`), matching Apple `libclosure` (`runtime.c`).

use std::ffi::{c_char, c_void};
use std::sync::atomic::{AtomicI32, Ordering};

pub const BLOCK_DEALLOCATING: i32 = 0x0001;
pub const BLOCK_REFCOUNT_MASK: i32 = 0xfffe;
pub const BLOCK_IS_NOESCAPE: i32 = 1 << 23;
pub const BLOCK_NEEDS_FREE: i32 = 1 << 24;
pub const BLOCK_HAS_COPY_DISPOSE: i32 = 1 << 25;
pub const BLOCK_IS_GLOBAL: i32 = 1 << 28;

pub const BLOCK_BYREF_NEEDS_FREE: i32 = 1 << 24;
pub const BLOCK_BYREF_HAS_COPY_DISPOSE: i32 = 1 << 25;
pub const BLOCK_BYREF_LAYOUT_EXTENDED: i32 = 1 << 28;

pub const BLOCK_FIELD_IS_OBJECT: i32 = 3;
pub const BLOCK_FIELD_IS_BLOCK: i32 = 7;
pub const BLOCK_FIELD_IS_BYREF: i32 = 8;
pub const BLOCK_FIELD_IS_WEAK: i32 = 16;
pub const BLOCK_BYREF_CALLER: i32 = 128;
const BLOCK_ALL_COPY_DISPOSE_FLAGS: i32 =
    BLOCK_FIELD_IS_OBJECT | BLOCK_FIELD_IS_BLOCK | BLOCK_FIELD_IS_BYREF | BLOCK_FIELD_IS_WEAK | BLOCK_BYREF_CALLER;

#[repr(C)]
pub struct BlockDescriptor {
    pub reserved: usize,
    pub size: usize,
    pub copy_helper: Option<extern "C" fn(*mut c_void, *const c_void)>,
    pub dispose_helper: Option<extern "C" fn(*mut c_void)>,
}

#[repr(C)]
pub struct BlockLiteral {
    pub isa: *const c_void,
    pub flags: AtomicI32,
    pub reserved: i32,
    pub invoke: *const c_void,
    pub descriptor: *const BlockDescriptor,
}

#[repr(C)]
pub struct BlockByref {
    pub isa: *mut c_void,
    pub forwarding: *mut BlockByref,
    pub flags: AtomicI32,
    pub size: u32,
}

#[repr(C)]
pub struct BlockByref2 {
    pub byref_keep: Option<extern "C" fn(*mut c_void, *const c_void)>,
    pub byref_dispose: Option<extern "C" fn(*mut c_void)>,
}

#[repr(C)]
pub struct BlockByref3 {
    pub layout: *const c_void,
}

#[no_mangle]
pub static _NSConcreteGlobalBlock: [usize; 8] = [0; 8];
#[no_mangle]
pub static _NSConcreteStackBlock: [usize; 8] = [0; 8];
#[no_mangle]
pub static _NSConcreteMallocBlock: [usize; 8] = [0; 8];

extern "C" {
    fn calloc(nmemb: usize, size: usize) -> *mut c_void;
    fn malloc(size: usize) -> *mut c_void;
    fn free(ptr: *mut c_void);
}

#[inline]
fn is_valid_aligned_ptr(ptr: *const c_void) -> bool {
    let addr = ptr as usize;
    addr >= 0x1000 && addr < 0x0000_8000_0000_0000 && (addr & 7) == 0
}

#[inline]
fn latching_incr_refcount(flags: &AtomicI32) {
    loop {
        let cur = flags.load(Ordering::Acquire);
        if (cur & BLOCK_DEALLOCATING) != 0 {
            return;
        }
        if (cur & BLOCK_REFCOUNT_MASK) >= (BLOCK_REFCOUNT_MASK - 2) {
            return;
        }
        if flags
            .compare_exchange_weak(cur, cur + 2, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            return;
        }
    }
}

/// Atomically decrements a block or byref refcount by 2.
/// Returns `true` iff the refcount transitioned from `2` to `0` (and marked `BLOCK_DEALLOCATING`).
#[inline]
fn latching_decr_should_dispose(flags: &AtomicI32) -> Option<i32> {
    loop {
        let cur = flags.load(Ordering::Acquire);
        let rc = cur & BLOCK_REFCOUNT_MASK;
        if rc == 0 || (cur & BLOCK_DEALLOCATING) != 0 {
            return None;
        }
        if rc == 2 {
            let next = (cur & !BLOCK_REFCOUNT_MASK) | BLOCK_DEALLOCATING;
            if flags
                .compare_exchange_weak(cur, next, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                return Some(cur);
            }
        } else if flags
            .compare_exchange_weak(cur, cur - 2, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            return None;
        }
    }
}

pub extern "C" fn block_copy(block: *const c_void) -> *mut c_void {
    if !is_valid_aligned_ptr(block) {
        return std::ptr::null_mut();
    }
    obuntu_abi_darwin::marks::used(block as usize, "copied", |_| String::new());
    let blk = unsafe { &*(block as *const BlockLiteral) };
    let flags = blk.flags.load(Ordering::Acquire);
    if (flags & BLOCK_IS_GLOBAL) != 0 {
        return block as *mut c_void;
    }
    if (flags & BLOCK_NEEDS_FREE) != 0 {
        latching_incr_refcount(&blk.flags);
        return block as *mut c_void;
    }
    let size = if !is_valid_aligned_ptr(blk.descriptor as *const c_void) {
        std::mem::size_of::<BlockLiteral>()
    } else {
        unsafe { (*blk.descriptor).size.max(std::mem::size_of::<BlockLiteral>()) }
    };
    let dst = unsafe { malloc(obuntu_abi_darwin::marks::room(size)) };
    if dst.is_null() {
        return std::ptr::null_mut();
    }
    obuntu_abi_darwin::marks::put(dst as usize, size, "a block");
    unsafe {
        std::ptr::copy_nonoverlapping(block as *const u8, dst as *mut u8, size);
        let d = &mut *(dst as *mut BlockLiteral);
        d.isa = _NSConcreteMallocBlock.as_ptr() as *const c_void;
        let clean = flags & !(BLOCK_REFCOUNT_MASK | BLOCK_DEALLOCATING | BLOCK_IS_NOESCAPE);
        d.flags.store(clean | BLOCK_NEEDS_FREE | 2, Ordering::Release);
        if (flags & BLOCK_HAS_COPY_DISPOSE) != 0 && is_valid_aligned_ptr(d.descriptor as *const c_void) {
            if let Some(copy_fn) = (*d.descriptor).copy_helper {
                // Guest code (arm64 programs run through the translator).
                obuntu_abi_darwin::guest_call::call_c(copy_fn as usize, &[dst as u64, block as u64]);
            }
        }
    }
    dst
}

pub extern "C" fn block_release(block: *mut c_void) {
    if !is_valid_aligned_ptr(block) {
        return;
    }
    obuntu_abi_darwin::marks::used(block as usize, "released", |_| String::new());
    let blk = unsafe { &*(block as *const BlockLiteral) };
    let initial = blk.flags.load(Ordering::Acquire);
    if (initial & BLOCK_IS_GLOBAL) != 0 || (initial & BLOCK_NEEDS_FREE) == 0 {
        return;
    }
    if let Some(cur) = latching_decr_should_dispose(&blk.flags) {
        unsafe {
            if (cur & BLOCK_HAS_COPY_DISPOSE) != 0 && is_valid_aligned_ptr(blk.descriptor as *const c_void) {
                if let Some(dispose_fn) = (*blk.descriptor).dispose_helper {
                    obuntu_abi_darwin::guest_call::call_c(dispose_fn as usize, &[block as u64]);
                }
            }
            obuntu_abi_darwin::marks::free(block as usize);
        }
    }
}

fn byref_copy(src: *mut c_void) -> *mut c_void {
    if !is_valid_aligned_ptr(src) {
        return std::ptr::null_mut();
    }
    let src_ref = unsafe { &mut *(src as *mut BlockByref) };
    let fwd = if src_ref.forwarding.is_null() {
        src as *mut BlockByref
    } else if is_valid_aligned_ptr(src_ref.forwarding as *const c_void) {
        src_ref.forwarding
    } else {
        return std::ptr::null_mut();
    };
    let fwd_flags = unsafe { (*fwd).flags.load(Ordering::Acquire) };
    if (fwd_flags & BLOCK_REFCOUNT_MASK) == 0 {
        // Stack `Block_byref`: promote to heap with refcount 4 (logical refcount 2:
        // one for the copying block, one for the originating stack scope's `_Block_object_dispose`!).
        let min_size = std::mem::size_of::<BlockByref>();
        let size = (src_ref.size as usize).max(min_size);
        let copy = unsafe { calloc(1, size) } as *mut BlockByref;
        if copy.is_null() {
            return src;
        }
        let src_flags = src_ref.flags.load(Ordering::Acquire);
        unsafe {
            (*copy).isa = std::ptr::null_mut();
            (*copy).forwarding = copy;
            (*copy).size = src_ref.size.max(min_size as u32);
            let clean = src_flags & !(BLOCK_REFCOUNT_MASK | BLOCK_DEALLOCATING);
            (*copy).flags.store(clean | BLOCK_BYREF_NEEDS_FREE | 4, Ordering::Release);
            src_ref.forwarding = copy;

            if (src_flags & BLOCK_BYREF_HAS_COPY_DISPOSE) != 0
                && size >= min_size + std::mem::size_of::<BlockByref2>()
            {
                let src2 = &*((src as *const u8).add(min_size) as *const BlockByref2);
                let copy2 = &mut *((copy as *mut u8).add(min_size) as *mut BlockByref2);
                copy2.byref_keep = src2.byref_keep;
                copy2.byref_dispose = src2.byref_dispose;

                let ext3_off = min_size + std::mem::size_of::<BlockByref2>();
                if (src_flags & BLOCK_BYREF_LAYOUT_EXTENDED) != 0
                    && size >= ext3_off + std::mem::size_of::<BlockByref3>()
                {
                    let src3 = &*((src as *const u8).add(ext3_off) as *const BlockByref3);
                    let copy3 = &mut *((copy as *mut u8).add(ext3_off) as *mut BlockByref3);
                    copy3.layout = src3.layout;
                }

                if let Some(keep_fn) = src2.byref_keep {
                    keep_fn(copy as *mut c_void, src);
                }
            } else if size > min_size {
                std::ptr::copy_nonoverlapping(
                    (src as *const u8).add(min_size),
                    (copy as *mut u8).add(min_size),
                    size - min_size,
                );
            }
        }
        return copy as *mut c_void;
    }
    if (fwd_flags & BLOCK_BYREF_NEEDS_FREE) != 0 {
        latching_incr_refcount(unsafe { &(*fwd).flags });
    }
    fwd as *mut c_void
}

fn byref_release(obj: *mut c_void) {
    if !is_valid_aligned_ptr(obj) {
        return;
    }
    let raw = obj as *mut BlockByref;
    let byref = unsafe {
        if (*raw).forwarding.is_null() {
            raw
        } else if is_valid_aligned_ptr((*raw).forwarding as *const c_void) {
            (*raw).forwarding
        } else {
            return;
        }
    };
    let initial = unsafe { (*byref).flags.load(Ordering::Acquire) };
    if (initial & BLOCK_BYREF_NEEDS_FREE) == 0 {
        return;
    }
    if let Some(cur) = latching_decr_should_dispose(unsafe { &(*byref).flags }) {
        let min_size = std::mem::size_of::<BlockByref>();
        let size = unsafe { (*byref).size as usize };
        unsafe {
            if (cur & BLOCK_BYREF_HAS_COPY_DISPOSE) != 0
                && size >= min_size + std::mem::size_of::<BlockByref2>()
            {
                let ext = &*((byref as *const u8).add(min_size) as *const BlockByref2);
                if let Some(dispose_fn) = ext.byref_dispose {
                    dispose_fn(byref as *mut c_void);
                }
            }
            free(byref as *mut c_void);
        }
    }
}

const FIELD_BYREF_WEAK: i32 = BLOCK_FIELD_IS_BYREF | BLOCK_FIELD_IS_WEAK;
const FIELD_OBJECT_WEAK: i32 = BLOCK_FIELD_IS_OBJECT | BLOCK_FIELD_IS_WEAK;
const FIELD_BLOCK_WEAK: i32 = BLOCK_FIELD_IS_BLOCK | BLOCK_FIELD_IS_WEAK;
const FIELD_BYREF_CALLER_OBJECT: i32 = BLOCK_BYREF_CALLER | BLOCK_FIELD_IS_OBJECT;
const FIELD_BYREF_CALLER_BLOCK: i32 = BLOCK_BYREF_CALLER | BLOCK_FIELD_IS_BLOCK;
const FIELD_BYREF_CALLER_OBJECT_WEAK: i32 =
    BLOCK_BYREF_CALLER | BLOCK_FIELD_IS_OBJECT | BLOCK_FIELD_IS_WEAK;
const FIELD_BYREF_CALLER_BLOCK_WEAK: i32 =
    BLOCK_BYREF_CALLER | BLOCK_FIELD_IS_BLOCK | BLOCK_FIELD_IS_WEAK;

pub extern "C" fn block_object_assign(dst: *mut *mut c_void, src: *mut c_void, flags: i32) {
    if dst.is_null() {
        return;
    }
    match flags & BLOCK_ALL_COPY_DISPOSE_FLAGS {
        BLOCK_FIELD_IS_OBJECT => {
            if !src.is_null() {
                crate::runtime::objc_retain(src);
            }
            unsafe { *dst = src; }
        }
        BLOCK_FIELD_IS_BLOCK => {
            unsafe { *dst = block_copy(src); }
        }
        BLOCK_FIELD_IS_BYREF | FIELD_BYREF_WEAK => {
            unsafe { *dst = byref_copy(src); }
        }
        FIELD_OBJECT_WEAK | FIELD_BLOCK_WEAK => {
            crate::weak::objc_initWeak(dst, src);
        }
        FIELD_BYREF_CALLER_OBJECT
        | FIELD_BYREF_CALLER_BLOCK
        | FIELD_BYREF_CALLER_OBJECT_WEAK
        | FIELD_BYREF_CALLER_BLOCK_WEAK => {
            unsafe { *dst = src; }
        }
        _ => {
            unsafe { *dst = src; }
        }
    }
}

pub extern "C" fn block_object_dispose(obj: *mut c_void, flags: i32) {
    if obj.is_null() {
        return;
    }
    match flags & BLOCK_ALL_COPY_DISPOSE_FLAGS {
        BLOCK_FIELD_IS_BYREF | FIELD_BYREF_WEAK => {
            byref_release(obj);
        }
        BLOCK_FIELD_IS_BLOCK => {
            block_release(obj);
        }
        BLOCK_FIELD_IS_OBJECT => {
            crate::runtime::objc_release(obj);
        }
        FIELD_BYREF_CALLER_OBJECT
        | FIELD_BYREF_CALLER_BLOCK
        | FIELD_BYREF_CALLER_OBJECT_WEAK
        | FIELD_BYREF_CALLER_BLOCK_WEAK => {}
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::{ns_object_class, objc_alloc_init, objc_release, objc_retain_count};
    use std::sync::atomic::AtomicUsize;

    #[repr(C)]
    struct InnerBlock {
        hdr: BlockLiteral,
        val: usize,
    }

    #[repr(C)]
    struct OuterBlock {
        hdr: BlockLiteral,
        captured_block: *mut c_void,
        captured_obj: *mut c_void,
    }

    #[repr(C)]
    struct IntByrefWithCopy {
        hdr: BlockByref,
        ext: BlockByref2,
        value: i64,
    }

    #[repr(C)]
    struct ByrefCapturingBlock {
        hdr: BlockLiteral,
        byref: *mut c_void,
    }

    static INNER_DISPOSED: AtomicUsize = AtomicUsize::new(0);
    static BYREF_KEPT: AtomicUsize = AtomicUsize::new(0);
    /// The byref tests count copy/dispose helper calls in shared counters; run them one at a time.
    static BYREF_COUNTER_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    static BYREF_DISPOSED: AtomicUsize = AtomicUsize::new(0);

    extern "C" fn inner_dispose(_blk: *mut c_void) {
        INNER_DISPOSED.fetch_add(1, Ordering::SeqCst);
    }

    extern "C" fn outer_copy(dst: *mut c_void, src: *const c_void) {
        unsafe {
            let d = &mut *(dst as *mut OuterBlock);
            let s = &*(src as *const OuterBlock);
            block_object_assign(&mut d.captured_block, s.captured_block, BLOCK_FIELD_IS_BLOCK);
            block_object_assign(&mut d.captured_obj, s.captured_obj, BLOCK_FIELD_IS_OBJECT);
        }
    }

    extern "C" fn outer_dispose(blk: *mut c_void) {
        unsafe {
            let b = &*(blk as *const OuterBlock);
            block_object_dispose(b.captured_block, BLOCK_FIELD_IS_BLOCK);
            block_object_dispose(b.captured_obj, BLOCK_FIELD_IS_OBJECT);
        }
    }

    extern "C" fn byref_keep_cb(dst: *mut c_void, src: *const c_void) {
        unsafe {
            (*(dst as *mut IntByrefWithCopy)).value = (*(src as *const IntByrefWithCopy)).value;
        }
        BYREF_KEPT.fetch_add(1, Ordering::SeqCst);
    }

    extern "C" fn byref_dispose_cb(_byref: *mut c_void) {
        BYREF_DISPOSED.fetch_add(1, Ordering::SeqCst);
    }

    extern "C" fn byref_blk_copy(dst: *mut c_void, src: *const c_void) {
        unsafe {
            let d = &mut *(dst as *mut ByrefCapturingBlock);
            let s = &*(src as *const ByrefCapturingBlock);
            block_object_assign(&mut d.byref, s.byref, BLOCK_FIELD_IS_BYREF);
        }
    }

    extern "C" fn byref_blk_dispose(blk: *mut c_void) {
        unsafe {
            let b = &*(blk as *const ByrefCapturingBlock);
            block_object_dispose(b.byref, BLOCK_FIELD_IS_BYREF);
        }
    }

    static INNER_DESC: BlockDescriptor = BlockDescriptor {
        reserved: 0,
        size: std::mem::size_of::<InnerBlock>(),
        copy_helper: None,
        dispose_helper: Some(inner_dispose),
    };

    static OUTER_DESC: BlockDescriptor = BlockDescriptor {
        reserved: 0,
        size: std::mem::size_of::<OuterBlock>(),
        copy_helper: Some(outer_copy),
        dispose_helper: Some(outer_dispose),
    };

    static BYREF_BLK_DESC: BlockDescriptor = BlockDescriptor {
        reserved: 0,
        size: std::mem::size_of::<ByrefCapturingBlock>(),
        copy_helper: Some(byref_blk_copy),
        dispose_helper: Some(byref_blk_dispose),
    };

    #[test]
    fn stack_block_copy_nested_capture_and_objc_object_retention_work() {
        let obj = objc_alloc_init(ns_object_class());
        assert_eq!(objc_retain_count(obj), 1);

        let inner_stack = InnerBlock {
            hdr: BlockLiteral {
                isa: _NSConcreteStackBlock.as_ptr() as *const c_void,
                flags: AtomicI32::new(BLOCK_HAS_COPY_DISPOSE),
                reserved: 0,
                invoke: std::ptr::null(),
                descriptor: &INNER_DESC,
            },
            val: 0xBEEF,
        };
        let outer_stack = OuterBlock {
            hdr: BlockLiteral {
                isa: _NSConcreteStackBlock.as_ptr() as *const c_void,
                flags: AtomicI32::new(BLOCK_HAS_COPY_DISPOSE),
                reserved: 0,
                invoke: std::ptr::null(),
                descriptor: &OUTER_DESC,
            },
            captured_block: &inner_stack as *const InnerBlock as *mut c_void,
            captured_obj: obj,
        };

        let before_disposed = INNER_DISPOSED.load(Ordering::SeqCst);
        let heap_outer = block_copy(&outer_stack as *const OuterBlock as *const c_void);
        assert_ne!(heap_outer, &outer_stack as *const OuterBlock as *mut c_void);
        unsafe {
            let ho = &*(heap_outer as *const OuterBlock);
            assert_eq!(ho.hdr.isa, _NSConcreteMallocBlock.as_ptr() as *const c_void);
            assert_ne!(ho.captured_block, &inner_stack as *const InnerBlock as *mut c_void);
            assert_eq!((*(ho.captured_block as *const InnerBlock)).val, 0xBEEF);
            // Captured ObjC object was retained by BLOCK_FIELD_IS_OBJECT
            assert_eq!(objc_retain_count(obj), 2);
        }

        // Copying a heap block increments refcount rather than re-allocating
        let heap_outer2 = block_copy(heap_outer);
        assert_eq!(heap_outer2, heap_outer);

        // BLOCK_BYREF_CALLER suppresses extra retain/release on OBJECT
        let mut slot = std::ptr::null_mut();
        block_object_assign(&mut slot, obj, BLOCK_FIELD_IS_OBJECT | BLOCK_BYREF_CALLER);
        assert_eq!(slot, obj);
        assert_eq!(objc_retain_count(obj), 2);
        block_object_dispose(slot, BLOCK_FIELD_IS_OBJECT | BLOCK_BYREF_CALLER);
        assert_eq!(objc_retain_count(obj), 2);

        block_release(heap_outer2);
        assert_eq!(INNER_DISPOSED.load(Ordering::SeqCst), before_disposed);
        block_release(heap_outer);
        assert_eq!(INNER_DISPOSED.load(Ordering::SeqCst), before_disposed + 1);
        assert_eq!(objc_retain_count(obj), 1);
        objc_release(obj);
    }

    #[test]
    fn block_byref_promotion_forwarding_and_dispose_work() {
        let _serial = BYREF_COUNTER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut stack_byref = IntByrefWithCopy {
            hdr: BlockByref {
                isa: std::ptr::null_mut(),
                forwarding: std::ptr::null_mut(),
                flags: AtomicI32::new(BLOCK_BYREF_HAS_COPY_DISPOSE),
                size: std::mem::size_of::<IntByrefWithCopy>() as u32,
            },
            ext: BlockByref2 {
                byref_keep: Some(byref_keep_cb),
                byref_dispose: Some(byref_dispose_cb),
            },
            value: 10,
        };
        stack_byref.hdr.forwarding = &mut stack_byref.hdr;

        let blk1_stack = ByrefCapturingBlock {
            hdr: BlockLiteral {
                isa: _NSConcreteStackBlock.as_ptr() as *const c_void,
                flags: AtomicI32::new(BLOCK_HAS_COPY_DISPOSE),
                reserved: 0,
                invoke: std::ptr::null(),
                descriptor: &BYREF_BLK_DESC,
            },
            byref: &mut stack_byref.hdr as *mut BlockByref as *mut c_void,
        };
        let blk2_stack = ByrefCapturingBlock {
            hdr: BlockLiteral {
                isa: _NSConcreteStackBlock.as_ptr() as *const c_void,
                flags: AtomicI32::new(BLOCK_HAS_COPY_DISPOSE),
                reserved: 0,
                invoke: std::ptr::null(),
                descriptor: &BYREF_BLK_DESC,
            },
            byref: &mut stack_byref.hdr as *mut BlockByref as *mut c_void,
        };

        let kept0 = BYREF_KEPT.load(Ordering::SeqCst);
        let disp0 = BYREF_DISPOSED.load(Ordering::SeqCst);

        // First block promotes stack_byref to heap and updates forwarding pointer
        let heap1 = block_copy(&blk1_stack as *const _ as *const c_void);
        let promoted = unsafe { (*(heap1 as *const ByrefCapturingBlock)).byref as *mut IntByrefWithCopy };
        assert_ne!(promoted, &mut stack_byref as *mut IntByrefWithCopy);
        assert_eq!(stack_byref.hdr.forwarding, promoted as *mut BlockByref);
        assert_eq!(unsafe { (*promoted).hdr.forwarding }, promoted as *mut BlockByref);
        assert_eq!(BYREF_KEPT.load(Ordering::SeqCst), kept0 + 1);

        // Second block capturing the same stack_byref shares the promoted heap copy
        let heap2 = block_copy(&blk2_stack as *const _ as *const c_void);
        let promoted2 = unsafe { (*(heap2 as *const ByrefCapturingBlock)).byref as *mut IntByrefWithCopy };
        assert_eq!(promoted2, promoted);
        assert_eq!(BYREF_KEPT.load(Ordering::SeqCst), kept0 + 1);

        // Mutation through stack_byref.forwarding is visible through both blocks
        unsafe { (*(stack_byref.hdr.forwarding as *mut IntByrefWithCopy)).value = 99 };
        assert_eq!(unsafe { (*promoted).value }, 99);

        // Exiting the originating stack scope emits `_Block_object_dispose(&stack_byref, BLOCK_FIELD_IS_BYREF)`:
        // refcount transitions 6 -> 4 (still alive for heap1 + heap2!).
        block_object_dispose(&mut stack_byref.hdr as *mut BlockByref as *mut c_void, BLOCK_FIELD_IS_BYREF);
        assert_eq!(BYREF_DISPOSED.load(Ordering::SeqCst), disp0);

        // Releasing first block decrements refcount 4 -> 2 (still alive for heap2!).
        block_release(heap1);
        assert_eq!(BYREF_DISPOSED.load(Ordering::SeqCst), disp0);

        // Releasing second block hits refcount 2 -> 0, invokes byref_dispose, and frees heap byref.
        block_release(heap2);
        assert_eq!(BYREF_DISPOSED.load(Ordering::SeqCst), disp0 + 1);
    }

    #[test]
    fn async_byref_outlives_stack_scope_and_weak_field_flags_work() {
        let _serial = BYREF_COUNTER_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        // Exact Teams WebView2 scenario:
        // 1. Stack frame allocates `__block` variable and dispatches a single async block capturing it.
        // 2. Stack frame immediately exits (`_Block_object_dispose(&stack_byref, BLOCK_FIELD_IS_BYREF)`).
        // 3. Later, async block runs on main runloop and copies a nested block capturing the same `__block` var!
        let disp0 = BYREF_DISPOSED.load(Ordering::SeqCst);
        let heap_async = {
            let mut stack_byref = IntByrefWithCopy {
                hdr: BlockByref {
                    isa: std::ptr::null_mut(),
                    forwarding: std::ptr::null_mut(),
                    flags: AtomicI32::new(BLOCK_BYREF_HAS_COPY_DISPOSE),
                    size: std::mem::size_of::<IntByrefWithCopy>() as u32,
                },
                ext: BlockByref2 {
                    byref_keep: Some(byref_keep_cb),
                    byref_dispose: Some(byref_dispose_cb),
                },
                value: 42,
            };
            stack_byref.hdr.forwarding = &mut stack_byref.hdr;

            let async_stack = ByrefCapturingBlock {
                hdr: BlockLiteral {
                    isa: _NSConcreteStackBlock.as_ptr() as *const c_void,
                    flags: AtomicI32::new(BLOCK_HAS_COPY_DISPOSE | BLOCK_IS_NOESCAPE),
                    reserved: 0,
                    invoke: std::ptr::null(),
                    descriptor: &BYREF_BLK_DESC,
                },
                byref: &mut stack_byref.hdr as *mut BlockByref as *mut c_void,
            };
            let copied = block_copy(&async_stack as *const _ as *const c_void);
            // BLOCK_IS_NOESCAPE must be cleared on heap copy
            assert_eq!(unsafe { (*(copied as *const BlockLiteral)).flags.load(Ordering::Acquire) } & BLOCK_IS_NOESCAPE, 0);
            // Stack frame exits and disposes its stack byref reference!
            block_object_dispose(&mut stack_byref.hdr as *mut BlockByref as *mut c_void, BLOCK_FIELD_IS_BYREF);
            // Heap byref MUST STILL BE ALIVE because `copied` owns refcount 2!
            assert_eq!(BYREF_DISPOSED.load(Ordering::SeqCst), disp0);
            copied
        };

        // Later on runloop: `heap_async` copies a nested block capturing `heap_async->byref`!
        let nested_stack = ByrefCapturingBlock {
            hdr: BlockLiteral {
                isa: _NSConcreteStackBlock.as_ptr() as *const c_void,
                flags: AtomicI32::new(BLOCK_HAS_COPY_DISPOSE),
                reserved: 0,
                invoke: std::ptr::null(),
                descriptor: &BYREF_BLK_DESC,
            },
            byref: unsafe { (*(heap_async as *const ByrefCapturingBlock)).byref },
        };
        let heap_nested = block_copy(&nested_stack as *const _ as *const c_void);
        let promoted = unsafe { (*(heap_nested as *const ByrefCapturingBlock)).byref as *const IntByrefWithCopy };
        assert_eq!(unsafe { (*promoted).value }, 42);

        block_release(heap_async);
        assert_eq!(BYREF_DISPOSED.load(Ordering::SeqCst), disp0);
        block_release(heap_nested);
        assert_eq!(BYREF_DISPOSED.load(Ordering::SeqCst), disp0 + 1);

        // Weak object capture (`BLOCK_FIELD_IS_OBJECT | BLOCK_FIELD_IS_WEAK = 19`) stores weak ref without retaining!
        let obj = objc_alloc_init(ns_object_class());
        assert_eq!(objc_retain_count(obj), 1);
        let mut weak_slot: *mut c_void = std::ptr::null_mut();
        block_object_assign(&mut weak_slot, obj, BLOCK_FIELD_IS_OBJECT | BLOCK_FIELD_IS_WEAK);
        assert_eq!(weak_slot, obj);
        assert_eq!(objc_retain_count(obj), 1);
        objc_release(obj);
        // Zeroing weak reference cleared automatically on dealloc!
        assert!(weak_slot.is_null());
    }
}

// --- Blocks as Objective-C objects (`NSBlock` and its concrete subclasses) ---

/// Which concrete block class an object's `isa` names, if it is a block.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BlockKind {
    Stack,
    Malloc,
    Global,
}

pub fn block_kind(obj: *const c_void) -> Option<BlockKind> {
    if !is_valid_aligned_ptr(obj) {
        return None;
    }
    let isa = unsafe { *(obj as *const usize) };
    if isa == _NSConcreteStackBlock.as_ptr() as usize {
        Some(BlockKind::Stack)
    } else if isa == _NSConcreteMallocBlock.as_ptr() as usize {
        Some(BlockKind::Malloc)
    } else if isa == _NSConcreteGlobalBlock.as_ptr() as usize {
        Some(BlockKind::Global)
    } else {
        None
    }
}

/// `-[NSBlock retain]`: heap blocks count in their flags; stack and global blocks return self.
pub fn block_retain(obj: *mut c_void) -> *mut c_void {
    if block_kind(obj) == Some(BlockKind::Malloc) {
        let blk = unsafe { &*(obj as *const BlockLiteral) };
        latching_incr_refcount(&blk.flags);
    }
    obj
}

extern "C-unwind" fn nsblock_copy(obj: *mut c_void, _sel: *const c_char) -> *mut c_void {
    block_copy(obj)
}
extern "C-unwind" fn nsblock_copy_with_zone(obj: *mut c_void, _sel: *const c_char, _zone: *mut c_void) -> *mut c_void {
    block_copy(obj)
}
extern "C-unwind" fn nsblock_retain(obj: *mut c_void, _sel: *const c_char) -> *mut c_void {
    block_retain(obj)
}
extern "C-unwind" fn nsblock_release(obj: *mut c_void, _sel: *const c_char) {
    block_release(obj)
}
extern "C-unwind" fn nsblock_autorelease(obj: *mut c_void, _sel: *const c_char) -> *mut c_void {
    crate::dispatch::objc_autorelease(obj)
}
extern "C-unwind" fn nsblock_retain_count(obj: *mut c_void, _sel: *const c_char) -> usize {
    match block_kind(obj) {
        Some(BlockKind::Malloc) => {
            let flags = unsafe { &*(obj as *const BlockLiteral) }.flags.load(Ordering::Acquire);
            ((flags & BLOCK_REFCOUNT_MASK) >> 1) as usize
        }
        _ => usize::MAX,
    }
}
extern "C-unwind" fn nsblock_invoke(obj: *mut c_void, _sel: *const c_char) {
    let blk = unsafe { &*(obj as *const BlockLiteral) };
    if !blk.invoke.is_null() {
        obuntu_abi_darwin::guest_call::call_c(blk.invoke as usize, &[obj as u64]);
    }
}

/// Registers `NSBlock` and `__NSStackBlock__` / `__NSMallocBlock__` / `__NSGlobalBlock__`, and
/// maps the `_NSConcrete*Block` isa addresses (which compiled code points blocks at) to them.
pub fn register_block_classes() {
    static DONE: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    DONE.get_or_init(|| {
        use crate::runtime::{class_addMethod, objc_allocateClassPair, objc_getClass, objc_registerClassPair};
        use crate::selector::intern_sel;
        let root = objc_getClass(c"NSObject".as_ptr());
        let nsblock = objc_allocateClassPair(root, c"NSBlock".as_ptr(), 0);
        let methods: [(&str, *const c_void); 7] = [
            ("copy", nsblock_copy as *const c_void),
            ("copyWithZone:", nsblock_copy_with_zone as *const c_void),
            ("retain", nsblock_retain as *const c_void),
            ("release", nsblock_release as *const c_void),
            ("autorelease", nsblock_autorelease as *const c_void),
            ("retainCount", nsblock_retain_count as *const c_void),
            ("invoke", nsblock_invoke as *const c_void),
        ];
        for (sel, imp) in methods {
            class_addMethod(nsblock, intern_sel(sel), imp, std::ptr::null());
        }
        objc_registerClassPair(nsblock);
        let concrete: [(&std::ffi::CStr, usize); 3] = [
            (c"__NSStackBlock__", _NSConcreteStackBlock.as_ptr() as usize),
            (c"__NSMallocBlock__", _NSConcreteMallocBlock.as_ptr() as usize),
            (c"__NSGlobalBlock__", _NSConcreteGlobalBlock.as_ptr() as usize),
        ];
        for (name, raw_isa) in concrete {
            let cls = objc_allocateClassPair(nsblock, name.as_ptr(), 0);
            objc_registerClassPair(cls);
            crate::macho_init::map_raw_class(raw_isa, cls as usize);
        }
    });
}

#[cfg(test)]
mod nsblock_tests {
    use super::*;

    extern "C" fn add_one(_blk: *mut c_void) {
        COUNT.fetch_add(1, Ordering::SeqCst);
    }
    static COUNT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    #[test]
    fn blocks_answer_copy_retain_release_and_invoke_messages() {
        register_block_classes();
        static DESC: BlockDescriptor = BlockDescriptor { reserved: 0, size: std::mem::size_of::<BlockLiteral>(), copy_helper: None, dispose_helper: None };
        let stack = BlockLiteral {
            isa: _NSConcreteStackBlock.as_ptr() as *const c_void,
            flags: std::sync::atomic::AtomicI32::new(0),
            reserved: 0,
            invoke: add_one as *const c_void,
            descriptor: &DESC,
        };
        let sp = &stack as *const BlockLiteral as *mut c_void;
        let cls = crate::runtime::object_getClass(sp);
        let name = unsafe { std::ffi::CStr::from_ptr(crate::runtime::class_getName(cls)) };
        assert_eq!(name.to_str().unwrap(), "__NSStackBlock__");
        // [stackBlock copy] must move it to the heap (a property setter's `copy`).
        let heap = crate::dispatch::objc_msgSend(sp, crate::selector::intern_sel("copy"), 0, 0, 0, 0);
        assert_ne!(heap, sp);
        assert_eq!(block_kind(heap), Some(BlockKind::Malloc));
        assert_eq!(nsblock_retain_count(heap, std::ptr::null()), 1);
        crate::dispatch::objc_retain(heap);
        assert_eq!(nsblock_retain_count(heap, std::ptr::null()), 2);
        crate::dispatch::objc_release(heap);
        assert_eq!(nsblock_retain_count(heap, std::ptr::null()), 1);
        crate::dispatch::objc_msgSend(heap, crate::selector::intern_sel("invoke"), 0, 0, 0, 0);
        assert_eq!(COUNT.load(Ordering::SeqCst), 1);
        crate::dispatch::objc_release(heap);
    }
}

// --- Blocks created by the runtime (completion handlers handed to apps) ---

/// A heap block whose body is a Rust closure: `{ isa, flags, reserved, invoke,
/// descriptor, closure }`. Apps can copy, retain, release and invoke it like any block.
#[repr(C)]
struct HostBlock {
    hdr: BlockLiteral,
    closure: *mut (dyn Fn(&[u64]) + Send + Sync),
}

extern "C" fn host_block_dispose(block: *mut c_void) {
    let b = block as *mut HostBlock;
    unsafe { drop(Box::from_raw((*b).closure)) };
}

static HOST_BLOCK_DESC: BlockDescriptor = BlockDescriptor {
    reserved: 0,
    size: std::mem::size_of::<HostBlock>(),
    copy_helper: None,
    dispose_helper: Some(host_block_dispose),
};

fn host_closure(block: *mut c_void) -> &'static (dyn Fn(&[u64]) + Send + Sync) {
    unsafe { &*(*(block as *const HostBlock)).closure }
}

extern "C" fn host_invoke0(block: *mut c_void) {
    host_closure(block)(&[]);
}
extern "C" fn host_invoke1(block: *mut c_void, a: u64) {
    host_closure(block)(&[a]);
}
extern "C" fn host_invoke2(block: *mut c_void, a: u64, b: u64) {
    host_closure(block)(&[a, b]);
}
extern "C" fn host_invoke3(block: *mut c_void, a: u64, b: u64, c: u64) {
    host_closure(block)(&[a, b, c]);
}

/// Creates a heap block taking `arity` (0..=3) integer/pointer arguments that runs `f`
/// with them. Returned with a reference count of one (release it when done).
pub fn host_block(arity: usize, f: impl Fn(&[u64]) + Send + Sync + 'static) -> *mut c_void {
    let invoke: *const c_void = match arity {
        0 => host_invoke0 as *const c_void,
        1 => host_invoke1 as *const c_void,
        2 => host_invoke2 as *const c_void,
        _ => host_invoke3 as *const c_void,
    };
    let size = std::mem::size_of::<HostBlock>();
    let mem = unsafe { malloc(obuntu_abi_darwin::marks::room(size)) } as *mut HostBlock;
    if mem.is_null() {
        return std::ptr::null_mut();
    }
    obuntu_abi_darwin::marks::put(mem as usize, size, "a host block");
    let boxed: Box<dyn Fn(&[u64]) + Send + Sync> = Box::new(f);
    unsafe {
        mem.write(HostBlock {
            hdr: BlockLiteral {
                isa: _NSConcreteMallocBlock.as_ptr() as *const c_void,
                flags: AtomicI32::new(BLOCK_NEEDS_FREE | BLOCK_HAS_COPY_DISPOSE | 2),
                reserved: 0,
                invoke,
                descriptor: &HOST_BLOCK_DESC,
            },
            closure: Box::into_raw(boxed),
        });
    }
    mem as *mut c_void
}

#[cfg(test)]
mod host_block_tests {
    use super::*;
    use std::sync::atomic::AtomicU64;

    #[test]
    fn host_blocks_invoke_copy_and_dispose() {
        static SUM: AtomicU64 = AtomicU64::new(0);
        static DROPPED: AtomicU64 = AtomicU64::new(0);
        struct Guard;
        impl Drop for Guard {
            fn drop(&mut self) {
                DROPPED.fetch_add(1, Ordering::SeqCst);
            }
        }
        let g = Guard;
        let b = host_block(2, move |a| {
            let _ = &g;
            SUM.fetch_add(a[0] + a[1], Ordering::SeqCst);
        });
        let invoke: extern "C" fn(*mut c_void, u64, u64) = unsafe { std::mem::transmute((*(b as *const BlockLiteral)).invoke) };
        invoke(b, 3, 4);
        let c = block_copy(b);
        assert_eq!(c, b);
        block_release(c);
        assert_eq!(DROPPED.load(Ordering::SeqCst), 0);
        block_release(b);
        assert_eq!(SUM.load(Ordering::SeqCst), 7);
        assert_eq!(DROPPED.load(Ordering::SeqCst), 1);
    }
}
