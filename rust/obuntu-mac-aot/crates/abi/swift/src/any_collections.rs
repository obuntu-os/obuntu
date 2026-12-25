//! Type-erased standard library collections: `AnySequence<Element>`, `AnyIterator<Element>`,
//! `AnyCollection<Element>`, and `AnyRandomAccessCollection<Element>`, plus their internal
//! `_AnySequenceBox` and `_AnyIteratorBoxBase` dispatch thunks.
//!
//! Each `Any*` struct is a single refcounted Swift heap object reference (8 bytes, `AnyObject`
//! value witnesses). `_AnySequenceBox` stores the concrete sequence value + its `(type, wt)`
//! so even lazy or non-trivial sequences iterate faithfully without eager materialization.

use crate::array_ext::{alloc_native_array, elem_offset};
use crate::combine::core::Val;
use crate::gtype;
use crate::heap::{register_heap_destroyer, swift_allocObject, swift_release, swift_retain, SwiftHeapObject};
use crate::metadata::{
    alloc_nominal_descriptor, alloc_type_metadata_args_xi, is_valid_user_ptr, metadata_stride,
    register_host_conformance, register_host_conformance_lookup, register_host_generic_name,
    swift_getAssociatedConformanceWitness, swift_getAssociatedTypeWitness,
    swift_getTypeContextDescriptor, value_copy, KIND_STRUCT, MetadataResponse,
};
use crate::rt::{call, destroy, init_take, rd64, size_of, stride_of};
use crate::stdlib::{empty_array_storage_ptr, stdlib_types};
use crate::stdlib_collections::{build_wt, int_comparable_wt, protocol, requirement, slot};
use crate::swiftcc::SwiftFrame;
use std::alloc::{alloc_zeroed, dealloc, Layout};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{Mutex, OnceLock};

#[repr(C)]
struct AnySeqBox {
    header: SwiftHeapObject,
    elem_ty: u64,
    seq_ty: u64,
    seq_wt: u64,
    val_ptr: u64,
    val_size: usize,
}

#[repr(C)]
struct AnyIterBox {
    header: SwiftHeapObject,
    elem_ty: u64,
    iter_ty: u64,
    iter_wt: u64,
    iter_ptr: u64,
    iter_size: usize,
}

#[repr(C)]
struct AnyCollBox {
    header: SwiftHeapObject,
    elem_ty: u64,
    storage: u64,
}

#[repr(C)]
struct AnyArrayIterBox {
    header: SwiftHeapObject,
    elem_ty: u64,
    storage: u64,
    pos: usize,
}

fn destroy_any_coll_box(obj: *mut SwiftHeapObject) {
    if obj.is_null() {
        return;
    }
    let b = unsafe { &*(obj as *const AnyCollBox) };
    if b.storage >= 0x1000 && b.storage != empty_array_storage_ptr() as u64 {
        swift_release(b.storage as *mut SwiftHeapObject);
    }
}

fn destroy_any_array_iter_box(obj: *mut SwiftHeapObject) {
    if obj.is_null() {
        return;
    }
    let b = unsafe { &*(obj as *const AnyArrayIterBox) };
    if b.storage >= 0x1000 && b.storage != empty_array_storage_ptr() as u64 {
        swift_release(b.storage as *mut SwiftHeapObject);
    }
}

fn any_coll_box_meta() -> *const c_void {
    static M: OnceLock<usize> = OnceLock::new();
    *M.get_or_init(|| {
        let mut words = vec![0usize; 28];
        words[0] = crate::metadata::metadata_vwt(stdlib_types().t_any_object_meta) as usize;
        #[cfg(target_arch = "x86_64")]
        {
            words[1 + 9] = crate::swift_entry_addr!(obuntu_aot_anycoll_box_make_iter);
            words[1 + 10] = crate::swift_entry_addr!(obuntu_aot_anycoll_box_count);
            words[1 + 15] = crate::swift_entry_addr!(obuntu_aot_anycoll_box_copy_contiguous);
        }
        let base = Box::leak(words.into_boxed_slice()).as_ptr();
        let meta = unsafe { base.add(1) } as *const c_void;
        register_heap_destroyer(meta, destroy_any_coll_box);
        meta as usize
    }) as *const c_void
}

fn any_array_iter_box_meta() -> *const c_void {
    static M: OnceLock<usize> = OnceLock::new();
    *M.get_or_init(|| {
        let mut words = vec![0usize; 16];
        words[0] = crate::metadata::metadata_vwt(stdlib_types().t_any_object_meta) as usize;
        #[cfg(target_arch = "x86_64")]
        {
            words[1 + 9] = crate::swift_entry_addr!(obuntu_aot_anyarrayiter_box_next);
        }
        let base = Box::leak(words.into_boxed_slice()).as_ptr();
        let meta = unsafe { base.add(1) } as *const c_void;
        register_heap_destroyer(meta, destroy_any_array_iter_box);
        meta as usize
    }) as *const c_void
}

/// Wraps a native `_ContiguousArrayStorage<elem_ty>` (takes ownership of 1 retain) in an
/// `AnyCollection<elem_ty>` / `AnyRandomAccessCollection<elem_ty>` box.
pub(crate) fn new_any_collection_from_storage(elem_ty: u64, storage: u64) -> u64 {
    let raw = swift_allocObject(any_coll_box_meta(), std::mem::size_of::<AnyCollBox>(), 7) as *mut AnyCollBox;
    if raw.is_null() {
        return 0;
    }
    unsafe {
        (*raw).elem_ty = elem_ty;
        (*raw).storage = if storage >= 0x1000 { storage } else { empty_array_storage_ptr() as u64 };
    }
    raw as u64
}

fn coll_storage_count(storage: u64) -> usize {
    if storage < 0x1000 || storage == empty_array_storage_ptr() as u64 {
        return 0;
    }
    rd64(storage + 16) as usize
}

fn coll_box_make_iter(box_ptr: u64) -> u64 {
    if !is_valid_user_ptr(box_ptr as usize, 8) {
        return 0;
    }
    let b = unsafe { &*(box_ptr as *const AnyCollBox) };
    let raw = swift_allocObject(any_array_iter_box_meta(), std::mem::size_of::<AnyArrayIterBox>(), 7) as *mut AnyArrayIterBox;
    if raw.is_null() {
        return 0;
    }
    if b.storage >= 0x1000 && b.storage != empty_array_storage_ptr() as u64 {
        swift_retain(b.storage as *mut SwiftHeapObject);
    }
    unsafe {
        (*raw).elem_ty = b.elem_ty;
        (*raw).storage = b.storage;
        (*raw).pos = 0;
    }
    raw as u64
}

