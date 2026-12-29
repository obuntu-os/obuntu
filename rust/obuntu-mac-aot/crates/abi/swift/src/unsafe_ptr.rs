//! Swift standard library `UnsafePointer`, `UnsafeMutablePointer`,
//! `UnsafeRawPointer`, `UnsafeMutableRawPointer`, `UnsafeBufferPointer`,
//! `UnsafeMutableBufferPointer`, and `UnsafeRawBufferPointer` methods,
//! generic metadata accessors, and protocol conformances.

use crate::gtype;
use crate::metadata::{
    intern_mangled_type, lookup_known_protocol, register_host_generic_name, register_mangled_type,
    swift_getGenericMetadata, KIND_STRUCT, MetadataResponse,
};
use crate::rt::*;
use crate::stdlib_collections::{protocol, slot};
use crate::swiftcc::SwiftFrame;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::OnceLock;

// --- Generic type descriptors & metadata accessors ---

struct PtrTypes {
    sp_desc: *const c_void,
    spm_desc: *const c_void,
    sr_desc: *const c_void,
    srm_desc: *const c_void,
    sr_iter_desc: *const c_void,
}

unsafe impl Sync for PtrTypes {}
unsafe impl Send for PtrTypes {}

fn build_one_word(desc: *const c_void, key: &[usize]) -> *const c_void {
    let w = known_type("Si") as usize;
    crate::tuple_meta::host_struct_metadata(desc, key, &[w])
}

fn build_two_words(desc: *const c_void, key: &[usize]) -> *const c_void {
    let w = known_type("Si") as usize;
    crate::tuple_meta::host_struct_metadata(desc, key, &[w, w])
}

fn ptr_types() -> &'static PtrTypes {
    static T: OnceLock<PtrTypes> = OnceLock::new();
    T.get_or_init(|| {
        let std_mod = gtype::module_descriptor("Swift");
        let sp_desc = gtype::struct_descriptor(std_mod, "UnsafePointer", 1, &[], 1, build_one_word) as *const c_void;
        let spm_desc = gtype::struct_descriptor(std_mod, "UnsafeMutablePointer", 1, &[], 1, build_one_word) as *const c_void;
        let sr_desc = gtype::struct_descriptor(std_mod, "UnsafeBufferPointer", 1, &[], 2, build_two_words) as *const c_void;
        let srm_desc = gtype::struct_descriptor(std_mod, "UnsafeMutableBufferPointer", 1, &[], 2, build_two_words) as *const c_void;
        let sr_iter_desc = gtype::struct_descriptor(sr_desc as u64, "Iterator", 1, &[], 2, build_two_words) as *const c_void;
        register_host_generic_name("SP", sp_desc);
        register_host_generic_name("Sp", spm_desc);
        register_host_generic_name("SR", sr_desc);
        register_host_generic_name("Sr", srm_desc);
        let (sp_m, _) = intern_mangled_type("SP", KIND_STRUCT, 8, 8, sp_desc);
        let (spm_m, _) = intern_mangled_type("Sp", KIND_STRUCT, 8, 8, spm_desc);
        let (sr_m, _) = intern_mangled_type("SR", KIND_STRUCT, 16, 8, sr_desc);
        let (srm_m, _) = intern_mangled_type("Sr", KIND_STRUCT, 16, 8, srm_desc);
        let (sri_m, _) = intern_mangled_type("SR8IteratorV", KIND_STRUCT, 16, 8, sr_iter_desc);
        register_mangled_type("SP", sp_m);
        register_mangled_type("Sp", spm_m);
        register_mangled_type("SR", sr_m);
        register_mangled_type("Sr", srm_m);
        register_mangled_type("SR8IteratorV", sri_m);
        PtrTypes {
            sp_desc,
            spm_desc,
            sr_desc,
            srm_desc,
            sr_iter_desc,
        }
    })
}

pub extern "C" fn ma_unsafe_ptr(req: usize, elem: *const c_void) -> MetadataResponse {
    let args = [elem, std::ptr::null()];
    swift_getGenericMetadata(req, args.as_ptr(), ptr_types().sp_desc)
}

pub extern "C" fn ma_unsafe_mut_ptr(req: usize, elem: *const c_void) -> MetadataResponse {
    let args = [elem, std::ptr::null()];
    swift_getGenericMetadata(req, args.as_ptr(), ptr_types().spm_desc)
}

pub extern "C" fn ma_unsafe_buf_ptr(req: usize, elem: *const c_void) -> MetadataResponse {
    let args = [elem, std::ptr::null()];
    swift_getGenericMetadata(req, args.as_ptr(), ptr_types().sr_desc)
}

pub extern "C" fn ma_unsafe_mut_buf_ptr(req: usize, elem: *const c_void) -> MetadataResponse {
    let args = [elem, std::ptr::null()];
    swift_getGenericMetadata(req, args.as_ptr(), ptr_types().srm_desc)
}

pub extern "C" fn ma_unsafe_buf_iter(req: usize, elem: *const c_void) -> MetadataResponse {
    let args = [elem, std::ptr::null()];
    swift_getGenericMetadata(req, args.as_ptr(), ptr_types().sr_iter_desc)
}

// --- UnsafePointer / UnsafeMutablePointer / UnsafeRawPointer methods ---

