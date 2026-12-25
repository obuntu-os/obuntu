//! Value witnesses for standard-library values that hold references.
//!
//! `String`, `Array`, `Dictionary`, `Set`, `Substring`, closures and `Foundation.Data` are
//! small structs around strong references. Copying one must retain what it refers to and
//! destroying one must release it: compiled code does this inline, so a runtime copy that
//! only moves bytes leaves the counts wrong and frees storage that is still in use.
//!
//! Spare values ("extra inhabitants") live in the reference word too: `nil` of `String?` is
//! a null bridge object, not an all-zero string (which is how `""` starts).

use crate::heap::{swift_bridgeObjectRelease, swift_bridgeObjectRetain};
use crate::metadata::{
    metadata_is_non_inline, pod_enum_witnesses, pod_init_buf_copy_fn, swift_getEnumTagSinglePayloadGeneric,
    swift_storeEnumTagSinglePayloadGeneric, ValueWitnessTable,
};
use std::ffi::c_void;

const IS_NON_POD: u32 = 0x0001_0000;
const IS_NON_INLINE: u32 = 0x0002_0000;
/// Spare values of a word that holds a heap reference.
pub const REFERENCE_XI: u32 = 0x7fff_ffff;
/// Addresses below this are never valid objects on Darwin; the range encodes spare values.
const LEAST_VALID_POINTER: usize = 0x1_0000_0000;

/// Low bits Objective-C reserves in an object pointer, which spare values keep clear: one
/// on Intel, none on Apple silicon.
fn reserved_low_bits() -> u32 {
    if obuntu_abi_darwin::os_identity::guest_is_arm64() {
        0
    } else {
        1
    }
}

/// `getEnumTagSinglePayload` for a reference word: 0 for a real reference, else 1 + the
/// spare value's index.
pub fn reference_tag(word: usize, num_empty: u32) -> u32 {
    let shift = reserved_low_bits();
    if word >= LEAST_VALID_POINTER || word & ((1 << shift) - 1) != 0 {
        return 0;
    }
    let index = word >> shift;
    if index < num_empty.min(REFERENCE_XI) as usize {
        index as u32 + 1
    } else {
        0
    }
}

/// The reference word that encodes empty case `which` (1-based).
pub fn reference_word_for_tag(which: u32) -> usize {
    ((which - 1) as usize) << reserved_low_bits()
}

unsafe fn word(p: *const c_void, i: usize) -> usize {
    unsafe { *(p as *const usize).add(i) }
}

extern "C" fn ref_destroy<const WORDS: usize, const REF: usize>(val: *mut c_void, _meta: *const c_void) {
    swift_bridgeObjectRelease(unsafe { word(val, REF) } as *mut c_void);
}

extern "C" fn ref_init_take<const WORDS: usize, const REF: usize>(dst: *mut c_void, src: *mut c_void, _meta: *const c_void) -> *mut c_void {
    unsafe { std::ptr::copy(src as *const usize, dst as *mut usize, WORDS) };
    dst
}

extern "C" fn ref_init_copy<const WORDS: usize, const REF: usize>(dst: *mut c_void, src: *mut c_void, meta: *const c_void) -> *mut c_void {
    swift_bridgeObjectRetain(unsafe { word(src, REF) } as *mut c_void);
    ref_init_take::<WORDS, REF>(dst, src, meta)
}

extern "C" fn ref_assign_copy<const WORDS: usize, const REF: usize>(dst: *mut c_void, src: *mut c_void, meta: *const c_void) -> *mut c_void {
    let old = unsafe { word(dst, REF) };
    ref_init_copy::<WORDS, REF>(dst, src, meta);
    swift_bridgeObjectRelease(old as *mut c_void);
    dst
}

extern "C" fn ref_assign_take<const WORDS: usize, const REF: usize>(dst: *mut c_void, src: *mut c_void, meta: *const c_void) -> *mut c_void {
    if dst != src {
        let old = unsafe { word(dst, REF) };
        ref_init_take::<WORDS, REF>(dst, src, meta);
        swift_bridgeObjectRelease(old as *mut c_void);
    }
    dst
}

