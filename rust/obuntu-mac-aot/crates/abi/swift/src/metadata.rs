//! Swift 5/6 Type Metadata, Value Witness Tables, generic/enum instantiation, tuples,
//! functions, existentials, opaque types, protocol conformances, and ObjC interop.

pub use crate::cast::{
    swift_copyKeyPathTrivialIndices, swift_dynamicCast, swift_dynamicCastClass,
    swift_dynamicCastClassUnconditional, swift_dynamicCastForeignClass, swift_dynamicCastMetatype,
    swift_dynamicCastMetatypeUnconditional, swift_dynamicCastObjCClass,
    swift_dynamicCastObjCClassUnconditional, swift_dynamicCastObjCProtocolConditional,
    swift_dynamicCastObjCProtocolUnconditional, swift_dynamicCastUnknownClass,
    swift_dynamicCastUnknownClassUnconditional, swift_getDynamicType, swift_getKeyPath,
};
pub use crate::concurrency::{
    swift_task_alloc, swift_task_dealloc, swift_task_enqueueGlobal, swift_task_getCurrent,
};

use obuntu_abi_objc::macho_init::canonical_objc_class;
use obuntu_abi_objc::runtime::{
    class_getInstanceSize, is_known_objc_class, is_objc_instance, object_getClass, ObjcClass,
};
use std::collections::{HashMap, HashSet};
use std::ffi::{c_char, c_void};
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

// --- Swift 5/6 Metadata Kind Constants ---

pub const KIND_CLASS: usize = 0x0;
pub const KIND_STRUCT: usize = 0x200;
pub const KIND_ENUM: usize = 0x201;
pub const KIND_OPTIONAL: usize = 0x202;
pub const KIND_FOREIGN_CLASS: usize = 0x203;
pub const KIND_OPAQUE: usize = 0x300;
pub const KIND_TUPLE: usize = 0x301;
pub const KIND_FUNCTION: usize = 0x302;
pub const KIND_EXISTENTIAL: usize = 0x303;
pub const KIND_METATYPE: usize = 0x304;
pub const KIND_OBJC_CLASS_WRAPPER: usize = 0x305;
pub const KIND_EXISTENTIAL_METATYPE: usize = 0x306;

/// Swift 5/6 Value Witness Table layout (placed at `metadata - 8`).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct ValueWitnessTable {
    pub initialize_buffer_with_copy_of_buffer:
        extern "C" fn(*mut c_void, *mut c_void, *const c_void) -> *mut c_void,
    pub destroy: extern "C" fn(*mut c_void, *const c_void),
    pub initialize_with_copy: extern "C" fn(*mut c_void, *mut c_void, *const c_void) -> *mut c_void,
    pub assign_with_copy: extern "C" fn(*mut c_void, *mut c_void, *const c_void) -> *mut c_void,
    pub initialize_with_take: extern "C" fn(*mut c_void, *mut c_void, *const c_void) -> *mut c_void,
    pub assign_with_take: extern "C" fn(*mut c_void, *mut c_void, *const c_void) -> *mut c_void,
    pub get_enum_tag_single_payload: extern "C" fn(*const c_void, u32, *const c_void) -> u32,
    pub store_enum_tag_single_payload: extern "C" fn(*mut c_void, u32, u32, *const c_void),
    pub size: usize,
    pub stride: usize,
    pub flags: u32,
    pub extra_inhabitant_count: u32,
    // Swift 5/6 EnumValueWitnessTable extension (+0x58, +0x60, +0x68)
    pub get_enum_tag: extern "C" fn(*const c_void, *const c_void) -> u32,
    pub destructive_project_enum_data: extern "C" fn(*mut c_void, *const c_void),
    pub destructive_inject_enum_tag: extern "C" fn(*mut c_void, u32, *const c_void),
}

/// Tail of a ValueWitnessTable passed to `swift_initEnumMetadata*` (`TypeLayout`).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct TypeLayout {
    pub size: usize,
    pub stride: usize,
    pub flags: u32,
    pub extra_inhabitant_count: u32,
}

#[repr(C)]
pub struct FullTypeMetadata {
    pub vwt: *const ValueWitnessTable,
    pub kind: usize,
    pub descriptor: *const c_void,
    pub arg0: usize,
    pub arg1: usize,
    pub arg2: usize,
    pub arg3: usize,
}

/// Compact nominal type descriptor (`*Mn`) for stdlib and overlay types.
#[repr(C)]
pub struct NominalTypeDescriptor {
    pub flags: u32,
    pub parent: i32,
    pub name_offset: i32,
    pub access_fn_offset: i32,
    pub fields_offset: i32,
    pub num_fields: u32,
    pub field_offset_vector_offset: u32,
    pub name_ptr: *const c_char,
}