/// `Unsafe(Mutable)(Raw)Pointer` / `OpaquePointer` `hashValue`: `arg(0)` = raw pointer -> `Hasher._hash(seed: 0, ptr)`.
extern "C" fn body_ptr_hash_value(f: &mut SwiftFrame) {
    f.ret1(crate::hasher::hash_u64(0, f.arg(0)));
}

/// `Unsafe(Mutable)(Raw)Pointer` / `OpaquePointer` `hash(into:)`: `arg(0)` = `&mut Hasher`, `arg(1)` = raw pointer.
extern "C" fn body_ptr_hash_into(f: &mut SwiftFrame) {
    if f.arg(0) >= 0x1000 {
        crate::hasher::SwiftHasher::at(f.arg(0)).u64(f.arg(1));
    }
}

/// `UnsafePointer.deallocate()` & `UnsafeMutablePointer.deallocate()` & `Unsafe(Mutable)BufferPointer.deallocate()`:
/// `arg(0)` = base/raw pointer.
extern "C" fn body_deallocate(f: &mut SwiftFrame) {
    let ptr = f.arg(0);
    if ptr >= 0x1000 {
        dealloc(ptr);
    }
}

/// `UnsafeMutablePointer.deinitialize(count:)`:
/// `arg(0)` = count, `arg(1)` = self ptr, `arg(2)` = Element -> returns `self_ptr` as `UnsafeMutableRawPointer`.
extern "C" fn body_sp_deinitialize(f: &mut SwiftFrame) {
    let (count, ptr, elem_ty) = (f.arg(0) as isize, f.arg(1), f.arg(2));
    if count > 0 && ptr >= 0x1000 && elem_ty >= 0x1000 {
        let stride = stride_of(elem_ty) as u64;
        for i in 0..(count as usize) {
            destroy(elem_ty, ptr + i as u64 * stride);
        }
    }
    f.ret1(ptr);
}

/// `UnsafeMutablePointer.move()`:
/// `f.indirect` = `&out`, `arg(0)` = self ptr, `arg(1)` = Element.
extern "C" fn body_sp_move(f: &mut SwiftFrame) {
    let (ptr, elem_ty) = (f.arg(0), f.arg(1));
    if f.indirect >= 0x1000 && ptr >= 0x1000 && elem_ty >= 0x1000 {
        init_take(elem_ty, f.indirect, ptr);
    }
}

/// `UnsafeMutablePointer.initialize(repeating:count:)`:
/// `arg(0)` = `&val`, `arg(1)` = count, `arg(2)` = self ptr, `arg(3)` = Element.
extern "C" fn body_sp_init_repeating(f: &mut SwiftFrame) {
    let (val_ptr, count, dst, elem_ty) = (f.arg(0), f.arg(1) as isize, f.arg(2), f.arg(3));
    if count > 0 && dst >= 0x1000 && val_ptr >= 0x1000 && elem_ty >= 0x1000 {
        let stride = stride_of(elem_ty) as u64;
        for i in 0..(count as usize) {
            init_copy(elem_ty, dst + i as u64 * stride, val_ptr);
        }
    }
}

/// `UnsafeMutablePointer.initialize(from:count:)`:
/// `arg(0)` = src, `arg(1)` = count, `arg(2)` = dst (self), `arg(3)` = Element.
extern "C" fn body_sp_init_from(f: &mut SwiftFrame) {
    let (src, count, dst, elem_ty) = (f.arg(0), f.arg(1) as isize, f.arg(2), f.arg(3));
    if count > 0 && src >= 0x1000 && dst >= 0x1000 && elem_ty >= 0x1000 {
        let stride = stride_of(elem_ty) as u64;
        for i in 0..(count as usize) {
            init_copy(elem_ty, dst + i as u64 * stride, src + i as u64 * stride);
        }
    }
}

/// `UnsafeMutablePointer.moveInitialize(from:count:)`:
/// `arg(0)` = src, `arg(1)` = count, `arg(2)` = dst (self), `arg(3)` = Element.
extern "C" fn body_sp_move_init_from(f: &mut SwiftFrame) {
    let (src, count, dst, elem_ty) = (f.arg(0), f.arg(1) as isize, f.arg(2), f.arg(3));
    if count <= 0 || src < 0x1000 || dst < 0x1000 || elem_ty < 0x1000 || src == dst {
        return;
    }
    let n = count as usize;
    let stride = stride_of(elem_ty) as u64;
    let bytes = n as u64 * stride;
    if dst > src && dst < src.saturating_add(bytes) {
        for i in (0..n).rev() {
            init_take(elem_ty, dst + i as u64 * stride, src + i as u64 * stride);
        }
    } else {
        for i in 0..n {
            init_take(elem_ty, dst + i as u64 * stride, src + i as u64 * stride);
        }
    }
}

/// `Unsafe(Mutable)RawPointer.load<T>(fromByteOffset:as:)`:
/// `f.indirect` = `&out`, `arg(0)` = byte offset, `arg(1)` = T.Type, `arg(2)` = self raw ptr, `arg(3)` = T.
extern "C" fn body_raw_load(f: &mut SwiftFrame) {
    let (offset, ty_arg, self_ptr, ty_gen) = (f.arg(0), f.arg(1), f.arg(2), f.arg(3));
    let ty = if ty_gen >= 0x1000 { ty_gen } else { ty_arg };
    let src = self_ptr.wrapping_add(offset);
    if f.indirect >= 0x1000 && src >= 0x1000 && ty >= 0x1000 {
        init_copy(ty, f.indirect, src);
    }
}