extern "C" fn ref_init_buffer<const WORDS: usize, const REF: usize>(dst: *mut c_void, src: *mut c_void, meta: *const c_void) -> *mut c_void {
    if metadata_is_non_inline(meta) {
        return pod_init_buf_copy_fn()(dst, src, meta);
    }
    ref_init_copy::<WORDS, REF>(dst, src, meta)
}

extern "C" fn ref_xi_get<const XI: usize>(val: *const c_void, num_empty: u32, _meta: *const c_void) -> u32 {
    reference_tag(unsafe { word(val, XI) }, num_empty)
}

extern "C" fn ref_xi_store<const XI: usize>(val: *mut c_void, which: u32, _num_empty: u32, _meta: *const c_void) {
    if which != 0 {
        unsafe { *(val as *mut usize).add(XI) = reference_word_for_tag(which) };
    }
}

extern "C" fn ref_get_tag<const WORDS: usize, const XI: usize>(val: *const c_void, empty: u32, meta: *const c_void) -> u32 {
    swift_getEnumTagSinglePayloadGeneric(val, empty, meta, Some(ref_xi_get::<XI>))
}

extern "C" fn ref_store_tag<const WORDS: usize, const XI: usize>(val: *mut c_void, which: u32, empty: u32, meta: *const c_void) {
    if which != 0 {
        unsafe { std::ptr::write_bytes(val as *mut usize, 0, WORDS) };
    }
    swift_storeEnumTagSinglePayloadGeneric(val, which, empty, meta, Some(ref_xi_store::<XI>));
}

/// Witnesses of a value of `WORDS` words whose word `REF` is a strong reference (a bridge
/// object: native, Objective-C or tagged) and whose word `XI` holds the spare values.
fn reference_vwt<const WORDS: usize, const REF: usize, const XI: usize>() -> *const ValueWitnessTable {
    let (get_enum_tag, project, inject) = pod_enum_witnesses();
    let size = WORDS * 8;
    Box::into_raw(Box::new(ValueWitnessTable {
        initialize_buffer_with_copy_of_buffer: ref_init_buffer::<WORDS, REF>,
        destroy: ref_destroy::<WORDS, REF>,
        initialize_with_copy: ref_init_copy::<WORDS, REF>,
        assign_with_copy: ref_assign_copy::<WORDS, REF>,
        initialize_with_take: ref_init_take::<WORDS, REF>,
        assign_with_take: ref_assign_take::<WORDS, REF>,
        get_enum_tag_single_payload: ref_get_tag::<WORDS, XI>,
        store_enum_tag_single_payload: ref_store_tag::<WORDS, XI>,
        size,
        stride: size,
        flags: 7 | IS_NON_POD | if size > 24 { IS_NON_INLINE } else { 0 },
        extra_inhabitant_count: REFERENCE_XI,
        get_enum_tag,
        destructive_project_enum_data: project,
        destructive_inject_enum_tag: inject,
    }))
}

/// `Array`, `Dictionary`, `Set`: one reference to their storage.
pub fn collection_vwt() -> *const ValueWitnessTable {
    reference_vwt::<1, 0, 0>()
}

/// `String`: `{ count and flags, bridge object }`.
pub fn string_vwt() -> *const ValueWitnessTable {
    reference_vwt::<2, 1, 1>()
}

/// `Substring`: `{ start, end, String }`.
pub fn substring_vwt() -> *const ValueWitnessTable {
    reference_vwt::<4, 3, 3>()
}

/// A Swift closure: `{ function, context }`.
pub fn closure_vwt() -> *const ValueWitnessTable {
    reference_vwt::<2, 1, 0>()
}

// --- Foundation.Data ---
//
// `Data._Representation` keeps its case in the top two bits of the second word: inline
// bytes, a slice `{ range, storage }`, a large slice `{ range object, storage }`, or empty.
// The other two top bits are clear in every value, so all four set is `nil`.

const DATA_POINTER: usize = 0x3fff_ffff_ffff_ffff;
const DATA_NIL: usize = 0xf000_0000_0000_0000;

