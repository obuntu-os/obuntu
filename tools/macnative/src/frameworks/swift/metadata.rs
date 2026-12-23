//! Swift type metadata (Darwin ABI): kinds, value witness tables, enum tag
//! encoding, and the structural metadata the runtime builds itself (tuples,
//! functions, metatypes, existentials, ObjC class wrappers, boxes) with caches.
//!
//! Value witness table layout (x86_64): 8 function pointers
//! (initializeBufferWithCopyOfBuffer, destroy, initializeWithCopy, assignWithCopy,
//! initializeWithTake, assignWithTake, getEnumTagSinglePayload,
//! storeEnumTagSinglePayload), size, stride, flags u32, extraInhabitantCount u32,
//! then for enums getEnumTag, destructiveProjectEnumData, destructiveInjectEnumTag.

#![allow(non_snake_case, dead_code)]

use super::abi::{self, fatal, rd16, rd32, rd64, rd8, wr32, wr64, wr8};
use super::arena;
use super::heap;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

// ---------------------------------------------------------------- kinds

pub const K_CLASS: u64 = 0;
pub const K_STRUCT: u64 = 0x200;
pub const K_ENUM: u64 = 0x201;
pub const K_OPTIONAL: u64 = 0x202;
pub const K_FOREIGN_CLASS: u64 = 0x203;
pub const K_FOREIGN_REF: u64 = 0x204;
pub const K_OPAQUE: u64 = 0x300;
pub const K_TUPLE: u64 = 0x301;
pub const K_FUNCTION: u64 = 0x302;
pub const K_EXISTENTIAL: u64 = 0x303;
pub const K_METATYPE: u64 = 0x304;
pub const K_OBJC_WRAPPER: u64 = 0x305;
pub const K_EXISTENTIAL_METATYPE: u64 = 0x306;
pub const K_EXTENDED_EXISTENTIAL: u64 = 0x307;
pub const K_HEAP_LOCAL: u64 = 0x400;
pub const K_HEAP_GENERIC_LOCAL: u64 = 0x500;
pub const K_ERROR_OBJECT: u64 = 0x501;
pub const K_TASK: u64 = 0x502;
pub const K_JOB: u64 = 0x503;

/// Metadata kind; any value above 0x7ff is an ObjC isa pointer, i.e. a class.
pub fn kind(md: u64) -> u64 {
    if md < 0x10000 || md >= 0x0000_8000_0000_0000 {
        return K_OPAQUE;
    }
    let k = rd64(md);
    if k > 0x7ff {
        K_CLASS
    } else {
        k
    }
}

pub fn is_class_kind(md: u64) -> bool {
    kind(md) == K_CLASS
}

// ---------------------------------------------------------------- metadata state

pub const STATE_COMPLETE: u64 = 0;
pub const STATE_NON_TRANSITIVE_COMPLETE: u64 = 1;
pub const STATE_LAYOUT_COMPLETE: u64 = 0x3f;
pub const STATE_ABSTRACT: u64 = 0xff;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct MetadataResponse {
    pub value: u64,
    pub state: u64,
}

// ---------------------------------------------------------------- value witness tables

pub const VW_INIT_BUFFER: u64 = 0;
pub const VW_DESTROY: u64 = 8;
pub const VW_INIT_COPY: u64 = 16;
pub const VW_ASSIGN_COPY: u64 = 24;
pub const VW_INIT_TAKE: u64 = 32;
pub const VW_ASSIGN_TAKE: u64 = 40;
pub const VW_GET_TAG_SP: u64 = 48;
pub const VW_STORE_TAG_SP: u64 = 56;
pub const VW_SIZE: u64 = 64;
pub const VW_STRIDE: u64 = 72;
pub const VW_FLAGS: u64 = 80;
pub const VW_XI: u64 = 84;
pub const VW_GET_ENUM_TAG: u64 = 88;
pub const VW_PROJECT_ENUM: u64 = 96;
pub const VW_INJECT_ENUM: u64 = 104;
pub const VWT_SIZE: usize = 88;
pub const ENUM_VWT_SIZE: usize = 112;

pub const F_ALIGN_MASK: u32 = 0xff;
pub const F_NON_POD: u32 = 0x10000;
pub const F_NON_INLINE: u32 = 0x20000;
pub const F_NON_BITWISE_TAKABLE: u32 = 0x100000;
pub const F_HAS_ENUM_WITNESSES: u32 = 0x200000;
pub const F_INCOMPLETE: u32 = 0x400000;
pub const F_NON_COPYABLE: u32 = 0x800000;
pub const MAX_XI: u32 = 0x7fff_ffff;

pub fn vwt_of(md: u64) -> u64 {
    if md < 0x10000 || md >= 0x0000_8000_0000_0000 {
        return builtins().i64;
    }
    let v = rd64(md - 8);
    if v < 0x10000 || v >= 0x0000_8000_0000_0000 {
        builtins().i64
    } else {
        v
    }
}
pub fn vwt_size(vwt: u64) -> usize {
    rd64(vwt + VW_SIZE) as usize
}
pub fn vwt_stride(vwt: u64) -> usize {
    rd64(vwt + VW_STRIDE) as usize
}
pub fn vwt_flags(vwt: u64) -> u32 {
    rd32(vwt + VW_FLAGS)
}
pub fn vwt_xi(vwt: u64) -> u32 {
    rd32(vwt + VW_XI)
}
pub fn vwt_align_mask(vwt: u64) -> usize {
    (vwt_flags(vwt) & F_ALIGN_MASK) as usize
}
pub fn is_pod(vwt: u64) -> bool {
    vwt_flags(vwt) & F_NON_POD == 0
}
pub fn is_bitwise_takable(vwt: u64) -> bool {
    vwt_flags(vwt) & F_NON_BITWISE_TAKABLE == 0
}
pub fn is_inline(vwt: u64) -> bool {
    vwt_flags(vwt) & F_NON_INLINE == 0
}
pub fn inline_fits(bitwise_takable: bool, size: usize, align_mask: usize) -> bool {
    bitwise_takable && size <= 24 && align_mask <= 7
}

pub fn size_of(md: u64) -> usize {
    vwt_size(vwt_of(md))
}
pub fn stride_of(md: u64) -> usize {
    vwt_stride(vwt_of(md))
}
pub fn align_mask_of(md: u64) -> usize {
    vwt_align_mask(vwt_of(md))
}

type VwCopy = extern "C" fn(u64, u64, u64) -> u64;
type VwDestroy = extern "C" fn(u64, u64);
type VwGetTag = extern "C" fn(u64, u32, u64) -> u32;
type VwStoreTag = extern "C" fn(u64, u32, u32, u64);
type VwEnumTag = extern "C" fn(u64, u64) -> u32;
type VwInject = extern "C" fn(u64, u32, u64);

fn vw<T: Copy>(md: u64, off: u64) -> T {
    let f = crate::rosetta::bridge::ensure_host_callable(rd64(vwt_of(md) + off));
    unsafe { std::mem::transmute_copy::<u64, T>(&f) }
}

pub fn vwt_init_with_copy(md: u64, dst: u64, src: u64) -> u64 {
    vw::<VwCopy>(md, VW_INIT_COPY)(dst, src, md)
}
pub fn vwt_init_with_take(md: u64, dst: u64, src: u64) -> u64 {
    vw::<VwCopy>(md, VW_INIT_TAKE)(dst, src, md)
}
pub fn vwt_assign_with_copy(md: u64, dst: u64, src: u64) -> u64 {
    vw::<VwCopy>(md, VW_ASSIGN_COPY)(dst, src, md)
}
pub fn vwt_assign_with_take(md: u64, dst: u64, src: u64) -> u64 {
    vw::<VwCopy>(md, VW_ASSIGN_TAKE)(dst, src, md)
}
pub fn vwt_destroy(md: u64, p: u64) {
    vw::<VwDestroy>(md, VW_DESTROY)(p, md)
}
pub fn vwt_init_buffer_with_copy(md: u64, dst: u64, src: u64) -> u64 {
    vw::<VwCopy>(md, VW_INIT_BUFFER)(dst, src, md)
}
pub fn vwt_get_tag_sp(md: u64, p: u64, empty: u32) -> u32 {
    vw::<VwGetTag>(md, VW_GET_TAG_SP)(p, empty, md)
}
pub fn vwt_store_tag_sp(md: u64, p: u64, which: u32, empty: u32) {
    vw::<VwStoreTag>(md, VW_STORE_TAG_SP)(p, which, empty, md)
}
pub fn vwt_get_enum_tag(md: u64, p: u64) -> u32 {
    vw::<VwEnumTag>(md, VW_GET_ENUM_TAG)(p, md)
}
pub fn vwt_project_enum(md: u64, p: u64) {
    vw::<VwDestroy>(md, VW_PROJECT_ENUM)(p, md)
}
pub fn vwt_inject_enum(md: u64, p: u64, tag: u32) {
    vw::<VwInject>(md, VW_INJECT_ENUM)(p, tag, md)
}

/// Address of the value stored in a 3-word existential buffer (inline, or in a box).
pub fn project_buffer(md: u64, buf: u64) -> u64 {
    let vwt = vwt_of(md);
    if is_inline(vwt) {
        buf
    } else {
        let bx = rd64(buf);
        let am = vwt_align_mask(vwt) as u64;
        bx + ((16 + am) & !am)
    }
}

/// Allocate storage in a buffer for a value of type `md` (boxing it when not inline).
pub fn allocate_buffer(md: u64, buf: u64) -> u64 {
    let vwt = vwt_of(md);
    if is_inline(vwt) {
        return buf;
    }
    let bx = heap::swift_allocBox(md);
    wr64(buf, bx.object);
    bx.buffer
}

pub fn destroy_buffer(md: u64, buf: u64) {
    let vwt = vwt_of(md);
    if is_inline(vwt) {
        vwt_destroy(md, buf);
    } else {
        heap::swift_release(rd64(buf));
    }
}

// ---------------------------------------------------------------- enum tag encoding helpers

pub fn load_le(p: u64, n: usize) -> u32 {
    let mut v = 0u32;
    for i in 0..n.min(4) {
        v |= (rd8(p + i as u64) as u32) << (8 * i);
    }
    v
}
pub fn store_le(p: u64, v: u32, n: usize) {
    for i in 0..n {
        let b = if i < 4 { (v >> (8 * i)) as u8 } else { 0 };
        wr8(p + i as u64, b);
    }
}