// --- UnsafeBufferPointer / UnsafeMutableBufferPointer methods ---

/// `Unsafe(Mutable)BufferPointer.init(start:count:)`, `init(mutating:)`, `init(_ mut:)`:
/// `arg(0)` = base, `arg(1)` = count -> returns `(base, count)`.
extern "C" fn body_buf_pair(f: &mut SwiftFrame) {
    f.ret2(f.arg(0), f.arg(1));
}

/// `UnsafeMutableBufferPointer.init(_empty: ())`: returns `(0, 0)`.
extern "C" fn body_buf_empty(f: &mut SwiftFrame) {
    f.ret2(0, 0);
}

/// `UnsafeMutableBufferPointer.allocate(capacity:)`:
/// `arg(0)` = capacity, `arg(1)` = Element -> returns `(ptr, capacity)`.
extern "C" fn body_buf_allocate(f: &mut SwiftFrame) {
    let (cap, elem_ty) = (f.arg(0) as isize, f.arg(1));
    if cap <= 0 || elem_ty < 0x1000 {
        f.ret2(0, 0);
        return;
    }
    let stride = stride_of(elem_ty).max(1);
    let align_mask = align_mask_of(elem_ty);
    let total = (cap as usize).saturating_mul(stride).max(1);
    let ptr = alloc(total, align_mask);
    f.ret2(ptr, cap as u64);
}

/// `UnsafeMutableBufferPointer.initialize(repeating:)`:
/// `arg(0)` = `&val`, `arg(1)` = base, `arg(2)` = count, `arg(3)` = Element.
extern "C" fn body_buf_init_repeating(f: &mut SwiftFrame) {
    let (val_ptr, base, count, elem_ty) = (f.arg(0), f.arg(1), f.arg(2) as isize, f.arg(3));
    if count > 0 && base >= 0x1000 && val_ptr >= 0x1000 && elem_ty >= 0x1000 {
        let stride = stride_of(elem_ty) as u64;
        for i in 0..(count as usize) {
            init_copy(elem_ty, base + i as u64 * stride, val_ptr);
        }
    }
}

/// `UnsafeMutableBufferPointer.swapAt(_:_:)`:
/// `arg(0)` = i, `arg(1)` = j, `arg(2)` = base, `arg(3)` = count, `arg(4)` = Element.
extern "C" fn body_buf_swap_at(f: &mut SwiftFrame) {
    let (i, j, base, count, elem_ty) = (f.arg(0) as usize, f.arg(1) as usize, f.arg(2), f.arg(3) as usize, f.arg(4));
    if i == j || i >= count || j >= count || base < 0x1000 || elem_ty < 0x1000 {
        return;
    }
    let sz = size_of(elem_ty).max(1);
    let align = align_mask_of(elem_ty);
    let stride = stride_of(elem_ty) as u64;
    let tmp = alloc(sz, align);
    let pi = base + i as u64 * stride;
    let pj = base + j as u64 * stride;
    init_take(elem_ty, tmp, pi);
    init_take(elem_ty, pi, pj);
    init_take(elem_ty, pj, tmp);
    dealloc(tmp);
}

/// `Unsafe(Mutable)BufferPointer.subscript(Range<Int>).getter`:
/// `arg(0)` = lo, `arg(1)` = hi, `arg(2)` = base, `arg(3)` = count -> returns `Slice` `(lo, hi, base, count)`.
extern "C" fn body_buf_slice_sub(f: &mut SwiftFrame) {
    f.ret4(f.arg(0), f.arg(1), f.arg(2), f.arg(3));
}

/// No-op coroutine resume for `UnsafeMutableBufferPointer.subscript(Int).modify`.
extern "C" fn coro_noop(_ctx: *mut c_void, _abort: bool) {}

/// `UnsafeMutableBufferPointer.subscript(Int).modify`:
/// `arg(0)` = coro_buf, `arg(1)` = idx, `arg(2)` = base, `arg(3)` = count, `arg(4)` = Element
/// -> returns `(resume_fn, &base[idx])`.
extern "C" fn body_buf_sub_modify(f: &mut SwiftFrame) {
    let (idx, base, elem_ty) = (f.arg(1), f.arg(2), f.arg(4));
    let stride = if elem_ty >= 0x1000 { stride_of(elem_ty) as u64 } else { 8 };
    f.ret2(coro_noop as *const () as u64, base.wrapping_add(idx.wrapping_mul(stride)));
}

/// `UnsafeBufferPointer._copyContents(initializing:)`:
/// `arg(0)` = dst_base, `arg(1)` = dst_count, `arg(2)` = self_base, `arg(3)` = self_count, `arg(4)` = Element
/// -> returns `(iter_pos, iter_end, copied)` in `ret[0..3]`.
extern "C" fn body_buf_copy_contents(f: &mut SwiftFrame) {
    let (dst_base, dst_count, self_base, self_count, elem_ty) = (
        f.arg(0),
        f.arg(1) as isize,
        f.arg(2),
        f.arg(3) as isize,
        f.arg(4),
    );
    if self_base < 0x1000 || self_count <= 0 || elem_ty < 0x1000 {
        f.ret[0] = 0;
        f.ret[1] = 0;
        f.ret[2] = 0;
        return;
    }
    let stride = stride_of(elem_ty) as u64;
    let end = self_base.wrapping_add(self_count as u64 * stride);
    let n = if dst_base >= 0x1000 && dst_count > 0 {
        (self_count as usize).min(dst_count as usize)
    } else {
        0
    };
    for i in 0..n {
        init_copy(elem_ty, dst_base + i as u64 * stride, self_base + i as u64 * stride);
    }
    f.ret[0] = self_base.wrapping_add(n as u64 * stride);
    f.ret[1] = end;
    f.ret[2] = n as u64;
}