extern "C" fn body_anycoll_box_make_iter(f: &mut SwiftFrame) {
    f.ret1(coll_box_make_iter(f.self_));
}

extern "C" fn body_anycoll_box_count(f: &mut SwiftFrame) {
    if !is_valid_user_ptr(f.self_ as usize, 8) {
        f.ret1(0);
        return;
    }
    let b = unsafe { &*(f.self_ as *const AnyCollBox) };
    f.ret1(coll_storage_count(b.storage) as u64);
}

extern "C" fn body_anycoll_box_copy_contiguous(f: &mut SwiftFrame) {
    if !is_valid_user_ptr(f.self_ as usize, 8) {
        f.ret1(empty_array_storage_ptr() as u64);
        return;
    }
    let b = unsafe { &*(f.self_ as *const AnyCollBox) };
    if b.storage >= 0x1000 && b.storage != empty_array_storage_ptr() as u64 {
        swift_retain(b.storage as *mut SwiftHeapObject);
    }
    f.ret1(b.storage);
}

extern "C" fn body_anycoll_box_subscript(f: &mut SwiftFrame) {
    if !is_valid_user_ptr(f.self_ as usize, 8) {
        return;
    }
    let b = unsafe { &*(f.self_ as *const AnyCollBox) };
    let idx = any_index_value(f.arg(0));
    let count = coll_storage_count(b.storage);
    if idx < count {
        let off = elem_offset(b.elem_ty);
        let stride = stride_of(b.elem_ty) as u64;
        value_copy(b.elem_ty as *const c_void, f.indirect as *mut u8, (b.storage + off + idx as u64 * stride) as *const u8);
    }
}

extern "C" fn body_anyarrayiter_box_next(f: &mut SwiftFrame) {
    if !is_valid_user_ptr(f.self_ as usize, 8) {
        return;
    }
    let b = unsafe { &mut *(f.self_ as *mut AnyArrayIterBox) };
    let count = coll_storage_count(b.storage);
    let t = b.elem_ty as *const c_void;
    let vwt = crate::metadata::metadata_vwt(t);
    if b.pos < count {
        let off = elem_offset(b.elem_ty);
        let stride = stride_of(b.elem_ty) as u64;
        value_copy(t, f.indirect as *mut u8, (b.storage + off + b.pos as u64 * stride) as *const u8);
        b.pos += 1;
        if !vwt.is_null() {
            unsafe { ((*vwt).store_enum_tag_single_payload)(f.indirect as *mut c_void, 0, 1, t) };
        }
    } else if !vwt.is_null() {
        unsafe { ((*vwt).store_enum_tag_single_payload)(f.indirect as *mut c_void, 1, 1, t) };
    }
}

// --- AnyIndex (16-byte struct: [index_val, magic_tag]) ---

const ANY_INDEX_TAG: usize = 0x4f42_4944_5800_0001;

fn any_index_value(raw_or_ptr: u64) -> usize {
    if is_valid_user_ptr(raw_or_ptr as usize, 8) {
        let tag = rd64(raw_or_ptr + 8) as usize;
        if tag == ANY_INDEX_TAG {
            return rd64(raw_or_ptr) as usize;
        }
    }
    raw_or_ptr as usize
}

pub fn any_index_meta() -> *const c_void {
    static M: OnceLock<usize> = OnceLock::new();
    *M.get_or_init(|| {
        let desc = alloc_nominal_descriptor(0x51, "AnyIndex") as *const c_void;
        let meta = alloc_type_metadata_args_xi(KIND_STRUCT, 16, 8, 4096, desc, [0; 4]);
        crate::metadata::register_nominal_metadata("s8AnyIndexV", desc, meta);
        meta as usize
    }) as *const c_void
}

extern "C" fn any_index_accessor(_req: usize) -> MetadataResponse {
    MetadataResponse { value: any_index_meta(), state: 0 }
}

extern "C" fn body_any_index_type_id(f: &mut SwiftFrame) {
    f.ret1(any_index_meta() as u64);
}

extern "C" fn body_any_index_is_equal(f: &mut SwiftFrame) {
    let a = any_index_value(f.self_);
    let b = any_index_value(f.arg(0));
    f.ret1((a == b) as u64);
}

extern "C" fn body_any_index_eq(f: &mut SwiftFrame) {
    f.ret1((any_index_value(f.arg(0)) == any_index_value(f.arg(1))) as u64);
}

extern "C" fn body_any_index_lt(f: &mut SwiftFrame) {
    f.ret1((any_index_value(f.arg(0)) < any_index_value(f.arg(1))) as u64);
}

extern "C" fn body_any_index_le(f: &mut SwiftFrame) {
    f.ret1((any_index_value(f.arg(0)) <= any_index_value(f.arg(1))) as u64);
}

extern "C" fn body_any_index_ge(f: &mut SwiftFrame) {
    f.ret1((any_index_value(f.arg(0)) >= any_index_value(f.arg(1))) as u64);
}

extern "C" fn body_any_index_gt(f: &mut SwiftFrame) {
    f.ret1((any_index_value(f.arg(0)) > any_index_value(f.arg(1))) as u64);
}

extern "C" fn read_resume_noop(_buf: *mut c_void, _unwind: bool) {}

extern "C" fn body_anycoll_wt_make_iter(f: &mut SwiftFrame) {
    let box_ptr = rd64(f.self_);
    let it = coll_box_make_iter(box_ptr);
    if is_valid_user_ptr(f.indirect as usize, 8) {
        unsafe { *(f.indirect as *mut u64) = it };
    } else {
        f.ret1(it);
    }
}

extern "C" fn body_anycoll_wt_count(f: &mut SwiftFrame) {
    let box_ptr = rd64(f.self_);
    let n = if is_valid_user_ptr(box_ptr as usize, 8) {
        coll_storage_count(unsafe { (*(box_ptr as *const AnyCollBox)).storage })
    } else {
        0
    };
    f.ret1(n as u64);
}

extern "C" fn body_anycoll_wt_is_empty(f: &mut SwiftFrame) {
    let box_ptr = rd64(f.self_);
    let n = if is_valid_user_ptr(box_ptr as usize, 8) {
        coll_storage_count(unsafe { (*(box_ptr as *const AnyCollBox)).storage })
    } else {
        0
    };
    f.ret1((n == 0) as u64);
}

extern "C" fn body_anycoll_wt_start(f: &mut SwiftFrame) {
    unsafe { *(f.indirect as *mut [usize; 2]) = [0, ANY_INDEX_TAG] };
}

