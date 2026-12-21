//! Swift tuple type metadata with the Darwin ABI layout and element-wise value witnesses.
//!
//! Layout (`TupleTypeMetadata`): `[-8] vwt, [0] kind, [8] NumElements, [16] Labels,
//! [24..] { Type: *const Metadata, Offset: usize } per element`.
//!
//! Value witnesses copy/take/destroy each element through that element's own witnesses, so
//! tuples containing strings, class references or existentials keep correct reference counts.
//! A tuple inherits the largest element extra-inhabitant count, so `Optional<(A, B)>` is laid
//! out exactly as the compiler expects.

use crate::metadata::{
    invoke_generic_callback, invoke_generic_callback4, metadata_vwt, pod_copy_fn_addr,
    pod_destroy_fn_addr, pod_enum_witnesses, pod_init_buf_copy_fn, swift_getEnumTagSinglePayloadGeneric,
    swift_storeEnumTagSinglePayloadGeneric, ValueWitnessTable, KIND_TUPLE,
};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{Mutex, OnceLock};

const VWF_ALIGN_MASK: u32 = 0xff;
const VWF_IS_NON_POD: u32 = 0x0001_0000;
const VWF_IS_NON_INLINE: u32 = 0x0002_0000;
const VWF_IS_NON_BITWISE_TAKABLE: u32 = 0x0010_0000;
const INLINE_BUFFER_BYTES: usize = 24;
const HEADER_WORDS: usize = 4; // vwt, kind, num_elements, labels
const MAX_TUPLE_ELEMENTS: usize = 1024;

#[derive(Clone, Copy)]
struct Element {
    meta: *const c_void,
    offset: usize,
}

fn tuple_cache() -> &'static Mutex<HashMap<Vec<usize>, usize>> {
    static CACHE: OnceLock<Mutex<HashMap<Vec<usize>, usize>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn elements_of(meta: *const c_void) -> Vec<Element> {
    if meta.is_null() {
        return Vec::new();
    }
    let words = meta as *const usize;
    let n = unsafe { *words.add(1) }.min(MAX_TUPLE_ELEMENTS);
    (0..n)
        .map(|i| unsafe {
            Element {
                meta: *words.add(3 + 2 * i) as *const c_void,
                offset: *words.add(4 + 2 * i),
            }
        })
        .collect()
}

fn vwt_of(meta: *const c_void) -> Option<&'static ValueWitnessTable> {
    let v = metadata_vwt(meta);
    if v.is_null() {
        None
    } else {
        Some(unsafe { &*v })
    }
}

fn elem_size(meta: *const c_void) -> usize {
    vwt_of(meta).map(|v| v.size).unwrap_or(8)
}

/// Runs a three-argument `(dst, src, meta)` witness, using `memcpy` for POD witnesses.
fn run_copy_witness(f: usize, dst: *mut u8, src: *mut u8, meta: *const c_void) {
    if f == 0 || f == pod_copy_fn_addr() {
        unsafe { std::ptr::copy_nonoverlapping(src, dst, elem_size(meta)) };
        return;
    }
    if invoke_generic_callback(f, dst as usize, src as usize, meta as usize).is_none() {
        unsafe { std::ptr::copy_nonoverlapping(src, dst, elem_size(meta)) };
    }
}

fn for_each_pair(dst: *mut c_void, src: *mut c_void, meta: *const c_void, pick: fn(&ValueWitnessTable) -> usize) {
    if dst.is_null() || src.is_null() || dst == src {
        return;
    }
    for e in elements_of(meta) {
        let (d, s) = unsafe { ((dst as *mut u8).add(e.offset), (src as *mut u8).add(e.offset)) };
        let f = vwt_of(e.meta).map(pick).unwrap_or(0);
        run_copy_witness(f, d, s, e.meta);
    }
}

extern "C" fn tuple_destroy(val: *mut c_void, meta: *const c_void) {
    if val.is_null() {
        return;
    }
    for e in elements_of(meta) {
        let f = vwt_of(e.meta).map(|v| v.destroy as usize).unwrap_or(0);
        if f != 0 && f != pod_destroy_fn_addr() {
            let p = unsafe { (val as *mut u8).add(e.offset) };
            let _ = invoke_generic_callback(f, p as usize, e.meta as usize, 0);
        }
    }
}

extern "C" fn tuple_init_copy(dst: *mut c_void, src: *mut c_void, meta: *const c_void) -> *mut c_void {
    for_each_pair(dst, src, meta, |v| v.initialize_with_copy as usize);
    dst
}

extern "C" fn tuple_init_take(dst: *mut c_void, src: *mut c_void, meta: *const c_void) -> *mut c_void {
    for_each_pair(dst, src, meta, |v| v.initialize_with_take as usize);
    dst
}

extern "C" fn tuple_assign_copy(dst: *mut c_void, src: *mut c_void, meta: *const c_void) -> *mut c_void {
    for_each_pair(dst, src, meta, |v| v.assign_with_copy as usize);
    dst
}

extern "C" fn tuple_assign_take(dst: *mut c_void, src: *mut c_void, meta: *const c_void) -> *mut c_void {
    for_each_pair(dst, src, meta, |v| v.assign_with_take as usize);
    dst
}