/// (numTags, numTagBytes) for `empty` empty cases + `payload_cases` payload cases
/// over a payload of `size` bytes.
pub fn enum_tag_counts(size: usize, empty: u32, payload_cases: u32) -> (u32, usize) {
    let mut num_tags = payload_cases;
    if empty > 0 {
        if size >= 4 {
            num_tags += 1;
        } else {
            let bits = (size * 8) as u32;
            let per = 1u64 << bits;
            num_tags += ((empty as u64 + (per - 1)) >> bits) as u32;
        }
    }
    let bytes = if num_tags <= 1 {
        0
    } else if num_tags < 256 {
        1
    } else if num_tags < 65536 {
        2
    } else {
        4
    };
    (num_tags, bytes)
}

/// swift_getEnumTagSinglePayloadGeneric semantics with a payload described by
/// (size, xi count) and an extra-inhabitant reader `get_xi(value, xiCount) -> 0 | index+1`.
pub fn get_tag_sp_generic(value: u64, empty: u32, size: usize, payload_xi: u32, get_xi: &dyn Fn(u64, u32) -> u32) -> u32 {
    if empty > payload_xi {
        let (_, ntb) = enum_tag_counts(size, empty - payload_xi, 1);
        let extra = load_le(value + size as u64, ntb);
        if extra > 0 {
            let from_tag = if size >= 4 { 0 } else { (extra - 1) << (size * 8) };
            let from_value = if size > 0 { load_le(value, size.min(4)) } else { 0 };
            let no_payload = (from_tag | from_value) + payload_xi;
            return no_payload + 1;
        }
    }
    if payload_xi > 0 {
        return get_xi(value, payload_xi);
    }
    0
}

pub fn store_tag_sp_generic(value: u64, which: u32, empty: u32, size: usize, payload_xi: u32, store_xi: &dyn Fn(u64, u32, u32)) {
    let ntb = if empty > payload_xi { enum_tag_counts(size, empty - payload_xi, 1).1 } else { 0 };
    if which == 0 {
        if ntb > 0 {
            store_le(value + size as u64, 0, ntb);
        }
        return;
    }
    if which <= payload_xi {
        if ntb > 0 {
            store_le(value + size as u64, 0, ntb);
        }
        store_xi(value, which, payload_xi);
        return;
    }
    let no_payload = which - 1 - payload_xi;
    let (extra_index, payload_index) = if size >= 4 {
        (1u32, no_payload)
    } else {
        let bits = (size * 8) as u32;
        (1 + (no_payload >> bits), no_payload & ((1u32 << bits) - 1))
    };
    if size > 0 {
        let n = size.min(4);
        store_le(value, payload_index, n);
        for i in n..size {
            wr8(value + i as u64, 0);
        }
    }
    if ntb > 0 {
        store_le(value + size as u64, extra_index, ntb);
    }
}

/// Extra-inhabitant reader for a type through its own value witnesses.
pub fn xi_via_vwt(md: u64) -> impl Fn(u64, u32) -> u32 {
    move |v, n| vwt_get_tag_sp(md, v, n)
}

// ---------------------------------------------------------------- builtin value witnesses

extern "C" fn vw_noop_destroy(_p: u64, _md: u64) {}

extern "C" fn vw_pod_copy(dst: u64, src: u64, md: u64) -> u64 {
    let n = size_of(md);
    if n > 0 && dst != src && dst != 0 && src != 0 {
        unsafe { std::ptr::copy(src as *const u8, dst as *mut u8, n) };
    }
    dst
}

/// initializeBufferWithCopyOfBuffer for any type: inline → initWithCopy, else share the box.
extern "C" fn vw_init_buffer_generic(dst: u64, src: u64, md: u64) -> u64 {
    let vwt = vwt_of(md);
    if is_inline(vwt) {
        vwt_init_with_copy(md, dst, src)
    } else {
        let bx = rd64(src);
        heap::swift_retain(bx);
        wr64(dst, bx);
        project_buffer(md, dst)
    }
}

extern "C" fn vw_no_xi_get_tag(v: u64, empty: u32, md: u64) -> u32 {
    get_tag_sp_generic(v, empty, size_of(md), 0, &|_, _| 0)
}
extern "C" fn vw_no_xi_store_tag(v: u64, which: u32, empty: u32, md: u64) {
    store_tag_sp_generic(v, which, empty, size_of(md), 0, &|_, _, _| {})
}

// Heap object references: extra inhabitants are values below 4 GiB (Darwin's
// least valid pointer) with bit 0 clear; index i <-> value i << 1.
fn heap_xi_get(v: u64, count: u32) -> u32 {
    let x = rd64(v);
    if x >= 0x1_0000_0000 || x & 1 != 0 {
        return 0;
    }
    let idx = (x >> 1) as u32;
    if idx < count {
        idx + 1
    } else {
        0
    }
}
fn heap_xi_store(v: u64, tag: u32, _count: u32) {
    wr64(v, ((tag - 1) as u64) << 1);
}
// Plain pointers (raw pointers, metatypes, function pointers): index i <-> value i.
fn ptr_xi_get(v: u64, count: u32) -> u32 {
    let x = rd64(v);
    if x < count as u64 {
        x as u32 + 1
    } else {
        0
    }
}
fn ptr_xi_store(v: u64, tag: u32, _count: u32) {
    wr64(v, (tag - 1) as u64);
}

extern "C" fn vw_heap_get_tag(v: u64, empty: u32, _md: u64) -> u32 {
    get_tag_sp_generic(v, empty, 8, MAX_XI, &heap_xi_get)
}
extern "C" fn vw_heap_store_tag(v: u64, which: u32, empty: u32, _md: u64) {
    store_tag_sp_generic(v, which, empty, 8, MAX_XI, &heap_xi_store)
}
extern "C" fn vw_ptr_get_tag(v: u64, empty: u32, _md: u64) -> u32 {
    get_tag_sp_generic(v, empty, 8, MAX_XI, &ptr_xi_get)
}
extern "C" fn vw_ptr_store_tag(v: u64, which: u32, empty: u32, _md: u64) {
    store_tag_sp_generic(v, which, empty, 8, MAX_XI, &ptr_xi_store)
}

// Builtin.NativeObject
extern "C" fn vw_native_destroy(p: u64, _md: u64) {
    heap::swift_release(rd64(p));
}
extern "C" fn vw_native_init_copy(d: u64, s: u64, _md: u64) -> u64 {
    let o = rd64(s);
    heap::swift_retain(o);
    wr64(d, o);
    d
}
extern "C" fn vw_native_assign_copy(d: u64, s: u64, _md: u64) -> u64 {
    let n = rd64(s);
    heap::swift_retain(n);
    let o = rd64(d);
    wr64(d, n);
    heap::swift_release(o);
    d
}
extern "C" fn vw_word_take(d: u64, s: u64, _md: u64) -> u64 {
    wr64(d, rd64(s));
    d
}
extern "C" fn vw_native_assign_take(d: u64, s: u64, _md: u64) -> u64 {
    let o = rd64(d);
    wr64(d, rd64(s));
    heap::swift_release(o);
    d
}
// Builtin.UnknownObject (Swift or ObjC)
extern "C" fn vw_unknown_destroy(p: u64, _md: u64) {
    heap::swift_unknownObjectRelease(rd64(p));
}
extern "C" fn vw_unknown_init_copy(d: u64, s: u64, _md: u64) -> u64 {
    let o = rd64(s);
    heap::swift_unknownObjectRetain(o);
    wr64(d, o);
    d
}
extern "C" fn vw_unknown_assign_copy(d: u64, s: u64, _md: u64) -> u64 {
    let n = rd64(s);
    heap::swift_unknownObjectRetain(n);
    let o = rd64(d);
    wr64(d, n);
    heap::swift_unknownObjectRelease(o);
    d
}
extern "C" fn vw_unknown_assign_take(d: u64, s: u64, _md: u64) -> u64 {
    let o = rd64(d);
    wr64(d, rd64(s));
    heap::swift_unknownObjectRelease(o);
    d
}
// Builtin.BridgeObject
extern "C" fn vw_bridge_destroy(p: u64, _md: u64) {
    heap::swift_bridgeObjectRelease(rd64(p));
}
extern "C" fn vw_bridge_init_copy(d: u64, s: u64, _md: u64) -> u64 {
    let o = rd64(s);
    heap::swift_bridgeObjectRetain(o);
    wr64(d, o);
    d
}
extern "C" fn vw_bridge_assign_copy(d: u64, s: u64, _md: u64) -> u64 {
    let n = rd64(s);
    heap::swift_bridgeObjectRetain(n);
    let o = rd64(d);
    wr64(d, n);
    heap::swift_bridgeObjectRelease(o);
    d
}
extern "C" fn vw_bridge_assign_take(d: u64, s: u64, _md: u64) -> u64 {
    let o = rd64(d);
    wr64(d, rd64(s));
    heap::swift_bridgeObjectRelease(o);
    d
}
// Builtin.Int1 (Bool): one byte, 254 extra inhabitants (values 2...255).
fn int1_xi_get(v: u64, count: u32) -> u32 {
    let b = rd8(v) as u32;
    if b >= 2 && b - 2 < count {
        b - 1
    } else {
        0
    }
}
fn int1_xi_store(v: u64, tag: u32, _c: u32) {
    wr8(v, (tag + 1) as u8);
}
extern "C" fn vw_int1_get_tag(v: u64, empty: u32, _md: u64) -> u32 {
    get_tag_sp_generic(v, empty, 1, 254, &int1_xi_get)
}
extern "C" fn vw_int1_store_tag(v: u64, which: u32, empty: u32, _md: u64) {
    store_tag_sp_generic(v, which, empty, 1, 254, &int1_xi_store)
}
// Thick Swift function (fn, context): context is a native reference (nullable).
extern "C" fn vw_func_destroy(p: u64, _md: u64) {
    heap::swift_release(rd64(p + 8));
}
extern "C" fn vw_func_init_copy(d: u64, s: u64, _md: u64) -> u64 {
    let (f, c) = (rd64(s), rd64(s + 8));
    heap::swift_retain(c);
    wr64(d, f);
    wr64(d + 8, c);
    d
}
extern "C" fn vw_func_assign_copy(d: u64, s: u64, _md: u64) -> u64 {
    let (f, c) = (rd64(s), rd64(s + 8));
    heap::swift_retain(c);
    let old = rd64(d + 8);
    wr64(d, f);
    wr64(d + 8, c);
    heap::swift_release(old);
    d
}
extern "C" fn vw_func_take(d: u64, s: u64, _md: u64) -> u64 {
    wr64(d, rd64(s));
    wr64(d + 8, rd64(s + 8));
    d
}
extern "C" fn vw_func_assign_take(d: u64, s: u64, _md: u64) -> u64 {
    let old = rd64(d + 8);
    vw_func_take(d, s, 0);
    heap::swift_release(old);
    d
}
extern "C" fn vw_func_get_tag(v: u64, empty: u32, _md: u64) -> u32 {
    get_tag_sp_generic(v, empty, 16, MAX_XI, &ptr_xi_get)
}
extern "C" fn vw_func_store_tag(v: u64, which: u32, empty: u32, _md: u64) {
    store_tag_sp_generic(v, which, empty, 16, MAX_XI, &|p, t, c| {
        ptr_xi_store(p, t, c);
        wr64(p + 8, 0);
    })
}

