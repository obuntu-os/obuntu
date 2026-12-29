//! Foundation `NSFastEnumerationIterator`, `FileManager.enumerator(at:...)`, and
//! `_SwiftNewtypeWrapper._toCustomAnyHashable()`.

use crate::metadata::{
    alloc_nominal_descriptor, alloc_type_metadata_args_xi, is_valid_user_ptr,
    lookup_known_mangled_type, metadata_vwt, register_host_conformance,
    register_host_conformance_lookup, register_nominal_metadata, swift_getAssociatedTypeWitness,
    KIND_STRUCT, MetadataResponse,
};
use crate::rt::{call, rd64, size_of, wr64};
use crate::stdlib::stdlib_types;
use crate::stdlib_collections::{build_wt, protocol, raw_value_getter, requirement};
use crate::swiftcc::SwiftFrame;
use obuntu_abi_objc::runtime::{objc_msgSend, objc_retain};
use obuntu_abi_objc::selector::sel_registerName;
use std::collections::HashMap;
use std::ffi::{c_char, c_void};
use std::sync::OnceLock;

#[repr(C)]
struct FastEnumIter {
    enumerable: *mut c_void,
    state: [usize; 8], // NSFastEnumerationState (state, itemsPtr, mutationsPtr, extra[5])
    objects: [*mut c_void; 16],
    count: usize,
    index: usize,
}

struct FastEnumMeta {
    desc: *const c_void,
    meta: *const c_void,
}
unsafe impl Sync for FastEnumMeta {}
unsafe impl Send for FastEnumMeta {}

fn fast_enum_meta() -> &'static FastEnumMeta {
    static M: OnceLock<FastEnumMeta> = OnceLock::new();
    M.get_or_init(|| {
        let desc = alloc_nominal_descriptor(0x51, "NSFastEnumerationIterator") as *const c_void;
        let meta = alloc_type_metadata_args_xi(
            KIND_STRUCT,
            std::mem::size_of::<FastEnumIter>(),
            8,
            0,
            desc,
            [0; 4],
        );
        register_nominal_metadata("10Foundation25NSFastEnumerationIteratorV", desc, meta);
        FastEnumMeta { desc, meta }
    })
}

extern "C" fn ma_fast_enum(_req: usize) -> MetadataResponse {
    MetadataResponse { value: fast_enum_meta().meta, state: 0 }
}

fn sel(name: &[u8]) -> *const c_char {
    sel_registerName(name.as_ptr() as *const c_char)
}

fn init_fast_enum(dst: u64, enumerable: u64) {
    if !is_valid_user_ptr(dst as usize, 8) {
        return;
    }
    let ptr = dst as *mut FastEnumIter;
    unsafe {
        std::ptr::write_bytes(ptr, 0, 1);
        if enumerable >= 0x1000 {
            objc_retain(enumerable as *mut c_void);
            (*ptr).enumerable = enumerable as *mut c_void;
        }
    }
}

/// `NSEnumerator.makeIterator()` / `NSArray.makeIterator()` / `NSSet.makeIterator()`
extern "C" fn body_objc_make_iterator(f: &mut SwiftFrame) {
    let obj = if f.self_ >= 0x1000 { f.self_ } else { f.arg(0) };
    init_fast_enum(f.indirect, obj);
}

/// `NSFastEnumerationIterator.init(_ enumerable: any NSFastEnumeration)`
extern "C" fn body_fast_enum_init(f: &mut SwiftFrame) {
    init_fast_enum(f.indirect, f.arg(0));
}

/// `NSFastEnumerationIterator.next() -> Any?`
extern "C" fn body_fast_enum_next(f: &mut SwiftFrame) {
    if !is_valid_user_ptr(f.indirect as usize, 8) {
        return;
    }
    // Zero Optional<Any> (.none = metadata word 0)
    wr64(f.indirect, 0);
    wr64(f.indirect + 8, 0);
    wr64(f.indirect + 16, 0);
    wr64(f.indirect + 24, 0);

    if !is_valid_user_ptr(f.self_ as usize, 8) {
        return;
    }
    let it = unsafe { &mut *(f.self_ as *mut FastEnumIter) };
    if it.enumerable.is_null() {
        return;
    }
    if it.index >= it.count {
        let n = objc_msgSend(
            it.enumerable,
            sel(b"countByEnumeratingWithState:objects:count:\0"),
            it.state.as_mut_ptr() as usize,
            it.objects.as_mut_ptr() as usize,
            16,
            0,
        ) as usize;
        if n == 0 {
            return;
        }
        it.count = n;
        it.index = 0;
    }
    let items_ptr = it.state[1] as *const *mut c_void;
    if !is_valid_user_ptr(items_ptr as usize, 8) {
        it.index = it.count;
        return;
    }
    let obj = unsafe { *items_ptr.add(it.index) };
    it.index += 1;
    if obj.is_null() {
        return;
    }
    objc_retain(obj);
    let obj_ty = crate::objects::swift_getObjectType(obj) as u64;
    let ty = if obj_ty >= 0x1000 { obj_ty } else { stdlib_types().t_any_object_meta as u64 };
    wr64(f.indirect, obj as u64);
    wr64(f.indirect + 24, ty);
}