/// Compact protocol descriptor (`*Mp`) for stdlib and overlay protocols.
#[repr(C)]
pub struct ProtocolDescriptor {
    pub flags: u32,
    pub parent: i32,
    pub name_offset: i32,
    pub num_requirements_in_signature: u32,
    pub num_requirements: u32,
    pub associated_type_names_offset: i32,
    pub name_ptr: *const c_char,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MetadataResponse {
    pub value: *const c_void,
    pub state: usize,
}

#[derive(Clone, Copy)]
struct EnumLayoutInfo {
    payload_size: usize,
    num_payload_cases: u32,
    tag_bytes: usize,
}

extern "C" fn pod_destroy(_val: *mut c_void, _meta: *const c_void) {}

extern "C" fn pod_copy(dst: *mut c_void, src: *mut c_void, meta: *const c_void) -> *mut c_void {
    let sz = metadata_size(meta);
    if !dst.is_null() && !src.is_null() && sz > 0 {
        unsafe {
            std::ptr::copy_nonoverlapping(src as *const u8, dst as *mut u8, sz);
        }
    }
    dst
}

/// Swift 5 `ValueWitness::initializeBufferWithCopyOfBuffer` for POD / generic value types:
/// copies up to 24 bytes inline when `!IsNonInline`, or retains and copies the 8-byte `HeapObject*`
/// box pointer and returns its aligned payload address when `IsNonInline`.
extern "C" fn pod_init_buf_copy(
    dst_buf: *mut c_void,
    src_buf: *mut c_void,
    meta: *const c_void,
) -> *mut c_void {
    if dst_buf.is_null() || src_buf.is_null() {
        return dst_buf;
    }
    if metadata_is_non_inline(meta) {
        let boxed = unsafe { *(src_buf as *const *mut crate::heap::SwiftHeapObject) };
        crate::heap::swift_retain(boxed);
        unsafe {
            *(dst_buf as *mut *mut crate::heap::SwiftHeapObject) = boxed;
        }
        if boxed.is_null() {
            return std::ptr::null_mut();
        }
        let align_mask = metadata_align(meta).saturating_sub(1).min(4095);
        let payload_off = (16 + align_mask) & !align_mask;
        return unsafe { (boxed as *mut u8).add(payload_off) as *mut c_void };
    }
    let sz = metadata_size(meta).min(24);
    if sz > 0 {
        unsafe {
            std::ptr::copy_nonoverlapping(src_buf as *const u8, dst_buf as *mut u8, sz);
        }
    }
    dst_buf
}

extern "C" fn pod_get_enum_tag(val: *const c_void, empty: u32, meta: *const c_void) -> u32 {
    swift_getEnumTagSinglePayloadGeneric(val, empty, meta, Some(pod_xi_get))
}

/// Spare values of trivial types: one-byte types use the values above their cases (`Bool`:
/// 2, 3, ...); pointers use the invalid addresses from null up.
extern "C" fn pod_xi_get(val: *const c_void, num_empty: u32, meta: *const c_void) -> u32 {
    let size = metadata_size(meta);
    let xi = metadata_extra_inhabitants(meta);
    let index = match size {
        1 => (unsafe { *(val as *const u8) } as u32).checked_sub(256 - xi.min(255)),
        2..=7 => None,
        _ => Some(unsafe { *(val as *const usize) }).filter(|&w| w < 0x1000).map(|w| w as u32),
    };
    match index {
        Some(i) if i < num_empty.min(xi) => i + 1,
        _ => 0,
    }
}

extern "C" fn pod_xi_store(val: *mut c_void, which: u32, _num_empty: u32, meta: *const c_void) {
    if which == 0 {
        return;
    }
    let size = metadata_size(meta);
    if size == 1 {
        let xi = metadata_extra_inhabitants(meta).min(255);
        unsafe { *(val as *mut u8) = (256 - xi + which - 1) as u8 };
    } else if size >= 8 {
        unsafe {
            std::ptr::write_bytes(val as *mut u8, 0, size);
            *(val as *mut usize) = which as usize - 1;
        }
    }
}

extern "C" fn pod_store_enum_tag(val: *mut c_void, tag: u32, empty: u32, meta: *const c_void) {
    swift_storeEnumTagSinglePayloadGeneric(val, tag, empty, meta, Some(pod_xi_store));
}

extern "C" fn pod_enum_get_tag(val: *const c_void, meta: *const c_void) -> u32 {
    if val.is_null() {
        return 0;
    }
    let sz = metadata_size(meta);
    unsafe {
        match sz {
            0 => 0,
            1 => *(val as *const u8) as u32,
            2..=3 => *(val as *const u16) as u32,
            _ => *(val as *const u32),
        }
    }
}

extern "C" fn pod_enum_project_data(_val: *mut c_void, _meta: *const c_void) {}

extern "C" fn pod_enum_inject_tag(val: *mut c_void, tag: u32, meta: *const c_void) {
    if val.is_null() {
        return;
    }
    let sz = metadata_size(meta);
    unsafe {
        match sz {
            0 => {}
            1 => *(val as *mut u8) = tag as u8,
            2..=3 => *(val as *mut u16) = tag as u16,
            _ => *(val as *mut u32) = tag,
        }
    }
}

pub fn make_pod_vwt_with_xi(size: usize, align: usize, extra_inhabitants: u32) -> *const ValueWitnessTable {
    let a = align.max(1);
    let stride = if size == 0 { 1 } else { (size + a - 1) & !(a - 1) };
    let non_inline = if size > 24 || a > 8 { 0x0002_0000 } else { 0 };
    let flags = ((a - 1) as u32) | non_inline; // POD, bitwise-takable, IsNonInline when >24B or >8B align
    Box::into_raw(Box::new(ValueWitnessTable {
        initialize_buffer_with_copy_of_buffer: pod_init_buf_copy,
        destroy: pod_destroy,
        initialize_with_copy: pod_copy,
        assign_with_copy: pod_copy,
        initialize_with_take: pod_copy,
        assign_with_take: pod_copy,
        get_enum_tag_single_payload: pod_get_enum_tag,
        store_enum_tag_single_payload: pod_store_enum_tag,
        size,
        stride,
        flags,
        extra_inhabitant_count: extra_inhabitants,
        get_enum_tag: pod_enum_get_tag,
        destructive_project_enum_data: pod_enum_project_data,
        destructive_inject_enum_tag: pod_enum_inject_tag,
    }))
}

pub(crate) fn pod_copy_fn_addr() -> usize {
    pod_copy as *const () as usize
}

pub(crate) fn pod_destroy_fn_addr() -> usize {
    pod_destroy as *const () as usize
}

pub(crate) fn pod_init_buf_copy_fn(
) -> extern "C" fn(*mut c_void, *mut c_void, *const c_void) -> *mut c_void {
    pod_init_buf_copy
}

/// `(getEnumTag, destructiveProjectEnumData, destructiveInjectEnumTag)` for non-enum types.
pub(crate) fn pod_enum_witnesses() -> (
    extern "C" fn(*const c_void, *const c_void) -> u32,
    extern "C" fn(*mut c_void, *const c_void),
    extern "C" fn(*mut c_void, u32, *const c_void),
) {
    (pod_enum_get_tag, pod_enum_project_data, pod_enum_inject_tag)
}

pub fn make_pod_vwt(size: usize, align: usize) -> *const ValueWitnessTable {
    make_pod_vwt_with_xi(size, align, 0)
}

// --- Real Opaque & Class-Constrained Existential Value Witnesses ---

extern "C" fn opaque_ex_get_enum_tag(
    val: *const c_void,
    empty_cases: u32,
    _meta: *const c_void,
) -> u32 {
    if val.is_null() {
        return if empty_cases > 0 { 1 } else { 0 };
    }
    if empty_cases == 0 {
        return 0;
    }
    // Opaque existential `[val0, val1, val2, type_meta (+24), wt0...]` uses null `type_meta` at +24
    // as its extra inhabitant (`Optional<any P>.none` == `*(val + 24) == 0`).
    let ty = unsafe { *((val as *const usize).add(3)) };
    if ty == 0 { 1 } else { 0 }
}

extern "C" fn opaque_ex_store_enum_tag(
    val: *mut c_void,
    which_case: u32,
    empty_cases: u32,
    meta: *const c_void,
) {
    if val.is_null() || empty_cases == 0 {
        return;
    }
    if which_case != 0 {
        let sz = metadata_size(meta).max(32);
        unsafe {
            std::ptr::write_bytes(val as *mut u8, 0, sz);
        }
    }
}

extern "C" fn opaque_ex_destroy(val: *mut c_void, _ex_meta: *const c_void) {
    if val.is_null() {
        return;
    }
    let inner_ty = unsafe { *((val as *const usize).add(3)) as *const c_void };
    if !is_valid_user_ptr(inner_ty as usize, 8) {
        return;
    }
    if metadata_is_non_inline(inner_ty) {
        let boxed = unsafe { *(val as *const *mut crate::heap::SwiftHeapObject) };
        crate::heap::swift_release(boxed);
    } else {
        let vwt = metadata_vwt(inner_ty);
        if !vwt.is_null() {
            let destroy_fn = unsafe { (*vwt).destroy as usize };
            if destroy_fn != 0 && destroy_fn != pod_destroy as *const () as usize {
                let _ = invoke_generic_callback(destroy_fn, val as usize, inner_ty as usize, 0);
            }
        }
    }
}

extern "C" fn opaque_ex_init_copy(
    dst: *mut c_void,
    src: *mut c_void,
    ex_meta: *const c_void,
) -> *mut c_void {
    if dst.is_null() || src.is_null() {
        return dst;
    }
    let sz = metadata_size(ex_meta).max(32);
    let inner_ty = unsafe { *((src as *const usize).add(3)) as *const c_void };
    if !is_valid_user_ptr(inner_ty as usize, 8) {
        unsafe {
            std::ptr::copy_nonoverlapping(src as *const u8, dst as *mut u8, sz);
        }
        return dst;
    }
    // Copy metadata (+24) and all witness table words (+32..sz)
    unsafe {
        std::ptr::copy_nonoverlapping(
            (src as *const u8).add(24),
            (dst as *mut u8).add(24),
            sz.saturating_sub(24),
        );
    }
    if metadata_is_non_inline(inner_ty) {
        let boxed = unsafe { *(src as *const *mut crate::heap::SwiftHeapObject) };
        crate::heap::swift_retain(boxed);
        unsafe {
            *(dst as *mut *mut crate::heap::SwiftHeapObject) = boxed;
            *((dst as *mut usize).add(1)) = 0;
            *((dst as *mut usize).add(2)) = 0;
        }
    } else {
        let vwt = metadata_vwt(inner_ty);
        let mut copied = false;
        if !vwt.is_null() {
            let copy_fn = unsafe { (*vwt).initialize_with_copy as usize };
            if copy_fn != 0
                && copy_fn != pod_copy as *const () as usize
                && invoke_generic_callback(copy_fn, dst as usize, src as usize, inner_ty as usize)
                    .is_some()
            {
                copied = true;
            }
        }
        if !copied {
            unsafe {
                std::ptr::copy_nonoverlapping(src as *const u8, dst as *mut u8, 24);
            }
        }
    }
    dst
}

extern "C" fn opaque_ex_init_take(
    dst: *mut c_void,
    src: *mut c_void,
    ex_meta: *const c_void,
) -> *mut c_void {
    if dst.is_null() || src.is_null() {
        return dst;
    }
    let sz = metadata_size(ex_meta).max(32);
    unsafe {
        std::ptr::copy_nonoverlapping(src as *const u8, dst as *mut u8, sz);
    }
    dst
}

extern "C" fn opaque_ex_assign_copy(
    dst: *mut c_void,
    src: *mut c_void,
    ex_meta: *const c_void,
) -> *mut c_void {
    if dst == src || dst.is_null() || src.is_null() {
        return dst;
    }
    opaque_ex_destroy(dst, ex_meta);
    opaque_ex_init_copy(dst, src, ex_meta)
}

extern "C" fn opaque_ex_assign_take(
    dst: *mut c_void,
    src: *mut c_void,
    ex_meta: *const c_void,
) -> *mut c_void {
    if dst == src || dst.is_null() || src.is_null() {
        return dst;
    }
    opaque_ex_destroy(dst, ex_meta);
    opaque_ex_init_take(dst, src, ex_meta)
}

extern "C" fn opaque_ex_init_buf_copy(
    dst_buf: *mut c_void,
    src_buf: *mut c_void,
    ex_meta: *const c_void,
) -> *mut c_void {
    if dst_buf.is_null() || src_buf.is_null() {
        return dst_buf;
    }
    let boxed = unsafe { *(src_buf as *const *mut crate::heap::SwiftHeapObject) };
    crate::heap::swift_retain(boxed);
    unsafe {
        *(dst_buf as *mut *mut crate::heap::SwiftHeapObject) = boxed;
    }
    if boxed.is_null() {
        return std::ptr::null_mut();
    }
    let align_mask = metadata_align(ex_meta).saturating_sub(1);
    let payload_off = (16 + align_mask) & !align_mask;
    unsafe { (boxed as *mut u8).add(payload_off) as *mut c_void }
}

extern "C" fn class_ex_get_enum_tag(
    val: *const c_void,
    empty_cases: u32,
    _meta: *const c_void,
) -> u32 {
    if val.is_null() {
        return if empty_cases > 0 { 1 } else { 0 };
    }
    crate::value_witness::reference_tag(unsafe { *(val as *const usize) }, empty_cases)
}

extern "C" fn class_ex_store_enum_tag(
    val: *mut c_void,
    which_case: u32,
    empty_cases: u32,
    _meta: *const c_void,
) {
    if !val.is_null() && empty_cases > 0 && which_case != 0 {
        unsafe {
            *(val as *mut usize) = crate::value_witness::reference_word_for_tag(which_case);
        }
    }
}

extern "C" fn class_ex_destroy(val: *mut c_void, _ex_meta: *const c_void) {
    if val.is_null() {
        return;
    }
    let obj = unsafe { *(val as *const *mut crate::heap::SwiftHeapObject) };
    crate::heap::swift_release(obj);
}

extern "C" fn class_ex_init_copy(
    dst: *mut c_void,
    src: *mut c_void,
    ex_meta: *const c_void,
) -> *mut c_void {
    if dst.is_null() || src.is_null() {
        return dst;
    }
    let sz = metadata_size(ex_meta).max(8);
    unsafe {
        std::ptr::copy_nonoverlapping(src as *const u8, dst as *mut u8, sz);
    }
    let obj = unsafe { *(src as *const *mut crate::heap::SwiftHeapObject) };
    crate::heap::swift_retain(obj);
    dst
}

extern "C" fn class_ex_assign_copy(
    dst: *mut c_void,
    src: *mut c_void,
    ex_meta: *const c_void,
) -> *mut c_void {
    if dst == src || dst.is_null() || src.is_null() {
        return dst;
    }
    class_ex_destroy(dst, ex_meta);
    class_ex_init_copy(dst, src, ex_meta)
}

extern "C" fn class_ex_init_take(
    dst: *mut c_void,
    src: *mut c_void,
    ex_meta: *const c_void,
) -> *mut c_void {
    if dst.is_null() || src.is_null() {
        return dst;
    }
    let sz = metadata_size(ex_meta).max(8);
    unsafe {
        std::ptr::copy_nonoverlapping(src as *const u8, dst as *mut u8, sz);
    }
    dst
}

extern "C" fn class_ex_assign_take(
    dst: *mut c_void,
    src: *mut c_void,
    ex_meta: *const c_void,
) -> *mut c_void {
    if dst == src || dst.is_null() || src.is_null() {
        return dst;
    }
    class_ex_destroy(dst, ex_meta);
    class_ex_init_take(dst, src, ex_meta)
}

pub fn make_opaque_existential_vwt(size: usize) -> *const ValueWitnessTable {
    let sz = size.max(32);
    let flags: u32 = 7 | 0x0001_0000 | 0x0002_0000; // align=8, IsNonPOD, IsNonInline
    Box::into_raw(Box::new(ValueWitnessTable {
        initialize_buffer_with_copy_of_buffer: opaque_ex_init_buf_copy,
        destroy: opaque_ex_destroy,
        initialize_with_copy: opaque_ex_init_copy,
        assign_with_copy: opaque_ex_assign_copy,
        initialize_with_take: opaque_ex_init_take,
        assign_with_take: opaque_ex_assign_take,
        get_enum_tag_single_payload: opaque_ex_get_enum_tag,
        store_enum_tag_single_payload: opaque_ex_store_enum_tag,
        size: sz,
        stride: sz,
        flags,
        extra_inhabitant_count: 0x7fff_ffff,
        get_enum_tag: pod_enum_get_tag,
        destructive_project_enum_data: pod_enum_project_data,
        destructive_inject_enum_tag: pod_enum_inject_tag,
    }))
}

pub fn make_class_existential_vwt(size: usize) -> *const ValueWitnessTable {
    let sz = size.max(8);
    let non_inline = if sz > 24 { 0x0002_0000 } else { 0 };
    let flags: u32 = 7 | 0x0001_0000 | non_inline;
    Box::into_raw(Box::new(ValueWitnessTable {
        initialize_buffer_with_copy_of_buffer: if sz > 24 {
            opaque_ex_init_buf_copy
        } else {
            class_ex_init_copy
        },
        destroy: class_ex_destroy,
        initialize_with_copy: class_ex_init_copy,
        assign_with_copy: class_ex_assign_copy,
        initialize_with_take: class_ex_init_take,
        assign_with_take: class_ex_assign_take,
        get_enum_tag_single_payload: class_ex_get_enum_tag,
        store_enum_tag_single_payload: class_ex_store_enum_tag,
        size: sz,
        stride: sz,
        flags,
        extra_inhabitant_count: 0x7fff_ffff,
        get_enum_tag: pod_enum_get_tag,
        destructive_project_enum_data: pod_enum_project_data,
        destructive_inject_enum_tag: pod_enum_inject_tag,
    }))
}

// --- Real Optional<T> Value Witnesses (delegating to T's VWT on `.some`) ---

#[inline]
pub(crate) fn optional_elem_meta(opt_meta: *const c_void) -> *const c_void {
    if !is_valid_user_ptr(opt_meta as usize, 8) {
        return std::ptr::null();
    }
    let elem = unsafe { *((opt_meta as *const usize).add(2)) };
    if is_valid_user_ptr(elem, 8) {
        elem as *const c_void
    } else {
        std::ptr::null()
    }
}

/// Returns `true` if `val` holds `Optional<T>.none` (tag != 0), `false` for `.some(T)` (tag == 0).
pub(crate) fn optional_is_none(val: *const c_void, elem_meta: *const c_void) -> bool {
    if val.is_null() || elem_meta.is_null() {
        return true;
    }
    let elem_vwt = metadata_vwt(elem_meta);
    if elem_vwt.is_null() {
        return false;
    }
    value_enum_tag_single_payload(elem_meta, val as *const u8, 1) != 0
}

/// Spare values of `Optional<T>`: `T`'s, after the one `nil` uses.
extern "C" fn optional_xi_get(val: *const c_void, num_empty: u32, opt_meta: *const c_void) -> u32 {
    value_enum_tag_single_payload(optional_elem_meta(opt_meta), val as *const u8, num_empty + 1).saturating_sub(1)
}

extern "C" fn optional_xi_store(val: *mut c_void, which: u32, num_empty: u32, opt_meta: *const c_void) {
    if which != 0 {
        value_store_enum_tag_single_payload(optional_elem_meta(opt_meta), val as *mut u8, which + 1, num_empty + 1);
    }
}

extern "C" fn optional_get_enum_tag_sp(val: *const c_void, empty: u32, opt_meta: *const c_void) -> u32 {
    swift_getEnumTagSinglePayloadGeneric(val, empty, opt_meta, Some(optional_xi_get))
}

extern "C" fn optional_store_enum_tag_sp(val: *mut c_void, which: u32, empty: u32, opt_meta: *const c_void) {
    swift_storeEnumTagSinglePayloadGeneric(val, which, empty, opt_meta, Some(optional_xi_store));
}

/// `destructiveInjectEnumTag` of `Optional<T>`: 0 = some, 1 = none.
extern "C" fn optional_enum_inject_tag(val: *mut c_void, tag: u32, opt_meta: *const c_void) {
    value_store_enum_tag_single_payload(optional_elem_meta(opt_meta), val as *mut u8, tag, 1);
}

extern "C" fn optional_destroy(val: *mut c_void, opt_meta: *const c_void) {
    if val.is_null() || opt_meta.is_null() {
        return;
    }
    let elem_meta = optional_elem_meta(opt_meta);
    if elem_meta.is_null() || optional_is_none(val, elem_meta) {
        return;
    }
    let elem_vwt = metadata_vwt(elem_meta);
    if elem_vwt.is_null() {
        return;
    }
    let destroy_fn = unsafe { (*elem_vwt).destroy as usize };
    if destroy_fn != 0 && destroy_fn != pod_destroy as *const () as usize {
        let _ = invoke_generic_callback(destroy_fn, val as usize, elem_meta as usize, 0);
    }
}

extern "C" fn optional_initialize_with_copy(
    dst: *mut c_void,
    src: *mut c_void,
    opt_meta: *const c_void,
) -> *mut c_void {
    if dst.is_null() || src.is_null() || opt_meta.is_null() {
        return dst;
    }
    let opt_sz = metadata_size(opt_meta);
    let elem_meta = optional_elem_meta(opt_meta);
    if elem_meta.is_null() || optional_is_none(src, elem_meta) {
        if opt_sz > 0 {
            unsafe {
                std::ptr::copy_nonoverlapping(src as *const u8, dst as *mut u8, opt_sz);
            }
        }
        return dst;
    }
    let elem_vwt = metadata_vwt(elem_meta);
    if !elem_vwt.is_null() {
        let copy_fn = unsafe { (*elem_vwt).initialize_with_copy as usize };
        if copy_fn != 0
            && copy_fn != pod_copy as *const () as usize
            && invoke_generic_callback(copy_fn, dst as usize, src as usize, elem_meta as usize)
                .is_some()
        {
            let elem_sz = unsafe { (*elem_vwt).size };
            if opt_sz > elem_sz {
                unsafe {
                    *(dst as *mut u8).add(elem_sz) = 0;
                }
            }
            return dst;
        }
    }
    if opt_sz > 0 {
        unsafe {
            std::ptr::copy_nonoverlapping(src as *const u8, dst as *mut u8, opt_sz);
        }
    }
    dst
}

extern "C" fn optional_initialize_with_take(
    dst: *mut c_void,
    src: *mut c_void,
    opt_meta: *const c_void,
) -> *mut c_void {
    if dst.is_null() || src.is_null() || opt_meta.is_null() {
        return dst;
    }
    let opt_sz = metadata_size(opt_meta);
    let elem_meta = optional_elem_meta(opt_meta);
    if elem_meta.is_null() || optional_is_none(src, elem_meta) {
        if opt_sz > 0 {
            unsafe {
                std::ptr::copy_nonoverlapping(src as *const u8, dst as *mut u8, opt_sz);
            }
        }
        return dst;
    }
    let elem_vwt = metadata_vwt(elem_meta);
    if !elem_vwt.is_null() {
        let take_fn = unsafe { (*elem_vwt).initialize_with_take as usize };
        if take_fn != 0
            && take_fn != pod_copy as *const () as usize
            && invoke_generic_callback(take_fn, dst as usize, src as usize, elem_meta as usize)
                .is_some()
        {
            let elem_sz = unsafe { (*elem_vwt).size };
            if opt_sz > elem_sz {
                unsafe {
                    *(dst as *mut u8).add(elem_sz) = 0;
                }
            }
            return dst;
        }
    }
    if opt_sz > 0 {
        unsafe {
            std::ptr::copy_nonoverlapping(src as *const u8, dst as *mut u8, opt_sz);
        }
    }
    dst
}

extern "C" fn optional_assign_with_copy(
    dst: *mut c_void,
    src: *mut c_void,
    opt_meta: *const c_void,
) -> *mut c_void {
    if dst == src || dst.is_null() || src.is_null() {
        return dst;
    }
    optional_destroy(dst, opt_meta);
    optional_initialize_with_copy(dst, src, opt_meta)
}

extern "C" fn optional_assign_with_take(
    dst: *mut c_void,
    src: *mut c_void,
    opt_meta: *const c_void,
) -> *mut c_void {
    if dst == src || dst.is_null() || src.is_null() {
        return dst;
    }
    optional_destroy(dst, opt_meta);
    optional_initialize_with_take(dst, src, opt_meta)
}

extern "C" fn optional_init_buf_with_copy(
    dst_buf: *mut c_void,
    src_buf: *mut c_void,
    opt_meta: *const c_void,
) -> *mut c_void {
    if dst_buf.is_null() || src_buf.is_null() || opt_meta.is_null() {
        return dst_buf;
    }
    if !metadata_is_non_inline(opt_meta) {
        return optional_initialize_with_copy(dst_buf, src_buf, opt_meta);
    }
    let boxed = unsafe { *(src_buf as *const *mut crate::heap::SwiftHeapObject) };
    crate::heap::swift_retain(boxed);
    unsafe {
        *(dst_buf as *mut *mut crate::heap::SwiftHeapObject) = boxed;
    }
    if boxed.is_null() {
        return std::ptr::null_mut();
    }
    let align_mask = metadata_align(opt_meta).saturating_sub(1);
    let payload_off = (16 + align_mask) & !align_mask;
    unsafe { (boxed as *mut u8).add(payload_off) as *mut c_void }
}

extern "C" fn optional_enum_get_tag(val: *const c_void, opt_meta: *const c_void) -> u32 {
    let elem_meta = optional_elem_meta(opt_meta);
    if elem_meta.is_null() {
        0
    } else {
        u32::from(optional_is_none(val, elem_meta))
    }
}

/// Canonical cached `Optional<T>` type metadata with real delegating `ValueWitnessTable`
/// (calling `T`'s `initialize_with_copy`/`destroy`/`initialize_with_take` on `.some` values).
pub fn make_optional_metadata(wrapped: *const c_void) -> *const c_void {
    if !is_valid_user_ptr(wrapped as usize, 8) {
        report_type_error("Optional of an invalid type", &format!("{wrapped:p}"));
        return std::ptr::null();
    }
    let elem = wrapped;
    if let Some(&cached) = meta_reg().lock().unwrap().optionals.get(&(elem as usize)) {
        return cached as *const c_void;
    }

    let elem_vwt = metadata_vwt(elem);
    let (elem_sz, elem_align, elem_xi, elem_flags) = if !elem_vwt.is_null() {
        let v = unsafe { &*elem_vwt };
        (v.size, ((v.flags & 0xff) as usize + 1).clamp(1, 64), v.extra_inhabitant_count, v.flags)
    } else {
        (8, 8, 0, 7)
    };
    let (opt_sz, opt_xi, tag_bytes) = if elem_xi > 0 {
        (elem_sz, elem_xi - 1, 0usize)
    } else {
        (elem_sz + 1, 0, 1usize)
    };
    let opt_stride = if opt_sz == 0 {
        1
    } else {
        (opt_sz + elem_align - 1) & !(elem_align - 1)
    };
    let non_inline =
        opt_sz > 24 || elem_align > 8 || (elem_flags & 0x0010_0000) != 0;
    let opt_flags = ((elem_align - 1) as u32)
        | (elem_flags & 0x0011_0000) // preserve IsNonPOD & IsNonBitwiseTakable
        | if non_inline { 0x0002_0000 } else { 0 }
        | 0x0020_0000; // HasEnumWitnesses

    let vwt = Box::into_raw(Box::new(ValueWitnessTable {
        initialize_buffer_with_copy_of_buffer: optional_init_buf_with_copy,
        destroy: optional_destroy,
        initialize_with_copy: optional_initialize_with_copy,
        assign_with_copy: optional_assign_with_copy,
        initialize_with_take: optional_initialize_with_take,
        assign_with_take: optional_assign_with_take,
        get_enum_tag_single_payload: optional_get_enum_tag_sp,
        store_enum_tag_single_payload: optional_store_enum_tag_sp,
        size: opt_sz,
        stride: opt_stride,
        flags: opt_flags,
        extra_inhabitant_count: opt_xi,
        get_enum_tag: optional_enum_get_tag,
        destructive_project_enum_data: pod_enum_project_data,
        destructive_inject_enum_tag: optional_enum_inject_tag,
    }));

    let opt_desc = lookup_known_mangled_type("Sq")
        .map(|m| swift_getTypeContextDescriptor(m))
        .unwrap_or(std::ptr::null());
    let meta = alloc_type_metadata_with_vwt_args(
        vwt,
        KIND_OPTIONAL,
        opt_desc,
        [elem as usize, 0, 0, 0],
    );
    let mut reg = meta_reg().lock().unwrap();
    reg.enums.insert(
        meta as usize,
        EnumLayoutInfo {
            payload_size: elem_sz,
            num_payload_cases: 1,
            tag_bytes,
        },
    );
    let entry = *reg.optionals.entry(elem as usize).or_insert(meta as usize);
    entry as *const c_void
}

/// Metadata of a runtime-defined enum `desc<key...>` with one payload case, of type `key[0]`,
/// and one empty case: laid out like `Optional` of the payload.
pub fn single_payload_enum_metadata(desc: *const c_void, key: &[usize]) -> *const c_void {
    let optional = make_optional_metadata(key[0] as *const c_void);
    let mut words = vec![0usize; 3 + key.len()];
    words[0] = metadata_vwt(optional) as usize;
    words[1] = KIND_ENUM;
    words[2] = desc as usize;
    words[3..].copy_from_slice(key);
    unsafe { Box::leak(words.into_boxed_slice()).as_ptr().add(1) as *const c_void }
}

fn named_descriptors() -> &'static Mutex<HashMap<String, usize>> {
    static MAP: OnceLock<Mutex<HashMap<String, usize>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Mangled type names of descriptors made by [`named_descriptor_for_symbol`].
fn descriptor_mangled_names() -> &'static Mutex<HashMap<usize, String>> {
    static MAP: OnceLock<Mutex<HashMap<usize, String>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

/// A nominal type descriptor (`<type>Mn`) or protocol descriptor (`<proto>Mp`) for a Swift
/// symbol no loaded code defines. The descriptor records the type's mangled name; metadata
/// for it is whatever the runtime registered under that name, and protocols resolve by name.
pub fn named_descriptor_for_symbol(symbol: &str) -> Option<usize> {
    let mangled = symbol.strip_prefix("_$s")?;
    let (ty, is_proto) = if let Some(t) = mangled.strip_suffix("Mn") {
        (t, false)
    } else if let Some(t) = mangled.strip_suffix("Mp") {
        (t, true)
    } else {
        return None;
    };
    let kind = ty.as_bytes().last().copied()?;
    if !matches!(kind, b'V' | b'O' | b'C' | b'P') || (kind == b'P') != is_proto {
        return None;
    }
    if let Some(&d) = named_descriptors().lock().unwrap().get(symbol) {
        return Some(d);
    }
    let text = ty.as_bytes();
    let node = crate::type_names::parse_type_name(text, text.as_ptr() as usize)?;
    let simple: &'static str = Box::leak(crate::type_names::simple_name(&node)?.into_boxed_str());
    let desc = if is_proto {
        let p = alloc_protocol_descriptor(simple, 0);
        register_known_protocol(ty, p);
        p as usize
    } else {
        let flags = match kind {
            b'C' => 0x50,
            b'O' => 0x52,
            _ => 0x51,
        };
        alloc_nominal_descriptor(flags, simple) as usize
    };
    descriptor_mangled_names().lock().unwrap().insert(desc, ty.to_owned());
    named_descriptors().lock().unwrap().insert(symbol.to_owned(), desc);
    Some(desc)
}

/// The mangled type name a named descriptor stands for.
pub fn named_descriptor_type(desc: usize) -> Option<String> {
    descriptor_mangled_names().lock().unwrap().get(&desc).cloned()
}

/// The name recorded in a descriptor made by [`alloc_nominal_descriptor`] or
/// [`alloc_protocol_descriptor`] (whose relative name field is unused).
pub fn host_descriptor_name(desc: usize) -> Option<String> {
    let kind = unsafe { *(desc as *const u32) } & 0x1f;
    let name_ptr = if kind == 3 {
        unsafe { (*(desc as *const ProtocolDescriptor)).name_ptr }
    } else {
        unsafe { (*(desc as *const NominalTypeDescriptor)).name_ptr }
    };
    if !is_valid_user_ptr(name_ptr as usize, 1) {
        return None;
    }
    Some(unsafe { std::ffi::CStr::from_ptr(name_ptr) }.to_string_lossy().into_owned())
}

pub fn alloc_nominal_descriptor(kind_flags: u32, name: &'static str) -> *const NominalTypeDescriptor {
    let cstr = std::ffi::CString::new(name).unwrap_or_else(|_| std::ffi::CString::new("").unwrap());
    let name_ptr = cstr.into_raw() as *const c_char;
    Box::into_raw(Box::new(NominalTypeDescriptor {
        flags: kind_flags,
        parent: 0,
        name_offset: 0,
        access_fn_offset: 0,
        fields_offset: 0,
        num_fields: 0,
        field_offset_vector_offset: 0,
        name_ptr,
    }))
}

/// Requirement kinds (`ProtocolRequirementFlags`).
pub const REQ_BASE_PROTOCOL: u32 = 0;
pub const REQ_METHOD: u32 = 1;
pub const REQ_INIT: u32 = 2;
pub const REQ_GETTER: u32 = 3;
pub const REQ_SETTER: u32 = 4;
pub const REQ_READ_COROUTINE: u32 = 5;
pub const REQ_MODIFY_COROUTINE: u32 = 6;
pub const REQ_ASSOCIATED_TYPE: u32 = 7;
pub const REQ_ASSOCIATED_CONFORMANCE: u32 = 8;
pub const REQ_INSTANCE: u32 = 0x10;

/// A protocol this runtime defines: its requirement array (8-byte descriptors, in
/// witness-table order) and the default implementations requirements have.
struct RuntimeProtocol {
    requirements: usize,
    count: usize,
    defaults: Vec<usize>,
    assoc_names: Vec<String>,
}

fn runtime_protocols() -> &'static Mutex<HashMap<usize, RuntimeProtocol>> {
    static P: OnceLock<Mutex<HashMap<usize, RuntimeProtocol>>> = OnceLock::new();
    P.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Defines a resilient protocol with `reqs` = `(flags, default implementation or 0)` in
/// witness-table order. Returns the descriptor and each requirement descriptor's address
/// (the `Tq`/`Tl`/`Tn` symbols conformances and callers refer to); the base descriptor
/// (`TL`) is the address of the first requirement.
pub fn alloc_protocol_with_requirements(
    name: &'static str,
    reqs: &[(u32, usize)],
    assoc_names: &[&str],
) -> (*const ProtocolDescriptor, Vec<usize>) {
    let proto = alloc_protocol_descriptor(name, reqs.len() as u32);
    let table: &'static mut [[u32; 2]] = Box::leak(reqs.iter().map(|&(f, _)| [f, 0u32]).collect::<Vec<_>>().into_boxed_slice());
    let base = table.as_ptr() as usize;
    let addrs = (0..reqs.len()).map(|i| base + i * 8).collect();
    runtime_protocols().lock().unwrap().insert(
        proto as usize,
        RuntimeProtocol {
            requirements: base,
            count: reqs.len(),
            defaults: reqs.iter().map(|&(_, d)| d).collect(),
            assoc_names: assoc_names.iter().map(|s| (*s).to_owned()).collect(),
        },
    );
    (proto, addrs)
}

/// Fills a witness table for a conformance to a runtime-defined (resilient) protocol: the
/// conformance's resilient witnesses go to their requirements' slots, and requirements it
/// does not implement get the protocol's default implementations.
/// The requirement array of a protocol descriptor emitted by the Swift compiler (an app's
/// own or a bundled framework's protocol): after the 24-byte header and the requirement
/// signature, `numRequirements` 8-byte descriptors whose second word is the default
/// implementation.
fn compiled_protocol(proto: usize) -> Option<RuntimeProtocol> {
    if !is_valid_user_ptr(proto, 24) {
        return None;
    }
    let flags = unsafe { *(proto as *const u32) };
    if flags & 0x1f != 3 {
        return None; // not a protocol context descriptor
    }
    let num_sig = unsafe { *((proto + 12) as *const u32) } as usize;
    let count = unsafe { *((proto + 16) as *const u32) } as usize;
    if num_sig > 256 || count > 512 {
        return None;
    }
    let base = proto + 24 + num_sig * 12;
    let defaults = (0..count).map(|i| resolve_rel_direct(base + i * 8 + 4)).collect();
    let names_ptr = resolve_rel_direct(proto + 20);
    let assoc_names = if is_valid_user_ptr(names_ptr, 1) {
        unsafe { std::ffi::CStr::from_ptr(names_ptr as *const c_char) }
            .to_string_lossy()
            .split(' ')
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect()
    } else {
        Vec::new()
    };
    Some(RuntimeProtocol { requirements: base, count, defaults, assoc_names })
}

/// What resolving an associated type needs to know about a protocol.
pub struct ProtocolRequirementsInfo {
    /// Address of the first requirement descriptor (the `TL` symbol is one before it).
    pub requirements: usize,
    pub assoc_names: Vec<String>,
    /// Associated-type requirement descriptors, in the order of `assoc_names`.
    pub assoc_type_requirements: Vec<usize>,
}

/// Requirements of a protocol defined by the runtime or compiled into an image.
pub fn protocol_requirements_info(proto: usize) -> Option<ProtocolRequirementsInfo> {
    let rp = match runtime_protocols().lock().unwrap().get(&proto) {
        Some(rp) => RuntimeProtocol {
            requirements: rp.requirements,
            count: rp.count,
            defaults: Vec::new(),
            assoc_names: rp.assoc_names.clone(),
        },
        None => compiled_protocol(proto)?,
    };
    let assoc_type_requirements = (0..rp.count)
        .map(|i| rp.requirements + i * 8)
        .filter(|&r| unsafe { *(r as *const u32) } & 0x0f == REQ_ASSOCIATED_TYPE)
        .collect();
    Some(ProtocolRequirementsInfo { requirements: rp.requirements, assoc_names: rp.assoc_names, assoc_type_requirements })
}

/// Words in a witness table for `proto`: its conformance descriptor, then its requirements.
pub fn witness_table_words(proto: usize) -> usize {
    1 + unsafe { *((proto + 16) as *const u32) } as usize
}

/// Whether `meta` is `any Error`.
pub fn is_error_existential(meta: *const c_void) -> bool {
    lookup_existential_info(meta).is_some_and(|i| i.protocols.len() == 1 && lookup_known_protocol("s5ErrorP") == Some(i.protocols[0]))
}

/// Whether a protocol only admits classes (`AnyObject`-constrained), from its descriptor
/// flags (`ProtocolClassConstraint` bit 16: 0 = class, 1 = any).
pub fn protocol_is_class_bound(proto: usize) -> bool {
    is_valid_user_ptr(proto, 4) && (unsafe { *(proto as *const u32) } >> 16) & 1 == 0
}

fn known_protocols() -> &'static Mutex<HashMap<String, usize>> {
    static MAP: OnceLock<Mutex<HashMap<String, usize>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Registers a protocol descriptor under its mangled name (`SQ`, `7SwiftUI4ViewP`).
pub fn register_known_protocol(key: &str, proto: *const ProtocolDescriptor) {
    known_protocols().lock().unwrap().insert(key.to_owned(), proto as usize);
}

/// A protocol's name for messages: ours by the name they are looked up with.
pub fn protocol_name(p: usize) -> String {
    let ours = known_protocols().lock().unwrap().iter().find(|(_, &v)| v == p).map(|(k, _)| k.to_string());
    ours.or_else(|| crate::type_names::descriptor_name(p)).unwrap_or_else(|| format!("protocol {p:#x}"))
}

pub fn lookup_known_protocol(key: &str) -> Option<usize> {
    static STANDARD: std::sync::Once = std::sync::Once::new();
    STANDARD.call_once(|| {
        crate::stdlib::register_known_protocols();
        crate::stdlib_collections::ensure();
    });
    known_protocols().lock().unwrap().get(key).copied()
}

/// Calls a metadata accessor on any architecture: `(request, arguments...)` with up to three
/// generic key arguments, or `(request, pointer to the arguments)` with more.
pub fn call_metadata_accessor(f: usize, args: &[usize]) -> Option<usize> {
    let mut ints = [0u64; 6];
    if args.len() > 3 {
        ints[1] = args.as_ptr() as u64;
    } else {
        for (i, &a) in args.iter().enumerate() {
            ints[i + 1] = a as u64;
        }
    }
    let r = crate::swiftcc::swift_call(&crate::swiftcc::SwiftCall { func: f as u64, ints, ..Default::default() });
    let m = r.ints[0] as usize;
    is_valid_user_ptr(m, 8).then_some(m)
}

/// The key arguments a metadata accessor was called with (see [`call_metadata_accessor`]).
pub fn accessor_arguments(num_key_args: usize, registers: [usize; 3]) -> Vec<usize> {
    if num_key_args > 3 {
        (0..num_key_args).map(|i| unsafe { *(registers[0] as *const usize).add(i) }).collect()
    } else {
        registers[..num_key_args].to_vec()
    }
}

fn apply_resilient_witnesses(conf: usize, wt: *mut usize, wt_words: usize, resilient_off: Option<usize>) {
    let proto = resolve_rel_indirectable(conf);
    let reg = runtime_protocols().lock().unwrap();
    let compiled;
    let rp = match reg.get(&proto) {
        Some(rp) => rp,
        None => match compiled_protocol(proto) {
            Some(c) => {
                compiled = c;
                &compiled
            }
            None => return,
        },
    };
    let mut filled = vec![false; rp.count];
    if let Some(off) = resilient_off {
        let n = (unsafe { *((conf + off) as *const u32) } as usize).min(256);
        for i in 0..n {
            let ent = conf + off + 4 + i * 8;
            let req = resolve_rel_indirectable(ent);
            let imp = resolve_rel_direct(ent + 4);
            if trace_types() {
                eprintln!(
                    "[types] resilient witness {i}: requirement {req:#x} (table {:#x}..+{}) impl {imp:#x}",
                    rp.requirements,
                    rp.count
                );
            }
            if req < rp.requirements || req >= rp.requirements + rp.count * 8 || (req - rp.requirements) % 8 != 0 {
                continue;
            }
            let idx = (req - rp.requirements) / 8;
            // Associated type and conformance witnesses are mangled names, stored tagged
            // with the low bit until first use resolves them.
            let kind = unsafe { *(req as *const u32) } & 0x0f;
            let witness = if kind == REQ_ASSOCIATED_TYPE || kind == REQ_ASSOCIATED_CONFORMANCE { imp | 1 } else { imp };
            if 1 + idx < wt_words {
                unsafe { *wt.add(1 + idx) = witness };
                filled[idx] = true;
            }
        }
    }
    for (idx, &d) in rp.defaults.iter().enumerate() {
        if !filled[idx] && d != 0 && 1 + idx < wt_words && unsafe { *wt.add(1 + idx) } == 0 {
            unsafe { *wt.add(1 + idx) = d };
        }
    }
}

/// Number of witness-table words a conformance to a runtime protocol needs.
fn runtime_protocol_wt_words(conf: usize) -> Option<usize> {
    let proto = resolve_rel_indirectable(conf);
    if let Some(p) = runtime_protocols().lock().unwrap().get(&proto) {
        return Some(p.count + 1);
    }
    compiled_protocol(proto).map(|p| p.count + 1)
}

pub fn alloc_protocol_descriptor(name: &'static str, num_requirements: u32) -> *const ProtocolDescriptor {
    let cstr = std::ffi::CString::new(name).unwrap_or_else(|_| std::ffi::CString::new("").unwrap());
    let name_ptr = cstr.into_raw() as *const c_char;
    Box::into_raw(Box::new(ProtocolDescriptor {
        flags: 0x0001_0007, // ContextDescriptorKind::Protocol (3) | isSwift | ClassConstraint::Any (1 << 16)
        parent: 0,
        name_offset: 0,
        num_requirements_in_signature: 0,
        num_requirements,
        associated_type_names_offset: 0,
        name_ptr,
    }))
}

pub fn alloc_type_metadata_with_vwt_args(
    vwt: *const ValueWitnessTable,
    kind: usize,
    descriptor: *const c_void,
    args: [usize; 4],
) -> *const c_void {
    let full = Box::into_raw(Box::new(FullTypeMetadata {
        vwt,
        kind,
        descriptor,
        arg0: args[0],
        arg1: args[1],
        arg2: args[2],
        arg3: args[3],
    }));
    // Swift metadata pointer points to `kind` (offset +8 inside FullTypeMetadata).
    unsafe { &(*full).kind as *const usize as *const c_void }
}

pub fn alloc_type_metadata_with_vwt(
    vwt: *const ValueWitnessTable,
    kind: usize,
    descriptor: *const c_void,
    arg0: usize,
    arg1: usize,
) -> *const c_void {
    alloc_type_metadata_with_vwt_args(vwt, kind, descriptor, [arg0, arg1, 0, 0])
}

pub fn alloc_type_metadata_args(
    kind: usize,
    size: usize,
    align: usize,
    descriptor: *const c_void,
    args: [usize; 4],
) -> *const c_void {
    let vwt = make_pod_vwt(size, align);
    alloc_type_metadata_with_vwt_args(vwt, kind, descriptor, args)
}

pub fn alloc_type_metadata(
    kind: usize,
    size: usize,
    align: usize,
    descriptor: *const c_void,
    arg0: usize,
    arg1: usize,
) -> *const c_void {
    let vwt = make_pod_vwt(size, align);
    alloc_type_metadata_with_vwt_args(vwt, kind, descriptor, [arg0, arg1, 0, 0])
}

/// Read the ValueWitnessTable pointer at `meta - 8`, validating both the slot and target VWT.
pub fn metadata_vwt(meta: *const c_void) -> *const ValueWitnessTable {
    let addr = meta as usize;
    let slot = addr.wrapping_sub(8);
    if addr < 0x1000 || (addr & 7) != 0 || !is_valid_user_ptr(slot, 8) {
        return std::ptr::null();
    }
    // Guard against 32-bit truncated / unmapped low addresses (< 4 GiB) via zero-fault `mincore`.
    if addr < 0x1_0000_0000 {
        extern "C" {
            fn mincore(addr: *mut c_void, length: usize, vec: *mut u8) -> i32;
        }
        let mut present = 0u8;
        let page = (slot & !0xfff) as *mut c_void;
        if unsafe { mincore(page, 4096, &mut present) } != 0 {
            return std::ptr::null();
        }
    }
    let vwt_addr = unsafe { *((meta as *const usize).sub(1)) };
    if !is_valid_user_ptr(vwt_addr, 8) {
        return std::ptr::null();
    }
    vwt_addr as *const ValueWitnessTable
}

/// Returns `true` when `meta` requires heap boxing inside an opaque existential container
/// (Swift 5 `ValueWitnessFlags::IsNonInline` = bit 17 = `0x0002_0000`).
pub fn metadata_is_non_inline(meta: *const c_void) -> bool {
    let kind = metadata_kind(meta);
    if kind == KIND_CLASS || kind >= 0x10000 {
        return false; // Class references are always 8-byte inline pointers.
    }
    let vwt = metadata_vwt(meta);
    if !vwt.is_null() {
        (unsafe { (*vwt).flags } & 0x0002_0000) != 0
    } else {
        metadata_size(meta) > 24 || metadata_align(meta) > 8
    }
}

pub fn metadata_kind(meta: *const c_void) -> usize {
    if (meta as usize) < 0x1000 {
        return 0;
    }
    unsafe { *(meta as *const usize) }
}

pub fn metadata_size(meta: *const c_void) -> usize {
    let vwt = metadata_vwt(meta);
    if vwt.is_null() {
        8
    } else {
        unsafe { (*vwt).size }
    }
}

pub fn metadata_stride(meta: *const c_void) -> usize {
    let vwt = metadata_vwt(meta);
    if vwt.is_null() {
        8
    } else {
        unsafe { (*vwt).stride }
    }
}

pub fn metadata_align(meta: *const c_void) -> usize {
    let vwt = metadata_vwt(meta);
    if vwt.is_null() {
        8
    } else {
        ((unsafe { (*vwt).flags } & 0xff) as usize) + 1
    }
}

pub fn metadata_extra_inhabitants(meta: *const c_void) -> u32 {
    let vwt = metadata_vwt(meta);
    if vwt.is_null() {
        0
    } else {
        unsafe { (*vwt).extra_inhabitant_count }
    }
}

pub extern "C" fn swift_once(
    predicate: *mut AtomicI64,
    func: extern "C" fn(*mut c_void),
    context: *mut c_void,
) {
    obuntu_abi_darwin::sync::dispatch_once_f(predicate, context, func);
}

#[derive(Clone, Debug)]
pub struct ExistentialTypeInfo {
    pub class_constraint: i32,
    pub superclass: usize,
    pub protocols: Vec<usize>,
}

struct MetadataRegistry {
    witnesses: HashMap<(usize, usize), usize>,
    generics: HashMap<(usize, Vec<usize>), usize>,
    witness_tables: HashMap<(usize, usize), usize>,
    mutable_witness_tables: HashSet<usize>,
    assoc_types: HashMap<(usize, usize, usize), usize>,
    assoc_confs: HashMap<(usize, usize, usize), usize>,
    opaque_types: HashMap<(usize, usize, usize), usize>,
    foreign: HashMap<usize, usize>,
    functions: HashMap<(usize, Vec<usize>, Vec<u32>, usize), usize>,
    metatypes: HashMap<usize, usize>,
    existential_metatypes: HashMap<usize, usize>,
    existentials: HashMap<(i32, usize, Vec<usize>), usize>,
    existential_info: HashMap<usize, ExistentialTypeInfo>,
    objc_classes: HashMap<usize, usize>,
    objc_wrapper_to_class: HashMap<usize, usize>,
    mangled: HashMap<String, usize>,
    desc_to_meta: HashMap<usize, usize>,
    optionals: HashMap<usize, usize>,
    enums: HashMap<usize, EnumLayoutInfo>,
    registered_protocols: Vec<(usize, usize)>,
    registered_conformances: Vec<(usize, usize)>,
    /// Types found not to conform, with how many sections and known tables there were then:
    /// more of either may change the answer.
    non_conformances: HashMap<(usize, usize), (usize, usize)>,
    registered_type_records: Vec<(usize, usize)>,
}

static META_REG: OnceLock<Mutex<MetadataRegistry>> = OnceLock::new();

fn alloc_type_metadata_args_xi(
    kind: usize,
    size: usize,
    align: usize,
    xi: u32,
    descriptor: *const c_void,
    args: [usize; 4],
) -> *const c_void {
    let vwt = make_pod_vwt_with_xi(size, align, xi);
    let full = Box::into_raw(Box::new(FullTypeMetadata {
        vwt,
        kind,
        descriptor,
        arg0: args[0],
        arg1: args[1],
        arg2: args[2],
        arg3: args[3],
    }));
    unsafe { (&(*full).kind) as *const usize as *const c_void }
}

fn meta_reg() -> &'static Mutex<MetadataRegistry> {
    META_REG.get_or_init(|| {
        let int_meta = alloc_type_metadata(KIND_STRUCT, 8, 8, std::ptr::null(), 0, 0) as usize;
        let bool_meta = alloc_type_metadata_args_xi(KIND_STRUCT, 1, 1, 254, std::ptr::null(), [0; 4]) as usize;
        let fb = [int_meta; 4];
        let mut mangled: HashMap<String, usize> = HashMap::new();
        mangled.insert("Si".into(), int_meta);
        mangled.insert("Sb".into(), bool_meta);
        mangled.insert("SS".into(), alloc_type_metadata_args_xi(KIND_STRUCT, 16, 8, 0x7fff_ffff, std::ptr::null(), fb) as usize);
        mangled.insert("Su".into(), alloc_type_metadata_args(KIND_STRUCT, 8, 8, std::ptr::null(), fb) as usize);
        mangled.insert("Sd".into(), alloc_type_metadata_args(KIND_STRUCT, 8, 8, std::ptr::null(), fb) as usize);
        mangled.insert("Sf".into(), alloc_type_metadata_args(KIND_STRUCT, 4, 4, std::ptr::null(), fb) as usize);
        mangled.insert("Sa".into(), alloc_type_metadata_args_xi(KIND_STRUCT, 8, 8, 0x7fff_ffff, std::ptr::null(), fb) as usize);
        mangled.insert("SD".into(), alloc_type_metadata_args_xi(KIND_STRUCT, 8, 8, 0x7fff_ffff, std::ptr::null(), fb) as usize);
        mangled.insert("Sh".into(), alloc_type_metadata_args_xi(KIND_STRUCT, 8, 8, 0x7fff_ffff, std::ptr::null(), fb) as usize);
        mangled.insert("Sq".into(), alloc_type_metadata_args(KIND_OPTIONAL, 16, 8, std::ptr::null(), fb) as usize);
        let yp_full = Box::into_raw(Box::new(FullTypeMetadata {
            vwt: make_opaque_existential_vwt(32),
            kind: KIND_EXISTENTIAL,
            descriptor: std::ptr::null(),
            arg0: 0,
            arg1: 1,
            arg2: 0,
            arg3: 0,
        }));
        mangled.insert("yp".into(), unsafe { (&(*yp_full).kind) as *const usize as usize });
        mangled.insert("yt".into(), alloc_type_metadata_args(KIND_TUPLE, 0, 1, std::ptr::null(), fb) as usize);
        mangled.insert("s4Int8V".into(), alloc_type_metadata_args(KIND_STRUCT, 1, 1, std::ptr::null(), fb) as usize);
        mangled.insert("s5UInt8V".into(), alloc_type_metadata_args(KIND_STRUCT, 1, 1, std::ptr::null(), fb) as usize);
        mangled.insert("s5Int16V".into(), alloc_type_metadata_args(KIND_STRUCT, 2, 2, std::ptr::null(), fb) as usize);
        mangled.insert("s6UInt16V".into(), alloc_type_metadata_args(KIND_STRUCT, 2, 2, std::ptr::null(), fb) as usize);
        mangled.insert("s5Int32V".into(), alloc_type_metadata_args(KIND_STRUCT, 4, 4, std::ptr::null(), fb) as usize);
        mangled.insert("s6UInt32V".into(), alloc_type_metadata_args(KIND_STRUCT, 4, 4, std::ptr::null(), fb) as usize);
        mangled.insert("s5Int64V".into(), alloc_type_metadata_args(KIND_STRUCT, 8, 8, std::ptr::null(), fb) as usize);
        mangled.insert("s6UInt64V".into(), alloc_type_metadata_args(KIND_STRUCT, 8, 8, std::ptr::null(), fb) as usize);
        mangled.insert("10Foundation3URLV".into(), alloc_type_metadata_args_xi(KIND_STRUCT, 8, 8, 0x7fff_ffff, std::ptr::null(), fb) as usize);
        mangled.insert("10ObjectiveC8SelectorV".into(), alloc_type_metadata_args_xi(KIND_STRUCT, 8, 8, 0x7fff_ffff, std::ptr::null(), fb) as usize);
        mangled.insert("10ObjectiveC8ObjCBoolV".into(), alloc_type_metadata_args_xi(KIND_STRUCT, 1, 1, 254, std::ptr::null(), fb) as usize);
        mangled.insert("Ss".into(), alloc_type_metadata_args_xi(KIND_STRUCT, 32, 8, 0x7fff_ffff, std::ptr::null(), fb) as usize);
        mangled.insert("ScT".into(), alloc_type_metadata_args_xi(KIND_STRUCT, 8, 8, 0x7fff_ffff, std::ptr::null(), fb) as usize);
        mangled.insert("ScP".into(), alloc_type_metadata_args(KIND_STRUCT, 1, 1, std::ptr::null(), fb) as usize);
        mangled.insert("ScM".into(), alloc_type_metadata_args_xi(KIND_CLASS, 8, 8, 0x7fff_ffff, std::ptr::null(), fb) as usize);
        mangled.insert("__thick_fn".into(), alloc_type_metadata_args_xi(KIND_FUNCTION, 16, 8, 0x7fff_ffff, std::ptr::null(), fb) as usize);
        mangled.insert("10Foundation4DataV".into(), alloc_type_metadata_args_xi(KIND_STRUCT, 16, 8, 0x7fff_ffff, std::ptr::null(), fb) as usize);
        mangled.insert("10Foundation4DateV".into(), alloc_type_metadata_args(KIND_STRUCT, 8, 8, std::ptr::null(), fb) as usize);
        mangled.insert("10Foundation4UUIDV".into(), alloc_type_metadata_args(KIND_STRUCT, 16, 8, std::ptr::null(), fb) as usize);
        // Values that hold references copy through witnesses that retain them.
        for (key, vwt) in [
            ("SS", crate::value_witness::string_vwt()),
            ("Ss", crate::value_witness::substring_vwt()),
            ("Sa", crate::value_witness::collection_vwt()),
            ("SD", crate::value_witness::collection_vwt()),
            ("Sh", crate::value_witness::collection_vwt()),
            ("__thick_fn", crate::value_witness::closure_vwt()),
            ("10Foundation4DataV", crate::value_witness::data_vwt()),
        ] {
            let m: usize = mangled[key];
            unsafe { *(m as *mut usize).sub(1) = vwt as usize };
        }
        Mutex::new(MetadataRegistry {
            witnesses: HashMap::new(),
            generics: HashMap::new(),
            witness_tables: HashMap::new(),
            mutable_witness_tables: HashSet::new(),
            assoc_types: HashMap::new(),
            assoc_confs: HashMap::new(),
            opaque_types: HashMap::new(),
            foreign: HashMap::new(),
            functions: HashMap::new(),
            metatypes: HashMap::new(),
            existential_metatypes: HashMap::new(),
            existentials: HashMap::new(),
            existential_info: HashMap::new(),
            objc_classes: HashMap::new(),
            objc_wrapper_to_class: HashMap::new(),
            mangled,
            desc_to_meta: HashMap::new(),
            optionals: HashMap::new(),
            enums: HashMap::new(),
            registered_protocols: Vec::new(),
            registered_conformances: Vec::new(),
            non_conformances: HashMap::new(),
            registered_type_records: Vec::new(),
        })
    })
}