#[derive(Clone, Copy)]
pub struct VwtSpec {
    pub copy: u64,
    pub destroy: u64,
    pub assign_copy: u64,
    pub take: u64,
    pub assign_take: u64,
    pub get_tag: u64,
    pub store_tag: u64,
    pub size: usize,
    pub align_mask: usize,
    pub flags_extra: u32,
    pub xi: u32,
}

/// Build a value witness table in the arena.
pub fn make_vwt(s: VwtSpec) -> u64 {
    let v = arena::alloc(VWT_SIZE, 16);
    write_vwt(v, s);
    v
}

pub fn write_vwt(v: u64, s: VwtSpec) {
    wr64(v + VW_INIT_BUFFER, vw_init_buffer_generic as usize as u64);
    wr64(v + VW_DESTROY, s.destroy);
    wr64(v + VW_INIT_COPY, s.copy);
    wr64(v + VW_ASSIGN_COPY, s.assign_copy);
    wr64(v + VW_INIT_TAKE, s.take);
    wr64(v + VW_ASSIGN_TAKE, s.assign_take);
    wr64(v + VW_GET_TAG_SP, s.get_tag);
    wr64(v + VW_STORE_TAG_SP, s.store_tag);
    wr64(v + VW_SIZE, s.size as u64);
    let stride = ((s.size + s.align_mask) & !s.align_mask).max(1);
    wr64(v + VW_STRIDE, stride as u64);
    let bt = s.flags_extra & F_NON_BITWISE_TAKABLE == 0;
    let mut flags = s.align_mask as u32 | s.flags_extra;
    if !inline_fits(bt, s.size, s.align_mask) {
        flags |= F_NON_INLINE;
    }
    wr32(v + VW_FLAGS, flags);
    wr32(v + VW_XI, s.xi);
}

pub fn pod_spec(size: usize, align_mask: usize) -> VwtSpec {
    VwtSpec {
        copy: vw_pod_copy as usize as u64,
        destroy: vw_noop_destroy as usize as u64,
        assign_copy: vw_pod_copy as usize as u64,
        take: vw_pod_copy as usize as u64,
        assign_take: vw_pod_copy as usize as u64,
        get_tag: vw_no_xi_get_tag as usize as u64,
        store_tag: vw_no_xi_store_tag as usize as u64,
        size,
        align_mask,
        flags_extra: 0,
        xi: 0,
    }
}

pub struct Builtins {
    pub i1: u64,
    pub i8: u64,
    pub i16: u64,
    pub i32: u64,
    pub i64: u64,
    pub i128: u64,
    pub i256: u64,
    pub i512: u64,
    pub f16: u64,
    pub f32: u64,
    pub f64: u64,
    pub f80: u64,
    pub native: u64,
    pub unknown: u64,
    pub bridge: u64,
    pub raw_ptr: u64,
    pub metatype: u64,
    pub thick_func: u64,
    pub thin_func: u64,
    pub empty_tuple: u64,
    pub unsafe_value_buffer: u64,
}

pub fn builtins() -> &'static Builtins {
    static B: OnceLock<Builtins> = OnceLock::new();
    B.get_or_init(|| {
        let pod = |s, a| make_vwt(pod_spec(s, a));
        let ptr_xi = |s: VwtSpec| VwtSpec { get_tag: vw_ptr_get_tag as usize as u64, store_tag: vw_ptr_store_tag as usize as u64, xi: MAX_XI, ..s };
        let native = VwtSpec {
            copy: vw_native_init_copy as usize as u64,
            destroy: vw_native_destroy as usize as u64,
            assign_copy: vw_native_assign_copy as usize as u64,
            take: vw_word_take as usize as u64,
            assign_take: vw_native_assign_take as usize as u64,
            get_tag: vw_heap_get_tag as usize as u64,
            store_tag: vw_heap_store_tag as usize as u64,
            size: 8,
            align_mask: 7,
            flags_extra: F_NON_POD,
            xi: MAX_XI,
        };
        let unknown = VwtSpec {
            copy: vw_unknown_init_copy as usize as u64,
            destroy: vw_unknown_destroy as usize as u64,
            assign_copy: vw_unknown_assign_copy as usize as u64,
            assign_take: vw_unknown_assign_take as usize as u64,
            ..native
        };
        let bridge = VwtSpec {
            copy: vw_bridge_init_copy as usize as u64,
            destroy: vw_bridge_destroy as usize as u64,
            assign_copy: vw_bridge_assign_copy as usize as u64,
            assign_take: vw_bridge_assign_take as usize as u64,
            ..native
        };
        let i1 = VwtSpec { get_tag: vw_int1_get_tag as usize as u64, store_tag: vw_int1_store_tag as usize as u64, xi: 254, ..pod_spec(1, 0) };
        let thick = VwtSpec {
            copy: vw_func_init_copy as usize as u64,
            destroy: vw_func_destroy as usize as u64,
            assign_copy: vw_func_assign_copy as usize as u64,
            take: vw_func_take as usize as u64,
            assign_take: vw_func_assign_take as usize as u64,
            get_tag: vw_func_get_tag as usize as u64,
            store_tag: vw_func_store_tag as usize as u64,
            size: 16,
            align_mask: 7,
            flags_extra: F_NON_POD,
            xi: MAX_XI,
        };
        Builtins {
            i1: make_vwt(i1),
            i8: pod(1, 0),
            i16: pod(2, 1),
            i32: pod(4, 3),
            i64: pod(8, 7),
            i128: pod(16, 15),
            i256: pod(32, 15),
            i512: pod(64, 15),
            f16: pod(2, 1),
            f32: pod(4, 3),
            f64: pod(8, 7),
            f80: pod(16, 15),
            native: make_vwt(native),
            unknown: make_vwt(unknown),
            bridge: make_vwt(bridge),
            raw_ptr: make_vwt(ptr_xi(pod_spec(8, 7))),
            metatype: make_vwt(ptr_xi(pod_spec(8, 7))),
            thick_func: make_vwt(thick),
            thin_func: make_vwt(ptr_xi(pod_spec(8, 7))),
            empty_tuple: pod(0, 0),
            unsafe_value_buffer: make_vwt(VwtSpec { flags_extra: F_NON_BITWISE_TAKABLE, ..pod_spec(24, 7) }),
        }
    })
}

/// Opaque builtin metadata (`$sBi64_N` etc.): kind Opaque, VWT at -8.
pub fn opaque_metadata(vwt: u64) -> u64 {
    static M: Mutex<Vec<(u64, u64)>> = Mutex::new(Vec::new());
    let mut g = M.lock().unwrap();
    if let Some(&(_, m)) = g.iter().find(|(v, _)| *v == vwt) {
        return m;
    }
    let full = arena::alloc(32, 16);
    wr64(full + 8, vwt);
    wr64(full + 16, K_OPAQUE);
    g.push((vwt, full + 16));
    full + 16
}

// ---------------------------------------------------------------- classes

/// Swift class metadata (has the Swift part after the ObjC class): data bits 1|2.
pub fn is_swift_class(cls: u64) -> bool {
    cls != 0 && rd64(cls + 32) & 3 != 0
}
pub fn class_flags(cls: u64) -> u32 {
    rd32(cls + 40)
}
pub const CF_USES_SWIFT_REFCOUNTING: u32 = 2;
pub const CF_HAS_CUSTOM_OBJC_NAME: u32 = 4;
pub fn class_uses_swift_refcounting(cls: u64) -> bool {
    is_swift_class(cls) && class_flags(cls) & CF_USES_SWIFT_REFCOUNTING != 0
}
pub fn class_superclass(cls: u64) -> u64 {
    rd64(cls + 8)
}
pub fn class_description(cls: u64) -> u64 {
    if is_swift_class(cls) {
        rd64(cls + 64)
    } else {
        0
    }
}
pub fn class_instance_size(cls: u64) -> u32 {
    rd32(cls + 48)
}
pub fn class_instance_align_mask(cls: u64) -> u16 {
    rd16(cls + 52)
}

/// For a class metadata or ObjC class wrapper, the class object; else 0.
pub fn class_object_of(md: u64) -> u64 {
    match kind(md) {
        K_CLASS => md,
        K_OBJC_WRAPPER => rd64(md + 8),
        _ => 0,
    }
}

// ---------------------------------------------------------------- tuples

/// Tuple metadata: kind 0x301, NumElements, Labels, then {Type, Offset} per element.
pub fn tuple_count(md: u64) -> usize {
    rd64(md + 8) as usize
}
pub fn tuple_elt(md: u64, i: usize) -> (u64, usize) {
    let e = md + 24 + i as u64 * 16;
    (rd64(e), rd64(e + 8) as usize)
}

