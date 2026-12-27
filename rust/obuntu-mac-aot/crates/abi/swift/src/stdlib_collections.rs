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

/// A protocol of the standard library. Its requirements are in the order of Apple's own library:
/// an app may bring that, and a table is read by position.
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
            req!("_$sST8IteratorST_StTn", AC),
            req!("_$s7ElementSTTl", AT),
            req!("_$s8IteratorSTTl", AT),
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
            req!("_$sSl5IndexSl_SLTn", AC),
            req!("_$sSl7IndicesSl_SlTn", AC),
            req!("_$sSl11SubSequenceSl_SlTn", AC),
            req!("_$s5IndexSlTl", AT),
            req!("_$s11SubSequenceSlTl", AT),
            req!("_$s7IndicesSlTl", AT),
            req!("_$sSl10startIndex0B0QzvgTq", G, "_$sSl10startIndex0B0QzvgTj", 1),
            req!("_$sSl8endIndex0B0QzvgTq", G, "_$sSl8endIndex0B0QzvgTj", 1),
            req!("_$sSly7ElementQz5IndexQzcirTq", R, "_$sSly7ElementQz5IndexQzcirTj", 3),
            req!("_$sSly11SubSequenceQzSny5IndexQzGcigTq", G, "_$sSly11SubSequenceQzSny5IndexQzGcigTj", 2),
            req!("_$sSl7indices7IndicesQzvgTq", G, "_$sSl7indices7IndicesQzvgTj", 1),
            req!("_$sSl7isEmptySbvgTq", G, "_$sSl7isEmptySbvgTj", 1),
            req!("_$sSl5countSivgTq", G, "_$sSl5countSivgTj", 1),
            req!("_$sSl30_customIndexOfEquatableElementy0B0QzSgSg0E0QzFTq", M),
            req!("_$sSl34_customLastIndexOfEquatableElementy0C0QzSgSg0F0QzFTq", M),
            req!("_$sSl5index_8offsetBy5IndexQzAD_SitFTq", M, "_$sSl5index_8offsetBy5IndexQzAD_SitFTj", 3),
            req!("_$sSl5index_8offsetBy07limitedC05IndexQzSgAE_SiAEtFTq", M, "_$sSl5index_8offsetBy07limitedC05IndexQzSgAE_SiAEtFTj", 4),
            req!("_$sSl8distance4from2toSi5IndexQz_AEtFTq", M, "_$sSl8distance4from2toSi5IndexQz_AEtFTj", 3),
            req!("_$sSl20_failEarlyRangeCheck_6boundsy5IndexQz_SnyADGtFTq", M),
            req!("_$sSl20_failEarlyRangeCheck_6boundsy5IndexQz_SNyADGtFTq", M),
            req!("_$sSl20_failEarlyRangeCheck_6boundsySny5IndexQzG_AEtFTq", M),
            req!("_$sSl5index5after5IndexQzAD_tFTq", M, "_$sSl5index5after5IndexQzAD_tFTj", 2),
            req!("_$sSl9formIndex5aftery0B0Qzz_tFTq", M, "_$sSl9formIndex5aftery0B0Qzz_tFTj", 2),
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
            req!("_$sSK7IndicesSl_SKTn", AC),
            req!("_$sSK11SubSequenceSl_SKTn", AC),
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
            req!("_$sSk7IndicesSl_SkTn", AC),
            req!("_$sSk11SubSequenceSl_SkTn", AC),
            req!("_$sSk5index_8offsetBy5IndexQzAD_SitFTq", M, "_$sSk5index_8offsetBy5IndexQzAD_SitFTj", 3),
            req!("_$sSk5index_8offsetBy07limitedC05IndexQzSgAE_SiAEtFTq", M, "_$sSk5index_8offsetBy07limitedC05IndexQzSgAE_SiAEtFTj", 4),
            req!("_$sSk8distance4from2toSi5IndexQz_AEtFTq", M, "_$sSk8distance4from2toSi5IndexQz_AEtFTj", 3),
        ],
    },
    Proto {
        key: "SM",
        name: "MutableCollection",
        mp: "_$sSMMp",
        tl: "_$sSMTL",
        assoc: &[],
        reqs: &[
            req!("_$sSMSlTb", BP),
            req!("_$sSM11SubSequenceSl_SMTn", AC),
            req!("_$sSMy7ElementQz5IndexQzcisTq", M),
            req!("_$sSMy7ElementQz5IndexQzciMTq", M),
            req!("_$sSMy11SubSequenceQzSny5IndexQzGcisTq", M),
            req!("_$sSMy11SubSequenceQzSny5IndexQzGciMTq", M),
            req!("_$sSM9partition2by5IndexQzSb7ElementQzKXE_tKFTq", M),
            req!("_$sSM6swapAtyy5IndexQz_ACtFTq", M),
            req!("_$sSM42_withUnsafeMutableBufferPointerIfSupportedyqd__Sgqd__Sry7ElementQzGzKXEKlFTq", M),
            req!("_$sSM39withContiguousMutableStorageIfAvailableyqd__Sgqd__Sry7ElementQzGzKXEKlFTq", M),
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
            req!("_$sSx6StrideSx_SLTn", AC),
            req!("_$sSx6StrideSx_s13SignedNumericTn", AC),
            req!("_$s6StrideSxTl", AT),
            req!("_$sSx8distance2to6StrideQzx_tFTq", M, "_$sSx8distance2to6StrideQzx_tFTj", 2),
            req!("_$sSx8advanced2byx6StrideQz_tFTq", M, "_$sSx8advanced2byx6StrideQz_tFTj", 2),
            req!("_$sSx5_step5after4from2bySiSg5index_x5valuetAeF_xAGt_x6StrideQztFZTq", REQ_METHOD),
        ],
    },
    Proto {
        key: "s17CustomReflectableP",
        name: "CustomReflectable",
        mp: "_$ss17CustomReflectableMp",
        tl: "_$ss17CustomReflectableTL",
        assoc: &[],
        reqs: &[req!("_$ss17CustomReflectableP12customMirrors0D0VvgTq", G, "_$ss17CustomReflectableP12customMirrors0D0VvgTj", 1)],
    },
    Proto {
        key: "s35_HasCustomAnyHashableRepresentationP",
        name: "_HasCustomAnyHashableRepresentation",
        mp: "_$ss35_HasCustomAnyHashableRepresentationMp",
        tl: "_$ss35_HasCustomAnyHashableRepresentationTL",
        assoc: &[],
        reqs: &[req!("_$ss35_HasCustomAnyHashableRepresentationP03_tobcD0s0cD0VSgyFTq", M, "_$ss35_HasCustomAnyHashableRepresentationP03_tobcD0s0cD0VSgyFTj", 1)],
    },
    Proto {
        key: "s20_SwiftNewtypeWrapperP",
        name: "_SwiftNewtypeWrapper",
        mp: "_$ss20_SwiftNewtypeWrapperMp",
        tl: "_$ss20_SwiftNewtypeWrapperTL",
        assoc: &[],
        reqs: &[
            req!("_$ss20_SwiftNewtypeWrapperPSYTb", BP),
            req!("_$ss20_SwiftNewtypeWrapperPs35_HasCustomAnyHashableRepresentationTb", BP),
        ],
    },
    Proto {
        key: "s12IdentifiableP",
        name: "Identifiable",
        mp: "_$ss12IdentifiableMp",
        tl: "_$ss12IdentifiableTL",
        assoc: &["ID"],
        reqs: &[
            req!("_$ss12IdentifiableP2IDAB_SHTn", AC),
            req!("_$s2IDs12IdentifiablePTl", AT),
            req!("_$ss12IdentifiableP2id2IDQzvgTq", G, "_$ss12IdentifiableP2id2IDQzvgTj", 1),
        ],
    },
    Proto {
        key: "s5ErrorP",
        name: "Error",
        mp: "_$ss5ErrorMp",
        tl: "_$ss5ErrorTL",
        assoc: &[],
        reqs: &[
            req!("_$ss5ErrorP7_domainSSvgTq", G),
            req!("_$ss5ErrorP5_codeSivgTq", G),
            req!("_$ss5ErrorP9_userInfoyXlSgvgTq", G),
            req!("_$ss5ErrorP19_getEmbeddedNSErroryXlSgyFTq", M),
        ],
    },
    Proto {
        key: "s23CustomStringConvertibleP",
        name: "CustomStringConvertible",
        mp: "_$ss23CustomStringConvertibleMp",
        tl: "_$ss23CustomStringConvertibleTL",
        assoc: &[],
        reqs: &[req!("_$ss23CustomStringConvertibleP11descriptionSSvgTq", G)],
    },
    Proto {
        key: "s28CustomDebugStringConvertibleP",
        name: "CustomDebugStringConvertible",
        mp: "_$ss28CustomDebugStringConvertibleMp",
        tl: "_$ss28CustomDebugStringConvertibleTL",
        assoc: &[],
        reqs: &[req!("_$ss28CustomDebugStringConvertibleP16debugDescriptionSSvgTq", G)],
    },
    Proto {
        key: "s8SendableP",
        name: "Sendable",
        mp: "_$ss8SendableMp",
        tl: "_$ss8SendableTL",
        assoc: &[],
        reqs: &[],
    },
    Proto {
        key: "Sm",
        name: "RangeReplaceableCollection",
        mp: "_$sSmMp",
        tl: "_$sSmTL",
        assoc: &[],
        reqs: &[req!("_$sSmSlTb", BP)],
    },
    Proto {
        key: "Sy",
        name: "StringProtocol",
        mp: "_$sSyMp",
        tl: "_$sSyTL",
        assoc: &["UTF8View", "UTF16View", "UnicodeScalarView"],
        reqs: &[
            req!("_$sSySKTb", BP),
            req!("_$sSySLTb", BP),
            req!("_$sSySHTb", BP),
            req!("_$sSySmTb", BP),
        ],
    },
    Proto {
        key: "Sj",
        name: "Numeric",
        mp: "_$sSjMp",
        tl: "_$sSjTL",
        assoc: &["Magnitude"],
        reqs: &[req!("_$sSjSQTb", BP), req!("_$s9MagnitudeSjTl", AT)],
    },
    Proto {
        key: "SF",
        name: "FloatingPoint",
        mp: "_$sSFMp",
        tl: "_$sSFTL",
        assoc: &["Exponent"],
        reqs: &[req!("_$sSFSLTb", BP), req!("_$sSFSxTb", BP), req!("_$s8ExponentSFTl", AT)],
    },
    Proto {
        key: "Sz",
        name: "BinaryInteger",
        mp: "_$sSzMp",
        tl: "_$sSzTL",
        assoc: &["Words"],
        reqs: &[req!("_$sSzSHTb", BP), req!("_$sSzSjTb", BP), req!("_$sSzSxTb", BP), req!("_$s5WordsSzTl", AT)],
    },
    Proto {
        key: "SZ",
        name: "SignedInteger",
        mp: "_$sSZMp",
        tl: "_$sSZTL",
        assoc: &[],
        reqs: &[req!("_$sSZSzTb", BP)],
    },
    Proto {
        key: "SU",
        name: "UnsignedInteger",
        mp: "_$sSUMp",
        tl: "_$sSUTL",
        assoc: &[],
        reqs: &[req!("_$sSUSzTb", BP)],
    },
    Proto {
        key: "SG",
        name: "RandomNumberGenerator",
        mp: "_$sSGMp",
        tl: "_$sSGTL",
        assoc: &[],
        reqs: &[req!("_$sSG4nexts6UInt64VyFTq", M, "_$sSG4nexts6UInt64VyFTj", 1)],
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
            ("_$sSl5IndexSl_SLTn", "SL"),
            ("_$sSl11SubSequenceSl_SlTn", "Sl"),
            ("_$sSl7IndicesSl_SlTn", "Sl"),
            ("_$sSk11SubSequenceSl_SkTn", "Sk"),
            ("_$sSk7IndicesSl_SkTn", "Sk"),
            ("_$sSM11SubSequenceSl_SMTn", "SM"),
            ("_$ss12IdentifiableP2IDAB_SHTn", "SH"),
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

/// Default `RandomAccessCollection.indices` when `Index: Strideable, Indices == Range<Index>,
/// Index.Stride == Int`: writes `(startIndex, endIndex)` into `f.indirect`.
extern "C" fn random_access_indices(f: &mut SwiftFrame) {
    let self_meta = f.arg(0) as usize;
    let sk_wt = f.arg(1) as usize;
    let out = f.indirect as usize;
    if self_meta < 0x1000 || sk_wt < 0x1000 || out < 0x1000 {
        return;
    }
    let t = tables();
    let bi_wt = crate::metadata::swift_getAssociatedConformanceWitness(
        sk_wt as *const c_void,
        self_meta as *const c_void,
        self_meta as *const c_void,
        (t.reqs["_$sSkSKTb"] - 8) as *const c_void,
        t.reqs["_$sSkSKTb"] as *const c_void,
    ) as usize;
    if bi_wt < 0x1000 {
        return;
    }
    let sl_wt = crate::metadata::swift_getAssociatedConformanceWitness(
        bi_wt as *const c_void,
        self_meta as *const c_void,
        self_meta as *const c_void,
        (t.reqs["_$sSKSlTb"] - 8) as *const c_void,
        t.reqs["_$sSKSlTb"] as *const c_void,
    ) as usize;
    if sl_wt < 0x1000 {
        return;
    }
    let index_meta = crate::metadata::swift_getAssociatedTypeWitness(
        0,
        sl_wt as *const c_void,
        self_meta as *const c_void,
        (t.reqs["_$sSlSTTb"] - 8) as *const c_void,
        t.reqs["_$s5IndexSlTl"] as *const c_void,
    )
    .value;
    let stride = if !index_meta.is_null() {
        metadata_stride(index_meta).max(1)
    } else {
        8
    };
    let start_fn = unsafe { *((sl_wt as *const usize).add(slot("_$sSl10startIndex0B0QzvgTq"))) };
    let end_fn = unsafe { *((sl_wt as *const usize).add(slot("_$sSl8endIndex0B0QzvgTq"))) };
    if start_fn >= 0x1000 {
        crate::swiftcc::swift_call(&crate::swiftcc::SwiftCall {
            func: start_fn as u64,
            self_: f.self_,
            indirect: out as u64,
            ints: [self_meta as u64, sl_wt as u64, 0, 0, 0, 0],
            ..Default::default()
        });
    }
    if end_fn >= 0x1000 {
        crate::swiftcc::swift_call(&crate::swiftcc::SwiftCall {
            func: end_fn as u64,
            self_: f.self_,
            indirect: (out + stride) as u64,
            ints: [self_meta as u64, sl_wt as u64, 0, 0, 0, 0],
            ..Default::default()
        });
    }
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
crate::swift_entry!(obuntu_aot_sk_indices, random_access_indices);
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
pub(crate) fn build_wt(key: &'static str, ty: usize, fill: &[(&'static str, usize)]) -> usize {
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

/// Conformance descriptors made here: descriptor → (collection kind, protocol key).
#[derive(Clone, Copy)]
enum CollKind {
    Array,
    CollectionOfOne,
    CollectionOfOneIter,
    ArraySlice,
}

fn conformance_keys() -> &'static Mutex<HashMap<usize, (CollKind, &'static str)>> {
    static M: OnceLock<Mutex<HashMap<usize, (CollKind, &'static str)>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

// --- CollectionOfOne<Element> & CollectionOfOne<Element>.Iterator ---

fn build_one_field(desc: *const c_void, key: &[usize]) -> *const c_void {
    crate::tuple_meta::host_struct_metadata(desc, key, &[key[0]])
}

fn build_one_optional_field(desc: *const c_void, key: &[usize]) -> *const c_void {
    let opt = crate::metadata::make_optional_metadata(key[0] as *const c_void) as usize;
    crate::tuple_meta::host_struct_metadata(desc, key, &[opt])
}

/// `[CollectionOfOne descriptor, CollectionOfOne.Iterator descriptor]`.
pub fn collection_of_one_descriptors() -> [u64; 2] {
    static D: OnceLock<[u64; 2]> = OnceLock::new();
    *D.get_or_init(|| {
        crate::stdlib::stdlib_types();
        let swift = crate::gtype::module_descriptor("Swift");
        let coo = crate::gtype::struct_descriptor(swift, "CollectionOfOne", 1, &[], 1, build_one_field);
        let iter = crate::gtype::struct_descriptor(coo, "Iterator", 1, &[], 1, build_one_optional_field);
        crate::metadata::register_host_generic_name("s15CollectionOfOneV", coo as *const c_void);
        [coo, iter]
    })
}

extern "C" fn coo_accessor(_request: usize, elem: usize) -> crate::metadata::MetadataResponse {
    crate::gtype::access(collection_of_one_descriptors()[0], [elem, 0, 0])
}

extern "C" fn coo_iter_accessor(_request: usize, elem: usize) -> crate::metadata::MetadataResponse {
    crate::gtype::access(collection_of_one_descriptors()[1], [elem, 0, 0])
}

/// `CollectionOfOne.init(_ element: Element)`
extern "C" fn coo_init(f: &mut SwiftFrame) {
    let src = f.arg(0);
    let elem_ty = f.arg(1);
    let dst = f.indirect;
    if crate::metadata::is_valid_user_ptr(src as usize, 1)
        && crate::metadata::is_valid_user_ptr(dst as usize, 1)
        && crate::metadata::is_valid_user_ptr(elem_ty as usize, 8)
    {
        crate::rt::init_take(elem_ty, dst, src);
    }
}

/// `CollectionOfOne.makeIterator() -> CollectionOfOne.Iterator`
extern "C" fn coo_make_iterator(f: &mut SwiftFrame) {
    let coo_meta = f.arg(0) as usize;
    let elem_ty = element_type(coo_meta) as *const c_void;
    value_copy(elem_ty, f.indirect as *mut u8, f.self_ as *const u8);
    store_tag(elem_ty, f.indirect as usize, 0);
}

/// `CollectionOfOne.Iterator.next() -> Element?`
extern "C" fn coo_iter_next(f: &mut SwiftFrame) {
    let iter_meta = f.arg(0) as usize;
    let elem_ty = element_type(iter_meta) as *const c_void;
    let opt_ty = crate::metadata::make_optional_metadata(elem_ty) as u64;
    crate::rt::init_take(opt_ty, f.indirect, f.self_);
    store_tag(elem_ty, f.self_ as usize, 1);
}

extern "C" fn coo_zero(f: &mut SwiftFrame) {
    f.ret1(0);
}

extern "C" fn coo_one(f: &mut SwiftFrame) {
    f.ret1(1);
}

extern "C" fn coo_start_index_indirect(f: &mut SwiftFrame) {
    unsafe { *(f.indirect as *mut usize) = 0 };
}

extern "C" fn coo_end_index_indirect(f: &mut SwiftFrame) {
    unsafe { *(f.indirect as *mut usize) = 1 };
}

extern "C" fn coo_indices(f: &mut SwiftFrame) {
    unsafe { *(f.indirect as *mut [usize; 2]) = [0, 1] };
}

/// `CollectionOfOne.subscript(position: Int) -> Element` (getter `cig`)
extern "C" fn coo_subscript_get(f: &mut SwiftFrame) {
    let coo_meta = f.arg(1) as usize;
    let elem_ty = element_type(coo_meta) as *const c_void;
    value_copy(elem_ty, f.indirect as *mut u8, f.self_ as *const u8);
}

/// `CollectionOfOne.subscript(position: Int)` (read coroutine `cir` / `Sl` witness)
extern "C" fn coo_subscript_read(f: &mut SwiftFrame) {
    f.ret2(read_resume as *const () as u64, f.self_);
}

extern "C" fn coo_index_after_direct(f: &mut SwiftFrame) {
    f.ret1(f.arg(0).wrapping_add(1));
}

extern "C" fn coo_index_before_direct(f: &mut SwiftFrame) {
    f.ret1(f.arg(0).wrapping_sub(1));
}

#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_coo_init, coo_init);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_coo_make_iterator, coo_make_iterator);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_coo_iter_next, coo_iter_next);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_coo_zero, coo_zero);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_coo_one, coo_one);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_coo_start_indirect, coo_start_index_indirect);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_coo_end_indirect, coo_end_index_indirect);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_coo_indices, coo_indices);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_coo_subscript_get, coo_subscript_get);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_coo_subscript_read, coo_subscript_read);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_coo_index_after_direct, coo_index_after_direct);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_coo_index_before_direct, coo_index_before_direct);

#[cfg(target_arch = "x86_64")]
fn coo_iter_wt(iter_meta: usize, element: usize) -> usize {
    build_wt("St", iter_meta, &[("_$s7ElementStTl", element), ("_$sSt4next7ElementQzSgyFTq", crate::swift_entry_addr!(obuntu_aot_coo_iter_next))])
}

#[cfg(target_arch = "x86_64")]
fn coo_wt(key: &'static str, coo_meta: usize) -> usize {
    let t = element_type(coo_meta);
    match key {
        "ST" => {
            let iter = crate::gtype::instantiate(collection_of_one_descriptors()[1], &[t as u64]) as usize;
            build_wt(
                "ST",
                coo_meta,
                &[
                    ("_$s7ElementSTTl", t),
                    ("_$s8IteratorSTTl", iter),
                    ("_$sST8IteratorST_StTn", coo_iter_wt(iter, t)),
                    ("_$sST12makeIterator0B0QzyFTq", crate::swift_entry_addr!(obuntu_aot_coo_make_iterator)),
                    ("_$sST19underestimatedCountSivgTq", crate::swift_entry_addr!(obuntu_aot_coo_one)),
                ],
            )
        }
        "Sl" => build_wt(
            "Sl",
            coo_meta,
            &[
                ("_$sSlSTTb", coo_wt("ST", coo_meta)),
                ("_$s5IndexSlTl", int_t()),
                ("_$sSl5IndexSl_SLTn", INT_COMPARABLE.load(std::sync::atomic::Ordering::Acquire)),
                ("_$s7IndicesSlTl", range_int()),
                ("_$sSl10startIndex0B0QzvgTq", crate::swift_entry_addr!(obuntu_aot_coo_start_indirect)),
                ("_$sSl8endIndex0B0QzvgTq", crate::swift_entry_addr!(obuntu_aot_coo_end_indirect)),
                ("_$sSly7ElementQz5IndexQzcirTq", crate::swift_entry_addr!(obuntu_aot_coo_subscript_read)),
                ("_$sSl7indices7IndicesQzvgTq", crate::swift_entry_addr!(obuntu_aot_coo_indices)),
                ("_$sSl7isEmptySbvgTq", crate::swift_entry_addr!(obuntu_aot_coo_zero)),
                ("_$sSl5countSivgTq", crate::swift_entry_addr!(obuntu_aot_coo_one)),
                ("_$sSl5index5after5IndexQzAD_tFTq", crate::swift_entry_addr!(obuntu_aot_arr_after)),
                ("_$sSl9formIndex5aftery0B0Qzz_tFTq", crate::swift_entry_addr!(obuntu_aot_arr_form_after)),
                ("_$sSl8distance4from2toSi5IndexQz_AEtFTq", crate::swift_entry_addr!(obuntu_aot_arr_distance)),
                ("_$sSl5index_8offsetBy5IndexQzAD_SitFTq", crate::swift_entry_addr!(obuntu_aot_arr_offset)),
                ("_$sSl5index_8offsetBy07limitedC05IndexQzSgAE_SiAEtFTq", crate::swift_entry_addr!(obuntu_aot_arr_offset_limited)),
            ],
        ),
        "SK" => build_wt(
            "SK",
            coo_meta,
            &[
                ("_$sSKSlTb", coo_wt("Sl", coo_meta)),
                ("_$sSK5index6before5IndexQzAD_tFTq", crate::swift_entry_addr!(obuntu_aot_arr_before)),
                ("_$sSK9formIndex6beforey0B0Qzz_tFTq", crate::swift_entry_addr!(obuntu_aot_arr_form_before)),
            ],
        ),
        _ => build_wt(
            "Sk",
            coo_meta,
            &[
                ("_$sSkSKTb", coo_wt("SK", coo_meta)),
                ("_$sSk8distance4from2toSi5IndexQz_AEtFTq", crate::swift_entry_addr!(obuntu_aot_arr_distance)),
                ("_$sSk5index_8offsetBy5IndexQzAD_SitFTq", crate::swift_entry_addr!(obuntu_aot_arr_offset)),
                ("_$sSk5index_8offsetBy07limitedC05IndexQzSgAE_SiAEtFTq", crate::swift_entry_addr!(obuntu_aot_arr_offset_limited)),
            ],
        ),
    }
}

// --- ArraySlice<Element> ---
// Layout: `[owner, base_of_index_0, start, end << 1 | native]` (32 bytes).

fn slice_parts(slice_ptr: usize) -> (usize, usize, usize) {
    let w = slice_ptr as *const usize;
    unsafe { (*w.add(1), *w.add(2), *w.add(3) >> 1) }
}

extern "C" fn slice_make_iterator(f: &mut SwiftFrame) {
    let src = f.self_ as *const [usize; 4];
    let s = unsafe { *src };
    unsafe {
        *(f.indirect as *mut [usize; 5]) = [s[0], s[1], s[2], s[3], s[2]];
    }
}

extern "C" fn slice_count(f: &mut SwiftFrame) {
    let (_, start, end) = slice_parts(f.self_ as usize);
    f.ret1(end.saturating_sub(start) as u64);
}

extern "C" fn slice_is_empty(f: &mut SwiftFrame) {
    let (_, start, end) = slice_parts(f.self_ as usize);
    f.ret1((start >= end) as u64);
}

extern "C" fn slice_start_index(f: &mut SwiftFrame) {
    let (_, start, _) = slice_parts(f.self_ as usize);
    unsafe { *(f.indirect as *mut usize) = start };
}

extern "C" fn slice_end_index(f: &mut SwiftFrame) {
    let (_, _, end) = slice_parts(f.self_ as usize);
    unsafe { *(f.indirect as *mut usize) = end };
}

extern "C" fn slice_indices(f: &mut SwiftFrame) {
    let (_, start, end) = slice_parts(f.self_ as usize);
    unsafe { *(f.indirect as *mut [usize; 2]) = [start, end] };
}

extern "C" fn slice_subscript_read(f: &mut SwiftFrame) {
    let i = unsafe { *(f.arg(1) as *const usize) };
    let (base, _, _) = slice_parts(f.self_ as usize);
    let stride = metadata_stride(element_type(f.arg(2) as usize) as *const c_void);
    f.ret2(read_resume as *const () as u64, (base + i * stride) as u64);
}

extern "C" fn slice_iter_next(f: &mut SwiftFrame) {
    let iter_meta = f.arg(0) as usize;
    let slice_meta = unsafe { *((iter_meta + 16) as *const usize) };
    let t = element_type(slice_meta) as *const c_void;
    let it = f.self_ as *mut usize;
    let (base, _, end) = slice_parts(it as usize);
    let pos = unsafe { *it.add(4) };
    if pos < end {
        value_copy(t, f.indirect as *mut u8, (base + pos * metadata_stride(t)) as *const u8);
        unsafe { *it.add(4) = pos + 1 };
        store_tag(t, f.indirect as usize, 0);
    } else {
        store_tag(t, f.indirect as usize, 1);
    }
}

#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_slice_make_iterator, slice_make_iterator);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_slice_count, slice_count);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_slice_is_empty, slice_is_empty);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_slice_start, slice_start_index);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_slice_end, slice_end_index);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_slice_indices, slice_indices);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_slice_read, slice_subscript_read);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_slice_iter_next, slice_iter_next);

#[cfg(target_arch = "x86_64")]
fn slice_iter_wt(iter_meta: usize, element: usize) -> usize {
    build_wt("St", iter_meta, &[("_$s7ElementStTl", element), ("_$sSt4next7ElementQzSgyFTq", crate::swift_entry_addr!(obuntu_aot_slice_iter_next))])
}

#[cfg(target_arch = "x86_64")]
fn slice_wt(key: &'static str, slice_meta: usize) -> usize {
    let t = element_type(slice_meta);
    match key {
        "ST" => {
            let iter = iterator_type(slice_meta);
            build_wt(
                "ST",
                slice_meta,
                &[
                    ("_$s7ElementSTTl", t),
                    ("_$s8IteratorSTTl", iter),
                    ("_$sST8IteratorST_StTn", slice_iter_wt(iter, t)),
                    ("_$sST12makeIterator0B0QzyFTq", crate::swift_entry_addr!(obuntu_aot_slice_make_iterator)),
                    ("_$sST19underestimatedCountSivgTq", crate::swift_entry_addr!(obuntu_aot_slice_count)),
                ],
            )
        }
        "Sl" => build_wt(
            "Sl",
            slice_meta,
            &[
                ("_$sSlSTTb", slice_wt("ST", slice_meta)),
                ("_$s5IndexSlTl", int_t()),
                ("_$sSl5IndexSl_SLTn", INT_COMPARABLE.load(std::sync::atomic::Ordering::Acquire)),
                ("_$s7IndicesSlTl", range_int()),
                ("_$sSl10startIndex0B0QzvgTq", crate::swift_entry_addr!(obuntu_aot_slice_start)),
                ("_$sSl8endIndex0B0QzvgTq", crate::swift_entry_addr!(obuntu_aot_slice_end)),
                ("_$sSly7ElementQz5IndexQzcirTq", crate::swift_entry_addr!(obuntu_aot_slice_read)),
                ("_$sSl7indices7IndicesQzvgTq", crate::swift_entry_addr!(obuntu_aot_slice_indices)),
                ("_$sSl7isEmptySbvgTq", crate::swift_entry_addr!(obuntu_aot_slice_is_empty)),
                ("_$sSl5countSivgTq", crate::swift_entry_addr!(obuntu_aot_slice_count)),
                ("_$sSl5index5after5IndexQzAD_tFTq", crate::swift_entry_addr!(obuntu_aot_arr_after)),
                ("_$sSl9formIndex5aftery0B0Qzz_tFTq", crate::swift_entry_addr!(obuntu_aot_arr_form_after)),
                ("_$sSl8distance4from2toSi5IndexQz_AEtFTq", crate::swift_entry_addr!(obuntu_aot_arr_distance)),
                ("_$sSl5index_8offsetBy5IndexQzAD_SitFTq", crate::swift_entry_addr!(obuntu_aot_arr_offset)),
                ("_$sSl5index_8offsetBy07limitedC05IndexQzSgAE_SiAEtFTq", crate::swift_entry_addr!(obuntu_aot_arr_offset_limited)),
            ],
        ),
        "SK" => build_wt(
            "SK",
            slice_meta,
            &[
                ("_$sSKSlTb", slice_wt("Sl", slice_meta)),
                ("_$sSK5index6before5IndexQzAD_tFTq", crate::swift_entry_addr!(obuntu_aot_arr_before)),
                ("_$sSK9formIndex6beforey0B0Qzz_tFTq", crate::swift_entry_addr!(obuntu_aot_arr_form_before)),
            ],
        ),
        _ => build_wt(
            "Sk",
            slice_meta,
            &[
                ("_$sSkSKTb", slice_wt("SK", slice_meta)),
                ("_$sSk8distance4from2toSi5IndexQz_AEtFTq", crate::swift_entry_addr!(obuntu_aot_arr_distance)),
                ("_$sSk5index_8offsetBy5IndexQzAD_SitFTq", crate::swift_entry_addr!(obuntu_aot_arr_offset)),
                ("_$sSk5index_8offsetBy07limitedC05IndexQzSgAE_SiAEtFTq", crate::swift_entry_addr!(obuntu_aot_arr_offset_limited)),
            ],
        ),
    }
}

#[cfg(target_arch = "x86_64")]
fn collection_conformance(conf: usize, meta: usize) -> Option<usize> {
    let (kind, key) = *conformance_keys().lock().unwrap().get(&conf)?;
    Some(match kind {
        CollKind::Array => array_wt(key, meta),
        CollKind::CollectionOfOne => coo_wt(key, meta),
        CollKind::CollectionOfOneIter => coo_iter_wt(meta, element_type(meta)),
        CollKind::ArraySlice => slice_wt(key, meta),
    })
}

/// `swift_conformsToProtocol` for `Array`, `ContiguousArray`, `ArraySlice`, and `CollectionOfOne`.
#[cfg(target_arch = "x86_64")]
fn lookup(meta: usize, proto: usize) -> Option<usize> {
    let t = tables();
    let desc = crate::metadata::swift_getTypeContextDescriptor(meta as *const c_void);
    if desc.is_null() {
        return None;
    }
    let [coo_desc, coo_iter_desc] = collection_of_one_descriptors();
    if proto == t.protos["St"] && desc as u64 == coo_iter_desc {
        return Some(coo_iter_wt(meta, element_type(meta)));
    }
    let key = *["ST", "Sl", "SK", "Sk"].iter().find(|&&k| t.protos[k] == proto)?;
    if desc as u64 == coo_desc {
        return Some(coo_wt(key, meta));
    }
    if desc == crate::array_ext::contiguous_array_desc() {
        return Some(array_wt(key, meta));
    }
    if desc == crate::array_ext::array_slice_desc() {
        return Some(slice_wt(key, meta));
    }
    let array = lookup_known_mangled_type("Sa")? as usize;
    if desc == crate::metadata::swift_getTypeContextDescriptor(array as *const c_void) {
        return Some(array_wt(key, meta));
    }
    None
}

/// `Int: Comparable` (the index conformance of `Array`), from the standard library's tables.
static INT_COMPARABLE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

pub(crate) fn int_comparable_wt() -> usize {
    INT_COMPARABLE.load(std::sync::atomic::Ordering::Acquire)
}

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
    let [coo_desc, coo_iter_desc] = collection_of_one_descriptors();
    syms.insert("_$ss15CollectionOfOneVMn", coo_desc as usize);
    syms.insert("_$ss15CollectionOfOneVMa", coo_accessor as *const () as usize);
    syms.insert("_$ss15CollectionOfOneV8IteratorVMn", coo_iter_desc as usize);
    syms.insert("_$ss15CollectionOfOneV8IteratorVMa", coo_iter_accessor as *const () as usize);
    #[cfg(target_arch = "x86_64")]
    {
        for &(sym, wt, slot) in &t.thunks {
            syms.insert(sym, crate::dispatch_thunks::thunk(wt, slot));
        }
        syms.insert(
            "_$sSksSx5IndexRpzSnyABG7IndicesRtzSiAA_6StrideRTzrlE7indicesACvg",
            crate::swift_entry_addr!(obuntu_aot_sk_indices),
        );
        syms.extend([
            ("_$ss15CollectionOfOneVyAByxGxcfC", crate::swift_entry_addr!(obuntu_aot_coo_init)),
            ("_$ss15CollectionOfOneV8IteratorV4nextxSgyF", crate::swift_entry_addr!(obuntu_aot_coo_iter_next)),
            ("_$ss15CollectionOfOneV10startIndexSivg", crate::swift_entry_addr!(obuntu_aot_coo_zero)),
            ("_$ss15CollectionOfOneV8endIndexSivg", crate::swift_entry_addr!(obuntu_aot_coo_one)),
            ("_$ss15CollectionOfOneV5countSivg", crate::swift_entry_addr!(obuntu_aot_coo_one)),
            ("_$ss15CollectionOfOneVyxSicig", crate::swift_entry_addr!(obuntu_aot_coo_subscript_get)),
            ("_$ss15CollectionOfOneVyxSicir", crate::swift_entry_addr!(obuntu_aot_coo_subscript_read)),
            ("_$ss15CollectionOfOneV5index5afterS2i_tF", crate::swift_entry_addr!(obuntu_aot_coo_index_after_direct)),
            ("_$ss15CollectionOfOneV5index6beforeS2i_tF", crate::swift_entry_addr!(obuntu_aot_coo_index_before_direct)),
        ]);
        let confs: &[(&'static str, CollKind, &'static str)] = &[
            ("_$sSayxGSTsMc", CollKind::Array, "ST"),
            ("_$sSayxGSlsMc", CollKind::Array, "Sl"),
            ("_$sSayxGSKsMc", CollKind::Array, "SK"),
            ("_$sSayxGSksMc", CollKind::Array, "Sk"),
            ("_$ss15ContiguousArrayVyxGSTsMc", CollKind::Array, "ST"),
            ("_$ss15ContiguousArrayVyxGSlsMc", CollKind::Array, "Sl"),
            ("_$ss15ContiguousArrayVyxGSKsMc", CollKind::Array, "SK"),
            ("_$ss15ContiguousArrayVyxGSksMc", CollKind::Array, "Sk"),
            ("_$ss10ArraySliceVyxGSTsMc", CollKind::ArraySlice, "ST"),
            ("_$ss10ArraySliceVyxGSlsMc", CollKind::ArraySlice, "Sl"),
            ("_$ss10ArraySliceVyxGSKsMc", CollKind::ArraySlice, "SK"),
            ("_$ss10ArraySliceVyxGSksMc", CollKind::ArraySlice, "Sk"),
            ("_$ss15CollectionOfOneVyxGSTsMc", CollKind::CollectionOfOne, "ST"),
            ("_$ss15CollectionOfOneVyxGSlsMc", CollKind::CollectionOfOne, "Sl"),
            ("_$ss15CollectionOfOneVyxGSKsMc", CollKind::CollectionOfOne, "SK"),
            ("_$ss15CollectionOfOneVyxGSksMc", CollKind::CollectionOfOne, "Sk"),
            ("_$ss15CollectionOfOneV8IteratorVyx_GStsMc", CollKind::CollectionOfOneIter, "St"),
        ];
        for &(sym, kind, key) in confs {
            let desc = Box::leak(Box::new([t.protos[key], 0usize])).as_ptr() as usize;
            conformance_keys().lock().unwrap().insert(desc, (kind, key));
            register_host_conformance(desc, collection_conformance);
            syms.insert(sym, desc);
        }
        crate::metadata::register_host_conformance_lookup(lookup);
    }
}

#[cfg(all(test, target_arch = "x86_64"))]
mod tests {
    use super::*;
    use crate::combine::tests::symbols;
    use crate::rt::call;

    #[test]
    fn collection_of_one_metadata_init_subscript_and_iteration_work() {
        let syms = symbols();
        let int_ty = int_t() as u64;
        let coo_meta = coo_accessor(0, int_ty as usize).value as u64;
        assert_ne!(coo_meta, 0);
        assert_eq!(element_type(coo_meta as usize), int_ty as usize);

        // init(_:) moves Int into CollectionOfOne<Int>
        let mut elem: u64 = 42;
        let mut coo: u64 = 0;
        call(
            syms["_$ss15CollectionOfOneVyAByxGxcfC"] as u64,
            0,
            &mut coo as *mut u64 as u64,
            &[&mut elem as *mut u64 as u64, int_ty],
        );
        assert_eq!(coo, 42);

        // direct count / startIndex / endIndex / subscript
        assert_eq!(call(syms["_$ss15CollectionOfOneV5countSivg"] as u64, &coo as *const u64 as u64, 0, &[]).ints[0], 1);
        assert_eq!(call(syms["_$ss15CollectionOfOneV10startIndexSivg"] as u64, &coo as *const u64 as u64, 0, &[]).ints[0], 0);
        assert_eq!(call(syms["_$ss15CollectionOfOneV8endIndexSivg"] as u64, &coo as *const u64 as u64, 0, &[]).ints[0], 1);
        let mut got: u64 = 0;
        call(
            syms["_$ss15CollectionOfOneVyxSicig"] as u64,
            &coo as *const u64 as u64,
            &mut got as *mut u64 as u64,
            &[0, coo_meta],
        );
        assert_eq!(got, 42);

        // Sequence conformance -> makeIterator -> next yields .some(42), then .none
        let seq_wt = crate::metadata::swift_conformsToProtocol(coo_meta as *const c_void, protocol("ST") as *const c_void);
        assert!(!seq_wt.is_null());
        let mut iter_buf = [0u8; 16];
        let make_iter_fn = crate::rt::rd64(seq_wt as u64 + 8 * slot("_$sST12makeIterator0B0QzyFTq") as u64);
        call(make_iter_fn, &coo as *const u64 as u64, iter_buf.as_mut_ptr() as u64, &[coo_meta, seq_wt as u64]);

        let iter_meta = coo_iter_accessor(0, int_ty as usize).value as u64;
        let iter_wt = crate::metadata::swift_conformsToProtocol(iter_meta as *const c_void, protocol("St") as *const c_void);
        assert!(!iter_wt.is_null());

        let mut opt1 = [0u8; 16];
        call(
            syms["_$ss15CollectionOfOneV8IteratorV4nextxSgyF"] as u64,
            iter_buf.as_mut_ptr() as u64,
            opt1.as_mut_ptr() as u64,
            &[iter_meta],
        );
        assert_eq!(u64::from_ne_bytes(opt1[0..8].try_into().unwrap()), 42);
        assert_eq!(opt1[8], 0); // .some

        let mut opt2 = [0u8; 16];
        call(
            syms["_$ss15CollectionOfOneV8IteratorV4nextxSgyF"] as u64,
            iter_buf.as_mut_ptr() as u64,
            opt2.as_mut_ptr() as u64,
            &[iter_meta],
        );
        assert_eq!(opt2[8], 1); // .none
    }
}