/// Reports a type the runtime cannot describe (once per type). Callers answer with null:
/// inventing a type instead would give its values the wrong size and copy rules.
pub fn report_type_error(what: &str, which: &str) {
    static SEEN: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    let line = format!("{what}: {which}");
    if SEEN.get_or_init(|| Mutex::new(HashSet::new())).lock().unwrap().insert(line.clone()) {
        eprintln!("[swift] {line}");
    }
}

/// Safe fallback POD metadata (`Int`, 8 bytes, valid VWT at `-8`) used to populate
/// otherwise-null generic argument slots so guest code inspecting `*(meta + 0x10)` never SIGSEGVs.
pub fn default_pod_metadata() -> *const c_void {
    lookup_known_mangled_type("Si").expect("Si metadata initialized")
}

pub fn swift_int_metadata() -> *const c_void {
    default_pod_metadata()
}

pub fn swift_bool_metadata() -> *const c_void {
    lookup_known_mangled_type("Sb").expect("Sb metadata initialized")
}

pub fn lookup_known_mangled_type(name: &str) -> Option<*const c_void> {
    meta_reg()
        .lock()
        .unwrap()
        .mangled
        .get(name)
        .copied()
        .map(|p| p as *const c_void)
}

pub fn register_mangled_type(name: &str, meta: *const c_void) {
    let desc = swift_getTypeContextDescriptor(meta);
    let mut reg = meta_reg().lock().unwrap();
    reg.mangled.insert(name.to_owned(), meta as usize);
    if !desc.is_null() {
        reg.desc_to_meta.insert(desc as usize, meta as usize);
    }
}

/// Intern a canonical nominal type metadata by mangled name. If already pre-populated in
/// `meta_reg()`, binds `descriptor` onto the existing metadata record (if unset) and reuses
/// its exact address so `_$sSbN` and `swift_getTypeByMangledNameInContext("Sb")` always match.
pub fn intern_mangled_type(
    mangled: &str,
    kind: usize,
    size: usize,
    align: usize,
    descriptor: *const c_void,
) -> (*const c_void, *const ValueWitnessTable) {
    let mut reg = meta_reg().lock().unwrap();
    if let Some(&existing) = reg.mangled.get(mangled) {
        let meta = existing as *const c_void;
        if !descriptor.is_null() {
            unsafe {
                let desc_slot = (meta as *mut usize).add(1);
                if *desc_slot == 0 {
                    *desc_slot = descriptor as usize;
                }
            }
            reg.desc_to_meta.insert(descriptor as usize, existing);
        }
        return (meta, metadata_vwt(meta));
    }
    let fb = reg.mangled.get("Si").copied().unwrap_or(0);
    // Swift class references are ALWAYS 8-byte ARC pointers with `extra_inhabitant_count = 0x7fffffff`
    // (never `size`-byte POD structs!), so `Optional<SomeClass>` is 8 bytes and VWT copies never overflow.
    let vwt = if kind == KIND_CLASS {
        make_class_existential_vwt(8)
    } else {
        make_pod_vwt(size, align)
    };
    let meta = alloc_type_metadata_with_vwt_args(vwt, kind, descriptor, [fb; 4]);
    reg.mangled.insert(mangled.to_owned(), meta as usize);
    if !descriptor.is_null() {
        reg.desc_to_meta.insert(descriptor as usize, meta as usize);
    }
    (meta, vwt)
}

pub fn register_protocol_conformance(
    type_meta: *const c_void,
    proto: *const c_void,
    witness_table: *const c_void,
) {
    meta_reg()
        .lock()
        .unwrap()
        .witnesses
        .insert((type_meta as usize, proto as usize), witness_table as usize);
}

pub fn register_opaque_type(descriptor: *const c_void, index: usize, underlying_meta: *const c_void) {
    meta_reg()
        .lock()
        .unwrap()
        .opaque_types
        .insert((descriptor as usize, index, 0), underlying_meta as usize);
}