// --- Protocol witnesses for UnsafePointer / UnsafeBufferPointer / UnsafeRawBufferPointer ---

extern "C" fn body_sp_eq(f: &mut SwiftFrame) {
    let a = if f.arg(0) >= 0x1000 { rd64(f.arg(0)) } else { 0 };
    let b = if f.arg(1) >= 0x1000 { rd64(f.arg(1)) } else { 0 };
    f.ret1((a == b) as u64);
}

extern "C" fn body_sp_lt(f: &mut SwiftFrame) {
    let a = if f.arg(0) >= 0x1000 { rd64(f.arg(0)) } else { 0 };
    let b = if f.arg(1) >= 0x1000 { rd64(f.arg(1)) } else { 0 };
    f.ret1((a < b) as u64);
}

extern "C" fn body_sp_le(f: &mut SwiftFrame) {
    let a = if f.arg(0) >= 0x1000 { rd64(f.arg(0)) } else { 0 };
    let b = if f.arg(1) >= 0x1000 { rd64(f.arg(1)) } else { 0 };
    f.ret1((a <= b) as u64);
}

extern "C" fn body_sp_ge(f: &mut SwiftFrame) {
    let a = if f.arg(0) >= 0x1000 { rd64(f.arg(0)) } else { 0 };
    let b = if f.arg(1) >= 0x1000 { rd64(f.arg(1)) } else { 0 };
    f.ret1((a >= b) as u64);
}

extern "C" fn body_sp_gt(f: &mut SwiftFrame) {
    let a = if f.arg(0) >= 0x1000 { rd64(f.arg(0)) } else { 0 };
    let b = if f.arg(1) >= 0x1000 { rd64(f.arg(1)) } else { 0 };
    f.ret1((a > b) as u64);
}

/// `UnsafeRawBufferPointer.withUnsafeBytes<R>(_ body: (UnsafeRawBufferPointer) throws -> R) rethrows -> R`
extern "C" fn body_sw_with_unsafe_bytes(f: &mut SwiftFrame) {
    let (closure_fn, closure_ctx) = (f.arg(0), f.arg(1));
    let (base, count) = if f.self_ >= 0x1000 {
        (rd64(f.self_), rd64(f.self_ + 8))
    } else {
        (0, 0)
    };
    let r = call(closure_fn, closure_ctx, f.indirect, &[base, count]);
    f.error = r.error;
}

/// Witness `Sequence.makeIterator` for `Unsafe(Mutable)BufferPointer`:
/// writes `Iterator(pos = base, end = base + count * stride)` to `f.indirect`.
extern "C" fn body_buf_wt_make_iter(f: &mut SwiftFrame) {
    let (base, count) = if f.self_ >= 0x1000 { (rd64(f.self_), rd64(f.self_ + 8)) } else { (0, 0) };
    let elem_ty = generic_arg(f.arg(0), 0);
    let stride = if elem_ty >= 0x1000 { stride_of(elem_ty) as u64 } else { 8 };
    let end = if base >= 0x1000 { base.wrapping_add(count.wrapping_mul(stride)) } else { 0 };
    if f.indirect >= 0x1000 {
        wr64(f.indirect, base);
        wr64(f.indirect + 8, end);
    }
}

/// Witness `IteratorProtocol.next` for `UnsafeBufferPointer.Iterator`:
extern "C" fn body_buf_iter_next(f: &mut SwiftFrame) {
    let elem_ty = generic_arg(f.arg(0), 0);
    let pos = if f.self_ >= 0x1000 { rd64(f.self_) } else { 0 };
    let end = if f.self_ >= 0x1000 { rd64(f.self_ + 8) } else { 0 };
    if pos == 0 || pos >= end || elem_ty < 0x1000 {
        store_nil(elem_ty, f.indirect, true);
        return;
    }
    let stride = stride_of(elem_ty) as u64;
    init_copy(elem_ty, f.indirect, pos);
    store_nil(elem_ty, f.indirect, false);
    wr64(f.self_, pos.wrapping_add(stride));
}

extern "C" fn body_buf_wt_start_index(f: &mut SwiftFrame) {
    if f.indirect >= 0x1000 {
        wr64(f.indirect, 0);
    }
    f.ret1(0);
}

extern "C" fn body_buf_wt_end_index(f: &mut SwiftFrame) {
    let count = if f.self_ >= 0x1000 { rd64(f.self_ + 8) } else { 0 };
    if f.indirect >= 0x1000 {
        wr64(f.indirect, count);
    }
    f.ret1(count);
}

extern "C" fn body_buf_wt_count(f: &mut SwiftFrame) {
    let count = if f.self_ >= 0x1000 { rd64(f.self_ + 8) } else { 0 };
    f.ret1(count);
}

extern "C" fn body_buf_wt_is_empty(f: &mut SwiftFrame) {
    let count = if f.self_ >= 0x1000 { rd64(f.self_ + 8) } else { 0 };
    f.ret1((count == 0) as u64);
}