extern "C" fn body_anycoll_wt_end(f: &mut SwiftFrame) {
    let box_ptr = rd64(f.self_);
    let n = if is_valid_user_ptr(box_ptr as usize, 8) {
        coll_storage_count(unsafe { (*(box_ptr as *const AnyCollBox)).storage })
    } else {
        0
    };
    unsafe { *(f.indirect as *mut [usize; 2]) = [n, ANY_INDEX_TAG] };
}

extern "C" fn body_anycoll_wt_read(f: &mut SwiftFrame) {
    let box_ptr = rd64(f.self_);
    let i = any_index_value(f.arg(1));
    if is_valid_user_ptr(box_ptr as usize, 8) {
        let b = unsafe { &*(box_ptr as *const AnyCollBox) };
        let off = elem_offset(b.elem_ty);
        let stride = stride_of(b.elem_ty) as u64;
        f.ret2(read_resume_noop as *const () as u64, b.storage + off + i as u64 * stride);
    } else {
        f.ret2(read_resume_noop as *const () as u64, 0);
    }
}

extern "C" fn body_anycoll_wt_after(f: &mut SwiftFrame) {
    let i = any_index_value(f.arg(0));
    unsafe { *(f.indirect as *mut [usize; 2]) = [i + 1, ANY_INDEX_TAG] };
}

extern "C" fn body_anycoll_wt_form_after(f: &mut SwiftFrame) {
    let p = f.arg(0) as *mut usize;
    unsafe { *p = (*p).wrapping_add(1) };
}

extern "C" fn body_anycoll_wt_before(f: &mut SwiftFrame) {
    let i = any_index_value(f.arg(0));
    unsafe { *(f.indirect as *mut [usize; 2]) = [i.wrapping_sub(1), ANY_INDEX_TAG] };
}

extern "C" fn body_anycoll_wt_form_before(f: &mut SwiftFrame) {
    let p = f.arg(0) as *mut usize;
    unsafe { *p = (*p).wrapping_sub(1) };
}

extern "C" fn body_anycoll_wt_distance(f: &mut SwiftFrame) {
    let a = any_index_value(f.arg(0)) as isize;
    let b = any_index_value(f.arg(1)) as isize;
    f.ret1((b - a) as u64);
}

extern "C" fn body_anycoll_wt_offset(f: &mut SwiftFrame) {
    let a = any_index_value(f.arg(0)) as isize;
    let n = f.arg(1) as isize;
    unsafe { *(f.indirect as *mut [usize; 2]) = [(a + n) as usize, ANY_INDEX_TAG] };
}

extern "C" fn body_anycoll_wt_offset_limited(f: &mut SwiftFrame) {
    let i = any_index_value(f.arg(0)) as isize;
    let n = f.arg(1) as isize;
    let limit = any_index_value(f.arg(2)) as isize;
    let r = i + n;
    let beyond = (n >= 0 && i <= limit && r > limit) || (n < 0 && i >= limit && r < limit);
    if beyond {
        unsafe { *(f.indirect as *mut [usize; 2]) = [0, 0] };
    } else {
        unsafe { *(f.indirect as *mut [usize; 2]) = [r as usize, ANY_INDEX_TAG] };
    }
}

/// `AnyCollection.init<C: Collection>(_ base: C)`
extern "C" fn body_any_coll_init(f: &mut SwiftFrame) {
    let base_ptr = f.arg(0);
    let elem_ty = f.arg(1);
    let coll_ty = f.arg(2);
    let coll_wt = f.arg(3);
    // Collection refines Sequence at slot 1 (`_$sSlSTTb`).
    let seq_wt = rd64(coll_wt + 8 * slot("_$sSlSTTb") as u64);
    let tmp_seq = new_any_seq_box(elem_ty, coll_ty, seq_wt, base_ptr);
    let storage = seq_box_copy_to_contiguous(tmp_seq as u64);
    swift_release(tmp_seq as *mut SwiftHeapObject);
    f.ret1(new_any_collection_from_storage(elem_ty, storage));
}

fn alloc_value_buf(ty: u64) -> (*mut u8, usize) {
    let sz = size_of(ty).max(8);
    let layout = Layout::from_size_align(sz, 16).unwrap();
    let ptr = unsafe { alloc_zeroed(layout) };
    (ptr, sz)
}

fn free_value_buf(ptr: u64, sz: usize, ty: u64) {
    if ptr < 0x1000 {
        return;
    }
    if is_valid_user_ptr(ty as usize, 8) {
        destroy(ty, ptr);
    }
    let layout = Layout::from_size_align(sz.max(8), 16).unwrap();
    unsafe { dealloc(ptr as *mut u8, layout) };
}

fn destroy_any_seq_box(obj: *mut SwiftHeapObject) {
    if obj.is_null() {
        return;
    }
    let b = unsafe { &*(obj as *const AnySeqBox) };
    free_value_buf(b.val_ptr, b.val_size, b.seq_ty);
}

fn destroy_any_iter_box(obj: *mut SwiftHeapObject) {
    if obj.is_null() {
        return;
    }
    let b = unsafe { &*(obj as *const AnyIterBox) };
    free_value_buf(b.iter_ptr, b.iter_size, b.iter_ty);
}

/// Host class metadata for `_AnySequenceBox` with vtable entries at `+0x48` (`_makeIterator`),
/// `+0x50` (`_underestimatedCount`), and `+0x78` (`__copyToContiguousArray`).
fn any_seq_box_meta() -> *const c_void {
    static M: OnceLock<usize> = OnceLock::new();
    *M.get_or_init(|| {
        let mut words = vec![0usize; 24];
        words[0] = crate::metadata::metadata_vwt(stdlib_types().t_any_object_meta) as usize;
        // meta starts at words[1]:
        //   +0x48 = words[1 + 9] = _makeIterator
        //   +0x50 = words[1 + 10] = _underestimatedCount
        //   +0x78 = words[1 + 15] = __copyToContiguousArray
        #[cfg(target_arch = "x86_64")]
        {
            words[1 + 9] = crate::swift_entry_addr!(obuntu_aot_anyseq_box_make_iter);
            words[1 + 10] = crate::swift_entry_addr!(obuntu_aot_anyseq_box_underestimated);
            words[1 + 15] = crate::swift_entry_addr!(obuntu_aot_anyseq_box_copy_contiguous);
        }
        let base = Box::leak(words.into_boxed_slice()).as_ptr();
        let meta = unsafe { base.add(1) } as *const c_void;
        register_heap_destroyer(meta, destroy_any_seq_box);
        meta as usize
    }) as *const c_void
}