extern "C" fn vw_tuple_destroy(p: u64, md: u64) {
    for i in 0..tuple_count(md) {
        let (t, o) = tuple_elt(md, i);
        vwt_destroy(t, p + o as u64);
    }
}
fn tuple_each(d: u64, s: u64, md: u64, f: fn(u64, u64, u64) -> u64) -> u64 {
    for i in 0..tuple_count(md) {
        let (t, o) = tuple_elt(md, i);
        f(t, d + o as u64, s + o as u64);
    }
    d
}
extern "C" fn vw_tuple_init_copy(d: u64, s: u64, md: u64) -> u64 {
    tuple_each(d, s, md, vwt_init_with_copy)
}
extern "C" fn vw_tuple_assign_copy(d: u64, s: u64, md: u64) -> u64 {
    tuple_each(d, s, md, vwt_assign_with_copy)
}
extern "C" fn vw_tuple_init_take(d: u64, s: u64, md: u64) -> u64 {
    tuple_each(d, s, md, vwt_init_with_take)
}
extern "C" fn vw_tuple_assign_take(d: u64, s: u64, md: u64) -> u64 {
    tuple_each(d, s, md, vwt_assign_with_take)
}
/// The element with the most extra inhabitants provides the tuple's.
fn tuple_xi_elt(md: u64) -> Option<(u64, usize)> {
    let mut best: Option<(u64, usize, u32)> = None;
    for i in 0..tuple_count(md) {
        let (t, o) = tuple_elt(md, i);
        let x = vwt_xi(vwt_of(t));
        if x > 0 && best.map(|b| x > b.2).unwrap_or(true) {
            best = Some((t, o, x));
        }
    }
    best.map(|b| (b.0, b.1))
}
extern "C" fn vw_aggregate_get_tag_tuple(v: u64, empty: u32, md: u64) -> u32 {
    let xi = vwt_xi(vwt_of(md));
    let e = tuple_xi_elt(md);
    get_tag_sp_generic(v, empty, size_of(md), xi, &|p, n| match e {
        Some((t, o)) => vwt_get_tag_sp(t, p + o as u64, n),
        None => 0,
    })
}
extern "C" fn vw_aggregate_store_tag_tuple(v: u64, which: u32, empty: u32, md: u64) {
    let xi = vwt_xi(vwt_of(md));
    let e = tuple_xi_elt(md);
    store_tag_sp_generic(v, which, empty, size_of(md), xi, &|p, t, n| {
        if let Some((et, o)) = e {
            vwt_store_tag_sp(et, p + o as u64, t, n);
        }
    })
}

pub struct Layout {
    pub size: usize,
    pub align_mask: usize,
    pub pod: bool,
    pub bitwise_takable: bool,
    pub copyable: bool,
    pub xi: u32,
}

/// Lay out fields in order (struct and tuple rules); returns offsets and the layout.
/// Each element is (size, flags, xi) as a TypeLayout gives them.
pub fn basic_layout(fields: &[(usize, u32, u32)]) -> (Vec<usize>, Layout) {
    let mut size = 0usize;
    let mut am = 0usize;
    let mut pod = true;
    let mut bt = true;
    let mut cp = true;
    let mut xi = 0u32;
    let mut offs = Vec::with_capacity(fields.len());
    for &(fs, ff, fx) in fields {
        let fam = (ff & F_ALIGN_MASK) as usize;
        let off = (size + fam) & !fam;
        offs.push(off);
        size = off + fs;
        am |= fam;
        pod &= ff & F_NON_POD == 0;
        bt &= ff & F_NON_BITWISE_TAKABLE == 0;
        cp &= ff & F_NON_COPYABLE == 0;
        xi = xi.max(fx);
    }
    (offs, Layout { size, align_mask: am, pod, bitwise_takable: bt, copyable: cp, xi })
}

pub fn layout_flags(l: &Layout) -> u32 {
    let mut f = l.align_mask as u32;
    if !l.pod {
        f |= F_NON_POD;
    }
    if !l.bitwise_takable {
        f |= F_NON_BITWISE_TAKABLE;
    }
    if !l.copyable {
        f |= F_NON_COPYABLE;
    }
    if !inline_fits(l.bitwise_takable, l.size, l.align_mask) {
        f |= F_NON_INLINE;
    }
    f
}

/// Publish size/stride/flags/xi into a value witness table.
pub fn publish_layout(vwt: u64, l: &Layout, extra_flags: u32) {
    wr64(vwt + VW_SIZE, l.size as u64);
    let stride = ((l.size + l.align_mask) & !l.align_mask).max(1);
    wr64(vwt + VW_STRIDE, stride as u64);
    wr32(vwt + VW_XI, l.xi);
    std::sync::atomic::fence(Ordering::Release);
    wr32(vwt + VW_FLAGS, layout_flags(l) | extra_flags);
}

struct Caches {
    tuples: HashMap<(Vec<u64>, u64), u64>,
    functions: HashMap<Vec<u64>, u64>,
    metatypes: HashMap<u64, u64>,
    existential_metatypes: HashMap<u64, u64>,
    existentials: HashMap<(u64, u64, Vec<u64>), u64>,
    objc_wrappers: HashMap<u64, u64>,
    boxes: HashMap<u64, u64>,
}

fn caches() -> std::sync::MutexGuard<'static, Caches> {
    static C: OnceLock<Mutex<Caches>> = OnceLock::new();
    C.get_or_init(|| {
        Mutex::new(Caches {
            tuples: HashMap::new(),
            functions: HashMap::new(),
            metatypes: HashMap::new(),
            existential_metatypes: HashMap::new(),
            existentials: HashMap::new(),
            objc_wrappers: HashMap::new(),
            boxes: HashMap::new(),
        })
    })
    .lock()
    .unwrap()
}

/// Labels are compared by content (space-separated, as the compiler emits them).
fn labels_key(labels: u64) -> u64 {
    if labels == 0 {
        return 0;
    }
    static L: Mutex<Vec<(Vec<u8>, u64)>> = Mutex::new(Vec::new());
    let b = abi::cstr_bytes(labels).to_vec();
    let mut g = L.lock().unwrap();
    if let Some((_, p)) = g.iter().find(|(k, _)| *k == b) {
        return *p;
    }
    let mut z = b.clone();
    z.push(0);
    let p = arena::bytes(&z);
    g.push((b, p));
    p
}

pub fn tuple_metadata(elts: &[u64], labels: u64) -> u64 {
    if elts.is_empty() {
        return empty_tuple();
    }
    for &t in elts {
        if t != 0 {
            super::generic::swift_checkMetadataState(0, t);
        }
    }
    let labels = labels_key(labels);
    let key = (elts.to_vec(), labels);
    if let Some(&m) = caches().tuples.get(&key) {
        return m;
    }
    let fields: Vec<(usize, u32, u32)> = elts
        .iter()
        .map(|&t| {
            let v = vwt_of(t);
            (vwt_size(v), vwt_flags(v), vwt_xi(v))
        })
        .collect();
    let (offs, layout) = basic_layout(&fields);
    let n = elts.len();
    let full = abi::alloc_permanent(16 + 24 + 16 * n, 16);
    let md = full + 16;
    let vwt = abi::alloc_permanent(VWT_SIZE, 16);
    let spec = if layout.pod {
        VwtSpec { get_tag: vw_aggregate_get_tag_tuple as usize as u64, store_tag: vw_aggregate_store_tag_tuple as usize as u64, xi: layout.xi, ..pod_spec(layout.size, layout.align_mask) }
    } else {
        VwtSpec {
            copy: vw_tuple_init_copy as usize as u64,
            destroy: vw_tuple_destroy as usize as u64,
            assign_copy: vw_tuple_assign_copy as usize as u64,
            take: vw_tuple_init_take as usize as u64,
            assign_take: vw_tuple_assign_take as usize as u64,
            get_tag: vw_aggregate_get_tag_tuple as usize as u64,
            store_tag: vw_aggregate_store_tag_tuple as usize as u64,
            size: layout.size,
            align_mask: layout.align_mask,
            flags_extra: 0,
            xi: layout.xi,
        }
    };
    write_vwt(vwt, spec);
    wr32(vwt + VW_FLAGS, layout_flags(&layout));
    wr64(full + 8, vwt);
    wr64(md, K_TUPLE);
    wr64(md + 8, n as u64);
    wr64(md + 16, labels);
    for (i, &t) in elts.iter().enumerate() {
        wr64(md + 24 + i as u64 * 16, t);
        wr64(md + 32 + i as u64 * 16, offs[i] as u64);
    }
    let mut c = caches();
    *c.tuples.entry(key).or_insert(md)
}

/// `()` metadata (`$sytN`).
pub fn empty_tuple() -> u64 {
    static E: OnceLock<u64> = OnceLock::new();
    *E.get_or_init(|| {
        let full = arena::alloc(48, 16);
        wr64(full + 8, builtins().empty_tuple);
        let md = full + 16;
        wr64(md, K_TUPLE);
        wr64(md + 8, 0);
        wr64(md + 16, 0);
        md
    })
}

pub extern "C" fn swift_getTupleTypeMetadata(request: u64, flags: u64, elts: u64, labels: u64, _proposed: u64) -> MetadataResponse {
    let _ = request;
    let n = (flags & 0xffff) as usize;
    let v: Vec<u64> = (0..n).map(|i| rd64(elts + 8 * i as u64)).collect();
    MetadataResponse { value: tuple_metadata(&v, labels), state: STATE_COMPLETE }
}
pub extern "C" fn swift_getTupleTypeMetadata2(request: u64, a: u64, b: u64, labels: u64, _proposed: u64) -> MetadataResponse {
    let _ = request;
    MetadataResponse { value: tuple_metadata(&[a, b], labels), state: STATE_COMPLETE }
}
pub extern "C" fn swift_getTupleTypeMetadata3(request: u64, a: u64, b: u64, c: u64, labels: u64, _proposed: u64) -> MetadataResponse {
    let _ = request;
    MetadataResponse { value: tuple_metadata(&[a, b, c], labels), state: STATE_COMPLETE }
}

/// swift_getTupleTypeLayout(result TypeLayout*, elementOffsets u32*, flags, elements TypeLayout**)
pub extern "C" fn swift_getTupleTypeLayout(result: u64, offsets: u64, flags: u64, elts: u64) {
    let n = (flags & 0xffff) as usize;
    let fields: Vec<(usize, u32, u32)> = (0..n)
        .map(|i| {
            let tl = rd64(elts + 8 * i as u64);
            (rd64(tl) as usize, rd32(tl + 16), rd32(tl + 20))
        })
        .collect();
    let (offs, l) = basic_layout(&fields);
    if offsets != 0 {
        for (i, o) in offs.iter().enumerate() {
            wr32(offsets + 4 * i as u64, *o as u32);
        }
    }
    write_type_layout(result, &l);
}
/// swift_getTupleTypeLayout2(result, elt0, elt1) -> offset of elt1
pub extern "C" fn swift_getTupleTypeLayout2(result: u64, a: u64, b: u64) -> u64 {
    let mut offs = [0u32; 2];
    let elts = [a, b];
    swift_getTupleTypeLayout(result, offs.as_mut_ptr() as u64, 2, elts.as_ptr() as u64);
    offs[1] as u64
}
#[repr(C)]
pub struct Offsets2 {
    a: u64,
    b: u64,
}
pub extern "C" fn swift_getTupleTypeLayout3(result: u64, a: u64, b: u64, c: u64) -> Offsets2 {
    let mut offs = [0u32; 3];
    let elts = [a, b, c];
    swift_getTupleTypeLayout(result, offs.as_mut_ptr() as u64, 3, elts.as_ptr() as u64);
    Offsets2 { a: offs[1] as u64, b: offs[2] as u64 }
}