/// The references a `Data` value owns.
fn data_references(val: *const c_void) -> [usize; 2] {
    let (w0, w1) = unsafe { (word(val, 0), word(val, 1)) };
    match w1 >> 62 {
        1 => [0, w1 & DATA_POINTER],
        2 => [w0, w1 & DATA_POINTER],
        _ => [0, 0],
    }
}

extern "C" fn data_destroy(val: *mut c_void, _meta: *const c_void) {
    for r in data_references(val) {
        swift_bridgeObjectRelease(r as *mut c_void);
    }
}

extern "C" fn data_init_take(dst: *mut c_void, src: *mut c_void, _meta: *const c_void) -> *mut c_void {
    unsafe { std::ptr::copy(src as *const usize, dst as *mut usize, 2) };
    dst
}

extern "C" fn data_init_copy(dst: *mut c_void, src: *mut c_void, meta: *const c_void) -> *mut c_void {
    for r in data_references(src) {
        swift_bridgeObjectRetain(r as *mut c_void);
    }
    data_init_take(dst, src, meta)
}

extern "C" fn data_assign_copy(dst: *mut c_void, src: *mut c_void, meta: *const c_void) -> *mut c_void {
    let old = data_references(dst);
    data_init_copy(dst, src, meta);
    for r in old {
        swift_bridgeObjectRelease(r as *mut c_void);
    }
    dst
}

extern "C" fn data_assign_take(dst: *mut c_void, src: *mut c_void, meta: *const c_void) -> *mut c_void {
    if dst != src {
        data_destroy(dst, meta);
        data_init_take(dst, src, meta);
    }
    dst
}

extern "C" fn data_xi_get(val: *const c_void, _num_empty: u32, _meta: *const c_void) -> u32 {
    (unsafe { word(val, 1) } >> 60 == DATA_NIL >> 60) as u32
}

extern "C" fn data_xi_store(val: *mut c_void, which: u32, _num_empty: u32, _meta: *const c_void) {
    if which != 0 {
        unsafe { *(val as *mut [usize; 2]) = [0, DATA_NIL] };
    }
}

extern "C" fn data_get_tag(val: *const c_void, empty: u32, meta: *const c_void) -> u32 {
    swift_getEnumTagSinglePayloadGeneric(val, empty, meta, Some(data_xi_get))
}

extern "C" fn data_store_tag(val: *mut c_void, which: u32, empty: u32, meta: *const c_void) {
    swift_storeEnumTagSinglePayloadGeneric(val, which, empty, meta, Some(data_xi_store));
}

/// `Foundation.Data`. One spare value is described (`nil`); further empty cases use a tag.
pub fn data_vwt() -> *const ValueWitnessTable {
    let (get_enum_tag, project, inject) = pod_enum_witnesses();
    Box::into_raw(Box::new(ValueWitnessTable {
        initialize_buffer_with_copy_of_buffer: data_init_copy,
        destroy: data_destroy,
        initialize_with_copy: data_init_copy,
        assign_with_copy: data_assign_copy,
        initialize_with_take: data_init_take,
        assign_with_take: data_assign_take,
        get_enum_tag_single_payload: data_get_tag,
        store_enum_tag_single_payload: data_store_tag,
        size: 16,
        stride: 16,
        flags: 7 | IS_NON_POD,
        extra_inhabitant_count: 1,
        get_enum_tag,
        destructive_project_enum_data: project,
        destructive_inject_enum_tag: inject,
    }))
}

#[cfg(test)]
mod tests {
    use crate::heap::{swift_allocObject, swift_release, swift_retainCount, SwiftHeapObject};
    use crate::metadata::*;
    use std::ffi::c_void;

    fn known(k: &str) -> *const c_void {
        lookup_known_mangled_type(k).unwrap()
    }
    fn object() -> *mut SwiftHeapObject {
        swift_allocObject(crate::data_overlay::data_storage_class_meta(), 32, 7)
    }