/// Host class metadata for `_AnyIteratorBoxBase` with vtable entry at `+0x48` (`next`).
fn any_iter_box_meta() -> *const c_void {
    static M: OnceLock<usize> = OnceLock::new();
    *M.get_or_init(|| {
        let mut words = vec![0usize; 16];
        words[0] = crate::metadata::metadata_vwt(stdlib_types().t_any_object_meta) as usize;
        #[cfg(target_arch = "x86_64")]
        {
            words[1 + 9] = crate::swift_entry_addr!(obuntu_aot_anyiter_box_next);
        }
        let base = Box::leak(words.into_boxed_slice()).as_ptr();
        let meta = unsafe { base.add(1) } as *const c_void;
        register_heap_destroyer(meta, destroy_any_iter_box);
        meta as usize
    }) as *const c_void
}

fn new_any_seq_box(elem_ty: u64, seq_ty: u64, seq_wt: u64, src_val: u64) -> *mut AnySeqBox {
    let raw = swift_allocObject(any_seq_box_meta(), std::mem::size_of::<AnySeqBox>(), 7) as *mut AnySeqBox;
    if raw.is_null() {
        return raw;
    }
    let (val_ptr, val_size) = alloc_value_buf(seq_ty);
    if is_valid_user_ptr(src_val as usize, 1) && is_valid_user_ptr(seq_ty as usize, 8) {
        init_take(seq_ty, val_ptr as u64, src_val);
    }
    unsafe {
        (*raw).elem_ty = elem_ty;
        (*raw).seq_ty = seq_ty;
        (*raw).seq_wt = seq_wt;
        (*raw).val_ptr = val_ptr as u64;
        (*raw).val_size = val_size;
    }
    raw
}

fn new_any_iter_box(elem_ty: u64, iter_ty: u64, iter_wt: u64, iter_ptr: u64, iter_size: usize) -> *mut AnyIterBox {
    let raw = swift_allocObject(any_iter_box_meta(), std::mem::size_of::<AnyIterBox>(), 7) as *mut AnyIterBox;
    if raw.is_null() {
        return raw;
    }
    unsafe {
        (*raw).elem_ty = elem_ty;
        (*raw).iter_ty = iter_ty;
        (*raw).iter_wt = iter_wt;
        (*raw).iter_ptr = iter_ptr;
        (*raw).iter_size = iter_size;
    }
    raw
}

fn seq_box_make_iter(box_ptr: u64) -> u64 {
    if !is_valid_user_ptr(box_ptr as usize, 8) {
        return 0;
    }
    let b = unsafe { &*(box_ptr as *const AnySeqBox) };
    let req_base = (requirement("_$s7ElementSTTl") - 8 * slot("_$s7ElementSTTl")) as *const c_void;
    let iter_ty = swift_getAssociatedTypeWitness(
        0,
        b.seq_wt as *const c_void,
        b.seq_ty as *const c_void,
        req_base,
        requirement("_$s8IteratorSTTl") as *const c_void,
    )
    .value as u64;
    let iter_wt = swift_getAssociatedConformanceWitness(
        b.seq_wt as *const c_void,
        b.seq_ty as *const c_void,
        iter_ty as *const c_void,
        req_base,
        requirement("_$sST8IteratorST_StTn") as *const c_void,
    ) as u64;
    let (iter_ptr, iter_size) = alloc_value_buf(iter_ty);
    let make_iter_fn = rd64(b.seq_wt + 8 * slot("_$sST12makeIterator0B0QzyFTq") as u64);
    if make_iter_fn >= 0x1000 {
        call(make_iter_fn, b.val_ptr, iter_ptr as u64, &[b.seq_ty, b.seq_wt]);
    }
    new_any_iter_box(b.elem_ty, iter_ty, iter_wt, iter_ptr as u64, iter_size) as u64
}

fn seq_box_underestimated(box_ptr: u64) -> u64 {
    if !is_valid_user_ptr(box_ptr as usize, 8) {
        return 0;
    }
    let b = unsafe { &*(box_ptr as *const AnySeqBox) };
    let f = rd64(b.seq_wt + 8 * slot("_$sST19underestimatedCountSivgTq") as u64);
    if f >= 0x1000 {
        call(f, b.val_ptr, 0, &[b.seq_ty, b.seq_wt]).ints[0]
    } else {
        0
    }
}

fn iter_box_next(box_ptr: u64, out_opt: u64) {
    if !is_valid_user_ptr(box_ptr as usize, 8) {
        return;
    }
    let b = unsafe { &*(box_ptr as *const AnyIterBox) };
    let next_fn = rd64(b.iter_wt + 8 * slot("_$sSt4next7ElementQzSgyFTq") as u64);
    if next_fn >= 0x1000 {
        call(next_fn, b.iter_ptr, out_opt, &[b.iter_ty, b.iter_wt]);
    }
}

fn seq_box_copy_to_contiguous(box_ptr: u64) -> u64 {
    if !is_valid_user_ptr(box_ptr as usize, 8) {
        return empty_array_storage_ptr() as u64;
    }
    let b = unsafe { &*(box_ptr as *const AnySeqBox) };
    let elem_ty = b.elem_ty;
    let iter_box = seq_box_make_iter(box_ptr);
    if iter_box == 0 {
        return empty_array_storage_ptr() as u64;
    }
    let opt_sz = size_of(elem_ty) + 8;
    let mut opt_buf = vec![0u8; opt_sz.max(16)];
    let mut items: Vec<Val> = Vec::new();
    let vwt = crate::metadata::metadata_vwt(elem_ty as *const c_void);
    loop {
        opt_buf.fill(0);
        iter_box_next(iter_box, opt_buf.as_mut_ptr() as u64);
        let tag = if !vwt.is_null() {
            let get_tag = unsafe { (*vwt).get_enum_tag_single_payload };
            get_tag(opt_buf.as_ptr() as *const c_void, 1, elem_ty as *const c_void)
        } else {
            1
        };
        if tag != 0 {
            break;
        }
        items.push(Val::take(elem_ty, opt_buf.as_ptr() as u64));
    }
    swift_release(iter_box as *mut SwiftHeapObject);
    if items.is_empty() {
        return empty_array_storage_ptr() as u64;
    }
    let out = alloc_native_array(elem_ty, items.len(), items.len());
    let off = elem_offset(elem_ty);
    let stride = stride_of(elem_ty) as u64;
    for (i, v) in items.into_iter().enumerate() {
        v.move_into(out + off + i as u64 * stride);
    }
    out
}

// --- Generic type descriptors & accessors ---

fn build_one_object(desc: *const c_void, key: &[usize]) -> *const c_void {
    let any_obj = stdlib_types().t_any_object_meta as usize;
    crate::tuple_meta::host_struct_metadata(desc, key, &[any_obj])
}