/// TypeLayout = { size, stride, flags u32, xi u32 }.
pub fn write_type_layout(p: u64, l: &Layout) {
    wr64(p, l.size as u64);
    wr64(p + 8, (((l.size + l.align_mask) & !l.align_mask).max(1)) as u64);
    wr32(p + 16, layout_flags(l));
    wr32(p + 20, l.xi);
}

// ---------------------------------------------------------------- functions

pub const FN_NUM_PARAMS_MASK: u64 = 0xffff;
pub const FN_CONVENTION_SHIFT: u64 = 16;
pub const FN_CONVENTION_MASK: u64 = 0xff << 16;
pub const FN_THROWS: u64 = 1 << 24;
pub const FN_PARAM_FLAGS: u64 = 1 << 25;
pub const FN_ESCAPING: u64 = 1 << 26;
pub const FN_DIFFERENTIABLE: u64 = 1 << 27;
pub const FN_GLOBAL_ACTOR: u64 = 1 << 28;
pub const FN_ASYNC: u64 = 1 << 29;
pub const FN_SENDABLE: u64 = 1 << 30;
pub const FN_EXTENDED: u64 = 1 << 31;
pub const CONV_SWIFT: u64 = 0;
pub const CONV_BLOCK: u64 = 1;
pub const CONV_THIN: u64 = 2;
pub const CONV_C: u64 = 3;

pub struct FnType {
    pub flags: u64,
    pub params: Vec<u64>,
    pub param_flags: Vec<u32>,
    pub result: u64,
    pub diff_kind: u64,
    pub global_actor: u64,
    pub ext_flags: u32,
    pub thrown_error: u64,
}

pub fn function_metadata(f: &FnType) -> u64 {
    let mut key = vec![f.flags, f.result, f.diff_kind, f.global_actor, f.ext_flags as u64, f.thrown_error];
    key.extend(&f.params);
    key.extend(f.param_flags.iter().map(|x| *x as u64));
    if let Some(&m) = caches().functions.get(&key) {
        return m;
    }
    let n = f.params.len();
    let has_pf = f.flags & FN_PARAM_FLAGS != 0;
    let mut words = 3 + n; // kind, flags, result, params
    let pf_off = words * 8;
    if has_pf {
        words += (n * 4 + 7) / 8;
    }
    let diff_off = words * 8;
    if f.flags & FN_DIFFERENTIABLE != 0 {
        words += 1;
    }
    let ga_off = words * 8;
    if f.flags & FN_GLOBAL_ACTOR != 0 {
        words += 1;
    }
    let ext_off = words * 8;
    if f.flags & FN_EXTENDED != 0 {
        words += 2;
    }
    let full = abi::alloc_permanent(16 + words * 8, 16);
    let md = full + 16;
    let conv = (f.flags & FN_CONVENTION_MASK) >> FN_CONVENTION_SHIFT;
    let b = builtins();
    let vwt = match conv {
        CONV_SWIFT => {
            if f.flags & FN_ESCAPING == 0 {
                // non-escaping closures are trivial (fn, context) pairs
                b.thin_func_pair()
            } else {
                b.thick_func
            }
        }
        CONV_BLOCK => b.unknown,
        _ => b.thin_func,
    };
    wr64(full + 8, vwt);
    wr64(md, K_FUNCTION);
    wr64(md + 8, f.flags);
    wr64(md + 16, f.result);
    for (i, p) in f.params.iter().enumerate() {
        wr64(md + 24 + 8 * i as u64, *p);
    }
    if has_pf {
        for (i, pf) in f.param_flags.iter().enumerate() {
            wr32(md + pf_off as u64 + 4 * i as u64, *pf);
        }
    }
    if f.flags & FN_DIFFERENTIABLE != 0 {
        wr64(md + diff_off as u64, f.diff_kind);
    }
    if f.flags & FN_GLOBAL_ACTOR != 0 {
        wr64(md + ga_off as u64, f.global_actor);
    }
    if f.flags & FN_EXTENDED != 0 {
        wr32(md + ext_off as u64, f.ext_flags);
        wr64(md + ext_off as u64 + 8, f.thrown_error);
    }
    *caches().functions.entry(key).or_insert(md)
}

impl Builtins {
    /// A non-escaping Swift closure: (fn, context) with no ownership.
    fn thin_func_pair(&self) -> u64 {
        static V: OnceLock<u64> = OnceLock::new();
        *V.get_or_init(|| {
            make_vwt(VwtSpec { get_tag: vw_func_get_tag as usize as u64, store_tag: vw_func_store_tag as usize as u64, xi: MAX_XI, ..pod_spec(16, 7) })
        })
    }
}

pub fn fn_param_count(md: u64) -> usize {
    (rd64(md + 8) & FN_NUM_PARAMS_MASK) as usize
}

pub extern "C" fn swift_getFunctionTypeMetadata(flags: u64, params: u64, pflags: u64, result: u64) -> u64 {
    swift_getFunctionTypeMetadataGlobalActor(flags, 0, params, pflags, result, 0)
}
pub extern "C" fn swift_getFunctionTypeMetadataDifferentiable(flags: u64, diff: u64, params: u64, pflags: u64, result: u64) -> u64 {
    swift_getFunctionTypeMetadataGlobalActor(flags, diff, params, pflags, result, 0)
}
pub extern "C" fn swift_getFunctionTypeMetadataGlobalActor(flags: u64, diff: u64, params: u64, pflags: u64, result: u64, global_actor: u64) -> u64 {
    swift_getExtendedFunctionTypeMetadata(flags, diff, params, pflags, 0, result, global_actor, 0, 0)
}
pub extern "C" fn swift_getExtendedFunctionTypeMetadata(
    flags: u64,
    diff: u64,
    params: u64,
    pflags: u64,
    ext_flags: u64,
    result: u64,
    global_actor: u64,
    thrown_error: u64,
    _unused: u64,
) -> u64 {
    let n = (flags & FN_NUM_PARAMS_MASK) as usize;
    let ps: Vec<u64> = (0..n).map(|i| rd64(params + 8 * i as u64)).collect();
    let pf: Vec<u32> = if flags & FN_PARAM_FLAGS != 0 && pflags != 0 { (0..n).map(|i| rd32(pflags + 4 * i as u64)).collect() } else { Vec::new() };
    function_metadata(&FnType {
        flags,
        params: ps,
        param_flags: pf,
        result,
        diff_kind: diff,
        global_actor,
        ext_flags: ext_flags as u32,
        thrown_error,
    })
}
pub extern "C" fn swift_getFunctionTypeMetadata0(flags: u64, result: u64) -> u64 {
    swift_getFunctionTypeMetadata(flags & !FN_PARAM_FLAGS, 0, 0, result)
}
pub extern "C" fn swift_getFunctionTypeMetadata1(flags: u64, a: u64, result: u64) -> u64 {
    let p = [a];
    swift_getFunctionTypeMetadata(flags & !FN_PARAM_FLAGS, p.as_ptr() as u64, 0, result)
}
pub extern "C" fn swift_getFunctionTypeMetadata2(flags: u64, a: u64, b: u64, result: u64) -> u64 {
    let p = [a, b];
    swift_getFunctionTypeMetadata(flags & !FN_PARAM_FLAGS, p.as_ptr() as u64, 0, result)
}
pub extern "C" fn swift_getFunctionTypeMetadata3(flags: u64, a: u64, b: u64, c: u64, result: u64) -> u64 {
    let p = [a, b, c];
    swift_getFunctionTypeMetadata(flags & !FN_PARAM_FLAGS, p.as_ptr() as u64, 0, result)
}

// ---------------------------------------------------------------- metatypes

pub fn metatype_metadata(instance: u64) -> u64 {
    if let Some(&m) = caches().metatypes.get(&instance) {
        return m;
    }
    let full = abi::alloc_permanent(32, 16);
    wr64(full + 8, builtins().metatype);
    let md = full + 16;
    wr64(md, K_METATYPE);
    wr64(md + 8, instance);
    *caches().metatypes.entry(instance).or_insert(md)
}
pub extern "C" fn swift_getMetatypeMetadata(instance: u64) -> u64 {
    metatype_metadata(instance)
}

/// Existential metatype: `{ metatype, witness tables... }`; its instance is an existential type.
pub fn existential_metatype_metadata(instance: u64) -> u64 {
    if let Some(&m) = caches().existential_metatypes.get(&instance) {
        return m;
    }
    // number of witness tables: from the (possibly nested) existential
    let (nwt, class_bound) = match kind(instance) {
        K_EXISTENTIAL => (existential_num_wt(instance), false),
        K_EXISTENTIAL_METATYPE => (rd32(instance + 16) as usize, false),
        _ => (0, false),
    };
    let _ = class_bound;
    let size = 8 + 8 * nwt;
    let vwt = if nwt == 0 {
        builtins().metatype
    } else {
        make_vwt(VwtSpec { get_tag: vw_ptr_get_tag as usize as u64, store_tag: vw_ptr_store_tag as usize as u64, xi: MAX_XI, ..pod_spec(size, 7) })
    };
    let full = abi::alloc_permanent(40, 16);
    wr64(full + 8, vwt);
    let md = full + 16;
    wr64(md, K_EXISTENTIAL_METATYPE);
    wr64(md + 8, instance);
    // flags: same representation flags as the instance existential (NumWitnessTables)
    let flags = if kind(instance) == K_EXISTENTIAL { rd32(instance + 8) } else { nwt as u32 };
    wr32(md + 16, flags);
    *caches().existential_metatypes.entry(instance).or_insert(md)
}
/// Number of witness tables stored after the metatype in an existential metatype value.
pub fn existential_metatype_num_wt(md: u64) -> usize {
    let inst = rd64(md + 8);
    match kind(inst) {
        K_EXISTENTIAL => existential_num_wt(inst),
        K_EXISTENTIAL_METATYPE => existential_metatype_num_wt(inst),
        _ => 0,
    }
}
pub extern "C" fn swift_getExistentialMetatypeMetadata(instance: u64) -> u64 {
    existential_metatype_metadata(instance)
}