extern "C" fn tuple_init_buffer(dst: *mut c_void, src: *mut c_void, meta: *const c_void) -> *mut c_void {
    let flags = vwt_of(meta).map(|v| v.flags).unwrap_or(0);
    if flags & VWF_IS_NON_INLINE != 0 {
        // Out-of-line values live in a shared, reference-counted box.
        return pod_init_buf_copy_fn()(dst, src, meta);
    }
    tuple_init_copy(dst, src, meta)
}

/// The element whose extra inhabitants the tuple reuses (largest count, first wins).
fn xi_element(meta: *const c_void) -> Option<(Element, &'static ValueWitnessTable)> {
    elements_of(meta)
        .into_iter()
        .filter_map(|e| vwt_of(e.meta).map(|v| (e, v)))
        .filter(|(_, v)| v.extra_inhabitant_count > 0)
        .fold(None, |best: Option<(Element, &ValueWitnessTable)>, cur| match best {
            Some(b) if b.1.extra_inhabitant_count >= cur.1.extra_inhabitant_count => Some(b),
            _ => Some(cur),
        })
}

extern "C" fn tuple_get_xi_tag(val: *const c_void, num_empty: u32, meta: *const c_void) -> u32 {
    let Some((e, v)) = xi_element(meta) else { return 0 };
    let p = unsafe { (val as *const u8).add(e.offset) };
    invoke_generic_callback(
        v.get_enum_tag_single_payload as usize,
        p as usize,
        num_empty as usize,
        e.meta as usize,
    )
    .map(|(r, _)| r as u32)
    .unwrap_or(0)
}

extern "C" fn tuple_store_xi_tag(val: *mut c_void, which: u32, num_empty: u32, meta: *const c_void) {
    let Some((e, v)) = xi_element(meta) else { return };
    let p = unsafe { (val as *mut u8).add(e.offset) };
    let _ = invoke_generic_callback4(
        v.store_enum_tag_single_payload as usize,
        p as usize,
        which as usize,
        num_empty as usize,
        e.meta as usize,
    );
}

extern "C" fn tuple_get_enum_tag_sp(val: *const c_void, empty: u32, meta: *const c_void) -> u32 {
    swift_getEnumTagSinglePayloadGeneric(val, empty, meta, Some(tuple_get_xi_tag))
}

extern "C" fn tuple_store_enum_tag_sp(val: *mut c_void, which: u32, empty: u32, meta: *const c_void) {
    swift_storeEnumTagSinglePayloadGeneric(val, which, empty, meta, Some(tuple_store_xi_tag));
}

/// Returns uniqued tuple metadata for `elems` (element type metadata pointers).
pub fn tuple_metadata(elems: &[usize]) -> *const c_void {
    let elems = &elems[..elems.len().min(MAX_TUPLE_ELEMENTS)];
    let mut cache = tuple_cache().lock().unwrap();
    if let Some(&m) = cache.get(elems) {
        return m as *const c_void;
    }
    let (mut offset, mut align_mask, mut flags, mut xi) = (0usize, 0usize, 0u32, 0u32);
    let mut offsets = Vec::with_capacity(elems.len());
    for &e in elems {
        let v = vwt_of(e as *const c_void);
        let (size, eflags, exi) = v.map(|v| (v.size, v.flags, v.extra_inhabitant_count)).unwrap_or((8, 7, 0));
        let mask = (eflags & VWF_ALIGN_MASK) as usize;
        offset = (offset + mask) & !mask;
        offsets.push(offset);
        offset += size;
        align_mask = align_mask.max(mask);
        flags |= eflags & (VWF_IS_NON_POD | VWF_IS_NON_BITWISE_TAKABLE);
        xi = xi.max(exi);
    }
    let size = offset;
    let stride = ((size + align_mask) & !align_mask).max(1);
    let non_inline = size > INLINE_BUFFER_BYTES || align_mask > 7 || flags & VWF_IS_NON_BITWISE_TAKABLE != 0;
    flags |= align_mask as u32 | if non_inline { VWF_IS_NON_INLINE } else { 0 };
    let (get_enum_tag, project, inject) = pod_enum_witnesses();
    let vwt = Box::into_raw(Box::new(ValueWitnessTable {
        initialize_buffer_with_copy_of_buffer: tuple_init_buffer,
        destroy: tuple_destroy,
        initialize_with_copy: tuple_init_copy,
        assign_with_copy: tuple_assign_copy,
        initialize_with_take: tuple_init_take,
        assign_with_take: tuple_assign_take,
        get_enum_tag_single_payload: tuple_get_enum_tag_sp,
        store_enum_tag_single_payload: tuple_store_enum_tag_sp,
        size,
        stride,
        flags,
        extra_inhabitant_count: xi,
        get_enum_tag,
        destructive_project_enum_data: project,
        destructive_inject_enum_tag: inject,
    }));
    let mut words = vec![0usize; HEADER_WORDS + 2 * elems.len()];
    words[0] = vwt as usize;
    words[1] = KIND_TUPLE;
    words[2] = elems.len();
    for (i, (&e, &off)) in elems.iter().zip(&offsets).enumerate() {
        words[HEADER_WORDS + 2 * i] = e;
        words[HEADER_WORDS + 2 * i + 1] = off;
    }
    let base = Box::leak(words.into_boxed_slice()).as_ptr();
    let meta = unsafe { base.add(1) } as usize;
    cache.insert(elems.to_vec(), meta);
    meta as *const c_void
}