/// `[AnySequence, AnyIterator, AnyCollection, AnyRandomAccessCollection]` descriptors.
pub fn descriptors() -> [u64; 4] {
    static D: OnceLock<[u64; 4]> = OnceLock::new();
    *D.get_or_init(|| {
        stdlib_types();
        let swift = gtype::module_descriptor("Swift");
        let any_seq = gtype::struct_descriptor(swift, "AnySequence", 1, &[], 1, build_one_object);
        let any_iter = gtype::struct_descriptor(swift, "AnyIterator", 1, &[], 1, build_one_object);
        let any_coll = gtype::struct_descriptor(swift, "AnyCollection", 1, &[], 1, build_one_object);
        let any_rac = gtype::struct_descriptor(swift, "AnyRandomAccessCollection", 1, &[], 1, build_one_object);
        register_host_generic_name("s11AnySequenceV", any_seq as *const c_void);
        register_host_generic_name("s11AnyIteratorV", any_iter as *const c_void);
        register_host_generic_name("s13AnyCollectionV", any_coll as *const c_void);
        register_host_generic_name("s25AnyRandomAccessCollectionV", any_rac as *const c_void);
        [any_seq, any_iter, any_coll, any_rac]
    })
}

extern "C" fn any_seq_accessor(_req: usize, elem: usize) -> MetadataResponse {
    gtype::access(descriptors()[0], [elem, 0, 0])
}
extern "C" fn any_iter_accessor(_req: usize, elem: usize) -> MetadataResponse {
    gtype::access(descriptors()[1], [elem, 0, 0])
}
extern "C" fn any_coll_accessor(_req: usize, elem: usize) -> MetadataResponse {
    gtype::access(descriptors()[2], [elem, 0, 0])
}
extern "C" fn any_rac_accessor(_req: usize, elem: usize) -> MetadataResponse {
    gtype::access(descriptors()[3], [elem, 0, 0])
}

// --- Swift entrypoints ---

/// `AnySequence.init<S: Sequence>(_ base: S)`
extern "C" fn body_any_seq_init(f: &mut SwiftFrame) {
    let base_ptr = f.arg(0);
    let elem_ty = f.arg(1);
    let seq_ty = f.arg(2);
    let seq_wt = f.arg(3);
    let b = new_any_seq_box(elem_ty, seq_ty, seq_wt, base_ptr);
    f.ret1(b as u64);
}

/// `AnyIterator.init<I: IteratorProtocol>(_ base: I)`
extern "C" fn body_any_iter_init(f: &mut SwiftFrame) {
    let base_ptr = f.arg(0);
    let elem_ty = f.arg(1);
    let iter_ty = f.arg(2);
    let iter_wt = f.arg(3);
    let (iter_ptr, iter_size) = alloc_value_buf(iter_ty);
    if is_valid_user_ptr(base_ptr as usize, 1) && is_valid_user_ptr(iter_ty as usize, 8) {
        init_take(iter_ty, iter_ptr as u64, base_ptr);
    }
    let b = new_any_iter_box(elem_ty, iter_ty, iter_wt, iter_ptr as u64, iter_size);
    f.ret1(b as u64);
}

/// `AnySequence.makeIterator()` (direct, `self` = box in arg0 or self_)
extern "C" fn body_any_seq_make_iter_direct(f: &mut SwiftFrame) {
    let box_ptr = if f.self_ >= 0x1000 { f.self_ } else { f.arg(0) };
    let it = seq_box_make_iter(box_ptr);
    swift_release(box_ptr as *mut SwiftHeapObject);
    f.ret1(it);
}

/// `AnySequence: Sequence.makeIterator()` witness (`self_` = `&AnySequence`, `indirect` = `&AnyIterator`)
extern "C" fn body_any_seq_wt_make_iter(f: &mut SwiftFrame) {
    let box_ptr = rd64(f.self_);
    let it = seq_box_make_iter(box_ptr);
    if is_valid_user_ptr(f.indirect as usize, 8) {
        unsafe { *(f.indirect as *mut u64) = it };
    } else {
        f.ret1(it);
    }
}

/// `AnySequence: Sequence.underestimatedCount` witness (`self_` = `&AnySequence`)
extern "C" fn body_any_seq_wt_underestimated(f: &mut SwiftFrame) {
    f.ret1(seq_box_underestimated(rd64(f.self_)));
}

/// `_AnySequenceBox._makeIterator()` (dispatches for both `AnySeqBox` and `AnyCollBox`)
extern "C" fn body_anyseq_box_make_iter(f: &mut SwiftFrame) {
    if is_valid_user_ptr(f.self_ as usize, 8)
        && unsafe { (*(f.self_ as *const SwiftHeapObject)).metadata } == any_coll_box_meta()
    {
        body_anycoll_box_make_iter(f);
        return;
    }
    f.ret1(seq_box_make_iter(f.self_));
}

/// `_AnySequenceBox._underestimatedCount` (dispatches for both `AnySeqBox` and `AnyCollBox`)
extern "C" fn body_anyseq_box_underestimated(f: &mut SwiftFrame) {
    if is_valid_user_ptr(f.self_ as usize, 8)
        && unsafe { (*(f.self_ as *const SwiftHeapObject)).metadata } == any_coll_box_meta()
    {
        body_anycoll_box_count(f);
        return;
    }
    f.ret1(seq_box_underestimated(f.self_));
}

/// `_AnySequenceBox.__copyToContiguousArray()` (dispatches for both `AnySeqBox` and `AnyCollBox`)
extern "C" fn body_anyseq_box_copy_contiguous(f: &mut SwiftFrame) {
    if is_valid_user_ptr(f.self_ as usize, 8)
        && unsafe { (*(f.self_ as *const SwiftHeapObject)).metadata } == any_coll_box_meta()
    {
        body_anycoll_box_copy_contiguous(f);
        return;
    }
    f.ret1(seq_box_copy_to_contiguous(f.self_));
}

/// `_AnyIteratorBoxBase.next()`
extern "C" fn body_anyiter_box_next(f: &mut SwiftFrame) {
    if is_valid_user_ptr(f.self_ as usize, 8) {
        let meta = unsafe { (*(f.self_ as *const SwiftHeapObject)).metadata };
        if meta == any_array_iter_box_meta() {
            body_anyarrayiter_box_next(f);
            return;
        }
    }
    iter_box_next(f.self_, f.indirect);
}