// ---------------------------------------------------------------- existentials

pub const EX_NUM_WT_MASK: u32 = 0x00ff_ffff;
pub const EX_SPECIAL_SHIFT: u32 = 24;
pub const EX_SPECIAL_MASK: u32 = 0x3f00_0000;
pub const EX_HAS_SUPERCLASS: u32 = 0x4000_0000;
pub const EX_CLASS_CONSTRAINT_ANY: u32 = 0x8000_0000; // 1 = not class-bound
pub const SPECIAL_ERROR: u32 = 1;

pub fn existential_flags(md: u64) -> u32 {
    rd32(md + 8)
}
pub fn existential_num_wt(md: u64) -> usize {
    (existential_flags(md) & EX_NUM_WT_MASK) as usize
}
pub fn existential_num_protocols(md: u64) -> usize {
    rd32(md + 12) as usize
}
pub fn existential_superclass(md: u64) -> u64 {
    if existential_flags(md) & EX_HAS_SUPERCLASS != 0 {
        rd64(md + 16)
    } else {
        0
    }
}
pub fn existential_protocols(md: u64) -> Vec<u64> {
    let base = md + 16 + if existential_flags(md) & EX_HAS_SUPERCLASS != 0 { 8 } else { 0 };
    (0..existential_num_protocols(md)).map(|i| rd64(base + 8 * i as u64)).collect()
}
pub fn existential_is_class_bound(md: u64) -> bool {
    existential_flags(md) & EX_CLASS_CONSTRAINT_ANY == 0
}
pub fn existential_is_error(md: u64) -> bool {
    (existential_flags(md) & EX_SPECIAL_MASK) >> EX_SPECIAL_SHIFT == SPECIAL_ERROR
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ExRepr {
    Opaque,
    Class,
    Error,
}
pub fn existential_repr(md: u64) -> ExRepr {
    if existential_is_error(md) {
        ExRepr::Error
    } else if existential_is_class_bound(md) {
        ExRepr::Class
    } else {
        ExRepr::Opaque
    }
}

/// For an opaque existential container: (dynamic type, value address).
pub fn opaque_existential_project(container: u64) -> (u64, u64) {
    let ty = rd64(container + 24);
    (ty, project_buffer(ty, container))
}

extern "C" fn vw_opaque_ex_destroy(p: u64, _md: u64) {
    let ty = rd64(p + 24);
    destroy_buffer(ty, p);
}
fn ex_nwt(md: u64) -> usize {
    existential_num_wt(md)
}
extern "C" fn vw_opaque_ex_init_copy(d: u64, s: u64, md: u64) -> u64 {
    let ty = rd64(s + 24);
    if ty < 0x10000 || rd64(vwt_of(ty)) < 0x10000 {
        fatal(&format!(
            "copying an existential ({}) that holds no valid value (type word {ty:#x}) at {s:#x}, called from {}; last Combine closure call {:x?}\n{}",
            super::generic::type_name(md, true),
            crate::loader::describe(crate::rosetta::current_guest_lr()),
            super::combine::core::LAST_CALL.with(|l| l.get()),
            std::backtrace::Backtrace::force_capture()
        ));
    }
    wr64(d + 24, ty);
    for i in 0..ex_nwt(md) {
        wr64(d + 32 + 8 * i as u64, rd64(s + 32 + 8 * i as u64));
    }
    vwt_init_buffer_with_copy(ty, d, s);
    d
}
extern "C" fn vw_opaque_ex_init_take(d: u64, s: u64, md: u64) -> u64 {
    // inline values are bitwise-takable; boxes move by pointer
    let n = 32 + 8 * ex_nwt(md);
    unsafe { std::ptr::copy(s as *const u8, d as *mut u8, n) };
    d
}
extern "C" fn vw_opaque_ex_assign_copy(d: u64, s: u64, md: u64) -> u64 {
    if d == s {
        return d;
    }
    let mut tmp = [0u64; 64];
    let t = tmp.as_mut_ptr() as u64;
    vw_opaque_ex_init_copy(t, s, md);
    vw_opaque_ex_destroy(d, md);
    vw_opaque_ex_init_take(d, t, md);
    d
}
extern "C" fn vw_opaque_ex_assign_take(d: u64, s: u64, md: u64) -> u64 {
    if d == s {
        return d;
    }
    vw_opaque_ex_destroy(d, md);
    vw_opaque_ex_init_take(d, s, md)
}
// The type-metadata word provides extra inhabitants (pointer encoding).
extern "C" fn vw_opaque_ex_get_tag(v: u64, empty: u32, md: u64) -> u32 {
    get_tag_sp_generic(v, empty, size_of(md), MAX_XI, &|p, n| ptr_xi_get(p + 24, n))
}
extern "C" fn vw_opaque_ex_store_tag(v: u64, which: u32, empty: u32, md: u64) {
    store_tag_sp_generic(v, which, empty, size_of(md), MAX_XI, &|p, t, n| ptr_xi_store(p + 24, t, n))
}

// Class existentials: object + witness tables. Object retained as unknown object.
extern "C" fn vw_class_ex_destroy(p: u64, _md: u64) {
    heap::swift_unknownObjectRelease(rd64(p));
}
extern "C" fn vw_class_ex_init_copy(d: u64, s: u64, md: u64) -> u64 {
    let n = size_of(md);
    unsafe { std::ptr::copy(s as *const u8, d as *mut u8, n) };
    heap::swift_unknownObjectRetain(rd64(s));
    d
}
extern "C" fn vw_class_ex_take(d: u64, s: u64, md: u64) -> u64 {
    let n = size_of(md);
    unsafe { std::ptr::copy(s as *const u8, d as *mut u8, n) };
    d
}
extern "C" fn vw_class_ex_assign_copy(d: u64, s: u64, md: u64) -> u64 {
    let old = rd64(d);
    vw_class_ex_init_copy(d, s, md);
    heap::swift_unknownObjectRelease(old);
    d
}
extern "C" fn vw_class_ex_assign_take(d: u64, s: u64, md: u64) -> u64 {
    let old = rd64(d);
    vw_class_ex_take(d, s, md);
    heap::swift_unknownObjectRelease(old);
    d
}
extern "C" fn vw_class_ex_get_tag(v: u64, empty: u32, md: u64) -> u32 {
    get_tag_sp_generic(v, empty, size_of(md), MAX_XI, &heap_xi_get)
}
extern "C" fn vw_class_ex_store_tag(v: u64, which: u32, empty: u32, md: u64) {
    store_tag_sp_generic(v, which, empty, size_of(md), MAX_XI, &heap_xi_store)
}
// Error existential: one reference to an error box (ObjC-compatible object).
extern "C" fn vw_error_destroy(p: u64, _md: u64) {
    super::errors::swift_errorRelease(rd64(p));
}
extern "C" fn vw_error_init_copy(d: u64, s: u64, _md: u64) -> u64 {
    let o = rd64(s);
    super::errors::swift_errorRetain(o);
    wr64(d, o);
    d
}
extern "C" fn vw_error_assign_copy(d: u64, s: u64, _md: u64) -> u64 {
    let n = rd64(s);
    super::errors::swift_errorRetain(n);
    let o = rd64(d);
    wr64(d, n);
    super::errors::swift_errorRelease(o);
    d
}
extern "C" fn vw_error_assign_take(d: u64, s: u64, _md: u64) -> u64 {
    let o = rd64(d);
    wr64(d, rd64(s));
    super::errors::swift_errorRelease(o);
    d
}

/// Existential metadata for (class-constraint, superclass, protocols). Protocol
/// references carry bit 0 = Objective-C protocol.
pub fn existential_metadata(class_bound: bool, superclass: u64, protocols: &[u64]) -> u64 {
    // Protocols stay in the order given: witness tables in the container follow it.
    let protos = protocols.to_vec();
    let key = (class_bound as u64 | if superclass != 0 { 2 } else { 0 }, superclass, protos.clone());
    if let Some(&m) = caches().existentials.get(&key) {
        return m;
    }
    // Swift protocols need witness tables; ObjC protocols don't.
    let nwt = protos.iter().filter(|p| **p & 1 == 0 && !super::conformance::protocol_is_objc(**p)).count();
    let class_bound = class_bound
        || superclass != 0
        || protos.iter().any(|p| *p & 1 != 0 || super::conformance::protocol_is_class_bound(*p));
    let special = if protos.len() == 1 && protos[0] & 1 == 0 && superclass == 0 && super::conformance::is_error_protocol(protos[0]) { SPECIAL_ERROR } else { 0 };
    let mut flags = nwt as u32 & EX_NUM_WT_MASK;
    flags |= special << EX_SPECIAL_SHIFT;
    if superclass != 0 {
        flags |= EX_HAS_SUPERCLASS;
    }
    if !class_bound {
        flags |= EX_CLASS_CONSTRAINT_ANY;
    }
    let words = 3 + if superclass != 0 { 1 } else { 0 } + protos.len();
    let full = abi::alloc_permanent(16 + words * 8, 16);
    let md = full + 16;
    let vwt = abi::alloc_permanent(VWT_SIZE, 16);
    if special == SPECIAL_ERROR {
        write_vwt(
            vwt,
            VwtSpec {
                copy: vw_error_init_copy as usize as u64,
                destroy: vw_error_destroy as usize as u64,
                assign_copy: vw_error_assign_copy as usize as u64,
                take: vw_word_take as usize as u64,
                assign_take: vw_error_assign_take as usize as u64,
                get_tag: vw_heap_get_tag as usize as u64,
                store_tag: vw_heap_store_tag as usize as u64,
                size: 8,
                align_mask: 7,
                flags_extra: F_NON_POD,
                xi: MAX_XI,
            },
        );
    } else if class_bound {
        write_vwt(
            vwt,
            VwtSpec {
                copy: vw_class_ex_init_copy as usize as u64,
                destroy: vw_class_ex_destroy as usize as u64,
                assign_copy: vw_class_ex_assign_copy as usize as u64,
                take: vw_class_ex_take as usize as u64,
                assign_take: vw_class_ex_assign_take as usize as u64,
                get_tag: vw_class_ex_get_tag as usize as u64,
                store_tag: vw_class_ex_store_tag as usize as u64,
                size: 8 + 8 * nwt,
                align_mask: 7,
                flags_extra: F_NON_POD,
                xi: MAX_XI,
            },
        );
    } else {
        write_vwt(
            vwt,
            VwtSpec {
                copy: vw_opaque_ex_init_copy as usize as u64,
                destroy: vw_opaque_ex_destroy as usize as u64,
                assign_copy: vw_opaque_ex_assign_copy as usize as u64,
                take: vw_opaque_ex_init_take as usize as u64,
                assign_take: vw_opaque_ex_assign_take as usize as u64,
                get_tag: vw_opaque_ex_get_tag as usize as u64,
                store_tag: vw_opaque_ex_store_tag as usize as u64,
                size: 32 + 8 * nwt,
                align_mask: 7,
                flags_extra: F_NON_POD,
                xi: MAX_XI,
            },
        );
        // opaque existentials are bitwise-takable but never stored inline in another buffer
        let f = rd32(vwt + VW_FLAGS);
        wr32(vwt + VW_FLAGS, f | F_NON_INLINE);
    }
    wr64(full + 8, vwt);
    wr64(md, K_EXISTENTIAL);
    wr32(md + 8, flags);
    wr32(md + 12, protos.len() as u32);
    let mut p = md + 16;
    if superclass != 0 {
        wr64(p, superclass);
        p += 8;
    }
    for pr in &protos {
        wr64(p, *pr);
        p += 8;
    }
    *caches().existentials.entry(key).or_insert(md)
}

/// swift_getExistentialTypeMetadata(classConstraint, superclass, numProtocols, protocols)
/// classConstraint: 0 = class, 1 = any.
pub extern "C" fn swift_getExistentialTypeMetadata(class_constraint: u32, superclass: u64, n: usize, protocols: u64) -> u64 {
    let ps: Vec<u64> = (0..n).map(|i| rd64(protocols + 8 * i as u64)).collect();
    existential_metadata(class_constraint == 0, superclass, &ps)
}

/// `Any` (`$sypN`).
pub fn any_metadata() -> u64 {
    static A: OnceLock<u64> = OnceLock::new();
    *A.get_or_init(|| existential_metadata(false, 0, &[]))
}
/// `AnyObject` (`$syXlN`).
pub fn any_object_metadata() -> u64 {
    static A: OnceLock<u64> = OnceLock::new();
    *A.get_or_init(|| existential_metadata(true, 0, &[]))
}

// ---------------------------------------------------------------- runtime-built structs

// A struct whose stored properties are exactly those of a tuple type, which is stored in the
// metadata word after the descriptor (`md + 16`): its witnesses are the tuple's.
extern "C" fn vw_struct_destroy(p: u64, md: u64) {
    vwt_destroy(rd64(md + 16), p);
}
extern "C" fn vw_struct_init_copy(d: u64, s: u64, md: u64) -> u64 {
    vwt_init_with_copy(rd64(md + 16), d, s)
}
extern "C" fn vw_struct_assign_copy(d: u64, s: u64, md: u64) -> u64 {
    vwt_assign_with_copy(rd64(md + 16), d, s)
}
extern "C" fn vw_struct_take(d: u64, s: u64, md: u64) -> u64 {
    vwt_init_with_take(rd64(md + 16), d, s)
}
extern "C" fn vw_struct_assign_take(d: u64, s: u64, md: u64) -> u64 {
    vwt_assign_with_take(rd64(md + 16), d, s)
}
extern "C" fn vw_struct_get_tag(v: u64, empty: u32, md: u64) -> u32 {
    vwt_get_tag_sp(rd64(md + 16), v, empty)
}
extern "C" fn vw_struct_store_tag(v: u64, which: u32, empty: u32, md: u64) {
    vwt_store_tag_sp(rd64(md + 16), v, which, empty)
}

// Generic structs built at run time keep their tuple of field types in a side table (their
// metadata words after the descriptor hold the generic arguments).
fn generic_struct_tuples() -> &'static Mutex<HashMap<u64, u64>> {
    static M: OnceLock<Mutex<HashMap<u64, u64>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}
