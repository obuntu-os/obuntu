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

/// Tuple metadata by element types and labels.
type TupleCache = HashMap<(Vec<usize>, String), usize>;

fn tuple_cache() -> &'static Mutex<TupleCache> {
    static CACHE: OnceLock<Mutex<TupleCache>> = OnceLock::new();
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
    if std::env::var_os("OBUNTU_MAC_TRACE_TYPES").is_some() {
        let size = vwt_of(meta).map(|v| v.size).unwrap_or(0);
        if e.offset >= size.max(1) {
            eprintln!("[types] tuple {meta:?} (size {size}) extra-inhabitant element at offset {} of type {:?}", e.offset, e.meta);
        }
    }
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
    labelled_tuple_metadata(elems, "")
}

/// Tuple metadata whose elements have `labels`: each followed by a space (`"x y "`), or
/// nothing at all for an unlabelled tuple. Labels are part of a tuple type's identity.
pub fn labelled_tuple_metadata(elems: &[usize], labels: &str) -> *const c_void {
    let elems = &elems[..elems.len().min(MAX_TUPLE_ELEMENTS)];
    let labels = if labels.bytes().all(|b| b == b' ') { "" } else { labels };
    let key = (elems.to_vec(), labels.to_owned());
    if let Some(&m) = tuple_cache().lock().unwrap().get(&key) {
        return m as *const c_void;
    }
    use crate::unfinished;
    let parts: Vec<usize> = elems.iter().copied().filter(|&e| unfinished::is_unfinished(e)).collect();
    let meta = laid_out(elems, labels);
    if !parts.is_empty() {
        unfinished::claim(meta);
    }
    let known = *tuple_cache().lock().unwrap().entry(key).or_insert(meta);
    if !parts.is_empty() {
        if known != meta {
            unfinished::give_up(meta);
        } else {
            let elems = elems.to_vec();
            unfinished::follow(meta, parts, move |meta| {
                let new = laid_out(&elems, "");
                // SAFETY: they have as many elements; the labels stay.
                unsafe {
                    *((meta - 8) as *mut usize) = *((new - 8) as *const usize);
                    for i in 0..elems.len() {
                        let at = (HEADER_WORDS - 1 + 2 * i + 1) * 8;
                        *((meta + at) as *mut usize) = *((new + at) as *const usize);
                    }
                }
            });
        }
    }
    known as *const c_void
}
/// A tuple's record, with the sizes that its elements have now.
fn laid_out(elems: &[usize], labels: &str) -> usize {
    let (mut offset, mut align_mask, mut flags, mut xi) = (0usize, 0usize, 0u32, 0u32);
    let mut offsets = Vec::with_capacity(elems.len());
    for &e in elems {
        let v = vwt_of(e as *const c_void);
        let (size, eflags, exi) = v.map(|v| (v.size, v.flags, v.extra_inhabitant_count)).unwrap_or((8, 7, 0));
        let raw_mask = (eflags & VWF_ALIGN_MASK) as usize;
        let mask = (raw_mask + 1).next_power_of_two().min(256) - 1;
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
    if !labels.is_empty() {
        words[3] = std::ffi::CString::new(labels).map(|c| c.into_raw() as usize).unwrap_or(0);
    }
    for (i, (&e, &off)) in elems.iter().zip(&offsets).enumerate() {
        words[HEADER_WORDS + 2 * i] = e;
        words[HEADER_WORDS + 2 * i + 1] = off;
    }
    let base = Box::leak(words.into_boxed_slice()).as_ptr();
    unsafe { base.add(1) as usize }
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
    if std::env::var_os("OBUNTU_MAC_TRACE_TYPES").is_some() {
        let align = vwt_of(meta).map(|v| (v.flags & VWF_ALIGN_MASK) as usize + 1).unwrap_or(1);
        if (val as usize) % align != 0 {
            let d = crate::metadata::swift_getTypeContextDescriptor(meta) as usize;
            let fields: Vec<String> = elements_of(tuple_twin(meta))
                .iter()
                .map(|e| {
                    let d = crate::metadata::swift_getTypeContextDescriptor(e.meta) as usize;
                    format!("{:?}@{}", crate::type_names::descriptor_name(d), e.offset)
                })
                .collect();
            eprintln!("[types] misaligned {:?} value {val:?} (align {align}): fields {}", crate::type_names::descriptor_name(d), fields.join(", "));
            let mut fp: usize;
            unsafe { std::arch::asm!("mov {}, rbp", out(reg) fp) };
            for _ in 0..40 {
                if fp < 0x1000 || fp & 7 != 0 {
                    break;
                }
                let ret = unsafe { *((fp + 8) as *const usize) };
                eprintln!("[types]   return {ret:#x}");
                fp = unsafe { *(fp as *const usize) };
            }
        }
    }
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
    let desc_num_fields = if !desc.is_null() {
        let nf = unsafe { *((desc as *const u8).add(0x14) as *const u32) } as usize;
        if nf == 0 && !offsets.is_empty() {
            unsafe { *((desc as *mut u8).add(0x14) as *mut u32) = offsets.len() as u32 };
            offsets.len()
        } else {
            nf
        }
    } else {
        offsets.len()
    };
    let tail_word = offset_words.max(desc_num_fields.div_ceil(2));
    let mut words = vec![0usize; 4 + args.len() + tail_word + 1];
    words[0] = t as usize;
    words[1] = vwt as usize;
    words[2] = crate::metadata::KIND_STRUCT;
    words[3] = desc as usize;
    words[4..4 + args.len()].copy_from_slice(args);
    // Canonical specialization flag (`0x2`) checked by Apple's `libswiftCore.dylib`
    // `isCanonicalStaticallySpecializedGenericMetadata` right after the field-offset vector.
    words[4 + args.len() + tail_word] = 0x2;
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

// --- Host-defined multi-payload enums ---
//
// Layout of a runtime-defined enum whose cases carry payloads of arbitrary (generic) types:
// the payload area is as large as the largest payload, followed by one tag byte that holds
// the case index (payload cases first, then empty cases). This is the layout Swift uses for
// enums whose payload layouts depend on generic arguments.

struct HostEnum {
    payloads: Vec<usize>,
    num_empty: u32,
    payload_size: usize,
}

fn host_enums() -> &'static Mutex<HashMap<usize, HostEnum>> {
    static MAP: OnceLock<Mutex<HashMap<usize, HostEnum>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

fn host_enum_info(meta: *const c_void) -> Option<(Vec<usize>, u32, usize)> {
    host_enums().lock().unwrap().get(&(meta as usize)).map(|e| (e.payloads.clone(), e.num_empty, e.payload_size))
}

/// `(payload size, number of payload cases)` of a host enum; its tag byte follows the payload.
pub fn host_enum_layout(meta: *const c_void) -> Option<(usize, u32)> {
    host_enum_info(meta).map(|(payloads, _, size)| (size, payloads.len() as u32))
}

/// The case index stored in a host enum value.
pub fn host_enum_case(val: *const c_void, meta: *const c_void) -> u32 {
    let Some((_, _, size)) = host_enum_info(meta) else { return 0 };
    unsafe { *(val as *const u8).add(size) as u32 }
}

fn enum_payload_meta(val: *const c_void, meta: *const c_void) -> Option<(*const c_void, usize)> {
    let (payloads, _, size) = host_enum_info(meta)?;
    let case = unsafe { *(val as *const u8).add(size) } as usize;
    payloads.get(case).map(|&p| (p as *const c_void, size))
}

extern "C" fn enum_destroy(val: *mut c_void, meta: *const c_void) {
    if let Some((p, _)) = enum_payload_meta(val, meta) {
        if let Some(v) = vwt_of(p) {
            let f = v.destroy as usize;
            if f != pod_destroy_fn_addr() {
                let _ = invoke_generic_callback(f, val as usize, p as usize, 0);
            }
        }
    }
}

fn enum_copy(dst: *mut c_void, src: *mut c_void, meta: *const c_void, pick: fn(&ValueWitnessTable) -> usize) -> *mut c_void {
    let Some((_, _, size)) = host_enum_info(meta) else { return dst };
    match enum_payload_meta(src, meta) {
        Some((p, _)) => {
            let f = vwt_of(p).map(pick).unwrap_or(0);
            run_copy_witness(f, dst as *mut u8, src as *mut u8, p);
        }
        None => unsafe { std::ptr::copy_nonoverlapping(src as *const u8, dst as *mut u8, size) },
    }
    unsafe { *(dst as *mut u8).add(size) = *(src as *const u8).add(size) };
    dst
}

extern "C" fn enum_init_copy(dst: *mut c_void, src: *mut c_void, meta: *const c_void) -> *mut c_void {
    enum_copy(dst, src, meta, |v| v.initialize_with_copy as usize)
}
extern "C" fn enum_init_take(dst: *mut c_void, src: *mut c_void, meta: *const c_void) -> *mut c_void {
    enum_copy(dst, src, meta, |v| v.initialize_with_take as usize)
}
extern "C" fn enum_assign_copy(dst: *mut c_void, src: *mut c_void, meta: *const c_void) -> *mut c_void {
    if dst != src {
        enum_destroy(dst, meta);
        enum_init_copy(dst, src, meta);
    }
    dst
}
extern "C" fn enum_assign_take(dst: *mut c_void, src: *mut c_void, meta: *const c_void) -> *mut c_void {
    if dst != src {
        enum_destroy(dst, meta);
        enum_init_take(dst, src, meta);
    }
    dst
}
extern "C" fn enum_init_buffer(dst: *mut c_void, src: *mut c_void, meta: *const c_void) -> *mut c_void {
    let flags = vwt_of(meta).map(|v| v.flags).unwrap_or(0);
    if flags & VWF_IS_NON_INLINE != 0 {
        return pod_init_buf_copy_fn()(dst, src, meta);
    }
    enum_init_copy(dst, src, meta)
}

/// Extra inhabitants live in the tag byte: values past the last case.
fn enum_tag_count(meta: *const c_void) -> u32 {
    host_enum_info(meta).map(|(p, e, _)| p.len() as u32 + e).unwrap_or(1)
}
extern "C" fn enum_get_xi_tag(val: *const c_void, _num_empty: u32, meta: *const c_void) -> u32 {
    let Some((_, _, size)) = host_enum_info(meta) else { return 0 };
    let tag = unsafe { *(val as *const u8).add(size) } as u32;
    let cases = enum_tag_count(meta);
    if tag >= cases { tag - cases + 1 } else { 0 }
}
extern "C" fn enum_store_xi_tag(val: *mut c_void, which: u32, _num_empty: u32, meta: *const c_void) {
    let Some((_, _, size)) = host_enum_info(meta) else { return };
    let cases = enum_tag_count(meta);
    if which > 0 {
        unsafe { *(val as *mut u8).add(size) = (cases + which - 1) as u8 };
    }
}
extern "C" fn enum_get_enum_tag_sp(val: *const c_void, empty: u32, meta: *const c_void) -> u32 {
    swift_getEnumTagSinglePayloadGeneric(val, empty, meta, Some(enum_get_xi_tag))
}
extern "C" fn enum_store_enum_tag_sp(val: *mut c_void, which: u32, empty: u32, meta: *const c_void) {
    swift_storeEnumTagSinglePayloadGeneric(val, which, empty, meta, Some(enum_store_xi_tag));
}
extern "C" fn enum_get_tag(val: *const c_void, meta: *const c_void) -> u32 {
    host_enum_case(val, meta)
}
extern "C" fn enum_project(_val: *mut c_void, _meta: *const c_void) {}
extern "C" fn enum_inject(val: *mut c_void, tag: u32, meta: *const c_void) {
    if let Some((_, _, size)) = host_enum_info(meta) {
        unsafe { *(val as *mut u8).add(size) = tag as u8 };
    }
}

/// Builds enum metadata for a runtime-defined enum `desc` with generic arguments `args`,
/// payload cases of types `payloads` (in case order) and `num_empty` cases without payload.
pub fn host_enum_metadata(desc: *const c_void, args: &[usize], payloads: &[usize], num_empty: u32) -> *const c_void {
    let (mut size, mut align_mask, mut flags) = (0usize, 0usize, 0u32);
    for &p in payloads {
        let v = vwt_of(p as *const c_void);
        let (psize, pflags) = v.map(|v| (v.size, v.flags)).unwrap_or((8, 7));
        size = size.max(psize);
        align_mask = align_mask.max((pflags & VWF_ALIGN_MASK) as usize);
        flags |= pflags & (VWF_IS_NON_POD | VWF_IS_NON_BITWISE_TAKABLE);
    }
    let cases = payloads.len() as u32 + num_empty;
    let total = size + 1;
    let stride = ((total + align_mask) & !align_mask).max(1);
    let non_inline = total > INLINE_BUFFER_BYTES || align_mask > 7 || flags & VWF_IS_NON_BITWISE_TAKABLE != 0;
    flags |= align_mask as u32 | if non_inline { VWF_IS_NON_INLINE } else { 0 } | 0x0020_0000; // HasEnumWitnesses
    let vwt = Box::into_raw(Box::new(ValueWitnessTable {
        initialize_buffer_with_copy_of_buffer: enum_init_buffer,
        destroy: enum_destroy,
        initialize_with_copy: enum_init_copy,
        assign_with_copy: enum_assign_copy,
        initialize_with_take: enum_init_take,
        assign_with_take: enum_assign_take,
        get_enum_tag_single_payload: enum_get_enum_tag_sp,
        store_enum_tag_single_payload: enum_store_enum_tag_sp,
        size: total,
        stride,
        flags,
        extra_inhabitant_count: 256u32.saturating_sub(cases),
        get_enum_tag: enum_get_tag,
        destructive_project_enum_data: enum_project,
        destructive_inject_enum_tag: enum_inject,
    }));
    let mut words = vec![0usize; 3 + args.len() + 2];
    words[0] = vwt as usize;
    words[1] = crate::metadata::KIND_ENUM;
    words[2] = desc as usize;
    words[3..3 + args.len()].copy_from_slice(args);
    // Darwin `TargetEnumDescriptor`: `NumPayloadCasesAndPayloadSizeOffset` (+0x14) stores
    // `(payloadSizeOffset << 24) | numPayloadCases`, where `meta[payloadSizeOffset]` holds
    // the payload byte size used by `libswiftCore.dylib`'s `swift_getEnumCaseMultiPayload`
    // and `swift_storeEnumTagMultiPayload`.
    let payload_size_word_offset = 2 + args.len();
    words[3 + args.len()] = size;
    // Trailing canonical-specialization flag byte (`0x2`) so `libswiftCore.dylib`
    // `swift_checkMetadataState` treats host generic enum metadata as Complete.
    words[4 + args.len()] = 0x2;
    if (desc as usize) >= 0x1000 && payload_size_word_offset < 256 {
        let packed = ((payload_size_word_offset as u32) << 24) | (payloads.len() as u32 & 0x00ff_ffff);
        unsafe {
            *((desc as usize + 0x14) as *mut u32) = packed;
            *((desc as usize + 0x18) as *mut u32) = num_empty;
        }
    }
    let meta = unsafe { Box::leak(words.into_boxed_slice()).as_ptr().add(1) } as usize;
    host_enums()
        .lock()
        .unwrap()
        .insert(meta, HostEnum { payloads: payloads.to_vec(), num_empty, payload_size: size });
    meta as *const c_void
}

/// Payload types of a host enum, in case order.
pub fn host_enum_payloads(meta: *const c_void) -> Vec<usize> {
    host_enum_info(meta).map(|(p, _, _)| p).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metadata::{alloc_nominal_descriptor, swift_getEnumCaseMultiPayload, swift_storeEnumTagMultiPayload};

    /// Storing the tag of a runtime-defined enum's second payload case must keep the
    /// payload (it was once taken for an empty case and zeroed).
    #[test]
    fn multi_payload_tag_keeps_the_payload_of_later_cases() {
        let int = crate::metadata::lookup_known_mangled_type("Si").expect("Int metadata") as usize;
        let desc = alloc_nominal_descriptor(0x52, "Either") as *const c_void;
        let meta = host_enum_metadata(desc, &[], &[int, int], 1);
        for case in 0..2u32 {
            let mut value = [0x1122_3344_5566_7788u64, 0];
            let ptr = value.as_mut_ptr() as *mut c_void;
            swift_storeEnumTagMultiPayload(ptr, meta, case);
            assert_eq!(swift_getEnumCaseMultiPayload(ptr, meta), case);
            assert_eq!(host_enum_case(ptr, meta), case);
            assert_eq!(value[0], 0x1122_3344_5566_7788);
        }
        let mut value = [0u64; 2];
        let ptr = value.as_mut_ptr() as *mut c_void;
        swift_storeEnumTagMultiPayload(ptr, meta, 2);
        assert_eq!(swift_getEnumCaseMultiPayload(ptr, meta), 2);

        // Verify Darwin TargetEnumDescriptor payload-size word offset and counts
        // for both non-generic and generic host enums (read by libswiftCore.dylib).
        let packed = unsafe { *((desc as usize + 0x14) as *const u32) };
        let empty = unsafe { *((desc as usize + 0x18) as *const u32) };
        assert_eq!(packed & 0x00ff_ffff, 2);
        assert_eq!(packed >> 24, 2);
        assert_eq!(empty, 1);
        assert_eq!(unsafe { *(meta as *const usize).add(2) }, 8);

        let gdesc = alloc_nominal_descriptor(0x52, "GenEither") as *const c_void;
        let gmeta = host_enum_metadata(gdesc, &[int], &[int, int], 0);
        let gpacked = unsafe { *((gdesc as usize + 0x14) as *const u32) };
        assert_eq!(gpacked & 0x00ff_ffff, 2);
        assert_eq!(gpacked >> 24, 3);
        assert_eq!(unsafe { *(gmeta as *const usize).add(3) }, 8);
    }
}