/// `AnyIterator: IteratorProtocol.next()` (`self_` = `&AnyIterator`)
extern "C" fn body_any_iter_wt_next(f: &mut SwiftFrame) {
    let box_ptr = rd64(f.self_);
    if is_valid_user_ptr(box_ptr as usize, 8) {
        let meta = unsafe { (*(box_ptr as *const SwiftHeapObject)).metadata };
        if meta == any_array_iter_box_meta() {
            let mut sub = *f;
            sub.self_ = box_ptr;
            body_anyarrayiter_box_next(&mut sub);
            return;
        }
    }
    iter_box_next(box_ptr, f.indirect);
}

/// `AnyIterator: Sequence.makeIterator()` (`self_` = `&AnyIterator`)
extern "C" fn body_any_iter_wt_make_iter(f: &mut SwiftFrame) {
    let box_ptr = rd64(f.self_);
    swift_retain(box_ptr as *mut SwiftHeapObject);
    if is_valid_user_ptr(f.indirect as usize, 8) {
        unsafe { *(f.indirect as *mut u64) = box_ptr };
    } else {
        f.ret1(box_ptr);
    }
}

extern "C" fn body_zero(f: &mut SwiftFrame) {
    f.ret1(0);
}

#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_any_seq_init, body_any_seq_init);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_any_iter_init, body_any_iter_init);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_any_seq_make_iter_direct, body_any_seq_make_iter_direct);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_any_seq_wt_make_iter, body_any_seq_wt_make_iter);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_any_seq_wt_underestimated, body_any_seq_wt_underestimated);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_anyseq_box_make_iter, body_anyseq_box_make_iter);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_anyseq_box_underestimated, body_anyseq_box_underestimated);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_anyseq_box_copy_contiguous, body_anyseq_box_copy_contiguous);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_anyiter_box_next, body_anyiter_box_next);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_any_iter_wt_next, body_any_iter_wt_next);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_any_iter_wt_make_iter, body_any_iter_wt_make_iter);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_any_zero, body_zero);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_anycoll_box_make_iter, body_anycoll_box_make_iter);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_anycoll_box_count, body_anycoll_box_count);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_anycoll_box_copy_contiguous, body_anycoll_box_copy_contiguous);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_anycoll_box_subscript, body_anycoll_box_subscript);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_anyarrayiter_box_next, body_anyarrayiter_box_next);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_any_index_type_id, body_any_index_type_id);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_any_index_is_equal, body_any_index_is_equal);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_any_index_eq, body_any_index_eq);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_any_index_lt, body_any_index_lt);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_any_index_le, body_any_index_le);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_any_index_ge, body_any_index_ge);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_any_index_gt, body_any_index_gt);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_anycoll_wt_make_iter, body_anycoll_wt_make_iter);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_anycoll_wt_count, body_anycoll_wt_count);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_anycoll_wt_is_empty, body_anycoll_wt_is_empty);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_anycoll_wt_start, body_anycoll_wt_start);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_anycoll_wt_end, body_anycoll_wt_end);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_anycoll_wt_read, body_anycoll_wt_read);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_anycoll_wt_after, body_anycoll_wt_after);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_anycoll_wt_form_after, body_anycoll_wt_form_after);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_anycoll_wt_before, body_anycoll_wt_before);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_anycoll_wt_form_before, body_anycoll_wt_form_before);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_anycoll_wt_distance, body_anycoll_wt_distance);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_anycoll_wt_offset, body_anycoll_wt_offset);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_anycoll_wt_offset_limited, body_anycoll_wt_offset_limited);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_any_coll_init, body_any_coll_init);

#[cfg(target_arch = "x86_64")]
fn any_index_eq_wt() -> usize {
    build_wt("SQ", any_index_meta() as usize, &[("_$sSQ2eeoiySbx_xtFZTq", crate::swift_entry_addr!(obuntu_aot_any_index_eq))])
}

#[cfg(target_arch = "x86_64")]
fn any_index_cmp_wt() -> usize {
    build_wt(
        "SL",
        any_index_meta() as usize,
        &[
            ("_$sSLSQTb", any_index_eq_wt()),
            ("_$sSL1loiySbx_xtFZTq", crate::swift_entry_addr!(obuntu_aot_any_index_lt)),
            ("_$sSL2leoiySbx_xtFZTq", crate::swift_entry_addr!(obuntu_aot_any_index_le)),
            ("_$sSL2geoiySbx_xtFZTq", crate::swift_entry_addr!(obuntu_aot_any_index_ge)),
            ("_$sSL1goiySbx_xtFZTq", crate::swift_entry_addr!(obuntu_aot_any_index_gt)),
        ],
    )
}

#[cfg(target_arch = "x86_64")]
fn any_coll_wt(key: &'static str, coll_meta: usize) -> usize {
    let t = elem_of(coll_meta);
    let _ = int_comparable_wt();
    match key {
        "ST" => {
            let iter = gtype::instantiate(descriptors()[1], &[t as u64]) as usize;
            build_wt(
                "ST",
                coll_meta,
                &[
                    ("_$s7ElementSTTl", t),
                    ("_$s8IteratorSTTl", iter),
                    ("_$sST8IteratorST_StTn", any_iter_st_wt(iter)),
                    ("_$sST12makeIterator0B0QzyFTq", crate::swift_entry_addr!(obuntu_aot_anycoll_wt_make_iter)),
                    ("_$sST19underestimatedCountSivgTq", crate::swift_entry_addr!(obuntu_aot_anycoll_wt_count)),
                ],
            )
        }
        "Sl" => build_wt(
            "Sl",
            coll_meta,
            &[
                ("_$sSlSTTb", any_coll_wt("ST", coll_meta)),
                ("_$s5IndexSlTl", any_index_meta() as usize),
                ("_$sSl5IndexSl_SLTn", any_index_cmp_wt()),
                ("_$sSl10startIndex0B0QzvgTq", crate::swift_entry_addr!(obuntu_aot_anycoll_wt_start)),
                ("_$sSl8endIndex0B0QzvgTq", crate::swift_entry_addr!(obuntu_aot_anycoll_wt_end)),
                ("_$sSly7ElementQz5IndexQzcirTq", crate::swift_entry_addr!(obuntu_aot_anycoll_wt_read)),
                ("_$sSl7isEmptySbvgTq", crate::swift_entry_addr!(obuntu_aot_anycoll_wt_is_empty)),
                ("_$sSl5countSivgTq", crate::swift_entry_addr!(obuntu_aot_anycoll_wt_count)),
                ("_$sSl5index5after5IndexQzAD_tFTq", crate::swift_entry_addr!(obuntu_aot_anycoll_wt_after)),
                ("_$sSl9formIndex5aftery0B0Qzz_tFTq", crate::swift_entry_addr!(obuntu_aot_anycoll_wt_form_after)),
                ("_$sSl8distance4from2toSi5IndexQz_AEtFTq", crate::swift_entry_addr!(obuntu_aot_anycoll_wt_distance)),
                ("_$sSl5index_8offsetBy5IndexQzAD_SitFTq", crate::swift_entry_addr!(obuntu_aot_anycoll_wt_offset)),
                ("_$sSl5index_8offsetBy07limitedC05IndexQzSgAE_SiAEtFTq", crate::swift_entry_addr!(obuntu_aot_anycoll_wt_offset_limited)),
            ],
        ),
        "SK" => build_wt(
            "SK",
            coll_meta,
            &[
                ("_$sSKSlTb", any_coll_wt("Sl", coll_meta)),
                ("_$sSK5index6before5IndexQzAD_tFTq", crate::swift_entry_addr!(obuntu_aot_anycoll_wt_before)),
                ("_$sSK9formIndex6beforey0B0Qzz_tFTq", crate::swift_entry_addr!(obuntu_aot_anycoll_wt_form_before)),
            ],
        ),
        _ => build_wt(
            "Sk",
            coll_meta,
            &[
                ("_$sSkSKTb", any_coll_wt("SK", coll_meta)),
                ("_$sSk8distance4from2toSi5IndexQz_AEtFTq", crate::swift_entry_addr!(obuntu_aot_anycoll_wt_distance)),
                ("_$sSk5index_8offsetBy5IndexQzAD_SitFTq", crate::swift_entry_addr!(obuntu_aot_anycoll_wt_offset)),
                ("_$sSk5index_8offsetBy07limitedC05IndexQzSgAE_SiAEtFTq", crate::swift_entry_addr!(obuntu_aot_anycoll_wt_offset_limited)),
            ],
        ),
    }
}