fn gs_tuple(md: u64) -> u64 {
    generic_struct_tuples().lock().unwrap().get(&md).copied().unwrap_or(0)
}
extern "C" fn vw_gstruct_destroy(p: u64, md: u64) {
    vwt_destroy(gs_tuple(md), p);
}
extern "C" fn vw_gstruct_init_copy(d: u64, s: u64, md: u64) -> u64 {
    vwt_init_with_copy(gs_tuple(md), d, s)
}
extern "C" fn vw_gstruct_assign_copy(d: u64, s: u64, md: u64) -> u64 {
    vwt_assign_with_copy(gs_tuple(md), d, s)
}
extern "C" fn vw_gstruct_take(d: u64, s: u64, md: u64) -> u64 {
    vwt_init_with_take(gs_tuple(md), d, s)
}
extern "C" fn vw_gstruct_assign_take(d: u64, s: u64, md: u64) -> u64 {
    vwt_assign_with_take(gs_tuple(md), d, s)
}
extern "C" fn vw_gstruct_get_tag(v: u64, empty: u32, md: u64) -> u32 {
    vwt_get_tag_sp(gs_tuple(md), v, empty)
}
extern "C" fn vw_gstruct_store_tag(v: u64, which: u32, empty: u32, md: u64) {
    vwt_store_tag_sp(gs_tuple(md), v, which, empty)
}

/// Completes a generic struct's metadata `md` built at run time from the metadata of its stored
/// properties: field offsets into the vector at `md + 8 * offsets_word`, and value witnesses that
/// copy, destroy and move each field with its own type's witnesses.
pub fn init_generic_struct(md: u64, offsets_word: u64, fields: &[u64]) {
    let tuple = tuple_metadata(fields, 0);
    for i in 0..fields.len() {
        wr32(md + 8 * offsets_word + 4 * i as u64, tuple_elt(tuple, i).1 as u32);
    }
    generic_struct_tuples().lock().unwrap().insert(md, tuple);
    let t = vwt_of(tuple);
    let keep = F_NON_POD | F_NON_BITWISE_TAKABLE;
    let v = make_vwt(VwtSpec {
        copy: vw_gstruct_init_copy as usize as u64,
        destroy: vw_gstruct_destroy as usize as u64,
        assign_copy: vw_gstruct_assign_copy as usize as u64,
        take: vw_gstruct_take as usize as u64,
        assign_take: vw_gstruct_assign_take as usize as u64,
        get_tag: vw_gstruct_get_tag as usize as u64,
        store_tag: vw_gstruct_store_tag as usize as u64,
        size: vwt_size(t),
        align_mask: vwt_align_mask(t),
        flags_extra: vwt_flags(t) & keep,
        xi: vwt_xi(t),
    });
    wr64(md - 8, v);
}

/// Value witness table of a struct with stored properties of types `fields`; its metadata must
/// hold the returned tuple metadata at `+16`. Returns `(vwt, tuple)`.
pub fn struct_vwt(fields: &[u64]) -> (u64, u64) {
    let tuple = tuple_metadata(fields, 0);
    let t = vwt_of(tuple);
    let keep = F_NON_POD | F_NON_BITWISE_TAKABLE;
    let v = make_vwt(VwtSpec {
        copy: vw_struct_init_copy as usize as u64,
        destroy: vw_struct_destroy as usize as u64,
        assign_copy: vw_struct_assign_copy as usize as u64,
        take: vw_struct_take as usize as u64,
        assign_take: vw_struct_assign_take as usize as u64,
        get_tag: vw_struct_get_tag as usize as u64,
        store_tag: vw_struct_store_tag as usize as u64,
        size: vwt_size(t),
        align_mask: vwt_align_mask(t),
        flags_extra: vwt_flags(t) & keep,
        xi: vwt_xi(t),
    });
    (v, tuple)
}

// ---------------------------------------------------------------- runtime-built enums

// Enum with real payload cases (then empty cases), stored as `payload area | tag byte`. The word
// at `md + 16` points at its case table: `{ payload cases, empty cases, payload size, types... }`.
// Case numbers are Swift's: payload cases in declaration order, then empty cases.
/// The case table of a runtime-built enum: in the metadata, or on the side for a generic one
/// (whose metadata words hold its arguments).
fn enum_table(md: u64) -> u64 {
    if !matches!(kind(md), K_ENUM | K_OPTIONAL) {
        return rd64(md + 16);
    }
    generic_enum_tables().read().unwrap().get(&md).copied().unwrap_or_else(|| rd64(md + 16))
}
fn generic_enum_tables() -> &'static std::sync::RwLock<HashMap<u64, u64>> {
    static M: OnceLock<std::sync::RwLock<HashMap<u64, u64>>> = OnceLock::new();
    M.get_or_init(Default::default)
}
/// Completes the metadata `md` of a generic enum built at run time: `payloads` are the types of
/// its payload cases, followed by `empty` cases without one.
pub fn init_generic_enum(md: u64, payloads: &[u64], empty: usize) {
    let (vwt, table) = enum_vwt(payloads, empty);
    generic_enum_tables().write().unwrap().insert(md, table);
    wr64(md - 8, vwt);
}
fn enum_tag_addr(v: u64, md: u64) -> u64 {
    v + rd64(enum_table(md) + 16)
}
/// Type of the payload `v` currently holds, or 0.
fn enum_payload_type(v: u64, md: u64) -> u64 {
    let t = enum_table(md);
    let tag = rd8(enum_tag_addr(v, md)) as u64;
    if tag < rd64(t) { rd64(t + 24 + 8 * tag) } else { 0 }
}
extern "C" fn vw_enum_destroy(p: u64, md: u64) {
    let ty = enum_payload_type(p, md);
    if ty != 0 {
        vwt_destroy(ty, p);
    }
}
extern "C" fn vw_enum_init_copy(d: u64, s: u64, md: u64) -> u64 {
    let ty = enum_payload_type(s, md);
    if ty != 0 {
        vwt_init_with_copy(ty, d, s);
    }
    wr8(enum_tag_addr(d, md), rd8(enum_tag_addr(s, md)));
    d
}
extern "C" fn vw_enum_take(d: u64, s: u64, md: u64) -> u64 {
    let ty = enum_payload_type(s, md);
    if ty != 0 {
        vwt_init_with_take(ty, d, s);
    }
    wr8(enum_tag_addr(d, md), rd8(enum_tag_addr(s, md)));
    d
}
extern "C" fn vw_enum_assign_copy(d: u64, s: u64, md: u64) -> u64 {
    if d != s {
        vw_enum_destroy(d, md);
        vw_enum_init_copy(d, s, md);
    }
    d
}
extern "C" fn vw_enum_assign_take(d: u64, s: u64, md: u64) -> u64 {
    vw_enum_destroy(d, md);
    vw_enum_take(d, s, md)
}
pub extern "C" fn vw_enum_case(v: u64, md: u64) -> u32 {
    rd8(enum_tag_addr(v, md)) as u32
}
extern "C" fn vw_enum_project(_v: u64, _md: u64) {}
pub extern "C" fn vw_enum_inject(v: u64, tag: u32, md: u64) {
    wr8(enum_tag_addr(v, md), tag as u8);
}
// Unused tag byte values are the extra inhabitants, counted down from 0xff.
extern "C" fn vw_enum_get_tag(v: u64, empty: u32, md: u64) -> u32 {
    let vwt = vwt_of(md);
    let at = rd64(enum_table(md) + 16);
    get_tag_sp_generic(v, empty, vwt_size(vwt), vwt_xi(vwt), &|p, n| {
        let i = 0xff - rd8(p + at) as u32;
        if i < n { i + 1 } else { 0 }
    })
}
extern "C" fn vw_enum_store_tag(v: u64, which: u32, empty: u32, md: u64) {
    let vwt = vwt_of(md);
    let at = rd64(enum_table(md) + 16);
    store_tag_sp_generic(v, which, empty, vwt_size(vwt), vwt_xi(vwt), &|p, t, _| wr8(p + at, (0x100 - t) as u8));
}