    #[test]
    fn copying_a_value_retains_what_it_refers_to() {
        // (type, words, index of the reference)
        for (key, words, at) in [("SS", 2, 1), ("Sa", 1, 0), ("SD", 1, 0), ("Sh", 1, 0), ("Ss", 4, 3), ("__thick_fn", 2, 1)] {
            let (meta, obj) = (known(key), object());
            let mut a = [0usize; 4];
            a[at] = obj as usize;
            let mut b = [0usize; 4];
            assert_eq!(metadata_size(meta), words * 8, "{key}");
            value_copy(meta, b.as_mut_ptr() as *mut u8, a.as_ptr() as *const u8);
            assert_eq!(swift_retainCount(obj), 2, "{key} copy");
            assert_eq!(a, b);
            value_destroy(meta, b.as_mut_ptr() as *mut u8);
            assert_eq!(swift_retainCount(obj), 1, "{key} destroy");
            swift_release(obj);
        }
    }

    #[test]
    fn an_empty_string_is_not_nil() {
        let opt = make_optional_metadata(known("SS"));
        assert_eq!(metadata_size(opt), 16);
        let empty = [0usize, 0xe000_0000_0000_0000];
        let mut nil = [7usize; 2];
        assert_eq!(value_enum_tag(opt, empty.as_ptr() as *const u8), 0);
        value_store_enum_tag_single_payload(known("SS"), nil.as_mut_ptr() as *mut u8, 1, 1);
        assert_eq!(nil[1], 0);
        assert_eq!(value_enum_tag(opt, nil.as_ptr() as *const u8), 1);
    }

    #[test]
    fn nested_optionals_keep_their_levels_apart() {
        for key in ["SS", "Sa", "Sb", "Si"] {
            let t = known(key);
            let (one, two) = (make_optional_metadata(t), make_optional_metadata(make_optional_metadata(t)));
            let mut v = [0u64; 4];
            let p = v.as_mut_ptr() as *mut u8;
            // .some(.none)
            value_store_enum_tag_single_payload(t, p, 1, 1);
            value_store_enum_tag_single_payload(one, p, 0, 1);
            assert_eq!((value_enum_tag(two, p), value_enum_tag(one, p)), (0, 1), "{key}: some(none)");
            // .none
            let mut w = [0u64; 4];
            let q = w.as_mut_ptr() as *mut u8;
            value_store_enum_tag_single_payload(one, q, 1, 1);
            assert_eq!(value_enum_tag(two, q), 1, "{key}: none");
        }
    }

    #[test]
    fn data_owns_its_storage_and_spells_nil_in_the_top_bits() {
        let meta = known("10Foundation4DataV");
        let (range, storage) = (object(), object());
        let mut large = [range as usize, storage as usize | 2 << 62];
        let mut copy = [0usize; 2];
        value_copy(meta, copy.as_mut_ptr() as *mut u8, large.as_ptr() as *const u8);
        assert_eq!((swift_retainCount(range), swift_retainCount(storage)), (2, 2));
        value_destroy(meta, copy.as_mut_ptr() as *mut u8);
        value_destroy(meta, large.as_mut_ptr() as *mut u8);
        let opt = make_optional_metadata(meta);
        assert_eq!(metadata_size(opt), 16);
        let inline = [0usize, 0];
        assert_eq!(value_enum_tag(opt, inline.as_ptr() as *const u8), 0, "zero bytes of inline data are not nil");
        let mut nil = [0usize; 2];
        value_store_enum_tag_single_payload(meta, nil.as_mut_ptr() as *mut u8, 1, 1);
        assert_eq!(nil[1] >> 60, 0xf);
        assert_eq!(value_enum_tag(opt, nil.as_ptr() as *const u8), 1);
    }

    #[test]
    fn optional_class_reference_nests_with_spare_pointer_values() {
        let class = crate::data_overlay::data_storage_class_meta();
        let (one, two) = (make_optional_metadata(class), make_optional_metadata(make_optional_metadata(class)));
        assert_eq!(metadata_size(two), 8);
        let mut v = [0u64; 1];
        let p = v.as_mut_ptr() as *mut u8;
        value_store_enum_tag_single_payload(one, p, 1, 1);
        assert_eq!(value_enum_tag(two, p), 1);
        unsafe { *(p as *mut u64) = 0 };
        assert_eq!((value_enum_tag(two, p), value_enum_tag(one, p)), (0, 1));
    }
}