pub extern "C" fn swift_conformsToProtocol(
    type_meta: *const c_void,
    proto: *const c_void,
) -> *const c_void {
    let key = (type_meta as usize, proto as usize);
    let sections: Vec<(usize, usize)> = {
        let reg = meta_reg().lock().unwrap();
        if let Some(&wt) = reg.witnesses.get(&key) {
            if trace_types() && wt == 0 {
                eprintln!("[types] cached non-conformance {key:x?}");
            }
            return wt as *const c_void;
        }
        reg.registered_conformances.clone()
    };
    let scanned = sections.len();

    if !is_valid_user_ptr(type_meta as usize, 8) || !is_valid_user_ptr(proto as usize, 4) {
        return std::ptr::null();
    }
    if let Some(wt) = host_conformance_for(type_meta as usize, proto as usize) {
        meta_reg().lock().unwrap().witnesses.insert(key, wt);
        return wt as *const c_void;
    }
    // Collect descriptor chain (type itself + Swift class superclasses) to match conformances.
    let mut type_descs = Vec::new();
    let mut cur_meta = type_meta;
    for _ in 0..16 {
        if !is_valid_user_ptr(cur_meta as usize, 8) {
            break;
        }
        let td = swift_getTypeContextDescriptor(cur_meta) as usize;
        if is_valid_user_ptr(td, 4) && !type_descs.contains(&td) {
            type_descs.push(td);
        }
        // Walk Swift class superclass at +0x08 when Swift class bit (+0x20 & 2) is set
        let data_bits = unsafe { *((cur_meta as *const usize).add(4)) };
        if (data_bits & 0x2) != 0 {
            let sup = unsafe { *((cur_meta as *const usize).add(1)) } as *const c_void;
            if sup.is_null() || sup == cur_meta {
                break;
            }
            cur_meta = sup;
        } else {
            break;
        }
    }
    if type_descs.is_empty() {
        return std::ptr::null();
    }
    {
        let reg = meta_reg().lock().unwrap();
        if reg.non_conformances.get(&key) == Some(&(scanned, reg.witnesses.len())) {
            return std::ptr::null();
        }
    }

    // Conformances are only usable when the runtime knows the protocol's requirement
    // table: protocols compiled into an image, and runtime-defined protocols with
    // requirements. (Standard-library protocols the runtime declares without their
    // requirement layout would yield tables with unplaced witnesses.)
    let known_layout = runtime_protocols().lock().unwrap().contains_key(&(proto as usize)) || compiled_protocol(proto as usize).is_some();
    let sections = if known_layout { sections } else { Vec::new() };
    // Scan registered `__swift5_proto` sections (each entry is an i32 relative direct ptr to
    // `TargetProtocolConformanceDescriptor`).
    for (begin, end) in sections {
        if !is_valid_user_ptr(begin, 4) || end <= begin || end - begin > (16 * 1024 * 1024) {
            continue;
        }
        let mut cur = begin;
        while cur + 4 <= end {
            let conf = resolve_rel_direct(cur);
            cur += 4;
            if !is_valid_user_ptr(conf, 4) {
                continue;
            }
            let conf_proto = resolve_rel_indirectable(conf);
            if conf_proto != proto as usize {
                if trace_types() {
                    let tref = resolve_rel_direct(conf + 4);
                    if type_descs.contains(&tref) {
                        let raw = unsafe { *(conf as *const i32) };
                        eprintln!("[types]   conformance {conf:#x} of the type is to {conf_proto:#x} (raw {raw:#x})");
                    }
                }
                continue;
            }
            let flags = unsafe { *((conf + 0x0c) as *const u32) };
            let ref_kind = (flags >> 3) & 0x7;
            let conf_type_ref = match ref_kind {
                0 => resolve_rel_direct(conf + 4),
                1 => {
                    let ind = resolve_rel_direct(conf + 4);
                    if is_valid_user_ptr(ind, 8) {
                        unsafe { *(ind as *const usize) }
                    } else {
                        0
                    }
                }
                _ => 0,
            };
            if type_descs.contains(&conf_type_ref) {
                let wt = swift_getWitnessTable(conf as *const c_void, type_meta, std::ptr::null());
                if !wt.is_null() {
                    meta_reg().lock().unwrap().witnesses.insert(key, wt as usize);
                    return wt;
                }
            }
        }
    }
    if trace_types() {
        eprintln!(
            "[types] {:?} does not conform to {:?} (type descriptors {:x?})",
            crate::type_names::descriptor_name(type_descs[0]),
            crate::type_names::descriptor_name(proto as usize),
            type_descs
        );
    }
    let mut reg = meta_reg().lock().unwrap();
    let known = reg.witnesses.len();
    reg.non_conformances.insert(key, (scanned, known));
    std::ptr::null()
}

pub extern "C" fn swift_getTypeContextDescriptor(meta: *const c_void) -> *const c_void {
    if (meta as usize) < 0x1000 {
        return std::ptr::null();
    }
    let k = metadata_kind(meta);
    if matches!(k, KIND_STRUCT | KIND_ENUM | KIND_OPTIONAL | KIND_FOREIGN_CLASS | KIND_OBJC_CLASS_WRAPPER) {
        return unsafe { *((meta as *const usize).add(1)) as *const c_void };
    }
    // Real Darwin Swift `TargetClassMetadata` stores Swift data bits at +0x20 (bit 1 set)
    // and its `TargetClassDescriptor*` at +0x40; synthetic `FullTypeMetadata` stores it at +0x08.
    if k == KIND_CLASS || k >= 0x10000 {
        let data_bits = unsafe { *((meta as *const usize).add(4)) };
        if (data_bits & 0x2) != 0 {
            let desc = unsafe { *((meta as *const usize).add(8)) };
            if desc >= 0x1000 {
                return desc as *const c_void;
            }
        }
        if k == KIND_CLASS {
            return unsafe { *((meta as *const usize).add(1)) as *const c_void };
        }
    }
    std::ptr::null()
}

const MIN_VALID_USER_ADDR: usize = 0x10000;
const MAX_VALID_USER_ADDR: usize = 0x0000_8000_0000_0000;

#[inline]
pub(crate) fn is_valid_user_ptr(addr: usize, align: usize) -> bool {
    addr >= MIN_VALID_USER_ADDR && addr < MAX_VALID_USER_ADDR && addr.is_multiple_of(align)
}

/// Optional host hook installed by the runtime to invoke foreign-architecture (e.g. ARM64)
/// Swift generic instantiation / completion functions. Returns `Some((r0, r1))` when handled.
pub type SwiftGenericInvoker = fn(
    fn_addr: usize,
    a0: usize,
    a1: usize,
    a2: usize,
    a3: usize,
) -> Option<(usize, usize)>;

static SWIFT_GENERIC_INVOKER: AtomicUsize = AtomicUsize::new(0);

pub fn set_swift_generic_invoker(invoker: SwiftGenericInvoker) {
    SWIFT_GENERIC_INVOKER.store(invoker as usize, Ordering::Release);
}

/// Tells whether an address is arm64 guest code (the loader knows where it is).
static ARM64_CODE_TEST: AtomicUsize = AtomicUsize::new(0);

pub fn set_arm64_code_test(test: fn(usize) -> bool) {
    ARM64_CODE_TEST.store(test as usize, Ordering::Release);
}

/// Tests that put arm64 code in memory say where, as the loader does for images.
#[cfg(test)]
pub fn mark_arm64_code_for_test(start: usize, len: usize) {
    static RANGES: std::sync::Mutex<Vec<std::ops::Range<usize>>> = std::sync::Mutex::new(Vec::new());
    RANGES.lock().unwrap().push(start..start + len);
    set_arm64_code_test(|addr| RANGES.lock().unwrap().iter().any(|r| r.contains(&addr)));
}

/// Whether `addr` can be called directly: any code that is not an arm64 guest's.
#[cfg(target_arch = "x86_64")]
pub(crate) fn is_native_code(addr: usize) -> bool {
    if !is_valid_user_ptr(addr, 1) {
        return false;
    }
    let test = ARM64_CODE_TEST.load(Ordering::Acquire);
    if test == 0 {
        return true;
    }
    let test: fn(usize) -> bool = unsafe { std::mem::transmute(test) };
    !test(addr)
}

pub(crate) fn invoke_generic_callback(fn_addr: usize, a0: usize, a1: usize, a2: usize) -> Option<(usize, usize)> {
    invoke_generic_callback4(fn_addr, a0, a1, a2, 0)
}

/// Invokes a guest (arm64 via the runtime hook) or native x86_64 callback with four
/// integer arguments, e.g. `storeExtraInhabitantTag(value, whichCase, numEmpty, meta)`.
pub(crate) fn invoke_generic_callback4(
    fn_addr: usize,
    a0: usize,
    a1: usize,
    a2: usize,
    a3: usize,
) -> Option<(usize, usize)> {
    if !is_valid_user_ptr(fn_addr, 1) {
        return None;
    }
    let hook_ptr = SWIFT_GENERIC_INVOKER.load(Ordering::Acquire);
    if hook_ptr != 0 {
        let hook: SwiftGenericInvoker = unsafe { std::mem::transmute(hook_ptr) };
        if let Some(res) = hook(fn_addr, a0, a1, a2, a3) {
            return Some(res);
        }
    }
    #[cfg(target_arch = "x86_64")]
    {
        if is_native_code(fn_addr) {
            let f: extern "C" fn(usize, usize, usize, usize) -> MetadataResponse =
                unsafe { std::mem::transmute(fn_addr) };
            let r = f(a0, a1, a2, a3);
            return Some((r.value as usize, r.state));
        }
    }
    None
}

/// Decode the canonical 2-instruction ARM64 non-generic metadata accessor pattern:
/// `adrp x0, #page; add x0, x0, #imm12` (returning the resolved static `FullTypeMetadata*`).
fn decode_arm64_adrp_add_accessor(fn_addr: usize) -> Option<usize> {
    if !is_valid_user_ptr(fn_addr, 4) {
        return None;
    }
    let w0 = unsafe { *(fn_addr as *const u32) };
    let w1 = unsafe { *((fn_addr + 4) as *const u32) };
    // adrp x0, #imm  => (w0 & 0x9f00_001f) == 0x9000_0000
    if (w0 & 0x9f00_001f) != 0x9000_0000 {
        return None;
    }
    // add x0, x0, #imm12 (sh == 0 or 1) => (w1 & 0xff80_03ff) == 0x9100_0000
    if (w1 & 0xff80_03ff) != 0x9100_0000 {
        return None;
    }
    let immlo = ((w0 >> 29) & 0x3) as i64;
    let immhi = (((w0 >> 5) & 0x7_ffff) as i64) << 2;
    let raw21 = immhi | immlo;
    let signed21 = (raw21 << 43) >> 43;
    let page_off = (signed21 << 12) as isize;
    let base_page = fn_addr & !0xfff;
    let mut imm12 = ((w1 >> 10) & 0xfff) as usize;
    if ((w1 >> 22) & 1) != 0 {
        imm12 <<= 12;
    }
    let target = base_page.wrapping_add_signed(page_off).wrapping_add(imm12);
    if is_valid_user_ptr(target, 8) {
        Some(target)
    } else {
        None
    }
}

/// Resolve a non-generic Swift `TargetTypeContextDescriptor` (`Class`/`Struct`/`Enum`) to its real
/// static `TypeMetadata*` by invoking its `access_fn` at `desc + 0x0c` (with caching and ARM64
/// `adrp+add` fallback). This ensures real Mach-O struct strides (e.g. 40B/88B) are preserved.
pub(crate) fn resolve_descriptor_metadata(desc: *const c_void) -> Option<*const c_void> {
    let addr = desc as usize;
    if !is_valid_user_ptr(addr, 4) {
        return None;
    }
    if let Some(&cached) = meta_reg().lock().unwrap().desc_to_meta.get(&addr) {
        return Some(cached as *const c_void);
    }
    if let Some(name) = named_descriptor_type(addr) {
        return lookup_known_mangled_type(&name);
    }
    let flags = unsafe { *(addr as *const u32) };
    let ctx_kind = flags & 0x1f;
    let is_generic = (flags & 0x80) != 0;
    if is_generic || !matches!(ctx_kind, 16 | 17 | 18) {
        return None;
    }
    let access_off = unsafe { *((addr + 12) as *const i32) };
    if access_off == 0 {
        return None;
    }
    let access_fn = (addr + 12).wrapping_add_signed(access_off as isize);
    let resolved = invoke_generic_callback(access_fn, 0, 0, 0)
        .map(|(r0, _)| r0)
        .filter(|&p| is_valid_user_ptr(p, 8))
        .or_else(|| decode_arm64_adrp_add_accessor(access_fn))
        .or_else(|| {
            if ((flags >> 16) & 3) == 1 {
                let p = swift_getSingletonMetadata(0, desc).value as usize;
                if is_valid_user_ptr(p, 8) { Some(p) } else { None }
            } else {
                None
            }
        });
    if let Some(meta) = resolved {
        meta_reg().lock().unwrap().desc_to_meta.insert(addr, meta);
        Some(meta as *const c_void)
    } else {
        None
    }
}

#[derive(Clone, Copy)]
struct ParsedGenericTypeDescriptor {
    ctx_kind: u32,
    num_fields: u32,
    num_key_args: u16,
    pattern: *const c_void,
    instantiation_fn: usize,
    completion_fn: usize,
    pattern_flags: u32,
}

#[inline]
fn resolve_rel_direct(slot_addr: usize) -> usize {
    let rel = unsafe { *(slot_addr as *const i32) };
    if rel == 0 {
        return 0;
    }
    (slot_addr as isize).wrapping_add(rel as isize) as usize
}

#[inline]
fn resolve_rel_indirectable(slot_addr: usize) -> usize {
    let rel = unsafe { *(slot_addr as *const i32) };
    if rel == 0 {
        return 0;
    }
    let is_indirect = (rel & 1) != 0;
    let target = (slot_addr as isize).wrapping_add((rel & !1) as isize) as usize;
    if is_indirect {
        if is_valid_user_ptr(target, 8) {
            unsafe { *(target as *const usize) }
        } else {
            0
        }
    } else {
        target
    }
}

/// Parse an Apple Swift 5/6 `TargetTypeContextDescriptor` + trailing
/// `TargetTypeGenericContextDescriptorHeader` + `TargetGenericMetadataPattern`.
fn parse_generic_type_descriptor(description: *const c_void) -> Option<ParsedGenericTypeDescriptor> {
    let base = description as usize;
    if !is_valid_user_ptr(base, 4) {
        return None;
    }
    let flags = unsafe { *(base as *const u32) };
    let ctx_kind = flags & 0x1f;
    let is_generic = (flags & 0x80) != 0;
    if !is_generic || !matches!(ctx_kind, 16 | 17 | 18) {
        return None;
    }
    let (num_fields, tail_off) = match ctx_kind {
        17 => (
            unsafe { *((base + 0x14) as *const u32) },
            0x1cusize,
        ),
        18 => (0u32, 0x1cusize),
        16 => (
            unsafe { *((base + 0x24) as *const u32) },
            0x2cusize,
        ),
        _ => return None,
    };

    // `TargetTypeGenericContextDescriptorHeader` at `base + tail_off`:
    //   +0x00: InstantiationCache (i32 rel)
    //   +0x04: DefaultInstantiationPattern (i32 rel)
    //   +0x08: num_params: u16, num_reqs: u16, num_key_args: u16, flags: u16
    let hdr = base + tail_off;
    let num_params = unsafe { *((hdr + 0x08) as *const u16) };
    let num_key_args = unsafe { *((hdr + 0x0c) as *const u16) };
    if num_params > 256 || num_key_args > 1024 {
        return None;
    }

    let pat_addr = resolve_rel_direct(hdr + 0x04);
    let (pattern, instantiation_fn, completion_fn, pattern_flags) = if is_valid_user_ptr(pat_addr, 4) {
        let inst = resolve_rel_direct(pat_addr);
        let comp = resolve_rel_direct(pat_addr + 4);
        let pflags = unsafe { *((pat_addr + 8) as *const u32) };
        (pat_addr as *const c_void, inst, comp, pflags)
    } else {
        (std::ptr::null(), 0, 0, 0)
    };

    Some(ParsedGenericTypeDescriptor {
        ctx_kind,
        num_fields,
        num_key_args,
        pattern,
        instantiation_fn,
        completion_fn,
        pattern_flags,
    })
}

/// Bytes of a value witness table without and with the enum witnesses.
const VWT_BYTES: usize = 0x58;
const ENUM_VWT_BYTES: usize = 0x70;
const VWT_HAS_ENUM_WITNESSES: u32 = 0x0020_0000;

/// A private copy of value witness table `v`, whose layout can then be filled in.
fn copy_vwt(v: *const ValueWitnessTable) -> *mut ValueWitnessTable {
    let copy = Box::into_raw(Box::new(unsafe { *make_pod_vwt(0, 1) }));
    let bytes = if unsafe { (*v).flags } & VWT_HAS_ENUM_WITNESSES != 0 { ENUM_VWT_BYTES } else { VWT_BYTES };
    unsafe { std::ptr::copy_nonoverlapping(v as *const u8, copy as *mut u8, bytes) };
    copy
}

/// Value witnesses for a new instance of a generic value type. The compiler's own (which
/// copy and destroy each field) come with the metadata pattern; their layout is completed by
/// `swift_initStructMetadata` / `swift_initEnumMetadata*`.
fn vwt_from_pattern(pattern: *const c_void, fallback_size: usize) -> *const ValueWitnessTable {
    let pat = pattern as usize;
    if is_valid_user_ptr(pat, 4) {
        let v = resolve_rel_indirectable(pat + 0x0c);
        if is_valid_user_ptr(v, 8) {
            return copy_vwt(v as *const ValueWitnessTable);
        }
    }
    make_pod_vwt(fallback_size.max(16), 8)
}

pub(crate) fn generic_type_num_key_args(desc: *const c_void) -> Option<usize> {
    parse_generic_type_descriptor(desc).map(|p| p.num_key_args as usize)
}

/// Instantiates metadata for a runtime-defined generic type from its generic arguments.
pub type HostGenericInstantiator = fn(desc: *const c_void, args: &[usize]) -> *const c_void;

/// The witness tables a host generic type keeps after its type arguments (one per
/// protocol requirement on its generic parameters), computed from the type arguments.
pub type HostKeyWitnesses = fn(desc: *const c_void, type_args: &[usize]) -> Vec<usize>;

struct HostGenericType {
    num_args: usize,
    num_witnesses: usize,
    witnesses: Option<HostKeyWitnesses>,
    instantiate: HostGenericInstantiator,
    cache: HashMap<Vec<usize>, usize>,
}