extern "C" fn body_buf_wt_sub_read(f: &mut SwiftFrame) {
    let idx = if f.arg(1) >= 0x1000 { rd64(f.arg(1)) } else { f.arg(1) };
    let elem_ty = generic_arg(f.arg(2), 0);
    let base = if f.self_ >= 0x1000 { rd64(f.self_) } else { 0 };
    let stride = if elem_ty >= 0x1000 { stride_of(elem_ty) as u64 } else { 8 };
    f.ret2(coro_noop as *const () as u64, base.wrapping_add(idx.wrapping_mul(stride)));
}

extern "C" fn body_buf_wt_sub_set(f: &mut SwiftFrame) {
    let val_ptr = f.arg(0);
    let idx = if f.arg(1) >= 0x1000 { rd64(f.arg(1)) } else { f.arg(1) };
    let elem_ty = generic_arg(f.arg(2), 0);
    let base = if f.self_ >= 0x1000 { rd64(f.self_) } else { 0 };
    if base >= 0x1000 && val_ptr >= 0x1000 && elem_ty >= 0x1000 {
        let stride = stride_of(elem_ty) as u64;
        let dst = base + idx * stride;
        destroy(elem_ty, dst);
        init_take(elem_ty, dst, val_ptr);
    }
}

extern "C" fn body_buf_wt_sub_modify(f: &mut SwiftFrame) {
    let idx = if f.arg(1) >= 0x1000 { rd64(f.arg(1)) } else { f.arg(1) };
    let elem_ty = generic_arg(f.arg(2), 0);
    let base = if f.self_ >= 0x1000 { rd64(f.self_) } else { 0 };
    let stride = if elem_ty >= 0x1000 { stride_of(elem_ty) as u64 } else { 8 };
    f.ret2(coro_noop as *const () as u64, base.wrapping_add(idx.wrapping_mul(stride)));
}

extern "C" fn body_buf_wt_index_after(f: &mut SwiftFrame) {
    let idx = if f.arg(0) >= 0x1000 { rd64(f.arg(0)) } else { f.arg(0) };
    if f.indirect >= 0x1000 {
        wr64(f.indirect, idx.wrapping_add(1));
    }
    f.ret1(idx.wrapping_add(1));
}

extern "C" fn body_buf_wt_index_before(f: &mut SwiftFrame) {
    let idx = if f.arg(0) >= 0x1000 { rd64(f.arg(0)) } else { f.arg(0) };
    if f.indirect >= 0x1000 {
        wr64(f.indirect, idx.wrapping_sub(1));
    }
    f.ret1(idx.wrapping_sub(1));
}

extern "C" fn body_buf_wt_index_offset(f: &mut SwiftFrame) {
    let idx = if f.arg(0) >= 0x1000 { rd64(f.arg(0)) } else { f.arg(0) };
    let off = f.arg(1) as i64;
    let res = (idx as i64).wrapping_add(off) as u64;
    if f.indirect >= 0x1000 {
        wr64(f.indirect, res);
    }
    f.ret1(res);
}

extern "C" fn body_buf_wt_distance(f: &mut SwiftFrame) {
    let a = if f.arg(0) >= 0x1000 { rd64(f.arg(0)) } else { f.arg(0) } as i64;
    let b = if f.arg(1) >= 0x1000 { rd64(f.arg(1)) } else { f.arg(1) } as i64;
    f.ret1(b.wrapping_sub(a) as u64);
}

#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_ptr_hash_value, body_ptr_hash_value);
crate::swift_entry!(obuntu_aot_ptr_hash_into, body_ptr_hash_into);
crate::swift_entry!(obuntu_aot_ptr_deallocate, body_deallocate);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sp_deinit, body_sp_deinitialize);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sp_move, body_sp_move);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sp_init_rep, body_sp_init_repeating);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sp_init_from, body_sp_init_from);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sp_move_init_from, body_sp_move_init_from);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_raw_load, body_raw_load);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_buf_pair, body_buf_pair);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_buf_empty, body_buf_empty);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_buf_alloc, body_buf_allocate);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_buf_init_rep, body_buf_init_repeating);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_buf_swap_at, body_buf_swap_at);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_buf_slice_sub, body_buf_slice_sub);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_buf_sub_modify, body_buf_sub_modify);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_buf_copy_contents, body_buf_copy_contents);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sp_eq, body_sp_eq);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sp_lt, body_sp_lt);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sp_le, body_sp_le);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sp_ge, body_sp_ge);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sp_gt, body_sp_gt);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sw_with_bytes, body_sw_with_unsafe_bytes);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_buf_wt_make_iter, body_buf_wt_make_iter);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_buf_iter_next, body_buf_iter_next);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_buf_wt_start_index, body_buf_wt_start_index);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_buf_wt_end_index, body_buf_wt_end_index);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_buf_wt_count, body_buf_wt_count);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_buf_wt_is_empty, body_buf_wt_is_empty);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_buf_wt_sub_read, body_buf_wt_sub_read);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_buf_wt_sub_set, body_buf_wt_sub_set);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_buf_wt_sub_modify, body_buf_wt_sub_modify);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_buf_wt_index_after, body_buf_wt_index_after);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_buf_wt_index_before, body_buf_wt_index_before);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_buf_wt_index_offset, body_buf_wt_index_offset);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_buf_wt_distance, body_buf_wt_distance);