fn elem_of(meta: usize) -> usize {
    unsafe { *((meta + 16) as *const usize) }
}

#[cfg(target_arch = "x86_64")]
fn any_iter_st_wt(iter_meta: usize) -> usize {
    let t = elem_of(iter_meta);
    build_wt(
        "St",
        iter_meta,
        &[
            ("_$s7ElementStTl", t),
            ("_$sSt4next7ElementQzSgyFTq", crate::swift_entry_addr!(obuntu_aot_any_iter_wt_next)),
        ],
    )
}

#[cfg(target_arch = "x86_64")]
fn any_iter_seq_wt(iter_meta: usize) -> usize {
    let t = elem_of(iter_meta);
    build_wt(
        "ST",
        iter_meta,
        &[
            ("_$s7ElementSTTl", t),
            ("_$s8IteratorSTTl", iter_meta),
            ("_$sST8IteratorST_StTn", any_iter_st_wt(iter_meta)),
            ("_$sST12makeIterator0B0QzyFTq", crate::swift_entry_addr!(obuntu_aot_any_iter_wt_make_iter)),
            ("_$sST19underestimatedCountSivgTq", crate::swift_entry_addr!(obuntu_aot_any_zero)),
        ],
    )
}

#[cfg(target_arch = "x86_64")]
fn any_seq_wt(seq_meta: usize) -> usize {
    let t = elem_of(seq_meta);
    let iter_meta = gtype::instantiate(descriptors()[1], &[t as u64]) as usize;
    build_wt(
        "ST",
        seq_meta,
        &[
            ("_$s7ElementSTTl", t),
            ("_$s8IteratorSTTl", iter_meta),
            ("_$sST8IteratorST_StTn", any_iter_st_wt(iter_meta)),
            ("_$sST12makeIterator0B0QzyFTq", crate::swift_entry_addr!(obuntu_aot_any_seq_wt_make_iter)),
            ("_$sST19underestimatedCountSivgTq", crate::swift_entry_addr!(obuntu_aot_any_seq_wt_underestimated)),
        ],
    )
}