fn host_generic_types() -> &'static Mutex<HashMap<usize, HostGenericType>> {
    static MAP: OnceLock<Mutex<HashMap<usize, HostGenericType>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Registers a generic type whose metadata the runtime builds itself (a framework type
/// implemented here): `swift_getGenericMetadata` on `desc` with `num_args` generic arguments
/// calls `instantiate` once per distinct argument list.
pub fn register_host_generic_type(desc: *const c_void, num_args: usize, instantiate: HostGenericInstantiator) {
    host_generic_types().lock().unwrap().insert(
        desc as usize,
        HostGenericType { num_args, num_witnesses: 0, witnesses: None, instantiate, cache: HashMap::new() },
    );
}

/// Like [`register_host_generic_type`] for a type whose generic parameters have protocol
/// requirements: its key arguments (what metadata accessors and `swift_getGenericMetadata`
/// receive, and what its metadata stores before the field offsets) are the `num_args` type
/// arguments followed by `num_witnesses` witness tables, which `witnesses` computes when
/// only the types are known.
pub fn register_host_generic_type_with_witnesses(
    desc: *const c_void,
    num_args: usize,
    num_witnesses: usize,
    witnesses: HostKeyWitnesses,
    instantiate: HostGenericInstantiator,
) {
    host_generic_types().lock().unwrap().insert(
        desc as usize,
        HostGenericType { num_args, num_witnesses, witnesses: Some(witnesses), instantiate, cache: HashMap::new() },
    );
}

/// Number of key arguments (type arguments, then witness tables) of a host generic type.
pub fn host_generic_key_count(desc: *const c_void) -> Option<usize> {
    host_generic_types().lock().unwrap().get(&(desc as usize)).map(|t| t.num_args + t.num_witnesses)
}

/// The full key arguments of host generic type `desc` given its type arguments (or the
/// complete key arguments, which are returned as they are).
pub fn host_generic_key_args(desc: *const c_void, type_args: &[usize]) -> Option<Vec<usize>> {
    let (n, w, witnesses) = {
        let map = host_generic_types().lock().unwrap();
        let t = map.get(&(desc as usize))?;
        (t.num_args, t.num_witnesses, t.witnesses)
    };
    if type_args.len() >= n + w {
        return Some(type_args[..n + w].to_vec());
    }
    let mut key: Vec<usize> = type_args.iter().copied().chain(std::iter::repeat(0)).take(n).collect();
    if let Some(f) = witnesses {
        let mut wts = f(desc, &key);
        wts.resize(w, 0);
        key.extend(wts);
    }
    Some(key)
}

fn host_generic_names() -> &'static Mutex<HashMap<String, usize>> {
    static MAP: OnceLock<Mutex<HashMap<String, usize>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Names a host generic type by its mangled nominal name (`s6ResultO`), so type names
/// that spell it out (rather than referencing its descriptor) bind it too.
pub fn register_host_generic_name(mangled: &str, desc: *const c_void) {
    host_generic_names().lock().unwrap().insert(mangled.to_string(), desc as usize);
}

/// The descriptor of a host generic type registered under `mangled`.
pub fn host_generic_by_name(mangled: &str) -> Option<usize> {
    host_generic_names().lock().unwrap().get(mangled).copied()
}

/// Whether `desc` was registered with [`register_host_generic_type`].
pub fn is_host_generic_type(desc: *const c_void) -> bool {
    host_generic_types().lock().unwrap().contains_key(&(desc as usize))
}

fn host_generic_metadata(args: *const *const c_void, description: *const c_void) -> Option<*const c_void> {
    let (num_args, instantiate) = {
        let map = host_generic_types().lock().unwrap();
        let t = map.get(&(description as usize))?;
        (t.num_args + t.num_witnesses, t.instantiate)
    };
    let key: Vec<usize> = (0..num_args).map(|i| unsafe { *args.add(i) } as usize).collect();
    if let Some(&m) = host_generic_types().lock().unwrap().get(&(description as usize)).and_then(|t| t.cache.get(&key)) {
        return Some(m as *const c_void);
    }
    // Instantiate outside the lock: field types may themselves be host generic types.
    let meta = instantiate(description, &key);
    let mut map = host_generic_types().lock().unwrap();
    let t = map.get_mut(&(description as usize))?;
    Some(*t.cache.entry(key).or_insert(meta as usize) as *const c_void)
}

pub extern "C" fn swift_getGenericMetadata(
    _request: usize,
    args: *const *const c_void,
    description: *const c_void,
) -> MetadataResponse {
    if let Some(value) = host_generic_metadata(args, description) {
        return MetadataResponse { value, state: 0 };
    }
    let Some(info) = parse_generic_type_descriptor(description) else {
        return MetadataResponse { value: bind_host_template(description, args), state: 0 };
    };
    if args.is_null() && info.num_key_args != 0 {
        report_type_error("generic type instantiated without arguments", &describe_descriptor(description));
        return MetadataResponse { value: std::ptr::null(), state: 0 };
    }
    let key_args: Vec<usize> = (0..info.num_key_args as usize).map(|i| unsafe { *args.add(i) as usize }).collect();
    let key = (description as usize, key_args);
    if let Some(&cached) = meta_reg().lock().unwrap().generics.get(&key) {
        return MetadataResponse { value: cached as *const c_void, state: 0 };
    }

    // The instantiation function allocates the metadata and stores the arguments.
    let allocated = if info.instantiation_fn != 0 {
        invoke_generic_callback(info.instantiation_fn, description as usize, args as usize, info.pattern as usize)
            .map(|(r0, _)| r0)
            .filter(|&p| is_valid_user_ptr(p, 8))
    } else {
        None
    };
    let meta = allocated.unwrap_or_else(|| {
        if info.ctx_kind == 16 {
            swift_allocateGenericClassMetadata(description, args, info.pattern) as usize
        } else {
            let extra = (info.num_key_args as usize + info.num_fields as usize) * 8 + 32;
            swift_allocateGenericValueMetadata(description, args, info.pattern, extra) as usize
        }
    });

    // Cached before completion, so recursive generic types find themselves.
    let entry = *meta_reg().lock().unwrap().generics.entry(key.clone()).or_insert(meta);
    if entry != meta {
        return MetadataResponse { value: entry as *const c_void, state: 0 };
    }

    // The completion function resolves the field types and lays the type out.
    if info.completion_fn != 0 {
        let mut context = [0usize; 4];
        let ran = invoke_generic_callback(info.completion_fn, meta, context.as_mut_ptr() as usize, info.pattern as usize);
        if ran.is_none() {
            report_type_error("generic type could not be completed", &describe_descriptor(description));
            meta_reg().lock().unwrap().generics.remove(&key);
            return MetadataResponse { value: std::ptr::null(), state: 0 };
        }
    } else if info.ctx_kind == 16 {
        crate::generic_class::install_superclass(meta);
    }
    MetadataResponse { value: meta as *const c_void, state: 0 }
}

fn describe_descriptor(description: *const c_void) -> String {
    crate::type_names::descriptor_name(description as usize).unwrap_or_else(|| format!("{description:p}"))
}

/// Metadata of a runtime-defined generic type described without a generic signature
/// (collection storage classes, `Array`, ...): its registered metadata is a template whose
/// layout and value witnesses hold for every argument, and `args` (up to a null) are bound.
fn bind_host_template(description: *const c_void, args: *const *const c_void) -> *const c_void {
    let template = meta_reg().lock().unwrap().desc_to_meta.get(&(description as usize)).copied();
    let Some(template) = template else {
        report_type_error("not a generic type", &format!("{description:p}"));
        return std::ptr::null();
    };
    if args.is_null() {
        return template as *const c_void;
    }
    let bound: Vec<usize> = (0..2).map(|i| unsafe { *args.add(i) } as usize).take_while(|&a| a != 0).collect();
    let key = (description as usize, bound.clone());
    if let Some(&m) = meta_reg().lock().unwrap().generics.get(&key) {
        return m as *const c_void;
    }
    let meta = if metadata_kind(template as *const c_void) == KIND_CLASS {
        swift_allocateGenericClassMetadata(description, args, std::ptr::null()) as usize
    } else {
        let mut words = [0usize; 4];
        words[..bound.len()].copy_from_slice(&bound);
        let template = template as *const c_void;
        alloc_type_metadata_with_vwt_args(metadata_vwt(template), metadata_kind(template), description, words) as usize
    };
    *meta_reg().lock().unwrap().generics.entry(key).or_insert(meta) as *const c_void
}

pub extern "C" fn swift_allocateGenericClassMetadata(
    description: *const c_void,
    args: *const *const c_void,
    pattern: *const c_void,
) -> *mut c_void {
    // Runtime-defined classes list at most two arguments and keep a few offsets after them.
    let (num_args, extra) = match parse_generic_type_descriptor(description) {
        Some(p) => (p.num_key_args as usize, p.num_fields as usize),
        None if args.is_null() => (0, 16),
        None => (2, 16),
    };
    let meta = crate::generic_class::allocate(description as usize, args, num_args, pattern as usize, extra);
    let base = meta as *mut u8;
    unsafe {
        // Spec-accurate Apple Swift 5/6 `ManagedBuffer<Header, Element>` class metadata layout:
        //   +0x30: instance_size = header_off + size(Header)
        //   +0x34: instance_align_mask = max(align(Header), align(Element), 8) - 1
        //   +0x50: arg0 (Header), +0x58: arg1 (Element)
        //   +0x60 (`_$ss13ManagedBufferCMo + 0x10`): `header` stored-property offset (`header_off`).
        // Inlined `OSAllocatedUnfairLock` / `ManagedBuffer` initializers read `[meta + 0x30]`
        // for allocation size and `[meta + 0x60]` for the header offset!
        if !description.is_null()
            && description == crate::collections::collection_types().t_managed_buffer.desc as *const c_void
        {
            let hdr = *(base.add(0x50) as *const *const c_void);
            let elem = *(base.add(0x58) as *const *const c_void);
            let hdr_sz = if is_valid_user_ptr(hdr as usize, 8) {
                metadata_size(hdr)
            } else {
                0
            };
            let hdr_align = if is_valid_user_ptr(hdr as usize, 8) {
                metadata_align(hdr).clamp(1, 64)
            } else {
                8
            };
            let elem_align = if is_valid_user_ptr(elem as usize, 8) {
                metadata_align(elem).clamp(1, 64)
            } else {
                8
            };
            let header_off = (16 + hdr_align - 1) & !(hdr_align - 1);
            let inst_size = header_off.saturating_add(hdr_sz);
            let inst_align = hdr_align.max(elem_align).max(8);
            *(base.add(0x30) as *mut u32) = inst_size as u32;
            *(base.add(0x34) as *mut u16) = (inst_align - 1) as u16;
            *(base.add(0x60) as *mut usize) = header_off;
        }
    }
    meta as *mut c_void
}

pub extern "C" fn swift_allocateGenericValueMetadata(
    description: *const c_void,
    args: *const *const c_void,
    pattern: *const c_void,
    extra_data_size: usize,
) -> *mut c_void {
    let parsed = parse_generic_type_descriptor(description);
    let pat_flags = if is_valid_user_ptr(pattern as usize, 4) {
        unsafe { *((pattern as usize + 8) as *const u32) }
    } else {
        parsed.map(|p| p.pattern_flags).unwrap_or(0)
    };
    let kind = {
        let pk = ((pat_flags >> 21) & 0x7ff) as usize;
        if matches!(pk, KIND_STRUCT | KIND_ENUM | KIND_OPTIONAL) {
            pk
        } else if parsed.is_some_and(|p| p.ctx_kind == 18) {
            KIND_ENUM
        } else {
            KIND_STRUCT
        }
    };
    let num_args = parsed
        .map(|p| p.num_key_args as usize)
        .unwrap_or_else(|| if args.is_null() { 0 } else { 1 });

    // Allocate zeroed metadata block: 8B VWT ptr at -8 + 16B (kind, description) + >= 256B extra.
    let alloc_extra = extra_data_size.max(num_args * 8 + 256);
    let total_bytes = 8 + 16 + ((alloc_extra + 7) & !7);
    let words = total_bytes / std::mem::size_of::<usize>();
    let mut buf = vec![0usize; words].into_boxed_slice();
    let vwt = vwt_from_pattern(pattern, extra_data_size);
    buf[0] = vwt as usize;
    buf[1] = kind;
    buf[2] = description as usize;

    // Copy ONLY the `num_args` actual generic arguments at +0x10..; leave trailing bytes
    // (such as field_offset_vector at +0x18 / +0x20) cleanly zero-initialized!
    if !args.is_null() && num_args > 0 {
        for i in 0..num_args {
            buf[3 + i] = unsafe { *args.add(i) as usize };
        }
    }

    let raw = Box::into_raw(buf) as *mut usize;
    let meta = unsafe { raw.add(1) as *mut c_void };

    // Copy `TargetGenericMetadataExtraDataPattern` if `HasExtraDataPattern` (bit 0) is set.
    if is_valid_user_ptr(pattern as usize, 4) && (pat_flags & 1) != 0 {
        let extra_hdr = (pattern as usize) + 0x10;
        let src_addr = resolve_rel_direct(extra_hdr);
        let offset_words = unsafe { *((extra_hdr + 4) as *const u16) } as usize;
        let size_words = unsafe { *((extra_hdr + 6) as *const u16) } as usize;
        let dst_off = 0x10 + offset_words * std::mem::size_of::<usize>();
        let copy_bytes = size_words * std::mem::size_of::<usize>();
        if is_valid_user_ptr(src_addr, 4)
            && copy_bytes > 0
            && dst_off + copy_bytes <= total_bytes - 8
        {
            unsafe {
                std::ptr::copy_nonoverlapping(
                    src_addr as *const u8,
                    (meta as *mut u8).add(dst_off),
                    copy_bytes,
                );
            }
        }
    }

    meta
}

/// Length of a Swift mangled type name (null-terminated; symbolic reference escapes carry
/// payloads that may contain zero bytes).
fn symbolic_mangled_name_len(ptr: *const u8) -> usize {
    if !is_valid_user_ptr(ptr as usize, 1) {
        return 0;
    }
    crate::type_names::mangled_name_len(ptr)
}

/// Extract the generic arguments pointer (`*const *const c_void`) from a conforming type's metadata.
pub(crate) fn generic_args_ptr_for_metadata(meta: *const c_void) -> *const *const c_void {
    if !is_valid_user_ptr(meta as usize, 8) {
        return std::ptr::null();
    }
    let k = metadata_kind(meta);
    if matches!(k, KIND_STRUCT | KIND_ENUM | KIND_OPTIONAL) {
        return unsafe { (meta as *const u8).add(0x10) as *const *const c_void };
    }
    // A class keeps them after the members it inherits.
    let data_bits = unsafe { *((meta as *const usize).add(4)) };
    if (data_bits & 0x2) != 0 {
        let desc = swift_getTypeContextDescriptor(meta) as usize;
        return (meta as usize + crate::generic_class::immediate_members_offset(desc)) as *const *const c_void;
    }
    unsafe { (meta as *const u8).add(0x10) as *const *const c_void }
}

/// Spec-accurate Apple Swift 5/6 `swift_getWitnessTable`:
/// Parses `TargetProtocolConformanceDescriptor` at `conformance` (`+0x08` = `WitnessTablePattern`,
/// `+0x0c` = flags, trailing `TargetGenericWitnessTable`), instantiating a real witness table
/// with all witness function pointers, base protocol witness tables, and associated type slots.
/// Provides the witness table of a runtime-defined conformance for a conforming type.
pub type HostConformance = fn(conformance: usize, type_meta: usize) -> Option<usize>;
/// Answers `swift_conformsToProtocol` for runtime-defined types: `(type, protocol) -> wt`.
pub type HostConformanceLookup = fn(type_meta: usize, proto: usize) -> Option<usize>;

fn host_conformances() -> &'static Mutex<HashMap<usize, HostConformance>> {
    static MAP: OnceLock<Mutex<HashMap<usize, HostConformance>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

fn host_conformance_lookups() -> &'static Mutex<Vec<HostConformanceLookup>> {
    static V: OnceLock<Mutex<Vec<HostConformanceLookup>>> = OnceLock::new();
    V.get_or_init(|| Mutex::new(Vec::new()))
}

/// Registers a runtime-defined conformance descriptor (`…Mc`).
pub fn register_host_conformance(conformance: usize, provide: HostConformance) {
    host_conformances().lock().unwrap().insert(conformance, provide);
}

/// Registers a lookup consulted by `swift_conformsToProtocol` before image conformances.
pub fn register_host_conformance_lookup(lookup: HostConformanceLookup) {
    host_conformance_lookups().lock().unwrap().push(lookup);
}

fn host_conformance_for(type_meta: usize, proto: usize) -> Option<usize> {
    let lookups = host_conformance_lookups().lock().unwrap().clone();
    lookups.into_iter().find_map(|l| l(type_meta, proto))
}

type ImportName = fn(slot: usize) -> Option<String>;
static IMPORT_NAME: OnceLock<ImportName> = OnceLock::new();

/// Tells what an unresolved import slot was meant to hold (the loader knows).
pub fn set_import_name_lookup(f: ImportName) {
    let _ = IMPORT_NAME.set(f);
}

/// The import an indirect relative reference at `at` goes through, for messages.
fn missing_import(at: usize) -> String {
    let rel = unsafe { *(at as *const i32) } as isize;
    let slot = (at as isize + (rel & !3)) as usize;
    IMPORT_NAME.get().and_then(|f| f(slot)).map(|n| format!(" ({n})")).unwrap_or_default()
}

pub extern "C" fn swift_getWitnessTable(
    conformance: *const c_void,
    type_meta: *const c_void,
    instantiation_args: *const *const c_void,
) -> *const c_void {
    let host = host_conformances().lock().unwrap().get(&(conformance as usize)).copied();
    if let Some(provide) = host {
        return provide(conformance as usize, type_meta as usize).unwrap_or(0) as *const c_void;
    }
    let key = (conformance as usize, type_meta as usize);
    if let Some(&cached) = meta_reg().lock().unwrap().witness_tables.get(&key) {
        return cached as *const c_void;
    }

    let conf = conformance as usize;
    if is_valid_user_ptr(conf, 4) {
        let pat_addr = resolve_rel_direct(conf + 0x08);
        let flags = unsafe { *((conf + 0x0c) as *const u32) };
        let has_retroactive = (flags & 0x0000_0040) != 0;
        let num_cond_reqs = ((flags >> 8) & 0xff) as usize;
        let has_resilient_witnesses = (flags & 0x0001_0000) != 0;
        let has_generic_wt = (flags & 0x0002_0000) != 0;

        // Conformances to resilient protocols may have no pattern at all: the table is just
        // the conformance descriptor followed by the resilient witnesses.
        let has_pattern = is_valid_user_ptr(pat_addr, 8);
        let proto = resolve_rel_indirectable(conf);
        let layout_known = runtime_protocols().lock().unwrap().contains_key(&proto) || compiled_protocol(proto).is_some();
        if has_pattern || (has_resilient_witnesses && layout_known) {
            if !has_generic_wt && !has_resilient_witnesses {
                // Non-generic conformance: `WitnessTablePattern` is the complete static witness table.
                let mut reg = meta_reg().lock().unwrap();
                let ptr = *reg.witness_tables.entry(key).or_insert(pat_addr);
                return ptr as *const c_void;
            }

            // Walk trailing records past +0x10 to locate `TargetGenericWitnessTable`.
            let mut off = 0x10usize;
            if has_retroactive {
                off += 4;
            }
            off += num_cond_reqs * 12;
            let resilient_off = has_resilient_witnesses.then_some(off);
            if has_resilient_witnesses {
                let num_resilient = (unsafe { *((conf + off) as *const u32) } as usize).min(256);
                off += 4 + num_resilient * 8;
            }

            let (wt_size_words, priv_words, instantiator) = if has_generic_wt {
                let sz = (unsafe { *((conf + off) as *const u16) } as usize).clamp(1, 256);
                let priv_and_req = unsafe { *((conf + off + 2) as *const u16) };
                let priv_w = ((priv_and_req >> 1) as usize).min(64);
                let inst = resolve_rel_direct(conf + off + 4);
                (sz, priv_w, inst)
            } else {
                (16usize, 0usize, 0usize)
            };
            // A conformance to a resilient protocol only carries the pattern's prefix; the
            // table must have a slot for every requirement.
            let full_words = runtime_protocol_wt_words(conf).map(|w| w.max(wt_size_words)).unwrap_or(wt_size_words);
            if trace_types() {
                let words: Vec<String> = if has_pattern {
                    (0..wt_size_words.min(12)).map(|i| format!("{:#x}", unsafe { *((pat_addr as *const usize).add(i)) })).collect()
                } else {
                    Vec::new()
                };
                eprintln!(
                    "[types] witness table for conformance {conf:#x}: flags {flags:#x}, size {wt_size_words}, private {priv_words}, instantiator {instantiator:#x}, pattern [{}]",
                    words.join(" ")
                );
            }
            let copy_words = if has_generic_wt { wt_size_words } else { 1 };

            let mut buf = vec![0usize; priv_words + full_words].into_boxed_slice();
            if has_pattern {
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        pat_addr as *const usize,
                        buf.as_mut_ptr().add(priv_words),
                        copy_words,
                    );
                }
            } else {
                buf[priv_words] = conf;
            }
            let raw = Box::into_raw(buf) as *mut usize;
            let wt_ptr = unsafe { raw.add(priv_words) as usize };
            apply_resilient_witnesses(conf, wt_ptr as *mut usize, full_words, resilient_off);

            {
                let mut reg = meta_reg().lock().unwrap();
                if let Some(&existing) = reg.witness_tables.get(&key) {
                    return existing as *const c_void;
                }
                reg.witness_tables.insert(key, wt_ptr);
                reg.mutable_witness_tables.insert(wt_ptr);
            }

            if instantiator != 0 {
                let _ = invoke_generic_callback(
                    instantiator,
                    wt_ptr,
                    type_meta as usize,
                    instantiation_args as usize,
                );
            }
            return wt_ptr as *const c_void;
        }
    }

    let protocol = if !is_valid_user_ptr(conf, 4) {
        "an unresolved conformance".to_owned()
    } else {
        match resolve_rel_indirectable(conf) {
            0 => format!("a protocol nothing defines{}", missing_import(conf)),
            p => protocol_name(p),
        }
    };
    report_type_error("cannot build the witness table of conformance", &format!("{}: {protocol}", crate::type_names::metadata_name(type_meta as usize)));
    std::ptr::null()
}

pub extern "C" fn swift_getAssociatedTypeWitness(
    _request: usize,
    wtable: *const c_void,
    conforming_type: *const c_void,
    req_base: *const c_void,
    assoc_type: *const c_void,
) -> MetadataResponse {
    let key = (wtable as usize, conforming_type as usize, assoc_type as usize);
    if let Some(&cached) = meta_reg().lock().unwrap().assoc_types.get(&key) {
        return MetadataResponse {
            value: cached as *const c_void,
            state: 0,
        };
    }

    // The requirements base descriptor (`TL`) sits one requirement before the first, so
    // the witness for a requirement is `wtable[(requirement - req_base) / 8]`.
    if is_valid_user_ptr(wtable as usize, 8)
        && is_valid_user_ptr(req_base as usize, 4)
        && (assoc_type as usize) >= (req_base as usize)
    {
        let diff = (assoc_type as usize) - (req_base as usize);
        if diff.is_multiple_of(8) && diff >= 8 && diff / 8 < 512 {
            let slot = diff / 8;
            let entry = unsafe { *((wtable as *const usize).add(slot)) };
            let resolved: Option<usize> = if entry == 0 {
                None
            } else if (entry & 1) == 0 {
                if is_valid_user_ptr(entry, 8) {
                    Some(entry)
                } else {
                    None
                }
            } else {
                // Bit 0 set: tagged pointer to mangled associated type name (`"yt"`, `"x"`, `"q_"`, etc.).
                let name_ptr = (entry & !1) as *const u8;
                let name_len = symbolic_mangled_name_len(name_ptr);
                if name_len > 0 {
                    let bytes = unsafe { std::slice::from_raw_parts(name_ptr, name_len) };
                    let gargs = generic_args_ptr_for_metadata(conforming_type);
                    let meta = if bytes == b"x" && is_valid_user_ptr(gargs as usize, 8) {
                        unsafe { *gargs }
                    } else if bytes == b"q_" && is_valid_user_ptr(gargs as usize, 8) {
                        unsafe { *gargs.add(1) }
                    } else if bytes == b"q0_" && is_valid_user_ptr(gargs as usize, 8) {
                        unsafe { *gargs.add(2) }
                    } else {
                        let ctx = swift_getTypeContextDescriptor(conforming_type);
                        crate::demangle::resolve_mangled_type(name_ptr, name_len, ctx, gargs)
                    };
                    if is_valid_user_ptr(meta as usize, 8) {
                        Some(meta as usize)
                    } else {
                        None
                    }
                } else {
                    None
                }
            };

            if let Some(m) = resolved {
                let mut reg = meta_reg().lock().unwrap();
                if reg.mutable_witness_tables.contains(&(wtable as usize)) {
                    unsafe {
                        *((wtable as *mut usize).add(slot)) = m;
                    }
                }
                reg.assoc_types.insert(key, m);
                return MetadataResponse {
                    value: m as *const c_void,
                    state: 0,
                };
            }
        }
    }

    report_type_error(
        "cannot resolve an associated type of",
        &describe_descriptor(swift_getTypeContextDescriptor(conforming_type)),
    );
    MetadataResponse { value: std::ptr::null(), state: 0 }
}

/// Resolves a tagged associated-conformance witness: an accessor reached through a
/// (possibly indirect) relative pointer, or a mangled conformance resolved by looking up
/// the associated type's conformance to the requirement's protocol.
fn resolve_associated_conformance(
    name: usize,
    wtable: *const c_void,
    conforming_type: *const c_void,
    assoc_type: *const c_void,
    assoc_conformance: *const c_void,
) -> Option<usize> {
    let tag = unsafe { *(name as *const u8) };
    if tag == 0x07 || tag == 0x08 {
        let rel = unsafe { std::ptr::read_unaligned((name + 1) as *const i32) } as isize;
        let mut target = (name as isize + 1 + rel) as usize;
        if tag == 0x08 {
            if !is_valid_user_ptr(target, 8) {
                return None;
            }
            target = unsafe { *(target as *const usize) };
        }
        let ret = crate::swiftcc::swift_call(&crate::swiftcc::SwiftCall {
            func: target as u64,
            ints: [assoc_type as u64, conforming_type as u64, wtable as u64, 0, 0, 0],
            ..Default::default()
        });
        let wt = ret.ints[0] as usize;
        return is_valid_user_ptr(wt, 8).then_some(wt);
    }
    runtime_associated_conformance(assoc_type, assoc_conformance)
}

/// The conformance of `assoc_type` to the protocol an associated-conformance requirement
/// of a runtime-defined protocol names.
fn runtime_associated_conformance(assoc_type: *const c_void, assoc_conformance: *const c_void) -> Option<usize> {
    let proto = *runtime_assoc_protocols().lock().unwrap().get(&(assoc_conformance as usize))?;
    let wt = swift_conformsToProtocol(assoc_type, proto as *const c_void) as usize;
    (wt != 0).then_some(wt)
}

fn runtime_assoc_protocols() -> &'static Mutex<HashMap<usize, usize>> {
    static MAP: OnceLock<Mutex<HashMap<usize, usize>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Records that the associated-conformance requirement at `requirement` requires a
/// conformance to `proto` (used for runtime-defined protocols such as `SwiftUI.View`).
pub fn set_associated_conformance_protocol(requirement: usize, proto: *const ProtocolDescriptor) {
    runtime_assoc_protocols().lock().unwrap().insert(requirement, proto as usize);
}