/// Value witness table of an enum with `payloads` (types of its payload cases) and `empty` further
/// cases; its metadata must hold the returned case table at `+16`. Returns `(vwt, table)`.
pub fn enum_vwt(payloads: &[u64], empty: usize) -> (u64, u64) {
    let size = payloads.iter().map(|&p| size_of(p)).max().unwrap_or(0);
    let align = payloads.iter().map(|&p| align_mask_of(p)).max().unwrap_or(0);
    let flags = payloads.iter().fold(0, |f, &p| f | vwt_flags(vwt_of(p)) & (F_NON_POD | F_NON_BITWISE_TAKABLE));
    let table = arena::alloc(24 + 8 * payloads.len(), 8);
    wr64(table, payloads.len() as u64);
    wr64(table + 8, empty as u64);
    wr64(table + 16, size as u64);
    for (i, &p) in payloads.iter().enumerate() {
        wr64(table + 24 + 8 * i as u64, p);
    }
    let v = arena::alloc(ENUM_VWT_SIZE, 16);
    write_vwt(v, VwtSpec {
        copy: vw_enum_init_copy as usize as u64,
        destroy: vw_enum_destroy as usize as u64,
        assign_copy: vw_enum_assign_copy as usize as u64,
        take: vw_enum_take as usize as u64,
        assign_take: vw_enum_assign_take as usize as u64,
        get_tag: vw_enum_get_tag as usize as u64,
        store_tag: vw_enum_store_tag as usize as u64,
        size: size + 1,
        align_mask: align,
        flags_extra: flags | F_HAS_ENUM_WITNESSES,
        xi: (256 - payloads.len() - empty) as u32,
    });
    wr64(v + VW_GET_ENUM_TAG, vw_enum_case as usize as u64);
    wr64(v + VW_PROJECT_ENUM, vw_enum_project as usize as u64);
    wr64(v + VW_INJECT_ENUM, vw_enum_inject as usize as u64);
    (v, table)
}

// ---------------------------------------------------------------- ObjC class wrappers

pub fn objc_wrapper(cls: u64) -> u64 {
    if let Some(&m) = caches().objc_wrappers.get(&cls) {
        return m;
    }
    let full = abi::alloc_permanent(32, 16);
    wr64(full + 8, builtins().unknown);
    let md = full + 16;
    wr64(md, K_OBJC_WRAPPER);
    wr64(md + 8, cls);
    *caches().objc_wrappers.entry(cls).or_insert(md)
}

// ---------------------------------------------------------------- generic boxes

/// Box metadata (HeapGenericLocalVariable): destroy at -16, kind, offset u32, boxed type.
pub fn box_metadata_for(ty: u64) -> u64 {
    if let Some(&m) = caches().boxes.get(&ty) {
        return m;
    }
    let full = abi::alloc_permanent(48, 16);
    wr64(full, box_destroy_entry());
    wr64(full + 8, builtins().native);
    let md = full + 16;
    wr64(md, K_HEAP_GENERIC_LOCAL);
    let am = align_mask_of(ty) as u64;
    wr32(md + 8, ((16 + am) & !am) as u32);
    wr64(md + 16, ty);
    *caches().boxes.entry(ty).or_insert(md)
}
pub fn box_offset(bm: u64) -> u64 {
    rd32(bm + 8) as u64
}

extern "C" fn box_destroy_body(f: &mut abi::Frame) {
    let obj = f.self_;
    let bm = rd64(obj);
    let ty = rd64(bm + 16);
    vwt_destroy(ty, obj + box_offset(bm));
    heap::swift_deallocObject(obj, 0, 0);
}
crate::swift_entry!(obuntu_swift_box_destroy, box_destroy_body);
fn box_destroy_entry() -> u64 {
    crate::entry_addr!(obuntu_swift_box_destroy)
}

// ---------------------------------------------------------------- test support

#[cfg(test)]
pub static TEST_DESTROYED: AtomicU64 = AtomicU64::new(0);

#[cfg(test)]
extern "C" fn test_destroy_body(f: &mut abi::Frame) {
    TEST_DESTROYED.store(f.self_, Ordering::SeqCst);
    heap::swift_deallocObject(f.self_, 32, 7);
}
#[cfg(test)]
crate::swift_entry!(obuntu_swift_test_destroy, test_destroy_body);

/// A minimal native Swift class metadata for unit tests (destroyer records the object).
#[cfg(test)]
pub fn test_class_metadata() -> u64 {
    static M: OnceLock<u64> = OnceLock::new();
    *M.get_or_init(|| {
        let full = arena::alloc(16 + 80, 16);
        wr64(full, crate::entry_addr!(obuntu_swift_test_destroy));
        wr64(full + 8, builtins().native);
        let md = full + 16;
        wr64(md, 0x1000_0000); // an "isa" above 0x7ff
        wr64(md + 32, 2); // Swift class bit
        wr32(md + 40, CF_USES_SWIFT_REFCOUNTING);
        wr32(md + 48, 32);
        md
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enum_tags_single_payload() {
        // Optional<Int64>-like: 8-byte payload, no XI, 1 empty case -> 1 extra tag byte
        let mut buf = [0u8; 9];
        let p = buf.as_mut_ptr() as u64;
        store_tag_sp_generic(p, 1, 1, 8, 0, &|_, _, _| {});
        assert_eq!(buf[8], 1);
        assert_eq!(get_tag_sp_generic(p, 1, 8, 0, &|_, _| 0), 1);
        store_tag_sp_generic(p, 0, 1, 8, 0, &|_, _, _| {});
        assert_eq!(get_tag_sp_generic(p, 1, 8, 0, &|_, _| 0), 0);
        // Bool payload with 3 empty cases uses XIs 2,3,4
        let mut b = [0u8; 1];
        let bp = b.as_mut_ptr() as u64;
        vw_int1_store_tag(bp, 3, 3, 0);
        assert_eq!(b[0], 4);
        assert_eq!(vw_int1_get_tag(bp, 3, 0), 3);
        b[0] = 1;
        assert_eq!(vw_int1_get_tag(bp, 3, 0), 0);
        // UInt8 payload, 300 empty cases: values in payload byte + extra tag byte
        let mut c = [0u8; 2];
        let cp = c.as_mut_ptr() as u64;
        store_tag_sp_generic(cp, 290, 300, 1, 0, &|_, _, _| {});
        assert_eq!(get_tag_sp_generic(cp, 300, 1, 0, &|_, _| 0), 290);
        assert_eq!(enum_tag_counts(1, 300, 1), (3, 1));
        // class references: nil = XI 0 (value 0), second XI = value 2
        let mut r = [0u64; 1];
        let rp = r.as_mut_ptr() as u64;
        vw_heap_store_tag(rp, 2, 2, 0);
        assert_eq!(r[0], 2);
        assert_eq!(vw_heap_get_tag(rp, 2, 0), 2);
    }

    #[test]
    fn tuple_layout_and_witnesses() {
        let b = builtins();
        let i8m = opaque_metadata(b.i8);
        let i64m = opaque_metadata(b.i64);
        let t = tuple_metadata(&[i8m, i64m, i8m], 0);
        assert_eq!(kind(t), K_TUPLE);
        assert_eq!(tuple_elt(t, 1).1, 8);
        assert_eq!(tuple_elt(t, 2).1, 16);
        assert_eq!(size_of(t), 17);
        assert_eq!(stride_of(t), 24);
        assert_eq!(tuple_metadata(&[i8m, i64m, i8m], 0), t);
        let mut src = [0u8; 24];
        src[0] = 7;
        src[8] = 9;
        src[16] = 11;
        let mut dst = [0u8; 24];
        vwt_init_with_copy(t, dst.as_mut_ptr() as u64, src.as_ptr() as u64);
        assert_eq!((dst[0], dst[8], dst[16]), (7, 9, 11));
    }

    #[test]
    fn existential_layouts() {
        let any = any_metadata();
        assert_eq!(kind(any), K_EXISTENTIAL);
        assert_eq!(size_of(any), 32);
        assert_eq!(existential_repr(any), ExRepr::Opaque);
        let ao = any_object_metadata();
        assert_eq!(size_of(ao), 8);
        assert_eq!(existential_repr(ao), ExRepr::Class);
        // Any holding an Int64 inline, copied through the witness table
        let i64m = opaque_metadata(builtins().i64);
        let mut a = [0u64; 4];
        a[0] = 42;
        a[3] = i64m;
        let mut b = [0u64; 4];
        vwt_init_with_copy(any, b.as_mut_ptr() as u64, a.as_ptr() as u64);
        assert_eq!(b[0], 42);
        assert_eq!(b[3], i64m);
        let mt = metatype_metadata(i64m);
        assert_eq!(metatype_metadata(i64m), mt);
        assert_eq!(rd64(mt + 8), i64m);
    }
}