#[derive(Clone, Copy)]
enum AnyConf {
    AnySeqST,
    AnyIterSt,
    AnyIterST,
    AnyColl(&'static str),
}

fn conf_map() -> &'static Mutex<HashMap<usize, AnyConf>> {
    static M: OnceLock<Mutex<HashMap<usize, AnyConf>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

#[cfg(target_arch = "x86_64")]
fn provide_conformance(conf: usize, meta: usize) -> Option<usize> {
    let kind = *conf_map().lock().unwrap().get(&conf)?;
    Some(match kind {
        AnyConf::AnySeqST => any_seq_wt(meta),
        AnyConf::AnyIterSt => any_iter_st_wt(meta),
        AnyConf::AnyIterST => any_iter_seq_wt(meta),
        AnyConf::AnyColl(k) => any_coll_wt(k, meta),
    })
}

#[cfg(target_arch = "x86_64")]
fn lookup(meta: usize, proto: usize) -> Option<usize> {
    if meta == any_index_meta() as usize {
        if proto == protocol("SQ") as usize {
            return Some(any_index_eq_wt());
        }
        if proto == protocol("SL") as usize {
            return Some(any_index_cmp_wt());
        }
        return None;
    }
    let desc = swift_getTypeContextDescriptor(meta as *const c_void) as u64;
    if desc == 0 {
        return None;
    }
    let [any_seq, any_iter, any_coll, any_rac] = descriptors();
    if desc == any_seq && proto == protocol("ST") as usize {
        return Some(any_seq_wt(meta));
    }
    if desc == any_iter {
        if proto == protocol("St") as usize {
            return Some(any_iter_st_wt(meta));
        }
        if proto == protocol("ST") as usize {
            return Some(any_iter_seq_wt(meta));
        }
    }
    if desc == any_coll || desc == any_rac {
        for k in ["ST", "Sl", "SK", "Sk"] {
            if proto == protocol(k) as usize {
                return Some(any_coll_wt(k, meta));
            }
        }
    }
    None
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    let [any_seq, any_iter, any_coll, any_rac] = descriptors();
    let idx_meta = any_index_meta() as usize;
    syms.extend([
        ("_$ss11AnySequenceVMn", any_seq as usize),
        ("_$ss11AnySequenceVMa", any_seq_accessor as *const () as usize),
        ("_$ss11AnyIteratorVMn", any_iter as usize),
        ("_$ss11AnyIteratorVMa", any_iter_accessor as *const () as usize),
        ("_$ss13AnyCollectionVMn", any_coll as usize),
        ("_$ss13AnyCollectionVMa", any_coll_accessor as *const () as usize),
        ("_$ss25AnyRandomAccessCollectionVMn", any_rac as usize),
        ("_$ss25AnyRandomAccessCollectionVMa", any_rac_accessor as *const () as usize),
        ("_$ss8AnyIndexVMa", any_index_accessor as *const () as usize),
        ("_$ss8AnyIndexVN", idx_meta - 8),
    ]);
    #[cfg(target_arch = "x86_64")]
    {
        use crate::swift_entry_addr as addr;
        syms.extend([
            ("_$ss11AnySequenceVyAByxGqd__c7ElementQyd__RszSTRd__lufC", addr!(obuntu_aot_any_seq_init)),
            ("_$ss11AnySequenceV12makeIterators0aD0VyxGyF", addr!(obuntu_aot_any_seq_make_iter_direct)),
            ("_$ss11AnyIteratorVyAByxGqd__c7ElementQyd__RszStRd__lufC", addr!(obuntu_aot_any_iter_init)),
            ("_$ss13AnyCollectionVyAByxGqd__c7ElementQyd__RszSlRd__lufC", addr!(obuntu_aot_any_coll_init)),
            ("_$ss15_AnySequenceBoxC13_makeIterators0aE0VyxGyFTj", addr!(obuntu_aot_anyseq_box_make_iter)),
            ("_$ss15_AnySequenceBoxC20_underestimatedCountSivgTj", addr!(obuntu_aot_anyseq_box_underestimated)),
            ("_$ss15_AnySequenceBoxC23__copyToContiguousArrays0fG0VyxGyFTj", addr!(obuntu_aot_anyseq_box_copy_contiguous)),
            ("_$ss17_AnyCollectionBoxC6_countSivgTj", addr!(obuntu_aot_anycoll_box_count)),
            ("_$ss17_AnyCollectionBoxCyxs01_a5IndexC0_pcigTj", addr!(obuntu_aot_anycoll_box_subscript)),
            ("_$ss19_AnyIteratorBoxBaseC4nextxSgyFTj", addr!(obuntu_aot_anyiter_box_next)),
            ("_$ss12_AnyIndexBoxP7_typeIDSOvgTj", addr!(obuntu_aot_any_index_type_id)),
            ("_$ss12_AnyIndexBoxP8_isEqual2toSbsAA_p_tFTj", addr!(obuntu_aot_any_index_is_equal)),
            ("_$ss8AnyIndexVSQsWP", any_index_eq_wt()),
            ("_$ss8AnyIndexVSLsWP", any_index_cmp_wt()),
        ]);
        for (sym, proto_key, kind) in [
            ("_$ss11AnySequenceVyxGSTsMc", "ST", AnyConf::AnySeqST),
            ("_$ss11AnyIteratorVyxGStsMc", "St", AnyConf::AnyIterSt),
            ("_$ss11AnyIteratorVyxGSTsMc", "ST", AnyConf::AnyIterST),
            ("_$ss13AnyCollectionVyxGSTsMc", "ST", AnyConf::AnyColl("ST")),
            ("_$ss13AnyCollectionVyxGSlsMc", "Sl", AnyConf::AnyColl("Sl")),
            ("_$ss25AnyRandomAccessCollectionVyxGSTsMc", "ST", AnyConf::AnyColl("ST")),
            ("_$ss25AnyRandomAccessCollectionVyxGSlsMc", "Sl", AnyConf::AnyColl("Sl")),
            ("_$ss25AnyRandomAccessCollectionVyxGSKsMc", "SK", AnyConf::AnyColl("SK")),
            ("_$ss25AnyRandomAccessCollectionVyxGSksMc", "Sk", AnyConf::AnyColl("Sk")),
        ] {
            let desc = Box::leak(Box::new([protocol(proto_key) as usize, 0usize])).as_ptr() as usize;
            conf_map().lock().unwrap().insert(desc, kind);
            register_host_conformance(desc, provide_conformance);
            syms.insert(sym, desc);
        }
        register_host_conformance_lookup(lookup);
    }
    let _ = metadata_stride;
}

#[cfg(all(test, target_arch = "x86_64"))]
mod tests {
    use super::*;
    use crate::combine::tests::symbols;
    use crate::metadata::{lookup_known_mangled_type, swift_conformsToProtocol};

    #[test]
    fn any_sequence_wraps_collection_of_one_and_iterates_and_copies() {
        let syms = symbols();
        let int_ty = lookup_known_mangled_type("Si").unwrap() as u64;
        let coo_meta = gtype::instantiate(crate::stdlib_collections::collection_of_one_descriptors()[0], &[int_ty]);
        let coo_seq_wt = swift_conformsToProtocol(coo_meta as *const c_void, protocol("ST") as *const c_void) as u64;
        assert_ne!(coo_seq_wt, 0);

        let mut coo: u64 = 99;
        let any_seq = call(
            syms["_$ss11AnySequenceVyAByxGqd__c7ElementQyd__RszSTRd__lufC"] as u64,
            0,
            0,
            &[&mut coo as *mut u64 as u64, int_ty, coo_meta, coo_seq_wt],
        )
        .ints[0];
        assert_ne!(any_seq, 0);

        // __copyToContiguousArray produces a 1-element native array with [99]
        let arr = call(syms["_$ss15_AnySequenceBoxC23__copyToContiguousArrays0fG0VyxGyFTj"] as u64, any_seq, 0, &[]).ints[0];
        assert_eq!(rd64(arr + 16), 1);
        assert_eq!(rd64(arr + 32), 99);

        // Sequence conformance -> makeIterator -> next yields .some(99), then .none
        let any_seq_meta = any_seq_accessor(0, int_ty as usize).value as u64;
        let any_seq_wt = swift_conformsToProtocol(any_seq_meta as *const c_void, protocol("ST") as *const c_void) as u64;
        assert_ne!(any_seq_wt, 0);
        let mut iter_box: u64 = 0;
        let make_fn = rd64(any_seq_wt + 8 * slot("_$sST12makeIterator0B0QzyFTq") as u64);
        call(make_fn, &any_seq as *const u64 as u64, &mut iter_box as *mut u64 as u64, &[any_seq_meta, any_seq_wt]);
        assert_ne!(iter_box, 0);

        let mut opt1 = [0u8; 16];
        call(syms["_$ss19_AnyIteratorBoxBaseC4nextxSgyFTj"] as u64, iter_box, opt1.as_mut_ptr() as u64, &[]);
        assert_eq!(u64::from_ne_bytes(opt1[0..8].try_into().unwrap()), 99);
        assert_eq!(opt1[8], 0);

        let mut opt2 = [0u8; 16];
        call(syms["_$ss19_AnyIteratorBoxBaseC4nextxSgyFTj"] as u64, iter_box, opt2.as_mut_ptr() as u64, &[]);
        assert_eq!(opt2[8], 1);

        swift_release(iter_box as *mut SwiftHeapObject);
        swift_release(any_seq as *mut SwiftHeapObject);
    }
}