pub extern "C" fn swift_getAssociatedConformanceWitness(
    wtable: *const c_void,
    conforming_type: *const c_void,
    assoc_type: *const c_void,
    req_base: *const c_void,
    assoc_conformance: *const c_void,
) -> *const c_void {
    let key = (wtable as usize, assoc_type as usize, assoc_conformance as usize);
    if let Some(&cached) = meta_reg().lock().unwrap().assoc_confs.get(&key) {
        return cached as *const c_void;
    }

    // The witness is at `wtable[(assoc_conformance - req_base) / 8]`: a witness table once
    // resolved, otherwise (low bit set) a mangled name; `\x07`/`\x08` + a relative pointer
    // name an associated conformance accessor `(assocType, conformingType, wtable)`.
    if is_valid_user_ptr(wtable as usize, 8)
        && is_valid_user_ptr(req_base as usize, 4)
        && (assoc_conformance as usize) >= (req_base as usize)
    {
        let diff = (assoc_conformance as usize) - (req_base as usize);
        if diff.is_multiple_of(8) && diff >= 8 && diff / 8 < 512 {
            let slot = diff / 8;
            let entry = unsafe { *((wtable as *const usize).add(slot)) };
            if is_valid_user_ptr(entry, 8) && (entry & 1) == 0 {
                meta_reg().lock().unwrap().assoc_confs.insert(key, entry);
                return entry as *const c_void;
            }
            let resolved = if entry & 1 == 1 && is_valid_user_ptr(entry & !1, 5) {
                resolve_associated_conformance(entry & !1, wtable, conforming_type, assoc_type, assoc_conformance)
            } else {
                runtime_associated_conformance(assoc_type, assoc_conformance)
            };
            if let Some(wt) = resolved {
                let mut reg = meta_reg().lock().unwrap();
                if reg.mutable_witness_tables.contains(&(wtable as usize)) {
                    unsafe { *((wtable as *mut usize).add(slot)) = wt };
                }
                reg.assoc_confs.insert(key, wt);
                return wt as *const c_void;
            }
        }
    }

    report_type_error(
        "cannot prove an associated type's conformance",
        &format!("{} of {}", crate::type_names::metadata_name(assoc_type as usize), crate::type_names::metadata_name(conforming_type as usize)),
    );
    std::ptr::null()
}

/// Resolves the underlying type (or conformance) `index` of a runtime-defined opaque type.
pub type HostOpaqueResolver = fn(desc: usize, args: &[usize], index: usize) -> Option<usize>;

fn host_opaque_types() -> &'static Mutex<HashMap<usize, (usize, HostOpaqueResolver)>> {
    static MAP: OnceLock<Mutex<HashMap<usize, (usize, HostOpaqueResolver)>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Registers an opaque type descriptor defined by the runtime (a framework function's
/// `some P` result) with `num_key_args` generic key arguments.
pub fn register_host_opaque_type(desc: usize, num_key_args: usize, resolve: HostOpaqueResolver) {
    host_opaque_types().lock().unwrap().insert(desc, (num_key_args, resolve));
}

fn opaque_cache() -> &'static Mutex<HashMap<(usize, Vec<usize>, usize), usize>> {
    static MAP: OnceLock<Mutex<HashMap<(usize, Vec<usize>, usize), usize>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

fn opaque_key_args(desc: usize, arguments: *const *const c_void) -> Vec<usize> {
    let n = if let Some(&(n, _)) = host_opaque_types().lock().unwrap().get(&desc) {
        n
    } else {
        crate::type_names::generic_counts(desc).map(|c| c.2).unwrap_or(0)
    };
    if arguments.is_null() {
        return Vec::new();
    }
    (0..n).map(|i| unsafe { *arguments.add(i) } as usize).collect()
}

/// The underlying type argument `index` of opaque type `desc` (a type, or for a conformance
/// entry a witness table), instantiated with the key arguments `args`.
pub fn opaque_type_metadata(desc: usize, args: &[usize], index: usize) -> Option<usize> {
    let key = (desc, args.to_vec(), index);
    if let Some(&m) = opaque_cache().lock().unwrap().get(&key) {
        return Some(m);
    }
    let host = host_opaque_types().lock().unwrap().get(&desc).copied();
    let resolved = if let Some((_, resolve)) = host {
        resolve(desc, args, index)
    } else {
        if !is_valid_user_ptr(desc, 4) || unsafe { *(desc as *const u32) } & 0x1f != 4 {
            return None;
        }
        let flags = unsafe { *(desc as *const u32) };
        let num_underlying = (flags >> 16) as usize;
        if index >= num_underlying {
            return None;
        }
        let names = match crate::type_names::generic_counts(desc) {
            Some((_, num_reqs, _, _, reqs)) => reqs + num_reqs * 12,
            None => desc + 8,
        };
        let name = resolve_rel_direct(names + index * 4) as *const u8;
        let len = crate::type_names::mangled_name_len(name);
        crate::type_names::resolve_type_name(name, len, desc, args.as_ptr() as *const *const c_void)
    };
    let m = resolved.filter(|&m| is_valid_user_ptr(m, 8))?;
    opaque_cache().lock().unwrap().insert(key, m);
    Some(m)
}

fn trace_types() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("OBUNTU_MAC_TRACE_TYPES").is_some())
}

pub extern "C" fn swift_getOpaqueTypeMetadata2(
    _request: usize,
    arguments: *const *const c_void,
    descriptor: *const c_void,
    index: usize,
) -> MetadataResponse {
    let key_args = opaque_key_args(descriptor as usize, arguments);
    if let Some(m) = opaque_type_metadata(descriptor as usize, &key_args, index) {
        return MetadataResponse { value: m as *const c_void, state: 0 };
    }
    let arg0 = if arguments.is_null() { 0 } else { unsafe { *arguments as usize } };
    let reg = meta_reg().lock().unwrap();
    if let Some(&exact) = reg.opaque_types.get(&(descriptor as usize, index, arg0)) {
        return MetadataResponse {
            value: exact as *const c_void,
            state: 0,
        };
    }
    if arg0 != 0 {
        if let Some(&generic) = reg.opaque_types.get(&(descriptor as usize, index, 0)) {
            return MetadataResponse {
                value: generic as *const c_void,
                state: 0,
            };
        }
    }
    drop(reg);
    report_type_error("cannot resolve opaque type", &format!("{:#x}[{index}]", descriptor as usize));
    MetadataResponse { value: std::ptr::null(), state: 0 }
}

pub extern "C" fn swift_getOpaqueTypeMetadata(
    request: usize,
    arguments: *const *const c_void,
    descriptor: *const c_void,
    index: usize,
) -> MetadataResponse {
    swift_getOpaqueTypeMetadata2(request, arguments, descriptor, index)
}

pub extern "C" fn swift_getOpaqueTypeConformance2(
    arguments: *const *const c_void,
    descriptor: *const c_void,
    index: usize,
) -> *const c_void {
    let key_args = opaque_key_args(descriptor as usize, arguments);
    if let Some(wt) = opaque_type_metadata(descriptor as usize, &key_args, index) {
        return wt as *const c_void;
    }
    report_type_error("cannot resolve the conformance of opaque type", &format!("{:#x}[{index}]", descriptor as usize));
    std::ptr::null()
}

pub extern "C" fn swift_getOpaqueTypeConformance(
    arguments: *const *const c_void,
    descriptor: *const c_void,
    index: usize,
) -> *const c_void {
    swift_getOpaqueTypeConformance2(arguments, descriptor, index)
}

pub extern "C" fn swift_getForeignTypeMetadata(
    _request: usize,
    non_unique: *mut c_void,
) -> MetadataResponse {
    if non_unique.is_null() {
        return MetadataResponse {
            value: std::ptr::null(),
            state: 0,
        };
    }
    let mut reg = meta_reg().lock().unwrap();
    let ptr = *reg.foreign.entry(non_unique as usize).or_insert(non_unique as usize);
    MetadataResponse {
        value: ptr as *const c_void,
        state: 0,
    }
}

const VWT_ALIGN_MASK: u32 = 0xff;
const VWT_IS_NON_POD: u32 = 0x0001_0000;
const VWT_IS_NON_INLINE: u32 = 0x0002_0000;
const VWT_IS_NON_BITWISE_TAKABLE: u32 = 0x0010_0000;
const VWT_IS_NON_BITWISE_BORROWABLE: u32 = 0x0100_0000;
const VWT_IS_NON_COPYABLE: u32 = 0x0080_0000;
/// Inline storage of an existential/opaque value buffer: three words.
const INLINE_BUFFER_SIZE: usize = 3 * 8;

/// Lays out tuple elements in order: each starts at the next multiple of its alignment;
/// the tuple takes the widest alignment and the union of the element flags. Returns the
/// layout and each element's offset, as the runtime's `swift_getTupleTypeLayout*` do.
pub fn tuple_layout(elts: &[TypeLayout]) -> (TypeLayout, Vec<usize>) {
    let mut size = 0usize;
    let mut align_mask = 0u32;
    let mut flags = 0u32;
    let mut xi = 0u32;
    let mut offsets = Vec::with_capacity(elts.len());
    for e in elts {
        let mask = e.flags & VWT_ALIGN_MASK;
        size = (size + mask as usize) & !(mask as usize);
        offsets.push(size);
        size += e.size;
        align_mask = align_mask.max(mask);
        flags |= e.flags & (VWT_IS_NON_POD | VWT_IS_NON_BITWISE_TAKABLE | VWT_IS_NON_BITWISE_BORROWABLE | VWT_IS_NON_COPYABLE);
        xi = xi.max(e.extra_inhabitant_count);
    }
    let stride = ((size + align_mask as usize) & !(align_mask as usize)).max(1);
    let inline = size <= INLINE_BUFFER_SIZE && align_mask < 8 && flags & VWT_IS_NON_BITWISE_TAKABLE == 0;
    flags |= align_mask;
    if !inline {
        flags |= VWT_IS_NON_INLINE;
    }
    (TypeLayout { size, stride, flags, extra_inhabitant_count: xi }, offsets)
}

/// `size_t swift_getTupleTypeLayout2(TypeLayout *result, const TypeLayout *e0,
/// const TypeLayout *e1)`: returns the offset of the second element.
pub extern "C" fn swift_getTupleTypeLayout2(result: *mut TypeLayout, e0: *const TypeLayout, e1: *const TypeLayout) -> usize {
    if result.is_null() || e0.is_null() || e1.is_null() {
        return 0;
    }
    let (layout, offs) = tuple_layout(unsafe { &[*e0, *e1] });
    unsafe { *result = layout };
    offs[1]
}

/// `struct { uint32_t offset1, offset2; } swift_getTupleTypeLayout3(TypeLayout *result,
/// const TypeLayout *e0, *e1, *e2)`: both offsets packed into one 64-bit return.
pub extern "C" fn swift_getTupleTypeLayout3(
    result: *mut TypeLayout,
    e0: *const TypeLayout,
    e1: *const TypeLayout,
    e2: *const TypeLayout,
) -> u64 {
    if result.is_null() || e0.is_null() || e1.is_null() || e2.is_null() {
        return 0;
    }
    let (layout, offs) = tuple_layout(unsafe { &[*e0, *e1, *e2] });
    unsafe { *result = layout };
    (offs[1] as u32 as u64) | ((offs[2] as u32 as u64) << 32)
}

/// `void swift_getTupleTypeLayout(TypeLayout *result, uint32_t *elementOffsets,
/// TupleTypeFlags flags, const TypeLayout * const *elements)`: offsets for every element
/// (the element count is in the low 16 bits of `flags`).
pub extern "C" fn swift_getTupleTypeLayout(
    result: *mut TypeLayout,
    offsets_out: *mut u32,
    flags: usize,
    elements: *const *const TypeLayout,
) {
    let n = flags & 0xffff;
    if result.is_null() || (n > 0 && elements.is_null()) {
        return;
    }
    let elts: Vec<TypeLayout> = (0..n).map(|i| unsafe { **elements.add(i) }).collect();
    let (layout, offs) = tuple_layout(&elts);
    unsafe { *result = layout };
    if !offsets_out.is_null() {
        for (i, o) in offs.iter().enumerate() {
            unsafe { *offsets_out.add(i) = *o as u32 };
        }
    }
}

/// The element labels passed to the tuple metadata functions.
fn tuple_labels(labels: *const c_char) -> String {
    if !is_valid_user_ptr(labels as usize, 1) {
        return String::new();
    }
    unsafe { std::ffi::CStr::from_ptr(labels) }.to_string_lossy().into_owned()
}

pub extern "C" fn swift_getTupleTypeMetadata(
    _request: usize,
    flags: usize,
    elements: *const *const c_void,
    labels: *const c_char,
    _proposed_witnesses: *const ValueWitnessTable,
) -> MetadataResponse {
    let n = if elements.is_null() { 0 } else { flags & 0xffff };
    if n == 0 {
        // `()` has one metadata record, the one `_$sytN` names.
        return MetadataResponse { value: lookup_known_mangled_type("yt").unwrap_or(std::ptr::null()), state: 0 };
    }
    let elems: Vec<usize> = (0..n).map(|i| unsafe { *elements.add(i) as usize }).collect();
    MetadataResponse { value: crate::tuple_meta::labelled_tuple_metadata(&elems, &tuple_labels(labels)), state: 0 }
}

pub extern "C" fn swift_getTupleTypeMetadata2(
    _request: usize,
    elt0: *const c_void,
    elt1: *const c_void,
    labels: *const c_char,
    _proposed_witnesses: *const ValueWitnessTable,
) -> MetadataResponse {
    let value = crate::tuple_meta::labelled_tuple_metadata(&[elt0 as usize, elt1 as usize], &tuple_labels(labels));
    MetadataResponse { value, state: 0 }
}

pub extern "C" fn swift_getTupleTypeMetadata3(
    _request: usize,
    elt0: *const c_void,
    elt1: *const c_void,
    elt2: *const c_void,
    labels: *const c_char,
    _proposed_witnesses: *const ValueWitnessTable,
) -> MetadataResponse {
    let elems = [elt0 as usize, elt1 as usize, elt2 as usize];
    MetadataResponse { value: crate::tuple_meta::labelled_tuple_metadata(&elems, &tuple_labels(labels)), state: 0 }
}

const FN_NUM_PARAMS: usize = 0xffff;
const FN_HAS_PARAM_FLAGS: usize = 0x0200_0000;

/// `FunctionTypeMetadata`: kind, flags, result, parameter types, then parameter flags. The
/// value is `{ function, context }` for Swift closures, a block object, or a bare pointer.
fn get_function_meta_impl(flags: usize, params: Vec<usize>, param_flags: Vec<u32>, result: *const c_void) -> *const c_void {
    let key = (flags, params, param_flags, result as usize);
    let mut reg = meta_reg().lock().unwrap();
    if let Some(&m) = reg.functions.get(&key) {
        return m as *const c_void;
    }
    let vwt = match (flags >> 16) & 0xff {
        0 => crate::value_witness::closure_vwt(),
        1 => make_class_existential_vwt(8),
        _ => make_pod_vwt_with_xi(8, 8, 1),
    };
    let (params, param_flags) = (&key.1, &key.2);
    let mut words = vec![0usize; 4 + params.len() + param_flags.len().div_ceil(2)];
    words[0] = vwt as usize;
    words[1] = KIND_FUNCTION;
    words[2] = flags;
    words[3] = result as usize;
    words[4..4 + params.len()].copy_from_slice(params);
    let base = Box::leak(words.into_boxed_slice()).as_mut_ptr();
    let tail = unsafe { base.add(4 + params.len()) } as *mut u32;
    for (i, &f) in param_flags.iter().enumerate() {
        unsafe { *tail.add(i) = f };
    }
    let meta = unsafe { base.add(1) } as usize;
    reg.functions.insert(key, meta);
    meta as *const c_void
}

pub extern "C" fn swift_getFunctionTypeMetadata(
    flags: usize,
    parameters: *const *const c_void,
    param_flags: *const u32,
    result: *const c_void,
) -> *const c_void {
    let n = if parameters.is_null() { 0 } else { flags & FN_NUM_PARAMS };
    let params = (0..n).map(|i| unsafe { *parameters.add(i) as usize }).collect();
    let with_flags = flags & FN_HAS_PARAM_FLAGS != 0 && !param_flags.is_null();
    let param_flags = if with_flags { (0..n).map(|i| unsafe { *param_flags.add(i) }).collect() } else { Vec::new() };
    get_function_meta_impl(flags, params, param_flags, result)
}

pub extern "C" fn swift_getFunctionTypeMetadata0(flags: usize, result: *const c_void) -> *const c_void {
    get_function_meta_impl(flags, Vec::new(), Vec::new(), result)
}

pub extern "C" fn swift_getFunctionTypeMetadata1(
    flags: usize,
    arg0: *const c_void,
    result: *const c_void,
) -> *const c_void {
    get_function_meta_impl(flags, vec![arg0 as usize], Vec::new(), result)
}

pub extern "C" fn swift_getFunctionTypeMetadata2(
    flags: usize,
    arg0: *const c_void,
    arg1: *const c_void,
    result: *const c_void,
) -> *const c_void {
    get_function_meta_impl(flags, vec![arg0 as usize, arg1 as usize], Vec::new(), result)
}

pub extern "C" fn swift_getFunctionTypeMetadata3(
    flags: usize,
    arg0: *const c_void,
    arg1: *const c_void,
    arg2: *const c_void,
    result: *const c_void,
) -> *const c_void {
    get_function_meta_impl(flags, vec![arg0 as usize, arg1 as usize, arg2 as usize], Vec::new(), result)
}

pub extern "C" fn swift_getMetatypeMetadata(instance_type: *const c_void) -> *const c_void {
    let mut reg = meta_reg().lock().unwrap();
    let ptr = *reg.metatypes.entry(instance_type as usize).or_insert_with(|| {
        alloc_type_metadata(KIND_METATYPE, 8, 8, instance_type, 0, 0) as usize
    });
    ptr as *const c_void
}

pub extern "C" fn swift_getExistentialMetatypeMetadata(
    instance_type: *const c_void,
) -> *const c_void {
    // The type, then a witness table for each of the protocols (Objective-C's have none).
    let tables = lookup_existential_info(instance_type).map_or(0, |i| i.protocols.iter().filter(|&&p| p & OBJC_PROTOCOL_BIT == 0).count());
    let mut reg = meta_reg().lock().unwrap();
    let ptr = *reg
        .existential_metatypes
        .entry(instance_type as usize)
        .or_insert_with(|| {
            alloc_type_metadata(KIND_EXISTENTIAL_METATYPE, 8 + 8 * tables, 8, instance_type, 0, 0) as usize
        });
    ptr as *const c_void
}

pub fn lookup_existential_info(meta: *const c_void) -> Option<ExistentialTypeInfo> {
    if (meta as usize) < 0x1000 {
        return None;
    }
    meta_reg()
        .lock()
        .unwrap()
        .existential_info
        .get(&(meta as usize))
        .cloned()
}

/// Marks an Objective-C protocol in a list of protocol references.
pub const OBJC_PROTOCOL_BIT: usize = 1;

pub extern "C" fn swift_getExistentialTypeMetadata(
    class_constraint: i32,
    superclass: *const c_void,
    num_protocols: usize,
    protocols: *const *const c_void,
) -> *const c_void {
    let mut protos = Vec::with_capacity(num_protocols);
    if !protocols.is_null() {
        for i in 0..num_protocols {
            protos.push(unsafe { *protocols.add(i) as usize });
        }
    }
    // `any Error` is one reference to a box that knows its type.
    let is_error = protos.len() == 1 && lookup_known_protocol("s5ErrorP") == Some(protos[0]);
    let key = (class_constraint, superclass as usize, protos.clone());
    let mut reg = meta_reg().lock().unwrap();
    // `Any` has one metadata record, the one `_$sypN` names.
    if class_constraint != 0 && superclass.is_null() && protos.is_empty() {
        let any = reg.mangled["yp"];
        reg.existential_info.entry(any).or_insert(ExistentialTypeInfo { class_constraint, superclass: 0, protocols: protos });
        return any as *const c_void;
    }
    if let Some(&existing) = reg.existentials.get(&key) {
        return existing as *const c_void;
    }
    // Class-constrained existential (`class_constraint == 0`): 1 object word + N witness words.
    // Opaque existential (`class_constraint != 0`): 3 value words + metadata word + N witness words.
    // Objective-C protocols (marked with the low bit) have no witness table.
    let tables = protos.iter().filter(|&&p| p & OBJC_PROTOCOL_BIT == 0).count();
    let words = if class_constraint == 0 { 1 + tables } else { 4 + tables };
    let size = words * std::mem::size_of::<usize>();
    let proto0 = protos.first().copied().unwrap_or(0);
    let vwt = if is_error {
        crate::value_witness::collection_vwt()
    } else if class_constraint == 0 {
        make_class_existential_vwt(size)
    } else {
        make_opaque_existential_vwt(size)
    };
    let full = Box::into_raw(Box::new(FullTypeMetadata {
        vwt,
        kind: KIND_EXISTENTIAL,
        descriptor: superclass,
        arg0: num_protocols,
        arg1: class_constraint as usize,
        arg2: proto0,
        arg3: 0,
    }));
    let ptr = unsafe { (&(*full).kind) as *const usize as usize };
    reg.existentials.insert(key, ptr);
    reg.existential_info.insert(
        ptr,
        ExistentialTypeInfo {
            class_constraint,
            superclass: superclass as usize,
            protocols: protos,
        },
    );
    ptr as *const c_void
}

pub extern "C" fn swift_getTypeByMangledNameInContext(
    name: *const u8,
    name_len: usize,
    context: *const c_void,
    generic_args: *const *const c_void,
) -> *const c_void {
    crate::demangle::resolve_mangled_type(name, name_len, context, generic_args)
}

/// The Swift class metadata for `cls` when it is a Swift class (whose metadata *is* its
/// Objective-C class object): either a realized class that records its raw Swift class, or
/// a raw class whose `class_data_bits` carry the Swift-stable/legacy flags.
fn swift_class_metadata_for(cls: usize) -> Option<usize> {
    if is_known_objc_class(cls) {
        let raw = unsafe { (*(cls as *const obuntu_abi_objc::runtime::ObjcClass)).raw_swift_cls };
        if raw >= 0x10000 {
            return Some(raw);
        }
        return None;
    }
    if obuntu_abi_objc::macho_init::canonical_objc_class(cls).is_some() {
        let data_bits = unsafe { *((cls + 0x20) as *const usize) };
        if data_bits & 0x3 != 0 {
            return Some(cls);
        }
    }
    None
}

/// `swift_getObjCClassMetadata`: Swift classes are their own metadata; only pure
/// Objective-C classes get an `ObjCClassWrapper`.
pub extern "C" fn swift_getObjCClassMetadata(the_class: *const c_void) -> *const c_void {
    if the_class.is_null() {
        return std::ptr::null();
    }
    if let Some(swift) = swift_class_metadata_for(the_class as usize) {
        return swift as *const c_void;
    }
    let mut reg = meta_reg().lock().unwrap();
    if let Some(&existing) = reg.objc_classes.get(&(the_class as usize)) {
        return existing as *const c_void;
    }
    static VALUES: OnceLock<usize> = OnceLock::new();
    let vwt = *VALUES.get_or_init(|| make_class_existential_vwt(8) as usize) as *const ValueWitnessTable;
    let wrapper = alloc_type_metadata_with_vwt(vwt, KIND_OBJC_CLASS_WRAPPER, the_class, 0, 0) as usize;
    reg.objc_classes.insert(the_class as usize, wrapper);
    reg.objc_wrapper_to_class.insert(wrapper, the_class as usize);
    wrapper as *const c_void
}

