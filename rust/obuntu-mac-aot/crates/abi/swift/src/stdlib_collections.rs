//! The standard library's basic protocols (`Equatable`, `Hashable`, `Comparable`,
//! `RawRepresentable`) and collection protocols (`Sequence`, `IteratorProtocol`,
//! `Collection`, `BidirectionalCollection`, `RandomAccessCollection`) with real
//! requirement tables, their dispatch thunks, and `Array`'s conformances.
//!
//! Code outside the standard library calls a requirement through its dispatch thunk
//! (`…Tj`), which loads the witness from the conformance's table at the requirement's slot
//! and calls it with the caller's registers. Apps' own conformances list resilient
//! witnesses against the requirement descriptors (`…Tq`, `…Tl`, `…Tn`), which the runtime
//! places at the same slots.

use crate::metadata::{
    alloc_nominal_descriptor, alloc_protocol_with_requirements, lookup_known_mangled_type, metadata_stride,
    register_host_conformance, register_known_protocol, set_associated_conformance_protocol, value_copy,
    ProtocolDescriptor, REQ_ASSOCIATED_CONFORMANCE, REQ_ASSOCIATED_TYPE, REQ_GETTER, REQ_INIT, REQ_INSTANCE, REQ_METHOD,
    REQ_READ_COROUTINE,
};
use crate::swiftcc::SwiftFrame;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{Mutex, OnceLock};

/// A requirement: its descriptor symbol, kind flags, dispatch thunk symbol and the
/// argument word holding the witness table in calls to that thunk.
struct Req {
    sym: &'static str,
    flags: u32,
    thunk: Option<(&'static str, usize)>,
}

const BP: u32 = crate::metadata::REQ_BASE_PROTOCOL;
const AT: u32 = REQ_ASSOCIATED_TYPE;
const AC: u32 = REQ_ASSOCIATED_CONFORMANCE;
const M: u32 = REQ_METHOD | REQ_INSTANCE;
const G: u32 = REQ_GETTER | REQ_INSTANCE;
const R: u32 = REQ_READ_COROUTINE | REQ_INSTANCE;

struct Proto {
    key: &'static str,
    name: &'static str,
    mp: &'static str,
    tl: &'static str,
    assoc: &'static [&'static str],
    reqs: &'static [Req],
}

macro_rules! req {
    ($sym:literal, $flags:expr) => {
        Req { sym: $sym, flags: $flags, thunk: None }
    };
    ($sym:literal, $flags:expr, $thunk:literal, $wt:expr) => {
        Req { sym: $sym, flags: $flags, thunk: Some(($thunk, $wt)) }
    };
}