#[cfg(target_arch = "x86_64")]
fn wt_sp_cmp(ty: u64) -> Vec<(usize, u64)> {
    use crate::swift_entry_addr as addr;
    let eq_wt = lookup_known_protocol("SQ").map(|sq| conforms(ty, sq as u64)).unwrap_or(0);
    vec![
        (1, eq_wt),
        (2, addr!(obuntu_aot_sp_lt) as u64),
        (3, addr!(obuntu_aot_sp_le) as u64),
        (4, addr!(obuntu_aot_sp_ge) as u64),
        (5, addr!(obuntu_aot_sp_gt) as u64),
    ]
}

#[cfg(target_arch = "x86_64")]
fn wt_buf_st(ty: u64) -> Vec<(usize, u64)> {
    use crate::swift_entry_addr as addr;
    let elem = generic_arg(ty, 0);
    let iter_ty = ma_unsafe_buf_iter(0, elem as *const c_void).value as u64;
    let iter_wt = conforms(iter_ty, protocol("St") as u64);
    vec![
        (slot("_$s7ElementSTTl"), elem),
        (slot("_$s8IteratorSTTl"), iter_ty),
        (slot("_$sST8IteratorST_StTn"), iter_wt),
        (slot("_$sST12makeIterator0B0QzyFTq"), addr!(obuntu_aot_buf_wt_make_iter) as u64),
        (slot("_$sST19underestimatedCountSivgTq"), addr!(obuntu_aot_buf_wt_count) as u64),
    ]
}

#[cfg(target_arch = "x86_64")]
fn wt_buf_sl(ty: u64) -> Vec<(usize, u64)> {
    use crate::swift_entry_addr as addr;
    let int_ty = known_type("Si");
    let seq_wt = conforms(ty, protocol("ST") as u64);
    let idx_cmp = lookup_known_protocol("SL").map(|p| conforms(int_ty, p as u64)).unwrap_or(0);
    vec![
        (slot("_$sSlSTTb"), seq_wt),
        (slot("_$s5IndexSlTl"), int_ty),
        (slot("_$sSl5IndexSl_SLTn"), idx_cmp),
        (slot("_$sSl10startIndex0B0QzvgTq"), addr!(obuntu_aot_buf_wt_start_index) as u64),
        (slot("_$sSl8endIndex0B0QzvgTq"), addr!(obuntu_aot_buf_wt_end_index) as u64),
        (slot("_$sSly7ElementQz5IndexQzcirTq"), addr!(obuntu_aot_buf_wt_sub_read) as u64),
        (slot("_$sSl7isEmptySbvgTq"), addr!(obuntu_aot_buf_wt_is_empty) as u64),
        (slot("_$sSl5countSivgTq"), addr!(obuntu_aot_buf_wt_count) as u64),
        (slot("_$sSl5index5after5IndexQzAD_tFTq"), addr!(obuntu_aot_buf_wt_index_after) as u64),
        (slot("_$sSl5index_8offsetBy5IndexQzAD_SitFTq"), addr!(obuntu_aot_buf_wt_index_offset) as u64),
        (slot("_$sSl8distance4from2toSi5IndexQz_AEtFTq"), addr!(obuntu_aot_buf_wt_distance) as u64),
    ]
}

#[cfg(target_arch = "x86_64")]
fn wt_buf_sk_bi(ty: u64) -> Vec<(usize, u64)> {
    use crate::swift_entry_addr as addr;
    let coll_wt = conforms(ty, protocol("Sl") as u64);
    vec![
        (slot("_$sSKSlTb"), coll_wt),
        (slot("_$sSK5index6before5IndexQzAD_tFTq"), addr!(obuntu_aot_buf_wt_index_before) as u64),
    ]
}

#[cfg(target_arch = "x86_64")]
fn wt_buf_sk_ra(ty: u64) -> Vec<(usize, u64)> {
    let bi_wt = conforms(ty, protocol("SK") as u64);
    vec![(slot("_$sSkSKTb"), bi_wt)]
}

#[cfg(target_arch = "x86_64")]
fn wt_buf_sm(ty: u64) -> Vec<(usize, u64)> {
    use crate::swift_entry_addr as addr;
    let coll_wt = conforms(ty, protocol("Sl") as u64);
    vec![
        (slot("_$sSMSlTb"), coll_wt),
        (slot("_$sSMy7ElementQz5IndexQzcisTq"), addr!(obuntu_aot_buf_wt_sub_set) as u64),
        (slot("_$sSMy7ElementQz5IndexQzciMTq"), addr!(obuntu_aot_buf_wt_sub_modify) as u64),
    ]
}