/// `FileManager.enumerator(at: URL, includingPropertiesForKeys: [URLResourceKey]?, options: DirectoryEnumerationOptions, errorHandler: ((URL, Error) -> Bool)?) -> NSDirectoryEnumerator?`
extern "C" fn body_file_manager_enumerator_at_url(f: &mut SwiftFrame) {
    let fm = f.self_ as *mut c_void;
    if fm.is_null() {
        f.ret1(0);
        return;
    }
    let url_ptr = f.arg(0);
    let nsurl = if is_valid_user_ptr(url_ptr as usize, 8) { rd64(url_ptr) } else { 0 };
    if nsurl < 0x1000 {
        f.ret1(0);
        return;
    }
    let options = f.arg(2) as usize;
    let enumerator = objc_msgSend(
        fm,
        sel(b"enumeratorAtURL:includingPropertiesForKeys:options:errorHandler:\0"),
        nsurl as usize,
        0,
        options,
        0,
    );
    f.ret1(enumerator as u64);
}

/// `_SwiftNewtypeWrapper<Self: Hashable where RawValue: Hashable>._toCustomAnyHashable() -> AnyHashable?`
extern "C" fn body_newtype_to_custom_any_hashable(f: &mut SwiftFrame) {
    // Args: self_ = &Self, arg(0) = Self, arg(1) = Self: _SwiftNewtypeWrapper, arg(2) = Self: Hashable, arg(3) = RawValue: Hashable
    let self_ty = f.arg(0);
    let nt_wt = f.arg(1);
    let raw_hash_wt = f.arg(3);
    let sy_wt = if is_valid_user_ptr(nt_wt as usize, 8) { rd64(nt_wt + 8) } else { 0 };
    if !is_valid_user_ptr(sy_wt as usize, 8) || !is_valid_user_ptr(f.indirect as usize, 8) {
        if is_valid_user_ptr(f.indirect as usize, 8) {
            unsafe { std::ptr::write_bytes(f.indirect as *mut u8, 0, 40) };
        }
        return;
    }
    let req_base = (requirement("_$s8RawValueSYTl") - 8 * crate::stdlib_collections::slot("_$s8RawValueSYTl")) as *const c_void;
    let raw_ty = swift_getAssociatedTypeWitness(
        0,
        sy_wt as *const c_void,
        self_ty as *const c_void,
        req_base,
        requirement("_$s8RawValueSYTl") as *const c_void,
    )
    .value as u64;
    let getter = raw_value_getter(sy_wt);
    if !is_valid_user_ptr(raw_ty as usize, 8) || getter < 0x1000 {
        unsafe { std::ptr::write_bytes(f.indirect as *mut u8, 0, 40) };
        return;
    }
    let mut raw_buf = vec![0u8; size_of(raw_ty).max(16)];
    call(getter, f.self_, raw_buf.as_mut_ptr() as u64, &[self_ty, sy_wt]);
    crate::any_hashable::wrap(f.indirect, raw_buf.as_mut_ptr() as u64, raw_ty, raw_hash_wt);
}

#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_objc_make_iterator, body_objc_make_iterator);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_fast_enum_init, body_fast_enum_init);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_fast_enum_next, body_fast_enum_next);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_fm_enumerator_at_url, body_file_manager_enumerator_at_url);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_newtype_to_any_hashable, body_newtype_to_custom_any_hashable);

#[cfg(target_arch = "x86_64")]
fn fast_enum_iter_wt() -> usize {
    let any_ty = lookup_known_mangled_type("yp").map(|p| p as usize).unwrap_or(0);
    build_wt(
        "St",
        fast_enum_meta().meta as usize,
        &[
            ("_$s7ElementStTl", any_ty),
            ("_$sSt4next7ElementQzSgyFTq", crate::swift_entry_addr!(obuntu_aot_fast_enum_next)),
        ],
    )
}

#[cfg(target_arch = "x86_64")]
fn provide_fast_enum_st(_conf: usize, _meta: usize) -> Option<usize> {
    Some(fast_enum_iter_wt())
}