static PROTOS: &[Proto] = &[
    Proto {
        key: "SQ",
        name: "Equatable",
        mp: "_$sSQMp",
        tl: "_$sSQTL",
        assoc: &[],
        reqs: &[req!("_$sSQ2eeoiySbx_xtFZTq", REQ_METHOD, "_$sSQ2eeoiySbx_xtFZTj", 3)],
    },
    Proto {
        key: "SH",
        name: "Hashable",
        mp: "_$sSHMp",
        tl: "_$sSHTL",
        assoc: &[],
        reqs: &[
            req!("_$sSHSQTb", BP),
            req!("_$sSH9hashValueSivgTq", G, "_$sSH9hashValueSivgTj", 1),
            req!("_$sSH4hash4intoys6HasherVz_tFTq", M, "_$sSH4hash4intoys6HasherVz_tFTj", 2),
            req!("_$sSH13_rawHashValue4seedS2i_tFTq", M, "_$sSH13_rawHashValue4seedS2i_tFTj", 2),
        ],
    },
    Proto {
        key: "SL",
        name: "Comparable",
        mp: "_$sSLMp",
        tl: "_$sSLTL",
        assoc: &[],
        reqs: &[
            req!("_$sSLSQTb", BP),
            req!("_$sSL1loiySbx_xtFZTq", REQ_METHOD, "_$sSL1loiySbx_xtFZTj", 3),
            req!("_$sSL2leoiySbx_xtFZTq", REQ_METHOD, "_$sSL2leoiySbx_xtFZTj", 3),
            req!("_$sSL2geoiySbx_xtFZTq", REQ_METHOD, "_$sSL2geoiySbx_xtFZTj", 3),
            req!("_$sSL1goiySbx_xtFZTq", REQ_METHOD, "_$sSL1goiySbx_xtFZTj", 3),
        ],
    },
    Proto {
        key: "SY",
        name: "RawRepresentable",
        mp: "_$sSYMp",
        tl: "_$sSYTL",
        assoc: &["RawValue"],
        reqs: &[
            req!("_$s8RawValueSYTl", AT),
            req!("_$sSY8rawValuexSg03RawB0Qz_tcfCTq", REQ_INIT, "_$sSY8rawValuexSg03RawB0Qz_tcfCTj", 2),
            req!("_$sSY8rawValue03RawB0QzvgTq", G, "_$sSY8rawValue03RawB0QzvgTj", 1),
        ],
    },
    Proto {
        key: "s21_ObjectiveCBridgeableP",
        name: "_ObjectiveCBridgeable",
        mp: "_$ss21_ObjectiveCBridgeableMp",
        tl: "_$ss21_ObjectiveCBridgeableTL",
        assoc: &["_ObjectiveCType"],
        reqs: &[
            req!("_$s15_ObjectiveCTypes01_A11CBridgeablePTl", AT),
            req!("_$ss21_ObjectiveCBridgeableP09_bridgeToA1C01_A5CTypeQzyFTq", M, "_$ss21_ObjectiveCBridgeableP09_bridgeToA1C01_A5CTypeQzyFTj", 1),
            req!(
                "_$ss21_ObjectiveCBridgeableP016_forceBridgeFromA1C_6resulty01_A5CTypeQz_xSgztFZTq",
                REQ_METHOD,
                "_$ss21_ObjectiveCBridgeableP016_forceBridgeFromA1C_6resulty01_A5CTypeQz_xSgztFZTj",
                3
            ),
            req!(
                "_$ss21_ObjectiveCBridgeableP024_conditionallyBridgeFromA1C_6resultSb01_A5CTypeQz_xSgztFZTq",
                REQ_METHOD,
                "_$ss21_ObjectiveCBridgeableP024_conditionallyBridgeFromA1C_6resultSb01_A5CTypeQz_xSgztFZTj",
                3
            ),
            req!(
                "_$ss21_ObjectiveCBridgeableP026_unconditionallyBridgeFromA1Cyx01_A5CTypeQzSgFZTq",
                REQ_METHOD,
                "_$ss21_ObjectiveCBridgeableP026_unconditionallyBridgeFromA1Cyx01_A5CTypeQzSgFZTj",
                2
            ),
        ],
    },
    Proto {
        key: "ST",
        name: "Sequence",
        mp: "_$sSTMp",
        tl: "_$sSTTL",
        assoc: &["Element", "Iterator"],
        reqs: &[
            req!("_$s7ElementSTTl", AT),
            req!("_$s8IteratorSTTl", AT),
            req!("_$sST8IteratorST_StTn", AC),
            req!("_$sST12makeIterator0B0QzyFTq", M, "_$sST12makeIterator0B0QzyFTj", 1),
            req!("_$sST19underestimatedCountSivgTq", G, "_$sST19underestimatedCountSivgTj", 1),
        ],
    },
    Proto {
        key: "St",
        name: "IteratorProtocol",
        mp: "_$sStMp",
        tl: "_$sStTL",
        assoc: &["Element"],
        reqs: &[req!("_$s7ElementStTl", AT), req!("_$sSt4next7ElementQzSgyFTq", M, "_$sSt4next7ElementQzSgyFTj", 1)],
    },
    Proto {
        key: "Sl",
        name: "Collection",
        mp: "_$sSlMp",
        tl: "_$sSlTL",
        assoc: &["Index", "SubSequence", "Indices"],
        reqs: &[
            req!("_$sSlSTTb", BP),
            req!("_$s5IndexSlTl", AT),
            req!("_$sSl5IndexSl_SLTn", AC),
            req!("_$s11SubSequenceSlTl", AT),
            req!("_$sSl11SubSequenceSl_SlTn", AC),
            req!("_$s7IndicesSlTl", AT),
            req!("_$sSl7IndicesSl_SlTn", AC),
            req!("_$sSl10startIndex0B0QzvgTq", G, "_$sSl10startIndex0B0QzvgTj", 1),
            req!("_$sSl8endIndex0B0QzvgTq", G, "_$sSl8endIndex0B0QzvgTj", 1),
            req!("_$sSly7ElementQz5IndexQzcirTq", R, "_$sSly7ElementQz5IndexQzcirTj", 3),
            req!("_$sSly11SubSequenceQzSny5IndexQzGcigTq", G, "_$sSly11SubSequenceQzSny5IndexQzGcigTj", 2),
            req!("_$sSl7indices7IndicesQzvgTq", G, "_$sSl7indices7IndicesQzvgTj", 1),
            req!("_$sSl7isEmptySbvgTq", G, "_$sSl7isEmptySbvgTj", 1),
            req!("_$sSl5countSivgTq", G, "_$sSl5countSivgTj", 1),
            req!("_$sSl5index5after5IndexQzAD_tFTq", M, "_$sSl5index5after5IndexQzAD_tFTj", 2),
            req!("_$sSl9formIndex5aftery0B0Qzz_tFTq", M, "_$sSl9formIndex5aftery0B0Qzz_tFTj", 2),
            req!("_$sSl8distance4from2toSi5IndexQz_AEtFTq", M, "_$sSl8distance4from2toSi5IndexQz_AEtFTj", 3),
            req!("_$sSl5index_8offsetBy5IndexQzAD_SitFTq", M, "_$sSl5index_8offsetBy5IndexQzAD_SitFTj", 3),
            req!("_$sSl5index_8offsetBy07limitedC05IndexQzSgAE_SiAEtFTq", M, "_$sSl5index_8offsetBy07limitedC05IndexQzSgAE_SiAEtFTj", 4),
            req!("_$sSl20_failEarlyRangeCheck_6boundsy5IndexQz_SnyADGtFTq", M),
            req!("_$sSl20_failEarlyRangeCheck_6boundsy5IndexQz_SNyADGtFTq", M),
            req!("_$sSl20_failEarlyRangeCheck_6boundsySny5IndexQzG_AEtFTq", M),
            req!("_$sSl30_customIndexOfEquatableElementy0B0QzSgSg0E0QzFTq", M),
            req!("_$sSl34_customLastIndexOfEquatableElementy0C0QzSgSg0F0QzFTq", M),
        ],
    },
    Proto {
        key: "SK",
        name: "BidirectionalCollection",
        mp: "_$sSKMp",
        tl: "_$sSKTL",
        assoc: &[],
        reqs: &[
            req!("_$sSKSlTb", BP),
            req!("_$sSK5index6before5IndexQzAD_tFTq", M, "_$sSK5index6before5IndexQzAD_tFTj", 2),
            req!("_$sSK9formIndex6beforey0B0Qzz_tFTq", M, "_$sSK9formIndex6beforey0B0Qzz_tFTj", 2),
        ],
    },
    Proto {
        key: "Sk",
        name: "RandomAccessCollection",
        mp: "_$sSkMp",
        tl: "_$sSkTL",
        assoc: &[],
        reqs: &[
            req!("_$sSkSKTb", BP),
            req!("_$sSk11SubSequenceSl_SkTn", AC),
            req!("_$sSk7IndicesSl_SkTn", AC),
            req!("_$sSk8distance4from2toSi5IndexQz_AEtFTq", M, "_$sSk8distance4from2toSi5IndexQz_AEtFTj", 3),
            req!("_$sSk5index_8offsetBy5IndexQzAD_SitFTq", M, "_$sSk5index_8offsetBy5IndexQzAD_SitFTj", 3),
            req!("_$sSk5index_8offsetBy07limitedC05IndexQzSgAE_SiAEtFTq", M, "_$sSk5index_8offsetBy07limitedC05IndexQzSgAE_SiAEtFTj", 4),
        ],
    },
    Proto {
        key: "Sx",
        name: "Strideable",
        mp: "_$sSxMp",
        tl: "_$sSxTL",
        assoc: &["Stride"],
        reqs: &[
            req!("_$sSxSLTb", BP),
            req!("_$s6StrideSxTl", AT),
            req!("_$sSx6StrideSx_SLTn", AC),
            req!("_$sSx6StrideSx_s13SignedNumericTn", AC),
            req!("_$sSx8distance2to6StrideQzx_tFTq", M, "_$sSx8distance2to6StrideQzx_tFTj", 2),
            req!("_$sSx8advanced2byx6StrideQz_tFTq", M, "_$sSx8advanced2byx6StrideQz_tFTj", 2),
            req!("_$sSx5_step5after4from2bySiSg5index_x5valuetAeF_xAGt_x6StrideQztFZTq", REQ_METHOD),
        ],
    },
];