#[cfg(target_arch = "x86_64")]
fn register_conformances(syms: &mut HashMap<&'static str, usize>) {
    use crate::swift_entry_addr as addr;
    let pt = ptr_types();

    // UnsafeMutablePointer: Equatable & Comparable
    if let Some(sq) = lookup_known_protocol("SQ") {
        let eq_d = crate::conformance::define(pt.spm_desc as u64, sq as u64, None, |_| {
            vec![(1, addr!(obuntu_aot_sp_eq) as u64)]
        });
        syms.insert("_$sSpyxGSQsMc", eq_d as usize);
        if let Some(sl_cmp) = lookup_known_protocol("SL") {
            let cmp_d = crate::conformance::define(pt.spm_desc as u64, sl_cmp as u64, None, wt_sp_cmp);
            syms.insert("_$sSpyxGSLsMc", cmp_d as usize);
        }
    }

    // UnsafeBufferPointer.Iterator: IteratorProtocol
    let st_iter = protocol("St") as u64;
    let iter_d = crate::conformance::define(pt.sr_iter_desc as u64, st_iter, None, |ty| {
        let elem = generic_arg(ty, 0);
        vec![
            (slot("_$s7ElementStTl"), elem),
            (slot("_$sSt4next7ElementQzSgyFTq"), addr!(obuntu_aot_buf_iter_next) as u64),
        ]
    });
    syms.insert("_$sSR8IteratorVyx_GStsMc", iter_d as usize);

    // UnsafeBufferPointer & UnsafeMutableBufferPointer: Sequence, Collection, BidirectionalCollection,
    // RandomAccessCollection, MutableCollection
    let p_st = protocol("ST") as u64;
    let p_sl = protocol("Sl") as u64;
    let p_sk_bi = protocol("SK") as u64;
    let p_sk_ra = protocol("Sk") as u64;
    let p_sm = protocol("SM") as u64;

    let mut reg_buf_confs = |desc: u64, sym_st: &'static str, sym_sl: &'static str, sym_sk_bi: &'static str, sym_sk_ra: &'static str, sym_sm: Option<&'static str>| {
        syms.insert(sym_st, crate::conformance::define(desc, p_st, None, wt_buf_st) as usize);
        syms.insert(sym_sl, crate::conformance::define(desc, p_sl, None, wt_buf_sl) as usize);
        syms.insert(sym_sk_bi, crate::conformance::define(desc, p_sk_bi, None, wt_buf_sk_bi) as usize);
        syms.insert(sym_sk_ra, crate::conformance::define(desc, p_sk_ra, None, wt_buf_sk_ra) as usize);
        if let Some(sm_sym) = sym_sm {
            syms.insert(sm_sym, crate::conformance::define(desc, p_sm, None, wt_buf_sm) as usize);
        }
    };

    reg_buf_confs(
        pt.sr_desc as u64,
        "_$sSRyxGSTsMc",
        "_$sSRyxGSlsMc",
        "_$sSRyxGSKsMc",
        "_$sSRyxGSksMc",
        None,
    );
    reg_buf_confs(
        pt.srm_desc as u64,
        "_$sSryxGSTsMc",
        "_$sSryxGSlsMc",
        "_$sSryxGSKsMc",
        "_$sSryxGSksMc",
        Some("_$sSryxGSMsMc"),
    );

    // UnsafeRawBufferPointer: Foundation.ContiguousBytes
    if let Some(cb_proto) = lookup_known_protocol("10Foundation15ContiguousBytesP") {
        let sw_wt = Box::leak(Box::new([cb_proto as usize, addr!(obuntu_aot_sw_with_bytes)])).as_ptr() as usize;
        syms.insert("_$sSW10Foundation15ContiguousBytesAAWP", sw_wt);
    }
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    let _ = ptr_types();
    syms.extend([
        ("_$sSPMa", ma_unsafe_ptr as *const () as usize),
        ("_$sSpMa", ma_unsafe_mut_ptr as *const () as usize),
        ("_$sSRMa", ma_unsafe_buf_ptr as *const () as usize),
        ("_$sSrMa", ma_unsafe_mut_buf_ptr as *const () as usize),
        ("_$sSR8IteratorVMa", ma_unsafe_buf_iter as *const () as usize),
    ]);
    #[cfg(target_arch = "x86_64")]
    {
        use crate::swift_entry_addr as addr;
        syms.extend([
            ("_$sSv9hashValueSivg", addr!(obuntu_aot_ptr_hash_value)),
            ("_$sSV9hashValueSivg", addr!(obuntu_aot_ptr_hash_value)),
            ("_$sSp9hashValueSivg", addr!(obuntu_aot_ptr_hash_value)),
            ("_$sSP9hashValueSivg", addr!(obuntu_aot_ptr_hash_value)),
            ("_$ss13OpaquePointerV9hashValueSivg", addr!(obuntu_aot_ptr_hash_value)),
            ("_$sSv4hash4intoys6HasherVz_tF", addr!(obuntu_aot_ptr_hash_into)),
            ("_$sSV4hash4intoys6HasherVz_tF", addr!(obuntu_aot_ptr_hash_into)),
            ("_$sSp4hash4intoys6HasherVz_tF", addr!(obuntu_aot_ptr_hash_into)),
            ("_$sSP4hash4intoys6HasherVz_tF", addr!(obuntu_aot_ptr_hash_into)),
            ("_$ss13OpaquePointerV4hash4intoys6HasherVz_tF", addr!(obuntu_aot_ptr_hash_into)),
            ("_$sSP10deallocateyyF", addr!(obuntu_aot_ptr_deallocate)),
            ("_$sSp10deallocateyyF", addr!(obuntu_aot_ptr_deallocate)),
            ("_$sSR10deallocateyyF", addr!(obuntu_aot_ptr_deallocate)),
            ("_$sSr10deallocateyyF", addr!(obuntu_aot_ptr_deallocate)),
            ("_$sSp12deinitialize5countSvSi_tF", addr!(obuntu_aot_sp_deinit)),
            ("_$sSp4movexyF", addr!(obuntu_aot_sp_move)),
            ("_$sSp10initialize9repeating5countyx_SitF", addr!(obuntu_aot_sp_init_rep)),
            ("_$sSp10initialize4from5countySPyxG_SitF", addr!(obuntu_aot_sp_init_from)),
            ("_$sSp14moveInitialize4from5countySpyxG_SitF", addr!(obuntu_aot_sp_move_init_from)),
            ("_$sSV4load14fromByteOffset2asxSi_xmtlF", addr!(obuntu_aot_raw_load)),
            ("_$sSv4load14fromByteOffset2asxSi_xmtlF", addr!(obuntu_aot_raw_load)),
            ("_$sSR5start5countSRyxGSPyxGSg_SitcfC", addr!(obuntu_aot_buf_pair)),
            ("_$sSr5start5countSryxGSpyxGSg_SitcfC", addr!(obuntu_aot_buf_pair)),
            ("_$sSr8mutatingSryxGSRyxG_tcfC", addr!(obuntu_aot_buf_pair)),
            ("_$sSRySRyxGSryxGcfC", addr!(obuntu_aot_buf_pair)),
            ("_$sSr6_emptySryxGyt_tcfC", addr!(obuntu_aot_buf_empty)),
            ("_$sSr8allocate8capacitySryxGSi_tFZ", addr!(obuntu_aot_buf_alloc)),
            ("_$sSr10initialize9repeatingyx_tF", addr!(obuntu_aot_buf_init_rep)),
            ("_$sSr6swapAtyySi_SitF", addr!(obuntu_aot_buf_swap_at)),
            ("_$sSRys5SliceVySRyxGGSnySiGcig", addr!(obuntu_aot_buf_slice_sub)),
            ("_$sSrys5SliceVySryxGGSnySiGcig", addr!(obuntu_aot_buf_slice_sub)),
            ("_$sSryxSiciM", addr!(obuntu_aot_buf_sub_modify)),
            ("_$sSR13_copyContents12initializingSR8IteratorVyx_G_SitSryxG_tF", addr!(obuntu_aot_buf_copy_contents)),
        ]);
        register_conformances(syms);
    }
}