#[cfg(target_arch = "x86_64")]
fn lookup_fast_enum(meta: usize, proto: usize) -> Option<usize> {
    if meta == fast_enum_meta().meta as usize && proto == protocol("St") as usize {
        return Some(fast_enum_iter_wt());
    }
    None
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    let m = fast_enum_meta();
    syms.extend([
        ("_$s10Foundation25NSFastEnumerationIteratorVMa", ma_fast_enum as *const () as usize),
        ("_$s10Foundation25NSFastEnumerationIteratorVMn", m.desc as usize),
        ("_$s10Foundation25NSFastEnumerationIteratorVN", (m.meta as usize) - 8),
        ("_$s10Foundation25NSFastEnumerationIteratorVWV", metadata_vwt(m.meta) as usize),
    ]);
    #[cfg(target_arch = "x86_64")]
    {
        use crate::swift_entry_addr as addr;
        syms.extend([
            ("_$s10Foundation25NSFastEnumerationIteratorV4nextypSgyF", addr!(obuntu_aot_fast_enum_next)),
            ("_$s10Foundation25NSFastEnumerationIteratorVyACSo0B0_pcfC", addr!(obuntu_aot_fast_enum_init)),
            ("_$sSo12NSEnumeratorC10FoundationE12makeIteratorAC017NSFastEnumerationD0VyF", addr!(obuntu_aot_objc_make_iterator)),
            ("_$sSo7NSArrayC10FoundationE12makeIteratorAC017NSFastEnumerationD0VyF", addr!(obuntu_aot_objc_make_iterator)),
            ("_$sSo5NSSetC10FoundationE12makeIteratorAC017NSFastEnumerationD0VyF", addr!(obuntu_aot_objc_make_iterator)),
            (
                "_$sSo13NSFileManagerC10FoundationE10enumerator2at26includingPropertiesForKeys7options12errorHandlerSo21NSDirectoryEnumeratorCSgAC3URLV_SaySo16NSURLResourceKeyaGSgSo0M18EnumerationOptionsVSbAM_s5Error_ptcSgtF",
                addr!(obuntu_aot_fm_enumerator_at_url),
            ),
            (
                "_$ss20_SwiftNewtypeWrapperPsSHRzSH8RawValueSYRpzrlE20_toCustomAnyHashables0hI0VSgyF",
                addr!(obuntu_aot_newtype_to_any_hashable),
            ),
        ]);
        let desc = Box::leak(Box::new([protocol("St") as usize, 0usize])).as_ptr() as usize;
        register_host_conformance(desc, provide_fast_enum_st);
        syms.insert("_$s10Foundation25NSFastEnumerationIteratorVStAAMc", desc);
        register_host_conformance_lookup(lookup_fast_enum);
    }
}

#[cfg(all(test, target_arch = "x86_64"))]
mod tests {
    use super::*;
    use crate::combine::tests::symbols;
    use obuntu_abi_objc::runtime::objc_getClass;

    #[test]
    fn fast_enumeration_iterator_walks_nsarray_items() {
        obuntu_abi_foundation::init_foundation_classes();
        let syms = symbols();
        let ns_str = objc_getClass(c"NSString".as_ptr()) as *mut c_void;
        let s1 = objc_msgSend(ns_str, sel(b"stringWithUTF8String:\0"), c"alpha".as_ptr() as usize, 0, 0, 0) as usize;
        let s2 = objc_msgSend(ns_str, sel(b"stringWithUTF8String:\0"), c"beta".as_ptr() as usize, 0, 0, 0) as usize;
        let ns_arr = objc_getClass(c"NSMutableArray".as_ptr()) as *mut c_void;
        let arr = objc_msgSend(ns_arr, sel(b"array\0"), 0, 0, 0, 0);
        objc_msgSend(arr, sel(b"addObject:\0"), s1, 0, 0, 0);
        objc_msgSend(arr, sel(b"addObject:\0"), s2, 0, 0, 0);

        let mut iter_buf = vec![0u8; std::mem::size_of::<FastEnumIter>()];
        call(
            syms["_$sSo7NSArrayC10FoundationE12makeIteratorAC017NSFastEnumerationD0VyF"] as u64,
            arr as u64,
            iter_buf.as_mut_ptr() as u64,
            &[],
        );

        let mut out1 = [0u64; 4];
        call(syms["_$s10Foundation25NSFastEnumerationIteratorV4nextypSgyF"] as u64, iter_buf.as_mut_ptr() as u64, out1.as_mut_ptr() as u64, &[]);
        assert_eq!(out1[0], s1 as u64);
        assert_ne!(out1[3], 0);

        let mut out2 = [0u64; 4];
        call(syms["_$s10Foundation25NSFastEnumerationIteratorV4nextypSgyF"] as u64, iter_buf.as_mut_ptr() as u64, out2.as_mut_ptr() as u64, &[]);
        assert_eq!(out2[0], s2 as u64);
        assert_ne!(out2[3], 0);

        let mut out3 = [0u64; 4];
        call(syms["_$s10Foundation25NSFastEnumerationIteratorV4nextypSgyF"] as u64, iter_buf.as_mut_ptr() as u64, out3.as_mut_ptr() as u64, &[]);
        assert_eq!(out3[3], 0);
    }
}