struct Tables {
    protos: HashMap<&'static str, usize>,
    /// Requirement descriptor by symbol.
    reqs: HashMap<&'static str, usize>,
    /// Slot by requirement symbol.
    slots: HashMap<&'static str, usize>,
    /// `(wt argument, slot)` by dispatch thunk symbol.
    thunks: Vec<(&'static str, usize, usize)>,
}

fn tables() -> &'static Tables {
    static T: OnceLock<Tables> = OnceLock::new();
    T.get_or_init(|| {
        let mut t = Tables { protos: HashMap::new(), reqs: HashMap::new(), slots: HashMap::new(), thunks: Vec::new() };
        for p in PROTOS {
            let flags: Vec<(u32, usize)> = p.reqs.iter().map(|r| (r.flags, 0)).collect();
            let (proto, addrs) = alloc_protocol_with_requirements(p.name, &flags, p.assoc);
            register_known_protocol(p.key, proto);
            t.protos.insert(p.key, proto as usize);
            for (i, (r, &a)) in p.reqs.iter().zip(&addrs).enumerate() {
                t.reqs.insert(r.sym, a);
                t.slots.insert(r.sym, i + 1);
                if let Some((thunk, wt)) = r.thunk {
                    t.thunks.push((thunk, wt, i + 1));
                }
            }
        }
        // Associated conformances: what each requires.
        for (sym, target) in [
            ("_$sST8IteratorST_StTn", "St"),
            ("_$sSl11SubSequenceSl_SlTn", "Sl"),
            ("_$sSl7IndicesSl_SlTn", "Sl"),
            ("_$sSk11SubSequenceSl_SkTn", "Sk"),
            ("_$sSk7IndicesSl_SkTn", "Sk"),
        ] {
            if let (Some(&r), Some(&p)) = (t.reqs.get(sym), t.protos.get(target)) {
                set_associated_conformance_protocol(r, p as *const ProtocolDescriptor);
            }
        }
        t
    })
}