#[cfg(all(test, target_arch = "x86_64"))]
mod tests {
    use super::*;
    use crate::combine::tests::symbols;

    #[test]
    fn unsafe_buffer_and_pointer_operations_work() {
        let syms = symbols();
        let int_ty = known_type("Si");

        // allocate(capacity: 4) -> initialize(repeating: 7) -> swapAt -> load -> copyContents -> deallocate
        let buf = call(syms["_$sSr8allocate8capacitySryxGSi_tFZ"] as u64, 0, 0, &[4, int_ty]);
        let (base, count) = (buf.ints[0], buf.ints[1]);
        assert!(base >= 0x1000);
        assert_eq!(count, 4);

        let mut seven = 7u64;
        call(
            syms["_$sSr10initialize9repeatingyx_tF"] as u64,
            0,
            0,
            &[&mut seven as *mut u64 as u64, base, count, int_ty],
        );
        wr64(base + 16, 42);
        call(syms["_$sSr6swapAtyySi_SitF"] as u64, 0, 0, &[0, 2, base, count, int_ty]);
        assert_eq!((rd64(base), rd64(base + 8), rd64(base + 16)), (42, 7, 7));

        // load(fromByteOffset: 0, as: Int.self)
        let mut loaded = 0u64;
        call(
            syms["_$sSV4load14fromByteOffset2asxSi_xmtlF"] as u64,
            0,
            &mut loaded as *mut u64 as u64,
            &[0, int_ty, base, int_ty],
        );
        assert_eq!(loaded, 42);

        // UnsafeBufferPointer(start: base, count: 4) + _copyContents(initializing:)
        let sr = call(syms["_$sSR5start5countSRyxGSPyxGSg_SitcfC"] as u64, 0, 0, &[base, 4, int_ty]);
        assert_eq!((sr.ints[0], sr.ints[1]), (base, 4));
        let mut dst = [0u64; 2];
        let cc = call(
            syms["_$sSR13_copyContents12initializingSR8IteratorVyx_G_SitSryxG_tF"] as u64,
            0,
            0,
            &[dst.as_mut_ptr() as u64, 2, base, 4, int_ty],
        );
        assert_eq!(dst, [42, 7]);
        assert_eq!(cc.ints[0], base + 16);
        assert_eq!(cc.ints[1], base + 32);
        assert_eq!(cc.ints[2], 2);

        // Slice subscript returns (lo, hi, base, count)
        let sl = call(syms["_$sSRys5SliceVySRyxGGSnySiGcig"] as u64, 0, 0, &[1, 3, base, 4, int_ty]);
        assert_eq!((sl.ints[0], sl.ints[1], sl.ints[2], sl.ints[3]), (1, 3, base, 4));

        // Sequence conformance iteration
        let sr_meta = ma_unsafe_buf_ptr(0, int_ty as *const c_void).value as u64;
        let seq_wt = crate::metadata::swift_conformsToProtocol(sr_meta as *const c_void, protocol("ST") as *const c_void);
        assert!(!seq_wt.is_null());
        let sr_val = [base, 4u64];
        let items = crate::array_ext::collect_sequence(sr_val.as_ptr() as u64, sr_meta, seq_wt as u64, int_ty);
        assert_eq!(items.len(), 4);
        assert_eq!(rd64(items[0].p()), 42);
        assert_eq!(rd64(items[1].p()), 7);

        // deinitialize + deallocate
        let raw = call(syms["_$sSp12deinitialize5countSvSi_tF"] as u64, 0, 0, &[4, base, int_ty]).ints[0];
        assert_eq!(raw, base);
        call(syms["_$sSr10deallocateyyF"] as u64, 0, 0, &[base, 4, int_ty]);
    }
}