// --- Host-defined structs laid out like tuples ---
//
// A struct's stored properties are laid out exactly like a tuple of the same types, so a
// struct defined by the runtime (a frozen framework type such as `SwiftUI.ModifiedContent`)
// reuses the tuple witnesses. The struct metadata keeps its tuple twin one word before its
// value witness table: `[-16] tuple metadata, [-8] vwt, [0] kind, [8] description,
// [16..] generic arguments, then the u32 field offset vector`.

fn tuple_twin(meta: *const c_void) -> *const c_void {
    unsafe { *(meta as *const *const c_void).sub(2) }
}

fn twin_vwt(meta: *const c_void) -> (&'static ValueWitnessTable, *const c_void) {
    let t = tuple_twin(meta);
    (vwt_of(t).expect("tuple twin has a value witness table"), t)
}

extern "C" fn struct_destroy(val: *mut c_void, meta: *const c_void) {
    let (_, t) = twin_vwt(meta);
    tuple_destroy(val, t)
}
extern "C" fn struct_init_copy(dst: *mut c_void, src: *mut c_void, meta: *const c_void) -> *mut c_void {
    tuple_init_copy(dst, src, tuple_twin(meta))
}
extern "C" fn struct_init_take(dst: *mut c_void, src: *mut c_void, meta: *const c_void) -> *mut c_void {
    tuple_init_take(dst, src, tuple_twin(meta))
}
extern "C" fn struct_assign_copy(dst: *mut c_void, src: *mut c_void, meta: *const c_void) -> *mut c_void {
    tuple_assign_copy(dst, src, tuple_twin(meta))
}
extern "C" fn struct_assign_take(dst: *mut c_void, src: *mut c_void, meta: *const c_void) -> *mut c_void {
    tuple_assign_take(dst, src, tuple_twin(meta))
}
extern "C" fn struct_init_buffer(dst: *mut c_void, src: *mut c_void, meta: *const c_void) -> *mut c_void {
    tuple_init_buffer(dst, src, tuple_twin(meta))
}
extern "C" fn struct_get_enum_tag_sp(val: *const c_void, empty: u32, meta: *const c_void) -> u32 {
    tuple_get_enum_tag_sp(val, empty, tuple_twin(meta))
}
extern "C" fn struct_store_enum_tag_sp(val: *mut c_void, which: u32, empty: u32, meta: *const c_void) {
    tuple_store_enum_tag_sp(val, which, empty, tuple_twin(meta))
}

/// Builds struct metadata for a runtime-defined struct type `desc` with generic arguments
/// `args` and stored properties of types `fields` (in declaration order), laid out and
/// copied exactly as the compiler would. Not uniqued: callers cache per argument list.
pub fn host_struct_metadata(desc: *const c_void, args: &[usize], fields: &[usize]) -> *const c_void {
    let t = tuple_metadata(fields);
    let tv = vwt_of(t).expect("tuple metadata has a value witness table");
    let vwt = Box::into_raw(Box::new(ValueWitnessTable {
        initialize_buffer_with_copy_of_buffer: struct_init_buffer,
        destroy: struct_destroy,
        initialize_with_copy: struct_init_copy,
        assign_with_copy: struct_assign_copy,
        initialize_with_take: struct_init_take,
        assign_with_take: struct_assign_take,
        get_enum_tag_single_payload: struct_get_enum_tag_sp,
        store_enum_tag_single_payload: struct_store_enum_tag_sp,
        ..*tv
    }));
    let offsets: Vec<u32> = elements_of(t).iter().map(|e| e.offset as u32).collect();
    let offset_words = offsets.len().div_ceil(2);
    let mut words = vec![0usize; 4 + args.len() + offset_words];
    words[0] = t as usize;
    words[1] = vwt as usize;
    words[2] = crate::metadata::KIND_STRUCT;
    words[3] = desc as usize;
    words[4..4 + args.len()].copy_from_slice(args);
    let base = Box::leak(words.into_boxed_slice()).as_mut_ptr();
    let offs = unsafe { base.add(4 + args.len()) } as *mut u32;
    for (i, &o) in offsets.iter().enumerate() {
        unsafe { *offs.add(i) = o };
    }
    unsafe { base.add(2) as *const c_void }
}

/// Offsets of the stored properties of a struct built by [`host_struct_metadata`].
pub fn host_struct_field_offsets(meta: *const c_void) -> Vec<usize> {
    elements_of(tuple_twin(meta)).iter().map(|e| e.offset).collect()
}

/// Field types of a struct built by [`host_struct_metadata`].
pub fn host_struct_field_types(meta: *const c_void) -> Vec<*const c_void> {
    elements_of(tuple_twin(meta)).iter().map(|e| e.meta).collect()
}