/// Slot of requirement `sym` in its protocol's witness tables.
pub fn slot(sym: &str) -> usize {
    tables().slots[sym]
}

/// Requirement descriptor of `sym`.
pub fn requirement(sym: &str) -> usize {
    tables().reqs[sym]
}

/// Descriptor of the protocol whose mangled name is `key`.
pub fn protocol(key: &str) -> *const ProtocolDescriptor {
    tables().protos[key] as *const ProtocolDescriptor
}

/// Defines the protocols (once).
pub fn ensure() {
    tables();
}

// --- Array ---
//
// `Array<T>` is one reference to `_ContiguousArrayStorage<T>`: count at +16, elements from
// +32. `IndexingIterator<[T]>` is `{ _elements: [T], _position: Int }`.

fn int_t() -> usize {
    lookup_known_mangled_type("Si").map(|m| m as usize).unwrap_or(0)
}

fn element_type(array_meta: usize) -> usize {
    unsafe { *((array_meta + 16) as *const usize) }
}

fn array_parts(array_ptr: usize) -> (usize, usize) {
    let storage = unsafe { *(array_ptr as *const usize) };
    if storage < 0x1000 || storage == crate::stdlib::empty_array_storage_ptr() as usize {
        return (0, 0);
    }
    (storage + 32, unsafe { *((storage + 16) as *const usize) })
}