pub extern "C" fn swift_getObjCClassFromMetadata(meta: *const c_void) -> *const c_void {
    if (meta as usize) < 0x1000 {
        return std::ptr::null();
    }
    if let Some(&cls) = meta_reg().lock().unwrap().objc_wrapper_to_class.get(&(meta as usize)) {
        return cls as *const c_void;
    }
    if metadata_kind(meta) == KIND_OBJC_CLASS_WRAPPER {
        return unsafe { *((meta as *const usize).add(1)) as *const c_void };
    }
    if is_known_objc_class(meta as usize) {
        return meta;
    }
    meta
}

pub extern "C" fn swift_getObjCClassFromObject(obj: *const c_void) -> *const c_void {
    if (obj as usize) < 0x1000 {
        return std::ptr::null();
    }
    if is_objc_instance(obj) {
        return object_getClass(obj) as *const c_void;
    }
    let isa = (unsafe { *(obj as *const usize) } & crate::concurrency::SWIFT_ISA_MASK) as *const c_void;
    swift_getObjCClassFromMetadata(isa)
}

pub extern "C" fn swift_getInitializedObjCClass(the_class: *mut c_void) -> *mut c_void {
    // Preserve the raw Swift `@objc` class metadata pointer so guest Swift vtable dispatch
    // (`call *0xa0(%rax)`) and field-offset reads hit the real Mach-O metadata; ObjC dispatch
    // (`object_getClass`, `objc_msgSend`, `class_createInstance`, `swift_dynamicCastClass`)
    // transparently resolves raw pointers to their canonical realized `ObjcClass*`.
    the_class
}

/// Read `(size, align)` from a Swift `*const TypeLayout` (`VWT + 0x40`).
/// Falls back to `(8, 8)` if the pointer is null, unaligned, or invalid.
fn read_type_layout_safe(ptr: *const c_void) -> (usize, usize) {
    if !is_valid_user_ptr(ptr as usize, 8) {
        return (8, 8);
    }
    let tl = unsafe { *(ptr as *const TypeLayout) };
    let size = if tl.size <= (1 << 24) { tl.size } else { 8 };
    let align = (((tl.flags & 0xff) as usize) + 1).clamp(1, 64);
    (size, align)
}

/// Extra-inhabitant count of a field `TypeLayout` (0 when unreadable).
fn read_type_layout_xi(ptr: *const c_void) -> u32 {
    if !is_valid_user_ptr(ptr as usize, 8) {
        return 0;
    }
    let tl = unsafe { *(ptr as *const TypeLayout) };
    if tl.size > (1 << 24) {
        return 0;
    }
    tl.extra_inhabitant_count.min(0x7fff_ffff)
}

fn read_type_layout_flags(ptr: *const c_void) -> u32 {
    if is_valid_user_ptr(ptr as usize, 8) {
        unsafe { (*(ptr as *const TypeLayout)).flags }
    } else {
        0
    }
}

/// Read `(size, align)` for class metadata field layout, accepting both Swift 5
/// `*const TypeLayout` (`VWT + 0x40`) and legacy `*const Metadata` pointers.
fn read_class_field_layout_safe(ptr: *const c_void) -> (usize, usize) {
    let addr = ptr as usize;
    if !is_valid_user_ptr(addr, 8) {
        return (8, 8);
    }
    let w0 = unsafe { *(addr as *const usize) };
    let w1 = unsafe { *((addr + 8) as *const usize) };
    let looks_like_meta = (KIND_STRUCT..=KIND_EXISTENTIAL_METATYPE).contains(&w0)
        && (w1 == 0 || w1 >= MIN_VALID_USER_ADDR);
    if looks_like_meta {
        return (metadata_size(ptr).max(1), metadata_align(ptr).clamp(1, 64));
    }
    read_type_layout_safe(ptr)
}

thread_local! {
    static IN_CLASS_LAYOUT: std::cell::RefCell<HashSet<usize>> =
        std::cell::RefCell::new(HashSet::new());
}

/// Inspect a Swift or ObjC superclass pointer at `meta + 0x08` to find its instance size & alignment.
/// If the superclass is an uninitialized Swift class metadata (`(data_bits & 3) != 0` with
/// `instance_size == 0`), completes the superclass first via `swift_getSingletonMetadata` so
/// subclass fields never overlap superclass fields.
fn superclass_layout(meta: *mut c_void) -> (usize, usize) {
    let maddr = meta as usize;
    if !is_valid_user_ptr(maddr, 8) {
        return (16, 8);
    }
    let super_ptr = unsafe { *((maddr + 0x08) as *const usize) };
    if !is_valid_user_ptr(super_ptr, 8) {
        return (16, 8);
    }
    // Check Swift `TargetClassMetadata` header (`+0x20` Swift data bits, `+0x30` instance_size,
    // `+0x34` align_mask) BEFORE `canonical_objc_class`, because a realized Swift class's live
    // Swift metadata carries the true post-completion `instance_size`.
    if !is_known_objc_class(super_ptr) {
        let data_bits = unsafe { *((super_ptr + 0x20) as *const usize) };
        if (data_bits & 0x3) != 0 {
            let mut inst_sz = unsafe { *((super_ptr + 0x30) as *const u32) } as usize;
            if inst_sz == 0 && super_ptr != maddr {
                let super_desc = unsafe { *((super_ptr + 0x40) as *const usize) };
                if is_valid_user_ptr(super_desc, 4) {
                    let entered = IN_CLASS_LAYOUT.with(|s| s.borrow_mut().insert(super_ptr));
                    if entered {
                        let _ = swift_getSingletonMetadata(0, super_desc as *const c_void);
                        IN_CLASS_LAYOUT.with(|s| s.borrow_mut().remove(&super_ptr));
                    }
                    inst_sz = unsafe { *((super_ptr + 0x30) as *const u32) } as usize;
                }
            }
            let align_mask = unsafe { *((super_ptr + 0x34) as *const u16) } as usize;
            let valid_mask = align_mask < 64 && ((align_mask + 1).is_power_of_two());
            if (16..=65536).contains(&inst_sz) {
                let align = if valid_mask { (align_mask + 1).max(8) } else { 8 };
                return (inst_sz, align);
            }
        }
    }
    if let Some(canon) = canonical_objc_class(super_ptr) {
        let sz = class_getInstanceSize(canon as *const ObjcClass);
        return (sz.max(16), 8);
    }
    if is_known_objc_class(super_ptr) {
        let sz = class_getInstanceSize(super_ptr as *const ObjcClass);
        return (sz.max(16), 8);
    }
    let inst_sz = unsafe { *((super_ptr + 0x30) as *const u32) } as usize;
    let align_mask = unsafe { *((super_ptr + 0x34) as *const u16) } as usize;
    let valid_mask = align_mask < 64 && ((align_mask + 1).is_power_of_two());
    if valid_mask && (16..=65536).contains(&inst_sz) {
        return (inst_sz, (align_mask + 1).max(8));
    }
    (16, 8)
}

/// Compute Swift 5/6 struct field offsets (`u32`) and install a fresh mutable
/// `ValueWitnessTable` at `meta - 8` with exact `size`, `stride`, and `flags`.
pub extern "C" fn swift_initStructMetadata(
    meta: *mut c_void,
    _layout_flags: usize,
    num_fields: usize,
    field_types: *const *const c_void,
    offsets_out: *mut u32,
) {
    let mut offset = 0usize;
    let mut max_align = 1usize;
    // A struct inherits the largest extra-inhabitant count of its fields (Swift ABI), which is
    // what lets `Optional<Struct>` reuse a field's spare values instead of adding a tag byte.
    let mut max_xi = 0u32;
    let mut field_flags = 0u32;
    let nf = num_fields;
    for i in 0..nf {
        let ftype = if field_types.is_null() {
            std::ptr::null()
        } else {
            unsafe { *field_types.add(i) }
        };
        let (f_size, f_align) = read_type_layout_safe(ftype);
        max_xi = max_xi.max(read_type_layout_xi(ftype));
        field_flags |= read_type_layout_flags(ftype);
        offset = (offset + f_align - 1) & !(f_align - 1);
        if is_valid_user_ptr(offsets_out as usize, 4) {
            unsafe {
                *offsets_out.add(i) = offset as u32;
            }
        }
        offset += f_size;
        max_align = max_align.max(f_align);
    }
    let stride = if offset == 0 {
        1
    } else {
        (offset + max_align - 1) & !(max_align - 1)
    };
    if is_valid_user_ptr(meta as usize, 8) {
        let old_vwt = metadata_vwt(meta);
        let mut tbl = ValueWitnessTable {
            initialize_buffer_with_copy_of_buffer: pod_init_buf_copy,
            destroy: pod_destroy,
            initialize_with_copy: pod_copy,
            assign_with_copy: pod_copy,
            initialize_with_take: pod_copy,
            assign_with_take: pod_copy,
            get_enum_tag_single_payload: pod_get_enum_tag,
            store_enum_tag_single_payload: pod_store_enum_tag,
            size: 0,
            stride: 0,
            flags: 0,
            extra_inhabitant_count: 0,
            get_enum_tag: pod_enum_get_tag,
            destructive_project_enum_data: pod_enum_project_data,
            destructive_inject_enum_tag: pod_enum_inject_tag,
        };
        if !old_vwt.is_null() {
            unsafe {
                // Copy only the 0x58-byte base ValueWitnessTable (structs omit the 0x18-byte enum tail).
                std::ptr::copy_nonoverlapping(
                    old_vwt as *const u8,
                    &mut tbl as *mut ValueWitnessTable as *mut u8,
                    0x58,
                );
            }
        }
        // clear Incomplete (0x400000), IsNonInline (0x20000), align_mask (0xff)
        let preserved_flags = tbl.flags & !0x0042_00ff
            | field_flags & (VWT_IS_NON_POD | VWT_IS_NON_BITWISE_TAKABLE | VWT_IS_NON_BITWISE_BORROWABLE | VWT_IS_NON_COPYABLE);
        let non_inline = offset > 24 || max_align > 8 || (preserved_flags & 0x0010_0000) != 0;
        if tbl.initialize_buffer_with_copy_of_buffer as *const () as usize
            == pod_copy as *const () as usize
        {
            tbl.initialize_buffer_with_copy_of_buffer = pod_init_buf_copy;
        }
        tbl.size = offset;
        tbl.stride = stride;
        tbl.extra_inhabitant_count = max_xi;
        tbl.flags = preserved_flags
            | ((max_align - 1) as u32)
            | if non_inline { 0x0002_0000 } else { 0 };
        let vwt = Box::into_raw(Box::new(tbl));
        unsafe {
            *((meta as *mut *const ValueWitnessTable).sub(1)) = vwt;
        }
    }
}

/// Update Swift/ObjC `class_ro_t->ivars` direct field-offset globals (`ivar_t::offset`)
/// with the computed field offsets from `swift_initClassMetadata2`/`swift_updateClassMetadata2`.
fn update_swift_ro_ivar_offsets(ro: usize, computed_offsets: &[usize]) {
    if computed_offsets.is_empty() || !is_valid_user_ptr(ro, 8) {
        return;
    }
    let ro_flags = unsafe { *(ro as *const u32) };
    if (ro_flags & 1) != 0 {
        return; // RO_META
    }
    let ivars_ptr = unsafe { *((ro + 0x30) as *const usize) };
    if !is_valid_user_ptr(ivars_ptr, 8) {
        return;
    }
    let entsize = (unsafe { *(ivars_ptr as *const u32) } & !3) as usize;
    let count = unsafe { *((ivars_ptr + 4) as *const u32) } as usize;
    if !(32..=128).contains(&entsize) || count == 0 || count > 1024 {
        return;
    }
    for (i, &field_off) in computed_offsets.iter().enumerate().take(count) {
        let ent = ivars_ptr + 8 + i * entsize;
        let off_ptr = unsafe { *(ent as *const usize) };
        if is_valid_user_ptr(off_ptr, 4) {
            let cur = unsafe { *(off_ptr as *const u32) };
            let want = field_off as u32;
            if cur != want {
                unsafe extern "C" {
                    fn mprotect(addr: *mut c_void, len: usize, prot: i32) -> i32;
                }
                let page = off_ptr & !0xfff;
                let len = ((off_ptr + 4) - page + 0xfff) & !0xfff;
                let _ = unsafe { mprotect(page as *mut c_void, len, 3) }; // PROT_READ | PROT_WRITE
                unsafe {
                    *(off_ptr as *mut u32) = want;
                }
            }
        }
    }
}

fn layout_class_metadata_fields(
    self_meta: *mut c_void,
    num_fields: usize,
    field_types: *const *const c_void,
    field_offsets: *mut usize,
) -> MetadataResponse {
    crate::generic_class::install_superclass(self_meta as usize);
    let (mut offset, mut max_align) = superclass_layout(self_meta);
    if obuntu_abi_objc::macho_init::canonical_objc_class(self_meta as usize).is_some() {
        offset = offset.max(std::mem::size_of::<obuntu_abi_objc::runtime::ObjcObject>());
    }
    let nf = num_fields;
    let mut computed_offsets = Vec::with_capacity(nf);
    for i in 0..nf {
        let ftype = if field_types.is_null() {
            std::ptr::null()
        } else {
            unsafe { *field_types.add(i) }
        };
        let (fsize, falign) = read_class_field_layout_safe(ftype);
        offset = (offset + falign - 1) & !(falign - 1);
        if is_valid_user_ptr(field_offsets as usize, 8) {
            unsafe {
                *field_offsets.add(i) = offset;
            }
        }
        computed_offsets.push(offset);
        offset += fsize;
        max_align = max_align.max(falign);
    }
    let final_size = ((offset + max_align - 1) & !(max_align - 1)).max(16);
    let maddr = self_meta as usize;
    if is_valid_user_ptr(maddr, 8) && !is_known_objc_class(maddr) {
        let base = self_meta as *mut u8;
        let data_bits = unsafe { *(base.add(0x20) as *const usize) };
        if (data_bits & 0x3) != 0 {
            unsafe {
                *(base.add(0x30) as *mut u32) = final_size as u32;
                *(base.add(0x34) as *mut u16) = (max_align - 1) as u16;
            }
            let ro = data_bits & 0x0000_7fff_ffff_fff8;
            update_swift_ro_ivar_offsets(ro, &computed_offsets);
        }
        if let Some(canon) = obuntu_abi_objc::macho_init::canonical_objc_class(maddr) {
            let c = unsafe { &mut *(canon as *mut obuntu_abi_objc::runtime::ObjcClass) };
            let aligned = (final_size.saturating_add(16) + 15) & !15;
            if c.instance_size < aligned {
                c.instance_size = aligned;
            }
        }
    }
    // Return `MetadataDependency::None` (`rax = 0, rdx = 0`) so completion callers see complete layout.
    MetadataResponse {
        value: std::ptr::null(),
        state: 0,
    }
}

pub extern "C" fn swift_initClassMetadata2(
    self_meta: *mut c_void,
    _flags: usize,
    num_fields: usize,
    field_types: *const *const c_void,
    field_offsets: *mut usize,
) -> MetadataResponse {
    layout_class_metadata_fields(self_meta, num_fields, field_types, field_offsets)
}

pub extern "C" fn swift_updateClassMetadata2(
    self_meta: *mut c_void,
    _flags: usize,
    num_fields: usize,
    field_types: *const *const c_void,
    field_offsets: *mut usize,
) -> MetadataResponse {
    layout_class_metadata_fields(self_meta, num_fields, field_types, field_offsets)
}

// --- Enum Metadata Initialization & Tag Operations ---

fn enum_tag_byte_count(payload_size: usize, empty_cases: u32, payload_cases: u32) -> usize {
    let empty_tags = if empty_cases == 0 {
        0u32
    } else if payload_size >= 4 {
        1
    } else {
        let payload_bits = (payload_size * 8) as u32;
        let capacity = 1u64 << payload_bits;
        ((empty_cases as u64 + capacity - 1) / capacity) as u32
    };
    let total_tags = payload_cases.saturating_add(empty_tags);
    if total_tags <= 1 {
        0
    } else if total_tags <= 0x100 {
        1
    } else if total_tags <= 0x1_0000 {
        2
    } else {
        4
    }
}

fn load_le_bytes(ptr: *const u8, len: usize) -> u32 {
    let mut val = 0u32;
    for i in 0..len.min(4) {
        let b = unsafe { *ptr.add(i) } as u32;
        val |= b << (i * 8);
    }
    val
}

fn store_le_bytes(ptr: *mut u8, val: u32, len: usize) {
    for i in 0..len.min(4) {
        unsafe {
            *ptr.add(i) = ((val >> (i * 8)) & 0xff) as u8;
        }
    }
}

/// Completes an enum's value witnesses with its layout. The witnesses themselves stay the
/// compiler's, which know which payload each case holds; an enum without any is trivial.
fn complete_enum_vwt(meta: *mut c_void, size: usize, align: usize, xi: u32, payload_flags: u32) {
    if (meta as usize) < 0x1000 {
        return;
    }
    let old = metadata_vwt(meta);
    let compiled = !old.is_null() && unsafe { (*old).destroy as usize } != pod_destroy as *const () as usize;
    let vwt = if compiled {
        let v = copy_vwt(old);
        let non_inline = size > INLINE_BUFFER_SIZE || align > 8 || payload_flags & VWT_IS_NON_BITWISE_TAKABLE != 0;
        let kept = payload_flags
            & (VWT_IS_NON_POD | VWT_IS_NON_BITWISE_TAKABLE | VWT_IS_NON_BITWISE_BORROWABLE | VWT_IS_NON_COPYABLE);
        unsafe {
            (*v).size = size;
            (*v).stride = ((size + align - 1) & !(align - 1)).max(1);
            (*v).extra_inhabitant_count = xi;
            (*v).flags = (align - 1) as u32
                | kept
                | (*old).flags & VWT_IS_NON_POD
                | VWT_HAS_ENUM_WITNESSES
                | if non_inline { VWT_IS_NON_INLINE } else { 0 };
        }
        v as *const ValueWitnessTable
    } else {
        make_pod_vwt_with_xi(size, align, xi)
    };
    unsafe {
        *((meta as *mut usize).sub(1)) = vwt as usize;
    }
}

pub extern "C" fn swift_initEnumMetadataSingleCase(
    self_meta: *mut c_void,
    _flags: usize,
    payload_layout: *const TypeLayout,
) {
    if self_meta.is_null() {
        return;
    }
    let (psize, palign, pxi, pflags) = if payload_layout.is_null() {
        (0, 1, 0, 0)
    } else {
        let tl = unsafe { *payload_layout };
        (tl.size, ((tl.flags & 0xff) as usize) + 1, tl.extra_inhabitant_count, tl.flags)
    };
    complete_enum_vwt(self_meta, psize, palign, pxi, pflags);
    meta_reg().lock().unwrap().enums.insert(
        self_meta as usize,
        EnumLayoutInfo {
            payload_size: psize,
            num_payload_cases: 1,
            tag_bytes: 0,
        },
    );
}

pub extern "C" fn swift_initEnumMetadataSinglePayload(
    self_meta: *mut c_void,
    _flags: usize,
    payload_layout: *const TypeLayout,
    empty_cases: u32,
) {
    if self_meta.is_null() {
        return;
    }
    let (psize, palign, pxi, pflags) = if payload_layout.is_null() {
        (0, 1, 0, 0)
    } else {
        let tl = unsafe { *payload_layout };
        (tl.size, ((tl.flags & 0xff) as usize) + 1, tl.extra_inhabitant_count, tl.flags)
    };
    let (size, xi, tag_bytes) = if empty_cases <= pxi {
        (psize, pxi - empty_cases, 0)
    } else {
        let extra = empty_cases - pxi;
        let tb = enum_tag_byte_count(psize, extra, 1);
        (psize + tb, 0, tb)
    };
    complete_enum_vwt(self_meta, size, palign, xi, pflags);
    meta_reg().lock().unwrap().enums.insert(
        self_meta as usize,
        EnumLayoutInfo {
            payload_size: psize,
            num_payload_cases: 1,
            tag_bytes,
        },
    );
}

pub extern "C" fn swift_initEnumMetadataMultiPayload(
    self_meta: *mut c_void,
    _flags: usize,
    num_payloads: usize,
    payload_layouts: *const *const TypeLayout,
) {
    if !is_valid_user_ptr(self_meta as usize, 8) {
        return;
    }
    let mut psize = 0usize;
    let mut palign = 1usize;
    let mut pflags = 0u32;
    if is_valid_user_ptr(payload_layouts as usize, 8) {
        for i in 0..num_payloads.min(256) {
            let tl_ptr = unsafe { *payload_layouts.add(i) };
            if is_valid_user_ptr(tl_ptr as usize, 8) {
                let tl = unsafe { *tl_ptr };
                if tl.size <= (1 << 24) {
                    psize = psize.max(tl.size);
                    pflags |= tl.flags;
                    palign = palign.max((((tl.flags & 0xff) as usize) + 1).clamp(1, 64));
                }
            }
        }
    }
    let np = num_payloads as u32;
    let mut empty_cases = 0u32;
    let desc = swift_getTypeContextDescriptor(self_meta) as usize;
    if is_valid_user_ptr(desc, 4) {
        let dflags = unsafe { *(desc as *const u32) };
        if (dflags & 0x1f) == 18 {
            let num_payload_and_psize_off = unsafe { *((desc + 0x14) as *const u32) };
            let psize_off = (num_payload_and_psize_off >> 24) as usize;
            empty_cases = unsafe { *((desc + 0x18) as *const u32) };
            if psize_off >= 2 && psize_off < 32 {
                unsafe {
                    *((self_meta as *mut usize).add(psize_off)) = psize;
                }
            }
        }
    }
    let tag_bytes = enum_tag_byte_count(psize, empty_cases, np.max(1));
    let tags_for_empty = if psize >= 4 {
        (empty_cases > 0) as u32
    } else {
        empty_cases.div_ceil(1u32 << (psize * 8))
    };
    let used_tags = np.saturating_add(tags_for_empty);
    let xi = match tag_bytes {
        0 => 0,
        4 => 0x7fff_ffff,
        n => ((1u32 << (n * 8)).saturating_sub(used_tags)).min(0x7fff_ffff),
    };
    complete_enum_vwt(self_meta, psize + tag_bytes, palign, xi, pflags);
    // The compiler's own single-payload witnesses for an enum laid out at run time only call
    // themselves again; the runtime always supplies these two.
    unsafe {
        let vwt = metadata_vwt(self_meta) as *mut ValueWitnessTable;
        (*vwt).get_enum_tag_single_payload = swift_getMultiPayloadEnumTagSinglePayload;
        (*vwt).store_enum_tag_single_payload = swift_storeMultiPayloadEnumTagSinglePayload;
    }
    meta_reg().lock().unwrap().enums.insert(
        self_meta as usize,
        EnumLayoutInfo {
            payload_size: psize,
            num_payload_cases: np,
            tag_bytes,
        },
    );
}