fn element_ptr(array_ptr: usize, array_meta: usize, i: usize) -> usize {
    let (base, _) = array_parts(array_ptr);
    base + i * metadata_stride(element_type(array_meta) as *const c_void)
}

fn host_meta_cache() -> &'static Mutex<HashMap<(&'static str, usize), usize>> {
    static M: OnceLock<Mutex<HashMap<(&'static str, usize), usize>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

fn host_struct(kind: &'static str, key: usize, fields: &[usize]) -> usize {
    if let Some(&m) = host_meta_cache().lock().unwrap().get(&(kind, key)) {
        return m;
    }
    let name: &'static str = Box::leak(kind.rsplit('.').next().unwrap_or(kind).to_owned().into_boxed_str());
    let desc = alloc_nominal_descriptor(0x51, name) as *const c_void;
    let m = crate::tuple_meta::host_struct_metadata(desc, &[key], fields) as usize;
    *host_meta_cache().lock().unwrap().entry((kind, key)).or_insert(m)
}

fn iterator_type(array_meta: usize) -> usize {
    host_struct("Swift.IndexingIterator", array_meta, &[array_meta, int_t()])
}

fn range_int() -> usize {
    crate::ranges::range_of(int_t() as u64) as usize
}

fn self_count(f: &SwiftFrame) -> usize {
    array_parts(f.self_ as usize).1
}

/// `makeIterator()` consumes the array: its reference moves into the iterator.
extern "C" fn array_make_iterator(f: &mut SwiftFrame) {
    let storage = unsafe { *(f.self_ as *const usize) };
    unsafe { *(f.indirect as *mut [usize; 2]) = [storage, 0] };
}

extern "C" fn array_count(f: &mut SwiftFrame) {
    f.ret1(self_count(f) as u64);
}

extern "C" fn array_is_empty(f: &mut SwiftFrame) {
    f.ret1((self_count(f) == 0) as u64);
}

extern "C" fn array_start_index(f: &mut SwiftFrame) {
    unsafe { *(f.indirect as *mut usize) = 0 };
}

extern "C" fn array_end_index(f: &mut SwiftFrame) {
    unsafe { *(f.indirect as *mut usize) = self_count(f) };
}

extern "C" fn array_indices(f: &mut SwiftFrame) {
    unsafe { *(f.indirect as *mut [usize; 2]) = [0, self_count(f)] };
}

extern "C" fn read_resume(_buf: *mut c_void, _unwind: bool) {}

/// `subscript(position:)` read coroutine: `(buffer, &position)` → `(resume, &element)`.
extern "C" fn array_subscript_read(f: &mut SwiftFrame) {
    let i = unsafe { *(f.arg(1) as *const usize) };
    let p = element_ptr(f.self_ as usize, f.arg(2) as usize, i);
    f.ret2(read_resume as *const () as u64, p as u64);
}

extern "C" fn array_index_after(f: &mut SwiftFrame) {
    unsafe { *(f.indirect as *mut usize) = *(f.arg(0) as *const usize) + 1 };
}

extern "C" fn array_form_index_after(f: &mut SwiftFrame) {
    unsafe { *(f.arg(0) as *mut usize) += 1 };
}

extern "C" fn array_index_before(f: &mut SwiftFrame) {
    unsafe { *(f.indirect as *mut usize) = (*(f.arg(0) as *const usize)).wrapping_sub(1) };
}

extern "C" fn array_form_index_before(f: &mut SwiftFrame) {
    unsafe { *(f.arg(0) as *mut usize) = (*(f.arg(0) as *const usize)).wrapping_sub(1) };
}

extern "C" fn array_distance(f: &mut SwiftFrame) {
    let (a, b) = unsafe { (*(f.arg(0) as *const isize), *(f.arg(1) as *const isize)) };
    f.ret1((b - a) as u64);
}

extern "C" fn array_offset(f: &mut SwiftFrame) {
    unsafe { *(f.indirect as *mut isize) = *(f.arg(0) as *const isize) + f.arg(1) as isize };
}

/// `index(_:offsetBy:limitedBy:) -> Index?`: `Optional<Int>` is the value and a tag byte.
extern "C" fn array_offset_limited(f: &mut SwiftFrame) {
    let i = unsafe { *(f.arg(0) as *const isize) };
    let n = f.arg(1) as isize;
    let limit = unsafe { *(f.arg(2) as *const isize) };
    let r = i + n;
    let beyond = (n >= 0 && i <= limit && r > limit) || (n < 0 && i >= limit && r < limit);
    unsafe {
        *(f.indirect as *mut isize) = if beyond { 0 } else { r };
        *((f.indirect as usize + 8) as *mut u8) = beyond as u8;
    }
}

/// The `init(rawValue:)` in a `RawRepresentable` table: `(raw value, Self, table)`.
pub fn raw_value_init(table: u64) -> u64 {
    crate::rt::rd64(table + 8 * 2)
}
/// The `rawValue` getter in a `RawRepresentable` table.
pub fn raw_value_getter(table: u64) -> u64 {
    crate::rt::rd64(table + 8 * 3)
}

extern "C" fn array_underestimated(f: &mut SwiftFrame) {
    f.ret1(self_count(f) as u64);
}

/// `IndexingIterator<[T]>.next()`: self (inout) by address, `Self`; `T?` result.
extern "C" fn iterator_next(f: &mut SwiftFrame) {
    let iter_meta = f.arg(0) as usize;
    let array_meta = unsafe { *((iter_meta + 16) as *const usize) };
    let t = element_type(array_meta) as *const c_void;
    let it = f.self_ as *mut usize;
    let (base, count) = array_parts(it as usize);
    let pos = unsafe { *it.add(1) };
    if pos < count {
        value_copy(t, f.indirect as *mut u8, (base + pos * metadata_stride(t)) as *const u8);
        unsafe { *it.add(1) = pos + 1 };
        store_tag(t, f.indirect as usize, 0);
    } else {
        store_tag(t, f.indirect as usize, 1);
    }
}

/// Stores `Optional<T>`'s case (0 = some, 1 = none) through `T`'s value witnesses.
fn store_tag(t: *const c_void, ptr: usize, tag: u32) {
    let v = crate::metadata::metadata_vwt(t);
    if !v.is_null() {
        let store = unsafe { (*v).store_enum_tag_single_payload };
        store(ptr as *mut c_void, tag, 1, t);
    }
}

#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_arr_make_iterator, array_make_iterator);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_arr_count, array_count);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_arr_is_empty, array_is_empty);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_arr_start, array_start_index);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_arr_end, array_end_index);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_arr_indices, array_indices);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_arr_read, array_subscript_read);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_arr_after, array_index_after);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_arr_form_after, array_form_index_after);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_arr_before, array_index_before);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_arr_form_before, array_form_index_before);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_arr_distance, array_distance);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_arr_offset, array_offset);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_arr_offset_limited, array_offset_limited);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_arr_underestimated, array_underestimated);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_iter_next, iterator_next);

/// Witness tables by (protocol key, conforming type).
fn wt_cache() -> &'static Mutex<HashMap<(&'static str, usize), usize>> {
    static M: OnceLock<Mutex<HashMap<(&'static str, usize), usize>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Builds a witness table for protocol `key`: `(requirement symbol, witness)` pairs.
fn build_wt(key: &'static str, ty: usize, fill: &[(&'static str, usize)]) -> usize {
    if let Some(&w) = wt_cache().lock().unwrap().get(&(key, ty)) {
        return w;
    }
    let p = PROTOS.iter().find(|p| p.key == key).expect("protocol");
    let wt: &'static mut [usize] = Box::leak(vec![0usize; p.reqs.len() + 1].into_boxed_slice());
    wt[0] = Box::leak(Box::new([tables().protos[key], 0usize])).as_ptr() as usize;
    for &(sym, w) in fill {
        wt[slot(sym)] = w;
    }
    let addr = wt.as_ptr() as usize;
    *wt_cache().lock().unwrap().entry((key, ty)).or_insert(addr)
}

#[cfg(target_arch = "x86_64")]
fn iterator_wt(iter_meta: usize, element: usize) -> usize {
    build_wt("St", iter_meta, &[("_$s7ElementStTl", element), ("_$sSt4next7ElementQzSgyFTq", crate::swift_entry_addr!(obuntu_aot_iter_next))])
}

#[cfg(target_arch = "x86_64")]
fn array_wt(key: &'static str, array_meta: usize) -> usize {
    let t = element_type(array_meta);
    match key {
        "ST" => {
            let iter = iterator_type(array_meta);
            build_wt(
                "ST",
                array_meta,
                &[
                    ("_$s7ElementSTTl", t),
                    ("_$s8IteratorSTTl", iter),
                    ("_$sST8IteratorST_StTn", iterator_wt(iter, t)),
                    ("_$sST12makeIterator0B0QzyFTq", crate::swift_entry_addr!(obuntu_aot_arr_make_iterator)),
                    ("_$sST19underestimatedCountSivgTq", crate::swift_entry_addr!(obuntu_aot_arr_underestimated)),
                ],
            )
        }
        "Sl" => build_wt(
            "Sl",
            array_meta,
            &[
                ("_$sSlSTTb", array_wt("ST", array_meta)),
                ("_$s5IndexSlTl", int_t()),
                ("_$sSl5IndexSl_SLTn", INT_COMPARABLE.load(std::sync::atomic::Ordering::Acquire)),
                ("_$s7IndicesSlTl", range_int()),
                ("_$sSl10startIndex0B0QzvgTq", crate::swift_entry_addr!(obuntu_aot_arr_start)),
                ("_$sSl8endIndex0B0QzvgTq", crate::swift_entry_addr!(obuntu_aot_arr_end)),
                ("_$sSly7ElementQz5IndexQzcirTq", crate::swift_entry_addr!(obuntu_aot_arr_read)),
                ("_$sSl7indices7IndicesQzvgTq", crate::swift_entry_addr!(obuntu_aot_arr_indices)),
                ("_$sSl7isEmptySbvgTq", crate::swift_entry_addr!(obuntu_aot_arr_is_empty)),
                ("_$sSl5countSivgTq", crate::swift_entry_addr!(obuntu_aot_arr_count)),
                ("_$sSl5index5after5IndexQzAD_tFTq", crate::swift_entry_addr!(obuntu_aot_arr_after)),
                ("_$sSl9formIndex5aftery0B0Qzz_tFTq", crate::swift_entry_addr!(obuntu_aot_arr_form_after)),
                ("_$sSl8distance4from2toSi5IndexQz_AEtFTq", crate::swift_entry_addr!(obuntu_aot_arr_distance)),
                ("_$sSl5index_8offsetBy5IndexQzAD_SitFTq", crate::swift_entry_addr!(obuntu_aot_arr_offset)),
                ("_$sSl5index_8offsetBy07limitedC05IndexQzSgAE_SiAEtFTq", crate::swift_entry_addr!(obuntu_aot_arr_offset_limited)),
            ],
        ),
        "SK" => build_wt(
            "SK",
            array_meta,
            &[
                ("_$sSKSlTb", array_wt("Sl", array_meta)),
                ("_$sSK5index6before5IndexQzAD_tFTq", crate::swift_entry_addr!(obuntu_aot_arr_before)),
                ("_$sSK9formIndex6beforey0B0Qzz_tFTq", crate::swift_entry_addr!(obuntu_aot_arr_form_before)),
            ],
        ),
        _ => build_wt(
            "Sk",
            array_meta,
            &[
                ("_$sSkSKTb", array_wt("SK", array_meta)),
                ("_$sSk8distance4from2toSi5IndexQz_AEtFTq", crate::swift_entry_addr!(obuntu_aot_arr_distance)),
                ("_$sSk5index_8offsetBy5IndexQzAD_SitFTq", crate::swift_entry_addr!(obuntu_aot_arr_offset)),
                ("_$sSk5index_8offsetBy07limitedC05IndexQzSgAE_SiAEtFTq", crate::swift_entry_addr!(obuntu_aot_arr_offset_limited)),
            ],
        ),
    }
}

/// Conformance descriptors made here: descriptor → protocol key.
fn conformance_keys() -> &'static Mutex<HashMap<usize, &'static str>> {
    static M: OnceLock<Mutex<HashMap<usize, &'static str>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

#[cfg(target_arch = "x86_64")]
fn array_conformance(conf: usize, meta: usize) -> Option<usize> {
    let key = *conformance_keys().lock().unwrap().get(&conf)?;
    Some(array_wt(key, meta))
}

/// `swift_conformsToProtocol` for `Array` and its iterator.
#[cfg(target_arch = "x86_64")]
fn lookup(meta: usize, proto: usize) -> Option<usize> {
    let t = tables();
    let key = *["ST", "Sl", "SK", "Sk"].iter().find(|&&k| t.protos[k] == proto)?;
    let array = lookup_known_mangled_type("Sa")? as usize;
    let desc = crate::metadata::swift_getTypeContextDescriptor(meta as *const c_void);
    if desc.is_null() || desc != crate::metadata::swift_getTypeContextDescriptor(array as *const c_void) {
        return None;
    }
    Some(array_wt(key, meta))
}

/// `Int: Comparable` (the index conformance of `Array`), from the standard library's tables.
static INT_COMPARABLE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    if let Some(&wt) = syms.get("_$sSiSLsWP") {
        INT_COMPARABLE.store(wt, std::sync::atomic::Ordering::Release);
    }
    let t = tables();
    for p in PROTOS {
        let proto = t.protos[p.key];
        syms.insert(p.mp, proto);
        if let Some(first) = p.reqs.first() {
            syms.insert(p.tl, t.reqs[first.sym] - 8);
        }
        for r in p.reqs {
            syms.insert(r.sym, t.reqs[r.sym]);
        }
    }
    #[cfg(target_arch = "x86_64")]
    {
        for &(sym, wt, slot) in &t.thunks {
            syms.insert(sym, crate::dispatch_thunks::thunk(wt, slot));
        }
        for (sym, key) in [("_$sSayxGSTsMc", "ST"), ("_$sSayxGSlsMc", "Sl"), ("_$sSayxGSKsMc", "SK"), ("_$sSayxGSksMc", "Sk")] {
            let desc = Box::leak(Box::new([t.protos[key], 0usize])).as_ptr() as usize;
            conformance_keys().lock().unwrap().insert(desc, key);
            register_host_conformance(desc, array_conformance);
            syms.insert(sym, desc);
        }
        crate::metadata::register_host_conformance_lookup(lookup);
    }
}