/// Spare values of a multi-payload enum are its unused tags, counted down from all ones.
extern "C" fn multi_payload_xi_get(value: *const c_void, num_empty: u32, enum_meta: *const c_void) -> u32 {
    let (psize, tag_bytes, _) = multi_payload_layout(enum_meta);
    if tag_bytes == 0 {
        return 0;
    }
    let tag = load_le_bytes(unsafe { (value as *const u8).add(psize) }, tag_bytes);
    let index = !tag & (u32::MAX >> (32 - tag_bytes * 8));
    if index < num_empty.min(metadata_extra_inhabitants(enum_meta)) {
        index + 1
    } else {
        0
    }
}

extern "C" fn multi_payload_xi_store(value: *mut c_void, which: u32, _num_empty: u32, enum_meta: *const c_void) {
    let (psize, tag_bytes, _) = multi_payload_layout(enum_meta);
    if which != 0 && tag_bytes != 0 {
        store_le_bytes(unsafe { (value as *mut u8).add(psize) }, !(which - 1), tag_bytes);
    }
}

pub extern "C" fn swift_getMultiPayloadEnumTagSinglePayload(
    value: *const c_void,
    empty_cases: u32,
    enum_meta: *const c_void,
) -> u32 {
    swift_getEnumTagSinglePayloadGeneric(value, empty_cases, enum_meta, Some(multi_payload_xi_get))
}

pub extern "C" fn swift_storeMultiPayloadEnumTagSinglePayload(
    value: *mut c_void,
    which_case: u32,
    empty_cases: u32,
    enum_meta: *const c_void,
) {
    swift_storeEnumTagSinglePayloadGeneric(value, which_case, empty_cases, enum_meta, Some(multi_payload_xi_store));
}

pub extern "C" fn swift_getEnumTagSinglePayloadGeneric(
    value: *const c_void,
    empty_cases: u32,
    payload_meta: *const c_void,
    get_extra_inhabitant_tag: Option<extern "C" fn(*const c_void, u32, *const c_void) -> u32>,
) -> u32 {
    if empty_cases == 0 {
        return 0;
    }
    if value.is_null() {
        return 1;
    }
    let psize = metadata_size(payload_meta);
    let pxi = metadata_extra_inhabitants(payload_meta);
    let extra_cases = empty_cases.saturating_sub(pxi);
    let tag_bytes = if extra_cases > 0 {
        enum_tag_byte_count(psize, extra_cases, 1)
    } else {
        0
    };
    let val_bytes = value as *const u8;
    let extra_tag = if tag_bytes > 0 {
        load_le_bytes(unsafe { val_bytes.add(psize) }, tag_bytes)
    } else {
        0
    };
    if extra_tag == 0 {
        if pxi > 0 {
            if let Some(f) = get_extra_inhabitant_tag {
                let fn_addr = f as usize;
                let xi_idx = if let Some((res, _)) = invoke_generic_callback(
                    fn_addr,
                    value as usize,
                    empty_cases.min(pxi) as usize,
                    payload_meta as usize,
                ) {
                    res as u32
                } else {
                    0
                };
                if xi_idx > 0 {
                    return xi_idx;
                }
            }
        }
        return 0;
    }
    let payload_bits = if psize >= 4 {
        load_le_bytes(val_bytes, 4)
    } else if psize > 0 {
        let lo = load_le_bytes(val_bytes, psize);
        ((extra_tag - 1) << (psize * 8)) | lo
    } else {
        extra_tag - 1
    };
    1 + pxi + payload_bits
}

pub(crate) fn vwt_copy_or_take(
    dest: *mut c_void,
    src: *mut c_void,
    ty: *const c_void,
    take: bool,
) {
    if dest.is_null() || src.is_null() || ty.is_null() {
        return;
    }
    let vwt = metadata_vwt(ty);
    if !vwt.is_null() {
        let fn_addr = unsafe {
            if take {
                (*vwt).initialize_with_take as usize
            } else {
                (*vwt).initialize_with_copy as usize
            }
        };
        if fn_addr != 0
            && fn_addr != pod_copy as *const () as usize
            && invoke_generic_callback(fn_addr, dest as usize, src as usize, ty as usize).is_some()
        {
            return;
        }
    }
    let sz = metadata_size(ty).max(1);
    unsafe {
        std::ptr::copy_nonoverlapping(src as *const u8, dest as *mut u8, sz);
    }
}

pub(crate) fn vwt_destroy_value(val: *mut c_void, ty: *const c_void) {
    if val.is_null() || ty.is_null() {
        return;
    }
    let vwt = metadata_vwt(ty);
    if !vwt.is_null() {
        let destroy_fn = unsafe { (*vwt).destroy as usize };
        if destroy_fn != 0 && destroy_fn != pod_destroy as *const () as usize {
            let _ = invoke_generic_callback(destroy_fn, val as usize, ty as usize, 0);
        }
    }
}

pub extern "C" fn swift_storeEnumTagSinglePayloadGeneric(
    value: *mut c_void,
    which_case: u32,
    empty_cases: u32,
    payload_meta: *const c_void,
    store_extra_inhabitant_tag: Option<extern "C" fn(*mut c_void, u32, u32, *const c_void)>,
) {
    if value.is_null() || empty_cases == 0 {
        return;
    }
    let psize = metadata_size(payload_meta);
    let pxi = metadata_extra_inhabitants(payload_meta);
    let extra_cases = empty_cases.saturating_sub(pxi);
    let tag_bytes = if extra_cases > 0 {
        enum_tag_byte_count(psize, extra_cases, 1)
    } else {
        0
    };
    let val_bytes = value as *mut u8;
    if which_case == 0 {
        if tag_bytes > 0 {
            store_le_bytes(unsafe { val_bytes.add(psize) }, 0, tag_bytes);
        }
        return;
    }
    let empty_index = which_case - 1;
    if empty_index < pxi {
        if tag_bytes > 0 {
            store_le_bytes(unsafe { val_bytes.add(psize) }, 0, tag_bytes);
        }
        if let Some(f) = store_extra_inhabitant_tag {
            let _ = invoke_generic_callback4(
                f as usize,
                value as usize,
                which_case as usize,
                empty_cases.min(pxi) as usize,
                payload_meta as usize,
            );
        }
        return;
    }
    let extra_idx = empty_index - pxi;
    if psize >= 4 {
        unsafe { std::ptr::write_bytes(val_bytes, 0, psize); }
        store_le_bytes(val_bytes, extra_idx, 4);
        if tag_bytes > 0 {
            store_le_bytes(unsafe { val_bytes.add(psize) }, 1, tag_bytes);
        }
    } else if psize > 0 {
        let mask = (1u32 << (psize * 8)) - 1;
        store_le_bytes(val_bytes, extra_idx & mask, psize);
        let hi = (extra_idx >> (psize * 8)) + 1;
        if tag_bytes > 0 {
            store_le_bytes(unsafe { val_bytes.add(psize) }, hi, tag_bytes);
        }
    } else if tag_bytes > 0 {
        store_le_bytes(val_bytes, extra_idx + 1, tag_bytes);
    }
}

/// `(payload size, tag bytes, number of payload cases)` of a multi-payload enum: one laid
/// out by the app through `swift_initEnumMetadataMultiPayload`, or one the runtime defines.
fn multi_payload_layout(enum_meta: *const c_void) -> (usize, usize, u32) {
    if let Some(i) = meta_reg().lock().unwrap().enums.get(&(enum_meta as usize)).copied() {
        return (i.payload_size, i.tag_bytes, i.num_payload_cases);
    }
    if let Some((payload_size, payload_cases)) = crate::tuple_meta::host_enum_layout(enum_meta) {
        return (payload_size, 1, payload_cases);
    }
    let total = metadata_size(enum_meta);
    let tag_bytes = if total > 0 { 1 } else { 0 };
    (total.saturating_sub(tag_bytes), tag_bytes, 1)
}

pub extern "C" fn swift_getEnumCaseMultiPayload(value: *const c_void, enum_meta: *const c_void) -> u32 {
    if value.is_null() {
        return 0;
    }
    let (psize, tag_bytes, npayload) = multi_payload_layout(enum_meta);
    let val_bytes = value as *const u8;
    let tag = if tag_bytes > 0 {
        load_le_bytes(unsafe { val_bytes.add(psize) }, tag_bytes)
    } else {
        0
    };
    if tag < npayload {
        return tag;
    }
    let extra_tag = tag - npayload;
    let payload_bits = if psize >= 4 {
        load_le_bytes(val_bytes, 4)
    } else if psize > 0 {
        let lo = load_le_bytes(val_bytes, psize);
        (extra_tag << (psize * 8)) | lo
    } else {
        extra_tag
    };
    npayload + payload_bits
}

pub extern "C" fn swift_storeEnumTagMultiPayload(
    value: *mut c_void,
    enum_meta: *const c_void,
    which_case: u32,
) {
    if value.is_null() {
        return;
    }
    let (psize, tag_bytes, npayload) = multi_payload_layout(enum_meta);
    let val_bytes = value as *mut u8;
    if which_case < npayload {
        if tag_bytes > 0 {
            store_le_bytes(unsafe { val_bytes.add(psize) }, which_case, tag_bytes);
        }
        return;
    }
    let empty_idx = which_case - npayload;
    if psize >= 4 {
        unsafe { std::ptr::write_bytes(val_bytes, 0, psize); }
        store_le_bytes(val_bytes, empty_idx, 4);
        if tag_bytes > 0 {
            store_le_bytes(unsafe { val_bytes.add(psize) }, npayload, tag_bytes);
        }
    } else if psize > 0 {
        let mask = (1u32 << (psize * 8)) - 1;
        store_le_bytes(val_bytes, empty_idx & mask, psize);
        let hi = npayload + (empty_idx >> (psize * 8));
        if tag_bytes > 0 {
            store_le_bytes(unsafe { val_bytes.add(psize) }, hi, tag_bytes);
        }
    } else if tag_bytes > 0 {
        store_le_bytes(val_bytes, npayload + empty_idx, tag_bytes);
    }
}

pub extern "C" fn swift_checkMetadataState(_request: usize, meta: *const c_void) -> MetadataResponse {
    MetadataResponse {
        value: meta,
        state: 0,
    }
}

pub extern "C" fn swift_getTypeByMangledNameInContextInMetadataState(
    _state: usize,
    name: *const u8,
    name_len: usize,
    context: *const c_void,
    generic_args: *const *const c_void,
) -> *const c_void {
    swift_getTypeByMangledNameInContext(name, name_len, context, generic_args)
}

pub extern "C" fn swift_getSingletonMetadata(
    _request: usize,
    desc: *const c_void,
) -> MetadataResponse {
    if (desc as usize) >= 0x1000 && (desc as usize).is_multiple_of(4) {
        let base = desc as usize;
        let flags = unsafe { *(base as *const u32) };
        let kind = flags & 0x1f;
        let is_generic = (flags & 0x80) != 0;
        let tflags = flags >> 16;
        let init_kind = tflags & 0x3;
        // Apple Swift 5/6 `MetadataInitialization::DirectUnique` (`init_kind == 1`):
        // Trailing `TargetSingletonMetadataInitialization` sits immediately after the descriptor:
        //   +0: RelativeDirectPointer<SingletonMetadataCache>
        //   +4: RelativeDirectPointer<Metadata> (IncompleteMetadata with VWT at -8, isa/super/vtable!)
        //   +8: RelativeDirectPointer<CompletionFunction>
        if !is_generic && init_kind == 1 {
            let has_resilient_super = kind == 16 && (tflags & 0x2000) != 0;
            let tail_off = match kind {
                16 => Some(0x2cusize + if has_resilient_super { 4 } else { 0 }),
                17 | 18 => Some(0x1cusize),
                _ => None,
            };
            if let Some(off) = tail_off {
                let cache_slot = base.wrapping_add(off);
                let cache_rel = unsafe { *(cache_slot as *const i32) };
                let cache_ptr = if cache_rel != 0 {
                    (cache_slot as isize).wrapping_add(cache_rel as isize) as usize
                } else {
                    0
                };
                if cache_ptr >= 0x1000 && cache_ptr.is_multiple_of(8) {
                    let cached = unsafe { *(cache_ptr as *const usize) };
                    if cached >= 0x1000 {
                        return MetadataResponse {
                            value: cached as *const c_void,
                            state: 0,
                        };
                    }
                }
                if !has_resilient_super {
                    let meta_slot = base.wrapping_add(off + 4);
                    let meta_rel = unsafe { *(meta_slot as *const i32) };
                    if meta_rel != 0 {
                        let meta_ptr = (meta_slot as isize).wrapping_add(meta_rel as isize) as usize;
                        if meta_ptr >= 0x1000 && meta_ptr.is_multiple_of(8) {
                            if cache_ptr >= 0x1000 && cache_ptr.is_multiple_of(8) {
                                unsafe { *(cache_ptr as *mut usize) = meta_ptr; }
                            }
                            let comp_slot = base.wrapping_add(off + 8);
                            let comp_rel = unsafe { *(comp_slot as *const i32) };
                            if comp_rel != 0 {
                                let comp_fn =
                                    (comp_slot as isize).wrapping_add(comp_rel as isize) as usize;
                                let mut comp_ctx = [0usize; 4];
                                let _ = invoke_generic_callback(
                                    comp_fn,
                                    meta_ptr,
                                    comp_ctx.as_mut_ptr() as usize,
                                    base,
                                );
                            }
                            return MetadataResponse {
                                value: meta_ptr as *const c_void,
                                state: 0,
                            };
                        }
                    }
                }
            }
        }
    }
    MetadataResponse {
        value: swift_getForeignTypeMetadata(0, desc as *mut c_void).value,
        state: 0,
    }
}

// --- Section Registration Hooks ---

pub extern "C" fn swift_registerProtocols(begin: *const c_void, end: *const c_void) {
    if !begin.is_null() && end >= begin {
        meta_reg()
            .lock()
            .unwrap()
            .registered_protocols
            .push((begin as usize, end as usize));
    }
}

pub extern "C" fn swift_registerProtocolConformances(begin: *const c_void, end: *const c_void) {
    if !begin.is_null() && end >= begin {
        meta_reg()
            .lock()
            .unwrap()
            .registered_conformances
            .push((begin as usize, end as usize));
    }
}

pub extern "C" fn swift_registerTypeMetadataRecords(begin: *const c_void, end: *const c_void) {
    if !begin.is_null() && end >= begin {
        meta_reg()
            .lock()
            .unwrap()
            .registered_type_records
            .push((begin as usize, end as usize));
    }
}

pub fn registered_record_counts() -> (usize, usize, usize) {
    let reg = meta_reg().lock().unwrap();
    (
        reg.registered_protocols.len(),
        reg.registered_conformances.len(),
        reg.registered_type_records.len(),
    )
}

#[cfg(test)]
mod tuple_layout_tests {
    use super::*;

    fn tl(size: usize, align: usize, flags: u32, xi: u32) -> TypeLayout {
        TypeLayout { size, stride: size.max(1).next_multiple_of(align), flags: (align as u32 - 1) | flags, extra_inhabitant_count: xi }
    }

    #[test]
    fn tuple_offsets_follow_alignment() {
        let mut out = TypeLayout { size: 0, stride: 0, flags: 0, extra_inhabitant_count: 0 };
        // (UInt8, Int64): Int64 starts at 8, size 16, align 8.
        let off = swift_getTupleTypeLayout2(&mut out, &tl(1, 1, 0, 0), &tl(8, 8, 0, 0));
        assert_eq!((off, out.size, out.stride, out.flags & 0xff), (8, 16, 16, 7));
        // (String, Bool, Int32): offsets 0, 16, 20; non-POD propagates; xi = max.
        let r = swift_getTupleTypeLayout3(&mut out, &tl(16, 8, VWT_IS_NON_POD, 0x7fff_ffff), &tl(1, 1, 0, 254), &tl(4, 4, 0, 0));
        assert_eq!((r as u32, (r >> 32) as u32), (16, 20));
        assert_eq!((out.size, out.stride, out.extra_inhabitant_count), (24, 24, 0x7fff_ffff));
        assert!(out.flags & VWT_IS_NON_POD != 0 && out.flags & VWT_IS_NON_INLINE == 0);
        // Four words no longer fit the inline buffer.
        let elts = [tl(16, 8, 0, 0), tl(16, 8, 0, 0)];
        let ptrs: Vec<*const TypeLayout> = elts.iter().map(|e| e as *const TypeLayout).collect();
        let mut offs = [0u32; 2];
        swift_getTupleTypeLayout(&mut out, offs.as_mut_ptr(), 2, ptrs.as_ptr());
        assert_eq!(offs, [0, 16]);
        assert!(out.flags & VWT_IS_NON_INLINE != 0);
    }
}

// --- Value operations through a type's value witnesses (any architecture) ---

fn witness(meta: *const c_void, pick: fn(&ValueWitnessTable) -> usize) -> Option<usize> {
    let v = metadata_vwt(meta);
    if v.is_null() {
        return None;
    }
    Some(pick(unsafe { &*v }))
}

/// Value witnesses of a `Builtin.BridgeObject`, a reference whose spare bits may hold flags.
fn bridge_object_vwt() -> *const ValueWitnessTable {
    extern "C" fn copy(dst: *mut c_void, src: *mut c_void, _: *const c_void) -> *mut c_void {
        unsafe {
            let obj = *(src as *const *mut c_void);
            crate::heap::swift_bridgeObjectRetain(obj as _);
            *(dst as *mut *mut c_void) = obj;
        }
        dst
    }
    extern "C" fn destroy(val: *mut c_void, _: *const c_void) {
        crate::heap::swift_bridgeObjectRelease(unsafe { *(val as *const *mut c_void) } as _);
    }
    extern "C" fn assign_copy(dst: *mut c_void, src: *mut c_void, meta: *const c_void) -> *mut c_void {
        let old = unsafe { *(dst as *const *mut c_void) };
        copy(dst, src, meta);
        crate::heap::swift_bridgeObjectRelease(old as _);
        dst
    }
    extern "C" fn assign_take(dst: *mut c_void, src: *mut c_void, _: *const c_void) -> *mut c_void {
        let old = unsafe { std::ptr::replace(dst as *mut *mut c_void, *(src as *const *mut c_void)) };
        crate::heap::swift_bridgeObjectRelease(old as _);
        dst
    }
    let object = unsafe { &*object_vwt() };
    Box::into_raw(Box::new(ValueWitnessTable {
        initialize_buffer_with_copy_of_buffer: copy,
        destroy,
        initialize_with_copy: copy,
        assign_with_copy: assign_copy,
        assign_with_take: assign_take,
        ..*object
    }))
}

/// Value witnesses of a reference to a Swift or Objective-C object: copies retain it.
fn object_vwt() -> *const ValueWitnessTable {
    metadata_vwt(crate::stdlib::stdlib_types().t_any_object_meta)
}

/// The witness tables class metadata points at (`$sBoWV` and its relatives).
pub fn register_object_witnesses(syms: &mut std::collections::HashMap<&'static str, usize>) {
    syms.insert("_$sBoWV", object_vwt() as usize);
    syms.insert("_$sBOWV", object_vwt() as usize);
    syms.insert("_$sBbWV", bridge_object_vwt() as usize);
}

/// `swift_isClassType`: whether `meta` is class metadata, whose first word is an isa
/// pointer (or the class kind) rather than one of the enumerated kinds.
pub extern "C" fn swift_isClassType(meta: *const c_void) -> bool {
    const LAST_ENUMERATED_KIND: usize = 0x7ff;
    let kind = metadata_kind(meta);
    !meta.is_null() && (kind == KIND_CLASS || kind > LAST_ENUMERATED_KIND)
}

/// Copies the value at `src` into uninitialized `dst` (`initializeWithCopy`).
pub fn value_copy(meta: *const c_void, dst: *mut u8, src: *const u8) {
    match witness(meta, |v| v.initialize_with_copy as usize) {
        Some(f) if f != pod_copy as *const () as usize => {
            if invoke_generic_callback(f, dst as usize, src as usize, meta as usize).is_none() {
                unsafe { std::ptr::copy_nonoverlapping(src, dst, metadata_size(meta)) };
            }
        }
        _ => unsafe { std::ptr::copy_nonoverlapping(src, dst, metadata_size(meta)) },
    }
}

/// Moves the value at `src` into uninitialized `dst` (`initializeWithTake`).
pub fn value_take(meta: *const c_void, dst: *mut u8, src: *mut u8) {
    match witness(meta, |v| v.initialize_with_take as usize) {
        Some(f) if f != pod_copy as *const () as usize => {
            if invoke_generic_callback(f, dst as usize, src as usize, meta as usize).is_none() {
                unsafe { std::ptr::copy_nonoverlapping(src, dst, metadata_size(meta)) };
            }
        }
        _ => unsafe { std::ptr::copy_nonoverlapping(src, dst, metadata_size(meta)) },
    }
}

/// Destroys the value at `ptr` (`destroy`).
pub fn value_destroy(meta: *const c_void, ptr: *mut u8) {
    if let Some(f) = witness(meta, |v| v.destroy as usize) {
        if f != pod_destroy as *const () as usize {
            let _ = invoke_generic_callback(f, ptr as usize, meta as usize, 0);
        }
    }
}

/// `getEnumTagSinglePayload`: 0 for a payload, `1..=empty` for the empty cases.
pub fn value_enum_tag_single_payload(meta: *const c_void, ptr: *const u8, empty: u32) -> u32 {
    match witness(meta, |v| v.get_enum_tag_single_payload as usize) {
        Some(f) => invoke_generic_callback(f, ptr as usize, empty as usize, meta as usize).map(|r| r.0 as u32).unwrap_or(0),
        None => 0,
    }
}

/// `storeEnumTagSinglePayload`: marks the value at `ptr` as a payload (0) or empty case `which`.
pub fn value_store_enum_tag_single_payload(meta: *const c_void, ptr: *mut u8, which: u32, empty: u32) {
    if let Some(f) = witness(meta, |v| v.store_enum_tag_single_payload as usize) {
        let _ = invoke_generic_callback4(f, ptr as usize, which as usize, empty as usize, meta as usize);
    }
}

/// `getEnumTag` of an enum value (case index).
pub fn value_enum_tag(meta: *const c_void, ptr: *const u8) -> u32 {
    match witness(meta, |v| v.get_enum_tag as usize) {
        Some(f) => invoke_generic_callback(f, ptr as usize, meta as usize, 0).map(|r| r.0 as u32).unwrap_or(0),
        None => 0,
    }
}
