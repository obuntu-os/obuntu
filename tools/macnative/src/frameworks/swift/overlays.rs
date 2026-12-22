//! Swift overlay libraries:
//! - `libswiftFoundation`: real bridging (`String <-> NSString`, `Array <-> NSArray`,
//!   `Dictionary <-> NSDictionary`, `Set <-> NSSet`, `Data <-> NSData`,
//!   `URL <-> NSURL`, `Date <-> NSDate`, `UUID <-> NSUUID`, `NSError <-> Error`,
//!   `NSNumber <-> Int/Double/Bool`), `URL`, `Data`, `Date`, `UUID`, `Locale`,
//!   `CharacterSet`, `JSONEncoder`, `JSONDecoder`.
//! - `libswiftDispatch`: `DispatchQueue`, `DispatchTime`, `DispatchQoS`,
//!   `DispatchWorkItem`, `DispatchSemaphore` on top of `frameworks::dispatch`.
//! - `libswiftObjectiveC`: `ObjCBool`, `Selector`, `NSObject` Equatable/Hashable/CVarArg.
//! - `libswiftDarwin` / `libswiftos`: `os.Logger`, `OSLog`, `os_log`, `os_signpost`, `OSSignpostID`.
//! - `libswiftCoreFoundation`: `_CFObject` Equatable/Hashable via `CFEqual`/`CFHash`.
//! - `libswiftCoreGraphics`: `CGMutablePath` / `CGColor` Swift extensions.

#![allow(non_snake_case, dead_code)]

use super::abi::{self, rd32, rd64, rd8, wr32, wr64, wr8};
use super::{conformance, errors, generic, heap, interop, metadata, stdlib};
use crate::frameworks::corefoundation::cf::bridge;
use crate::frameworks::{dispatch, objc};
use std::ffi::c_void;
use std::sync::OnceLock;

// ---------------------------------------------------------------- Foundation value types (16-byte / 8-byte Darwin layouts)
//
// `Data` is 16 bytes on Darwin x86_64: we represent it as `{ _nsdata: u64, _flags: u64 }`
// backed by a real CFData/NSData object (retained/released through its VWT).
// `URL`, `Locale`, `CharacterSet` are 8-byte wrappers around `NSURL`/`NSLocale`/`NSCharacterSet`.
// `Date` is 8 bytes (`f64` timeIntervalSinceReferenceDate).
// `UUID` is 16 bytes (raw 16-byte RFC 4122 UUID).

extern "C" fn vw_objc_wrap_destroy(p: u64, _md: u64) {
    interop::objc_release(rd64(p));
}
extern "C" fn vw_objc_wrap_init_copy(d: u64, s: u64, _md: u64) -> u64 {
    let o = rd64(s);
    interop::objc_retain(o);
    wr64(d, o);
    d
}
extern "C" fn vw_objc_wrap_assign_copy(d: u64, s: u64, _md: u64) -> u64 {
    let n = rd64(s);
    interop::objc_retain(n);
    let o = rd64(d);
    wr64(d, n);
    interop::objc_release(o);
    d
}
extern "C" fn vw_objc_wrap_take(d: u64, s: u64, _md: u64) -> u64 {
    wr64(d, rd64(s));
    d
}
extern "C" fn vw_objc_wrap_assign_take(d: u64, s: u64, _md: u64) -> u64 {
    let o = rd64(d);
    wr64(d, rd64(s));
    interop::objc_release(o);
    d
}

fn is_legacy_nsdata_word(w0: u64, w1: u64) -> bool {
    w1 == 0
        && w0 >= 0x10000
        && w0 < 0x0000_7fff_ffff_0000
        && (w0 & 7) == 0
        && crate::frameworks::corefoundation::cf::type_id(w0 as *const c_void)
            == crate::frameworks::corefoundation::cf::TYPE_DATA as usize
}

/// `Optional<Data>.none`: all spare bits of the second word set. x86_64 code tests
/// `w1 >> 56 > 0xfe`, arm64 code `w1 >> 60 > 0xe`.
pub const DATA_NIL: (u64, u64) = (0, 0xff00_0000_0000_0000);
/// `Data._Representation.empty`
const DATA_EMPTY: (u64, u64) = (0, 0xc000_0000_0000_0000);

/// `Data?` from an `NSData *` (nil for null).
pub fn opt_data_from_ns(ns: u64) -> (u64, u64) {
    if ns == 0 { DATA_NIL } else { data_from_bytes(&ns_data_bytes(ns)) }
}

pub fn ns_data_bytes(ns: u64) -> Vec<u8> {
    let len = unsafe { objc::msg_send(ns, "length", &[]) } as usize;
    let ptr = unsafe { objc::msg_send(ns, "bytes", &[]) };
    if len == 0 || ptr == 0 { Vec::new() } else { unsafe { std::slice::from_raw_parts(ptr as *const u8, len) }.to_vec() }
}

/// Retain a 16-byte Darwin Swift 5 `Foundation.Data._Representation` value (or legacy `{nsdata, 0}`).
pub fn data_retain_words(w0: u64, w1: u64) {
    let tag = w1 >> 62;
    match tag {
        1 => {
            // InlineSlice: storage in w1 & 0x3fff_ffff_ffff_ffff
            let st = w1 & 0x3fff_ffff_ffff_ffff;
            if st >= 0x10000 {
                heap::swift_retain(st);
            }
        }
        2 => {
            // LargeSlice: range box in w0, storage in w1 & 0x3fff_ffff_ffff_ffff
            if w0 >= 0x10000 {
                heap::swift_retain(w0);
            }
            let st = w1 & 0x3fff_ffff_ffff_ffff;
            if st >= 0x10000 {
                heap::swift_retain(st);
            }
        }
        0 => {
            if is_legacy_nsdata_word(w0, w1) {
                interop::objc_retain(w0);
            }
        }
        _ => {}
    }
}

/// Release a 16-byte Darwin Swift 5 `Foundation.Data._Representation` value (or legacy `{nsdata, 0}`).
pub fn data_release_words(w0: u64, w1: u64) {
    let tag = w1 >> 62;
    match tag {
        1 => {
            let st = w1 & 0x3fff_ffff_ffff_ffff;
            if st >= 0x10000 {
                heap::swift_release(st);
            }
        }
        2 => {
            if w0 >= 0x10000 {
                heap::swift_release(w0);
            }
            let st = w1 & 0x3fff_ffff_ffff_ffff;
            if st >= 0x10000 {
                heap::swift_release(st);
            }
        }
        0 => {
            if is_legacy_nsdata_word(w0, w1) {
                interop::objc_release(w0);
            }
        }
        _ => {}
    }
}

/// Extract the raw bytes of a 16-byte Darwin Swift 5 `Foundation.Data` value (or legacy `{nsdata, 0}`).
pub fn data_words_to_vec(w0: u64, w1: u64) -> Vec<u8> {
    let tag = w1 >> 62;
    match tag {
        1 => {
            // InlineSlice: w0 = start:u32 | (end:u32 << 32), w1 = storage | (1 << 62)
            let st = w1 & 0x3fff_ffff_ffff_ffff;
            if st >= 0x10000 && st < 0x0000_7fff_ffff_0000 && (st & 7) == 0 {
                let bptr = rd64(st + 16);
                let blen = rd64(st + 24) as usize;
                let boff = rd64(st + 40) as usize;
                let start = (w0 & 0xffff_ffff) as usize;
                let end = (w0 >> 32) as usize;
                if bptr >= 0x10000 && blen > 0 {
                    let lo = start.saturating_sub(boff).min(blen);
                    let hi = if end >= start { end.saturating_sub(boff).min(blen) } else { blen };
                    if hi > lo {
                        return unsafe { std::slice::from_raw_parts((bptr + lo as u64) as *const u8, hi - lo) }.to_vec();
                    }
                }
            }
            Vec::new()
        }
        2 => {
            // LargeSlice: w0 = RangeReference (offset 16 = lowerBound, 24 = upperBound), w1 = storage | (2 << 62)
            let st = w1 & 0x3fff_ffff_ffff_ffff;
            if st >= 0x10000 && st < 0x0000_7fff_ffff_0000 && (st & 7) == 0 {
                let bptr = rd64(st + 16);
                let blen = rd64(st + 24) as usize;
                let boff = rd64(st + 40) as usize;
                let (start, end) = if w0 >= 0x10000 && w0 < 0x0000_7fff_ffff_0000 && (w0 & 7) == 0 {
                    (rd64(w0 + 16) as usize, rd64(w0 + 24) as usize)
                } else {
                    (boff, boff + blen)
                };
                if bptr >= 0x10000 && blen > 0 {
                    let lo = start.saturating_sub(boff).min(blen);
                    let hi = if end >= start { end.saturating_sub(boff).min(blen) } else { blen };
                    if hi > lo {
                        return unsafe { std::slice::from_raw_parts((bptr + lo as u64) as *const u8, hi - lo) }.to_vec();
                    }
                }
            }
            Vec::new()
        }
        0 => {
            if w0 == 0 && w1 == 0 {
                return Vec::new();
            }
            if is_legacy_nsdata_word(w0, w1) {
                let len = (unsafe { objc::msg_send(w0, "length", &[]) }) as usize;
                let ptr = unsafe { objc::msg_send(w0, "bytes", &[]) };
                if ptr != 0 && len > 0 && len < (256 << 20) {
                    return unsafe { std::slice::from_raw_parts(ptr as *const u8, len) }.to_vec();
                }
                return Vec::new();
            }
            // InlineData: 14 bytes of storage, then the length
            let mut raw = [0u8; 16];
            raw[0..8].copy_from_slice(&w0.to_le_bytes());
            raw[8..16].copy_from_slice(&w1.to_le_bytes());
            let len = (raw[14] as usize).min(14);
            raw[..len].to_vec()
        }
        // `.empty` (and nil)
        _ => Vec::new(),
    }
}

/// Construct a real Darwin Swift 5 `Foundation.Data._Representation`: `.empty`, `.inline` up to
/// 14 bytes, `.slice` while the range fits 32-bit bounds, `.large` beyond.
pub fn data_from_bytes(bytes: &[u8]) -> (u64, u64) {
    if bytes.is_empty() {
        return DATA_EMPTY;
    }
    let len = bytes.len();
    if len <= 14 {
        let mut raw = [0u8; 16];
        raw[..len].copy_from_slice(bytes);
        raw[14] = len as u8;
        return (u64::from_le_bytes(raw[..8].try_into().unwrap()), u64::from_le_bytes(raw[8..].try_into().unwrap()));
    }
    let obj = heap::swift_allocObject(ma_data_storage(0).value, 72, 7);
    ds_init_common(obj, bytes.as_ptr() as u64, len, len, true, 0, 0, 0);
    if len >= i32::MAX as usize {
        // RangeReference { lowerBound, upperBound }
        let range = heap::swift_allocObject(ma_data_range_reference(0).value, 32, 7);
        wr64(range + 16, 0);
        wr64(range + 24, len as u64);
        return (range, obj | (2u64 << 62));
    }
    let w0 = (len as u64) << 32;
    let w1 = obj | (1u64 << 62);
    (w0, w1)
}

/// Bridge a 16-byte `Foundation.Data` value to a retained `NSData`.
pub fn data_words_to_nsdata(w0: u64, w1: u64) -> u64 {
    if is_legacy_nsdata_word(w0, w1) {
        return interop::objc_retain(w0);
    }
    let bytes = data_words_to_vec(w0, w1);
    bridge::data_new(&bytes, false) as u64
}

extern "C" fn vw_data_destroy(p: u64, _md: u64) {
    data_release_words(rd64(p), rd64(p + 8));
}
extern "C" fn vw_data_init_copy(d: u64, s: u64, _md: u64) -> u64 {
    let (w0, w1) = (rd64(s), rd64(s + 8));
    data_retain_words(w0, w1);
    wr64(d, w0);
    wr64(d + 8, w1);
    d
}
extern "C" fn vw_data_assign_copy(d: u64, s: u64, _md: u64) -> u64 {
    let (n0, n1) = (rd64(s), rd64(s + 8));
    data_retain_words(n0, n1);
    let (o0, o1) = (rd64(d), rd64(d + 8));
    wr64(d, n0);
    wr64(d + 8, n1);
    data_release_words(o0, o1);
    d
}
extern "C" fn vw_data_take(d: u64, s: u64, _md: u64) -> u64 {
    wr64(d, rd64(s));
    wr64(d + 8, rd64(s + 8));
    d
}
extern "C" fn vw_data_assign_take(d: u64, s: u64, _md: u64) -> u64 {
    let (o0, o1) = (rd64(d), rd64(d + 8));
    wr64(d, rd64(s));
    wr64(d + 8, rd64(s + 8));
    data_release_words(o0, o1);
    d
}

fn data_vwt() -> u64 {
    static V: OnceLock<u64> = OnceLock::new();
    *V.get_or_init(|| {
        metadata::make_vwt(metadata::VwtSpec {
            copy: vw_data_init_copy as usize as u64,
            destroy: vw_data_destroy as usize as u64,
            assign_copy: vw_data_assign_copy as usize as u64,
            take: vw_data_take as usize as u64,
            assign_take: vw_data_assign_take as usize as u64,
            get_tag: metadata::vwt_of(metadata::any_object_metadata()), // replaced below
            store_tag: 0,
            size: 16,
            align_mask: 7,
            flags_extra: metadata::F_NON_POD,
            xi: 0,
        })
    })
}

fn make_data_vwt() -> u64 {
    static V: OnceLock<u64> = OnceLock::new();
    *V.get_or_init(|| {
        let pod16 = metadata::pod_spec(16, 7);
        metadata::make_vwt(metadata::VwtSpec {
            copy: vw_data_init_copy as usize as u64,
            destroy: vw_data_destroy as usize as u64,
            assign_copy: vw_data_assign_copy as usize as u64,
            take: vw_data_take as usize as u64,
            assign_take: vw_data_assign_take as usize as u64,
            get_tag: pod16.get_tag,
            store_tag: pod16.store_tag,
            size: 16,
            align_mask: 7,
            flags_extra: metadata::F_NON_POD,
            xi: 0,
        })
    })
}

fn make_objc_ref_vwt() -> u64 {
    metadata::builtins().unknown
}

fn t_data() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_value_type("Foundation", "Data", false, make_data_vwt()))
}
fn t_url() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_value_type("Foundation", "URL", false, make_objc_ref_vwt()))
}
fn t_date() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_value_type("Foundation", "Date", false, metadata::builtins().f64))
}
fn t_uuid() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_value_type("Foundation", "UUID", false, metadata::builtins().i128))
}
fn t_locale() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_value_type("Foundation", "Locale", false, make_objc_ref_vwt()))
}
fn t_charset() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_value_type("Foundation", "CharacterSet", false, make_objc_ref_vwt()))
}
fn t_str_encoding() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_value_type("Foundation", "String.Encoding", false, metadata::builtins().i64))
}
fn make_swift_class_type(mod_name: &str, cls_name: &str) -> (u64, u64) {
    let m = stdlib::module_desc(mod_name);
    let d = super::arena::alloc(52, 8);
    wr32(d, super::desc::CK_CLASS | 0x40);
    super::arena::set_rel(d + 4, m);
    super::arena::set_rel(d + 8, super::arena::cstr(cls_name));
    wr32(d + 24, 2);
    wr32(d + 28, 13);
    super::sections::register_type_descriptor(d);

    let full = super::arena::alloc(16 + 104, 16);
    wr64(full, crate::entry_addr!(obuntu_nw_monitor_destroy));
    wr64(full + 8, metadata::builtins().native);
    let md = full + 16;
    wr64(md, interop::swift_object_metaclass());
    wr64(md + 8, interop::swift_object_class());
    wr64(md + 32, 2);
    wr32(md + 40, metadata::CF_USES_SWIFT_REFCOUNTING);
    wr32(md + 48, 64);
    abi::wr16(md + 52, 7);
    wr32(md + 56, 104);
    wr32(md + 60, 16);
    wr64(md + 64, d);
    super::generic::register_descriptor_metadata(d, md);
    (d, md)
}

fn t_json_encoder() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| make_swift_class_type("Foundation", "JSONEncoder"))
}
fn t_json_decoder() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| make_swift_class_type("Foundation", "JSONDecoder"))
}
fn t_plist_encoder() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| make_swift_class_type("Foundation", "PropertyListEncoder"))
}
fn t_plist_decoder() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| make_swift_class_type("Foundation", "PropertyListDecoder"))
}

pub fn md_json_encoder() -> u64 { t_json_encoder().1 }
pub fn md_json_decoder() -> u64 { t_json_decoder().1 }
pub fn md_plist_encoder() -> u64 { t_plist_encoder().1 }
pub fn md_plist_decoder() -> u64 { t_plist_decoder().1 }

pub fn md_data() -> u64 { t_data().1 }
pub fn desc_data() -> u64 { t_data().0 }
pub fn md_url() -> u64 { t_url().1 }
pub fn desc_url() -> u64 { t_url().0 }
pub fn md_date() -> u64 { t_date().1 }
pub fn desc_date() -> u64 { t_date().0 }
pub fn md_uuid() -> u64 { t_uuid().1 }
pub fn desc_uuid() -> u64 { t_uuid().0 }
pub fn md_locale() -> u64 { t_locale().1 }
pub fn desc_locale() -> u64 { t_locale().0 }
pub fn md_charset() -> u64 { t_charset().1 }
pub fn desc_charset() -> u64 { t_charset().0 }

// ---------------------------------------------------------------- Value <-> Objective-C dynamic bridging (used by cast.rs & Foundation overlay)

/// Bridge a Swift value `(src, src_ty)` into a newly retained Objective-C object.
pub fn bridge_value_to_objc(src: u64, src_ty: u64) -> Option<u64> {
    if src == 0 || src_ty == 0 {
        return None;
    }
    if src_ty == stdlib::md_string() || src_ty == stdlib::md_character() {
        let s = stdlib::string_to_rust(rd64(src), rd64(src + 8));
        return Some(bridge::str_new(&s, false) as u64);
    }
    if let Some((bits, signed)) = super::protocols::integer(src_ty) {
        // NSNumber remembers which C type it was made from
        let sel = match (bits, signed) {
            (8, true) => "numberWithChar:",
            (16, true) => "numberWithShort:",
            (32, true) => "numberWithInt:",
            (_, true) => "numberWithLongLong:",
            (8, false) => "numberWithUnsignedChar:",
            (16, false) => "numberWithUnsignedShort:",
            (32, false) => "numberWithUnsignedInt:",
            _ => "numberWithUnsignedLongLong:",
        };
        let v = super::protocols::load_int(src, bits / 8, signed) as u64;
        let n = unsafe { objc::msg_send(objc::class_by_name("NSNumber"), sel, &[v]) };
        return Some(interop::objc_retain(n));
    }
    if src_ty == stdlib::md_bool() {
        let v = (rd8(src) != 0) as u64;
        let cls = objc::class_by_name("NSNumber");
        let n = unsafe { objc::msg_send(cls, "numberWithBool:", &[v]) };
        return Some(interop::objc_retain(n));
    }
    if src_ty == stdlib::md_double() || src_ty == stdlib::md_cgfloat() {
        let v = f64::from_bits(rd64(src));
        let n = bridge::num_f64(v) as u64;
        return Some(n);
    }
    if src_ty == stdlib::md_float() {
        let v = f32::from_bits(rd32(src)) as f64;
        let n = bridge::num_f64(v) as u64;
        return Some(n);
    }
    if src_ty == md_data() {
        return Some(data_words_to_nsdata(rd64(src), rd64(src + 8)));
    }
    if src_ty == md_url() || src_ty == md_locale() || src_ty == md_charset() {
        let ns = rd64(src);
        if ns != 0 {
            return Some(interop::objc_retain(ns));
        }
        return None;
    }
    if src_ty == md_date() {
        let ti = f64::from_bits(rd64(src));
        return Some(bridge::date_new(ti) as u64);
    }
    if src_ty == md_uuid() {
        let bytes = unsafe { std::slice::from_raw_parts(src as *const u8, 16) };
        let s = format_uuid(bytes);
        let ns_str = bridge::str_new(&s, false) as u64;
        let cls = objc::class_by_name("NSUUID");
        let alloc = unsafe { objc::msg_send(cls, "alloc", &[]) };
        let u = unsafe { objc::msg_send(alloc, "initWithUUIDString:", &[ns_str]) };
        interop::objc_release(ns_str);
        return Some(u);
    }
    let td = generic::descriptor_of(src_ty);
    if td == stdlib::desc_array() {
        let elem_ty = rd64(generic::generic_args_ptr(src_ty));
        let storage = rd64(src);
        return Some(bridge_array_to_nsarray(storage, elem_ty));
    }
    if td == stdlib::desc_dictionary() {
        let ga = generic::generic_args_ptr(src_ty);
        let (kty, vty) = (rd64(ga), rd64(ga + 8));
        let storage = rd64(src);
        return Some(bridge_dict_to_nsdict(storage, kty, vty));
    }
    if td == stdlib::desc_set() {
        let elem_ty = rd64(generic::generic_args_ptr(src_ty));
        let storage = rd64(src);
        return Some(bridge_set_to_nsset(storage, elem_ty));
    }
    if matches!(metadata::kind(src_ty), metadata::K_CLASS | metadata::K_OBJC_WRAPPER) {
        let obj = rd64(src);
        if obj != 0 {
            return Some(heap::swift_unknownObjectRetain(obj));
        }
    }
    None
}

/// Bridge an Objective-C object into a Swift value buffer `(dst, dst_ty)`.
pub fn bridge_objc_to_value(obj: u64, dst: u64, dst_ty: u64) -> bool {
    if obj == 0 || dst == 0 || dst_ty == 0 {
        return false;
    }
    if let Some(done) = super::swift_value::object_to_value(obj, dst, dst_ty) {
        return done;
    }
    let cls = objc::object_get_class(obj);
    if dst_ty == stdlib::md_string() {
        let ns_str = objc::class_by_name("NSString");
        if ns_str != 0 && interop::is_subclass_of(cls, ns_str) {
            let text = nsstring_to_rust(obj);
            let (w0, w1) = stdlib::rust_to_string(&text);
            wr64(dst, w0);
            wr64(dst + 8, w1);
            return true;
        }
        return false;
    }
    if dst_ty == md_data() {
        let ns_data = objc::class_by_name("NSData");
        if ns_data != 0 && interop::is_subclass_of(cls, ns_data) {
            let len = (unsafe { objc::msg_send(obj, "length", &[]) }) as usize;
            let ptr = unsafe { objc::msg_send(obj, "bytes", &[]) };
            let slice = if ptr != 0 && len > 0 && len < (256 << 20) {
                unsafe { std::slice::from_raw_parts(ptr as *const u8, len) }
            } else {
                &[]
            };
            let (w0, w1) = data_from_bytes(slice);
            wr64(dst, w0);
            wr64(dst + 8, w1);
            return true;
        }
        return false;
    }
    if dst_ty == md_url() {
        let ns_url = objc::class_by_name("NSURL");
        if ns_url != 0 && interop::is_subclass_of(cls, ns_url) {
            wr64(dst, interop::objc_retain(obj));
            return true;
        }
        return false;
    }
    if dst_ty == md_date() {
        let ns_date = objc::class_by_name("NSDate");
        if ns_date != 0 && interop::is_subclass_of(cls, ns_date) {
            let ti = bridge::date_abs(obj as *const c_void);
            wr64(dst, ti.to_bits());
            return true;
        }
        return false;
    }
    let ns_num = objc::class_by_name("NSNumber");
    if ns_num != 0 && interop::is_subclass_of(cls, ns_num) {
        if let Some((bits, signed)) = super::protocols::integer(dst_ty) {
            // only exactly representable numbers convert
            let v = if signed {
                (unsafe { objc::msg_send(obj, "longLongValue", &[]) }) as i64 as i128
            } else {
                (unsafe { objc::msg_send(obj, "unsignedLongLongValue", &[]) }) as i128
            };
            let mut probe = 0u64;
            if super::protocols::store_int(&mut probe as *mut u64 as u64, v, bits / 8, signed) {
                return false;
            }
            if bridge::num_as_f64(obj as *const c_void).map(|d| d.fract() != 0.0).unwrap_or(false) {
                return false;
            }
            super::protocols::store_int(dst, v, bits / 8, signed);
            return true;
        }
        if dst_ty == stdlib::md_bool() {
            let v = unsafe { objc::msg_send(obj, "boolValue", &[]) } as u8;
            wr8(dst, (v != 0) as u8);
            return true;
        }
        if dst_ty == stdlib::md_double() || dst_ty == stdlib::md_cgfloat() {
            let v = bridge::num_as_f64(obj as *const c_void).unwrap_or(0.0);
            wr64(dst, v.to_bits());
            return true;
        }
        if dst_ty == stdlib::md_float() {
            let v = bridge::num_as_f64(obj as *const c_void).unwrap_or(0.0) as f32;
            wr32(dst, v.to_bits());
            return true;
        }
    }
    let td = generic::descriptor_of(dst_ty);
    if td == stdlib::desc_array() {
        let ns_arr = objc::class_by_name("NSArray");
        if ns_arr != 0 && interop::is_subclass_of(cls, ns_arr) {
            let elem_ty = rd64(generic::generic_args_ptr(dst_ty));
            wr64(dst, bridge_nsarray_to_array(obj, elem_ty));
            return true;
        }
    }
    if td == stdlib::desc_dictionary() {
        let ns_dict = objc::class_by_name("NSDictionary");
        if ns_dict != 0 && interop::is_subclass_of(cls, ns_dict) {
            let ga = generic::generic_args_ptr(dst_ty);
            wr64(dst, bridge_nsdict_to_dict(obj, rd64(ga), rd64(ga + 8)));
            return true;
        }
    }
    if td == stdlib::desc_set() {
        let ns_set = objc::class_by_name("NSSet");
        if ns_set != 0 && interop::is_subclass_of(cls, ns_set) {
            let elem_ty = rd64(generic::generic_args_ptr(dst_ty));
            wr64(dst, bridge_nsset_to_set(obj, elem_ty));
            return true;
        }
    }
    false
}

pub fn nsstring_to_rust(ns: u64) -> String {
    if ns == 0 {
        return String::new();
    }
    if let Some(s) = bridge::str_text(ns as *const c_void) {
        return s;
    }
    let utf8 = unsafe { objc::msg_send(ns, "UTF8String", &[]) };
    if utf8 != 0 {
        abi::cstr(utf8)
    } else {
        String::new()
    }
}

pub fn bridge_array_to_nsarray(storage: u64, elem_ty: u64) -> u64 {
    if storage == 0 || storage == stdlib::empty_array_storage() {
        return bridge::arr_new(&[], false) as u64;
    }
    if heap::bridge_is_objc(storage) {
        return interop::objc_retain(heap::bridge_pointer(storage));
    }
    let p = heap::bridge_pointer(storage);
    let cnt = rd64(p + 16) as usize;
    let elems = stdlib::array_storage_elems(p, elem_ty);
    let stride = if elem_ty != 0 { metadata::stride_of(elem_ty) as u64 } else { 8 };
    let mut items: Vec<*const c_void> = Vec::with_capacity(cnt);
    for i in 0..cnt as u64 {
        let ep = elems + i * stride;
        let obj = if elem_ty != 0 {
            super::swift_value::bridge_any(ep, elem_ty)
        } else {
            let raw = rd64(ep);
            if raw != 0 { heap::swift_unknownObjectRetain(raw) } else { 0 }
        };
        items.push(obj as *const c_void);
    }
    let arr = bridge::arr_new(&items, false) as u64;
    for it in items {
        interop::objc_release(it as u64);
    }
    arr
}

pub fn bridge_nsarray_to_array(ns: u64, elem_ty: u64) -> u64 {
    if ns == 0 {
        return stdlib::empty_array_storage();
    }
    let cnt = unsafe { objc::msg_send(ns, "count", &[]) } as usize;
    if cnt == 0 {
        return stdlib::empty_array_storage();
    }
    let (storage, elems) = stdlib::alloc_array_storage(elem_ty, cnt, cnt);
    let stride = if elem_ty != 0 { metadata::stride_of(elem_ty) as u64 } else { 8 };
    for i in 0..cnt as u64 {
        let item = unsafe { objc::msg_send(ns, "objectAtIndex:", &[i]) };
        let dst = elems + i * stride;
        if elem_ty == 0 || matches!(metadata::kind(elem_ty), metadata::K_CLASS | metadata::K_OBJC_WRAPPER) {
            heap::swift_unknownObjectRetain(item);
            wr64(dst, item);
        } else if elem_ty == metadata::any_metadata() {
            let dyn_ty = if item != 0 { interop::swift_getObjectType(item) } else { metadata::any_object_metadata() };
            heap::swift_unknownObjectRetain(item);
            wr64(dst, item);
            wr64(dst + 24, dyn_ty);
        } else if !bridge_objc_to_value(item, dst, elem_ty) {
            // Fallback zeroed
            unsafe { std::ptr::write_bytes(dst as *mut u8, 0, metadata::size_of(elem_ty)) };
        }
    }
    storage
}

pub fn bridge_dict_to_nsdict(storage: u64, key_ty: u64, val_ty: u64) -> u64 {
    if storage == 0 || storage == stdlib::empty_dict_singleton() {
        return bridge::dict_new(false) as u64;
    }
    if heap::bridge_is_objc(storage) {
        return interop::objc_retain(heap::bridge_pointer(storage));
    }
    let p = heap::bridge_pointer(storage);
    let scale = rd8(p + 32);
    let nbuckets = if scale == 0 { 0 } else { 1usize << (scale as u32) };
    let rk = rd64(p + 48);
    let rv = rd64(p + 56);
    let ks = if key_ty != 0 { metadata::stride_of(key_ty) as u64 } else { 8 };
    let vs = if val_ty != 0 { metadata::stride_of(val_ty) as u64 } else { 8 };
    let mut pairs: Vec<(*const c_void, *const c_void)> = Vec::new();
    for b in 0..nbuckets {
        let word = rd64(p + 64 + ((b >> 6) as u64) * 8);
        if (word >> (b & 63)) & 1 != 0 {
            let kp = rk + b as u64 * ks;
            let vp = rv + b as u64 * vs;
            let ko = super::swift_value::bridge_any(kp, key_ty);
            let vo = super::swift_value::bridge_any(vp, val_ty);
            if ko != 0 && vo != 0 {
                pairs.push((ko as *const c_void, vo as *const c_void));
            } else {
                if ko != 0 { interop::objc_release(ko); }
                if vo != 0 { interop::objc_release(vo); }
            }
        }
    }
    let keys: Vec<*const c_void> = pairs.iter().map(|p| p.0).collect();
    let vals: Vec<*const c_void> = pairs.iter().map(|p| p.1).collect();
    let d = bridge::dict_from(&keys, &vals, false) as u64;
    for (k, v) in pairs {
        interop::objc_release(k as u64);
        interop::objc_release(v as u64);
    }
    d
}

pub fn bridge_nsdict_to_dict(ns: u64, key_ty: u64, val_ty: u64) -> u64 {
    if ns == 0 {
        return stdlib::empty_dict_singleton();
    }
    let keys_arr = unsafe { objc::msg_send(ns, "allKeys", &[]) };
    let cnt = if keys_arr != 0 { (unsafe { objc::msg_send(keys_arr, "count", &[]) }) as usize } else { 0 };
    if cnt == 0 {
        return stdlib::empty_dict_singleton();
    }
    let storage = stdlib::alloc_dict_storage(key_ty, val_ty, cnt);
    let ksize = if key_ty != 0 { metadata::size_of(key_ty).max(8) } else { 8 };
    let vsize = if val_ty != 0 { metadata::size_of(val_ty).max(8) } else { 8 };
    let mut kbuf = vec![0u8; ksize];
    let mut vbuf = vec![0u8; vsize];
    for i in 0..cnt as u64 {
        let ko = unsafe { objc::msg_send(keys_arr, "objectAtIndex:", &[i]) };
        let vo = unsafe { objc::msg_send(ns, "objectForKey:", &[ko]) };
        kbuf.fill(0);
        vbuf.fill(0);
        let kp = kbuf.as_mut_ptr() as u64;
        let vp = vbuf.as_mut_ptr() as u64;
        let kok = if key_ty == 0 || matches!(metadata::kind(key_ty), metadata::K_CLASS | metadata::K_OBJC_WRAPPER) {
            heap::swift_unknownObjectRetain(ko);
            wr64(kp, ko);
            true
        } else {
            bridge_objc_to_value(ko, kp, key_ty)
        };
        let vok = if val_ty == 0 || matches!(metadata::kind(val_ty), metadata::K_CLASS | metadata::K_OBJC_WRAPPER) {
            heap::swift_unknownObjectRetain(vo);
            wr64(vp, vo);
            true
        } else if val_ty == metadata::any_metadata() {
            let dyn_ty = if vo != 0 { interop::swift_getObjectType(vo) } else { metadata::any_object_metadata() };
            heap::swift_unknownObjectRetain(vo);
            wr64(vp, vo);
            wr64(vp + 24, dyn_ty);
            true
        } else {
            bridge_objc_to_value(vo, vp, val_ty)
        };
        if kok && vok {
            let seed = rd64(storage + 40);
            let h = stdlib::hash_swift_key(kp, key_ty, 0, seed);
            stdlib::dict_storage_insert(storage, key_ty, val_ty, kp, vp, h, true);
        }
    }
    storage
}

pub fn bridge_set_to_nsset(storage: u64, elem_ty: u64) -> u64 {
    if storage == 0 || storage == stdlib::empty_set_singleton() {
        return unsafe { objc::msg_send(objc::class_by_name("NSSet"), "set", &[]) };
    }
    if heap::bridge_is_objc(storage) {
        return interop::objc_retain(heap::bridge_pointer(storage));
    }
    let p = heap::bridge_pointer(storage);
    let scale = rd8(p + 32);
    let nbuckets = if scale == 0 { 0 } else { 1usize << (scale as u32) };
    let rk = rd64(p + 48);
    let ks = if elem_ty != 0 { metadata::stride_of(elem_ty) as u64 } else { 8 };
    let mut items: Vec<u64> = Vec::new();
    for b in 0..nbuckets {
        let word = rd64(p + 64 + ((b >> 6) as u64) * 8);
        if (word >> (b & 63)) & 1 != 0 {
            {
                let o = super::swift_value::bridge_any(rk + b as u64 * ks, elem_ty);
                items.push(o);
            }
        }
    }
    let cls = objc::class_by_name("NSSet");
    let set = unsafe { objc::msg_send(cls, "setWithObjects:count:", &[items.as_ptr() as u64, items.len() as u64]) };
    let ret = interop::objc_retain(set);
    for o in items {
        interop::objc_release(o);
    }
    ret
}

pub fn bridge_nsset_to_set(ns: u64, elem_ty: u64) -> u64 {
    if ns == 0 {
        return stdlib::empty_set_singleton();
    }
    let all = unsafe { objc::msg_send(ns, "allObjects", &[]) };
    let cnt = if all != 0 { (unsafe { objc::msg_send(all, "count", &[]) }) as usize } else { 0 };
    if cnt == 0 {
        return stdlib::empty_set_singleton();
    }
    let storage = stdlib::alloc_dict_storage(elem_ty, 0, cnt);
    let esize = if elem_ty != 0 { metadata::size_of(elem_ty).max(8) } else { 8 };
    let mut ebuf = vec![0u8; esize];
    for i in 0..cnt as u64 {
        let eo = unsafe { objc::msg_send(all, "objectAtIndex:", &[i]) };
        ebuf.fill(0);
        let ep = ebuf.as_mut_ptr() as u64;
        let ok = if elem_ty == 0 || matches!(metadata::kind(elem_ty), metadata::K_CLASS | metadata::K_OBJC_WRAPPER) {
            heap::swift_unknownObjectRetain(eo);
            wr64(ep, eo);
            true
        } else {
            bridge_objc_to_value(eo, ep, elem_ty)
        };
        if ok {
            let seed = rd64(storage + 40);
            let h = stdlib::hash_swift_key(ep, elem_ty, 0, seed);
            stdlib::dict_storage_insert(storage, elem_ty, 0, ep, 0, h, true);
        }
    }
    storage
}

fn format_uuid(b: &[u8]) -> String {
    format!(
        "{:02X}{:02X}{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}",
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7], b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
    )
}

// ---------------------------------------------------------------- Foundation swiftcc entry points

// String._bridgeToObjectiveC() -> NSString
extern "C" fn body_str_to_ns(f: &mut abi::Frame) {
    let s = stdlib::string_to_rust(f.arg(0), f.arg(1));
    f.ret1(bridge::str_new(&s, false) as u64);
}
crate::swift_entry!(obuntu_fnd_str_to_ns, body_str_to_ns);

// String._unconditionallyBridgeFromObjectiveC(_ source: NSString?) -> String
extern "C" fn body_ns_to_str(f: &mut abi::Frame) {
    let s = nsstring_to_rust(f.arg(0));
    let (w0, w1) = stdlib::rust_to_string(&s);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_fnd_ns_to_str, body_ns_to_str);

// String._conditionallyBridgeFromObjectiveC(_ source: NSString, result: inout String?) -> Bool
extern "C" fn body_ns_to_str_cond(f: &mut abi::Frame) {
    let ns = f.arg(0);
    let out = f.arg(1);
    if ns == 0 || out == 0 {
        f.ret1(0);
        return;
    }
    let s = nsstring_to_rust(ns);
    let (w0, w1) = stdlib::rust_to_string(&s);
    wr64(out, w0);
    wr64(out + 8, w1);
    f.ret1(1);
}
crate::swift_entry!(obuntu_fnd_ns_to_str_cond, body_ns_to_str_cond);

// String._forceBridgeFromObjectiveC(_ source: NSString, result: inout String?)
extern "C" fn body_ns_to_str_force(f: &mut abi::Frame) {
    body_ns_to_str_cond(f);
}
crate::swift_entry!(obuntu_fnd_ns_to_str_force, body_ns_to_str_force);

// Array._bridgeToObjectiveC() -> NSArray (rdi = storage, rsi = Element md)
extern "C" fn body_arr_to_ns(f: &mut abi::Frame) {
    f.ret1(bridge_array_to_nsarray(f.arg(0), f.arg(1)));
}
crate::swift_entry!(obuntu_fnd_arr_to_ns, body_arr_to_ns);

// Array._unconditionallyBridgeFromObjectiveC(_ source: NSArray?) -> Array (rdi = nsarray, rsi = Element md)
extern "C" fn body_ns_to_arr(f: &mut abi::Frame) {
    f.ret1(bridge_nsarray_to_array(f.arg(0), f.arg(1)));
}
crate::swift_entry!(obuntu_fnd_ns_to_arr, body_ns_to_arr);

// Dictionary._bridgeToObjectiveC() -> NSDictionary (rdi = storage, rsi = Key, rdx = Value)
extern "C" fn body_dict_to_ns(f: &mut abi::Frame) {
    f.ret1(bridge_dict_to_nsdict(f.arg(0), f.arg(1), f.arg(2)));
}
crate::swift_entry!(obuntu_fnd_dict_to_ns, body_dict_to_ns);

// Dictionary._unconditionallyBridgeFromObjectiveC(_ source: NSDictionary?) -> Dictionary
// (rdi = nsdict, rsi = Key md, rdx = Value md, rcx = Key:Hashable wt)
extern "C" fn body_ns_to_dict(f: &mut abi::Frame) {
    f.ret1(bridge_nsdict_to_dict(f.arg(0), f.arg(1), f.arg(2)));
}
crate::swift_entry!(obuntu_fnd_ns_to_dict, body_ns_to_dict);

// Set._bridgeToObjectiveC() -> NSSet
extern "C" fn body_set_to_ns(f: &mut abi::Frame) {
    f.ret1(bridge_set_to_nsset(f.arg(0), f.arg(1)));
}
crate::swift_entry!(obuntu_fnd_set_to_ns, body_set_to_ns);

// Set._unconditionallyBridgeFromObjectiveC(_ source: NSSet?) -> Set
extern "C" fn body_ns_to_set(f: &mut abi::Frame) {
    f.ret1(bridge_nsset_to_set(f.arg(0), f.arg(1)));
}
crate::swift_entry!(obuntu_fnd_ns_to_set, body_ns_to_set);

// Data._bridgeToObjectiveC() -> NSData
extern "C" fn body_data_to_ns(f: &mut abi::Frame) {
    f.ret1(data_words_to_nsdata(f.arg(0), f.arg(1)));
}
crate::swift_entry!(obuntu_fnd_data_to_ns, body_data_to_ns);

// Data._unconditionallyBridgeFromObjectiveC(_ source: NSData?) -> Data
extern "C" fn body_ns_to_data(f: &mut abi::Frame) {
    let ns = f.arg(0);
    if ns == 0 {
        f.ret2(0, 0);
        return;
    }
    let len = (unsafe { objc::msg_send(ns, "length", &[]) }) as usize;
    let ptr = unsafe { objc::msg_send(ns, "bytes", &[]) };
    let slice = if ptr != 0 && len > 0 && len < (256 << 20) {
        unsafe { std::slice::from_raw_parts(ptr as *const u8, len) }
    } else {
        &[]
    };
    let (w0, w1) = data_from_bytes(slice);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_fnd_ns_to_data, body_ns_to_data);

// URL._bridgeToObjectiveC() -> NSURL
extern "C" fn body_url_to_ns(f: &mut abi::Frame) {
    let ns = if f.self_ != 0 { rd64(f.self_) } else { f.arg(0) };
    f.ret1(interop::objc_retain(ns));
}
crate::swift_entry!(obuntu_fnd_url_to_ns, body_url_to_ns);

// URL._unconditionallyBridgeFromObjectiveC(_ source: NSURL?) -> URL (indirect result in rax)
extern "C" fn body_ns_to_url(f: &mut abi::Frame) {
    let ns = interop::objc_retain(f.arg(0));
    if f.indirect != 0 {
        wr64(f.indirect, ns);
    }
    f.ret1(ns);
}
crate::swift_entry!(obuntu_fnd_ns_to_url, body_ns_to_url);

// URL.init?(string:) -> indirect optional result in rax, string in (rdi, rsi)
extern "C" fn body_url_init_string(f: &mut abi::Frame) {
    let s = stdlib::string_to_rust(f.arg(0), f.arg(1));
    let ns_str = bridge::str_new(&s, false) as u64;
    let cls = objc::class_by_name("NSURL");
    let u = unsafe { objc::msg_send(cls, "URLWithString:", &[ns_str]) };
    interop::objc_release(ns_str);
    let retained = interop::objc_retain(u);
    if f.indirect != 0 {
        wr64(f.indirect, retained);
    }
    f.ret1(retained);
}
crate::swift_entry!(obuntu_fnd_url_init_string, body_url_init_string);

// URL.appendPathComponent(_:isDirectory:) (mutating self in r13)
extern "C" fn body_url_mut_append_path_dir(f: &mut abi::Frame) {
    let sp = f.self_;
    if sp == 0 {
        return;
    }
    let ns = rd64(sp);
    let comp = stdlib::string_to_rust(f.arg(0), f.arg(1));
    let is_dir = (f.arg(2) & 1) as u64;
    let ns_comp = bridge::str_new(&comp, false) as u64;
    let next = unsafe { objc::msg_send(ns, "URLByAppendingPathComponent:isDirectory:", &[ns_comp, is_dir]) };
    interop::objc_release(ns_comp);
    let ret = interop::objc_retain(next);
    interop::objc_release(ns);
    wr64(sp, ret);
}
crate::swift_entry!(obuntu_fnd_url_mut_append_path_dir, body_url_mut_append_path_dir);

// URL.appendingPathComponent(_:isDirectory:) (non-mutating, self in r13, indirect out in rax)
extern "C" fn body_url_append_path_dir(f: &mut abi::Frame) {
    let ns = if f.self_ != 0 { rd64(f.self_) } else { 0 };
    let comp = stdlib::string_to_rust(f.arg(0), f.arg(1));
    let is_dir = (f.arg(2) & 1) as u64;
    let ns_comp = bridge::str_new(&comp, false) as u64;
    let next = unsafe { objc::msg_send(ns, "URLByAppendingPathComponent:isDirectory:", &[ns_comp, is_dir]) };
    interop::objc_release(ns_comp);
    let ret = interop::objc_retain(next);
    if f.indirect != 0 {
        wr64(f.indirect, ret);
    }
    f.ret1(ret);
}
crate::swift_entry!(obuntu_fnd_url_append_path_dir, body_url_append_path_dir);

// URL.init(fileURLWithPath:) / init(fileURLWithPath:isDirectory:)
extern "C" fn body_url_init_file_path(f: &mut abi::Frame) {
    let path = stdlib::string_to_rust(f.arg(0), f.arg(1));
    let ns_path = bridge::str_new(&path, false) as u64;
    let cls = objc::class_by_name("NSURL");
    let u = unsafe { objc::msg_send(cls, "fileURLWithPath:", &[ns_path]) };
    interop::objc_release(ns_path);
    let ret = interop::objc_retain(u);
    if f.indirect != 0 {
        wr64(f.indirect, ret);
    }
    f.ret1(ret);
}
crate::swift_entry!(obuntu_fnd_url_init_file_path, body_url_init_file_path);

// URL.path getter
extern "C" fn body_url_path(f: &mut abi::Frame) {
    let ns = if f.self_ != 0 { rd64(f.self_) } else { f.arg(0) };
    let s = unsafe { objc::msg_send(ns, "path", &[]) };
    let (w0, w1) = stdlib::rust_to_string(&nsstring_to_rust(s));
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_fnd_url_path, body_url_path);

// URL.appendingPathComponent(_:)
extern "C" fn body_url_append_path(f: &mut abi::Frame) {
    let ns = if f.self_ != 0 { rd64(f.self_) } else { 0 };
    let comp = stdlib::string_to_rust(f.arg(0), f.arg(1));
    let ns_comp = bridge::str_new(&comp, false) as u64;
    let next = unsafe { objc::msg_send(ns, "URLByAppendingPathComponent:", &[ns_comp]) };
    interop::objc_release(ns_comp);
    let ret = interop::objc_retain(next);
    if f.indirect != 0 {
        wr64(f.indirect, ret);
    }
    f.ret1(ret);
}
crate::swift_entry!(obuntu_fnd_url_append_path, body_url_append_path);

// URL.deletingLastPathComponent()
extern "C" fn body_url_del_last(f: &mut abi::Frame) {
    let ns = if f.self_ != 0 { rd64(f.self_) } else { 0 };
    let next = unsafe { objc::msg_send(ns, "URLByDeletingLastPathComponent", &[]) };
    let ret = interop::objc_retain(next);
    if f.indirect != 0 {
        wr64(f.indirect, ret);
    }
    f.ret1(ret);
}
crate::swift_entry!(obuntu_fnd_url_del_last, body_url_del_last);

// URL.absoluteString
extern "C" fn body_url_abs_string(f: &mut abi::Frame) {
    let ns = if f.self_ != 0 { rd64(f.self_) } else { f.arg(0) };
    let s = unsafe { objc::msg_send(ns, "absoluteString", &[]) };
    let (w0, w1) = stdlib::rust_to_string(&nsstring_to_rust(s));
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_fnd_url_abs_string, body_url_abs_string);

// UUID.init() -> random v4 UUID written to indirect (rax) or returned in (rax, rdx)
fn now_ref_secs() -> f64 {
    let dur = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    dur.as_secs_f64() - 978_307_200.0
}

extern "C" fn body_date_init_now(f: &mut abi::Frame) {
    wr64(f.indirect, now_ref_secs().to_bits());
}
crate::swift_entry!(obuntu_fnd_date_init_now, body_date_init_now);

extern "C" fn body_date_distant_past(f: &mut abi::Frame) {
    wr64(f.indirect, (-63_114_076_800.0f64).to_bits());
}
crate::swift_entry!(obuntu_fnd_date_distant_past, body_date_distant_past);

extern "C" fn body_date_distant_future(f: &mut abi::Frame) {
    wr64(f.indirect, 63_113_904_000.0f64.to_bits());
}
crate::swift_entry!(obuntu_fnd_date_distant_future, body_date_distant_future);

extern "C" fn body_date_static_ref(f: &mut abi::Frame) {
    f.fret[0] = now_ref_secs().to_bits();
}
crate::swift_entry!(obuntu_fnd_date_static_ref, body_date_static_ref);

extern "C" fn body_date_1970_to_ref(f: &mut abi::Frame) {
    f.fret[0] = 978_307_200.0f64.to_bits();
}
crate::swift_entry!(obuntu_fnd_date_1970_to_ref, body_date_1970_to_ref);

extern "C" fn body_date_init_ref(f: &mut abi::Frame) {
    wr64(f.indirect, f.xmm[0]);
}
crate::swift_entry!(obuntu_fnd_date_init_ref, body_date_init_ref);

extern "C" fn body_date_init_1970(f: &mut abi::Frame) {
    let v = f64::from_bits(f.xmm[0]) - 978_307_200.0;
    wr64(f.indirect, v.to_bits());
}
crate::swift_entry!(obuntu_fnd_date_init_1970, body_date_init_1970);

extern "C" fn body_date_init_since_now(f: &mut abi::Frame) {
    let v = now_ref_secs() + f64::from_bits(f.xmm[0]);
    wr64(f.indirect, v.to_bits());
}
crate::swift_entry!(obuntu_fnd_date_init_since_now, body_date_init_since_now);

extern "C" fn body_date_get_ref(f: &mut abi::Frame) {
    f.fret[0] = rd64(f.self_);
}
crate::swift_entry!(obuntu_fnd_date_get_ref, body_date_get_ref);

extern "C" fn body_date_get_1970(f: &mut abi::Frame) {
    let v = f64::from_bits(rd64(f.self_)) + 978_307_200.0;
    f.fret[0] = v.to_bits();
}
crate::swift_entry!(obuntu_fnd_date_get_1970, body_date_get_1970);

extern "C" fn body_date_get_since_now(f: &mut abi::Frame) {
    let v = f64::from_bits(rd64(f.self_)) - now_ref_secs();
    f.fret[0] = v.to_bits();
}
crate::swift_entry!(obuntu_fnd_date_get_since_now, body_date_get_since_now);

extern "C" fn body_date_since_other(f: &mut abi::Frame) {
    let a = f64::from_bits(rd64(f.self_));
    let b = f64::from_bits(rd64(f.arg(0)));
    f.fret[0] = (a - b).to_bits();
}
crate::swift_entry!(obuntu_fnd_date_since_other, body_date_since_other);

extern "C" fn body_date_distance_to(f: &mut abi::Frame) {
    let a = f64::from_bits(rd64(f.self_));
    let b = f64::from_bits(rd64(f.arg(0)));
    f.fret[0] = (b - a).to_bits();
}
crate::swift_entry!(obuntu_fnd_date_distance_to, body_date_distance_to);

extern "C" fn body_date_adding(f: &mut abi::Frame) {
    let a = f64::from_bits(rd64(f.self_));
    let dt = f64::from_bits(f.xmm[0]);
    wr64(f.indirect, (a + dt).to_bits());
}
crate::swift_entry!(obuntu_fnd_date_adding, body_date_adding);

extern "C" fn body_date_eq(f: &mut abi::Frame) {
    let a = f64::from_bits(rd64(f.arg(0)));
    let b = f64::from_bits(rd64(f.arg(1)));
    f.ret1(u64::from(a == b));
}
crate::swift_entry!(obuntu_fnd_date_eq, body_date_eq);

extern "C" fn body_date_lt(f: &mut abi::Frame) {
    let a = f64::from_bits(rd64(f.arg(0)));
    let b = f64::from_bits(rd64(f.arg(1)));
    f.ret1(u64::from(a < b));
}
crate::swift_entry!(obuntu_fnd_date_lt, body_date_lt);

extern "C" fn body_date_gt(f: &mut abi::Frame) {
    let a = f64::from_bits(rd64(f.arg(0)));
    let b = f64::from_bits(rd64(f.arg(1)));
    f.ret1(u64::from(a > b));
}
crate::swift_entry!(obuntu_fnd_date_gt, body_date_gt);

extern "C" fn body_date_compare(f: &mut abi::Frame) {
    let a = f64::from_bits(rd64(f.self_));
    let b = f64::from_bits(rd64(f.arg(0)));
    let r: i64 = if a < b { -1 } else if a > b { 1 } else { 0 };
    f.ret1(r as u64);
}
crate::swift_entry!(obuntu_fnd_date_compare, body_date_compare);

extern "C" fn body_date_to_ns(f: &mut abi::Frame) {
    let secs = f64::from_bits(rd64(f.self_));
    let cls = objc::class_by_name("NSDate");
    let sel = objc::selector("dateWithTimeIntervalSinceReferenceDate:");
    let msg: unsafe extern "C" fn(u64, u64, f64) -> u64 =
        unsafe { std::mem::transmute(objc::resolve("_objc_msgSend").unwrap() as usize) };
    let ns = unsafe { msg(cls, sel, secs) };
    f.ret1(interop::objc_retain(ns));
}
crate::swift_entry!(obuntu_fnd_date_to_ns, body_date_to_ns);

extern "C" fn body_ns_to_date(f: &mut abi::Frame) {
    let ns = f.arg(0);
    let secs = if ns != 0 {
        let sel = objc::selector("timeIntervalSinceReferenceDate");
        let msg: unsafe extern "C" fn(u64, u64) -> f64 =
            unsafe { std::mem::transmute(objc::resolve("_objc_msgSend").unwrap() as usize) };
        unsafe { msg(ns, sel) }
    } else {
        0.0
    };
    wr64(f.indirect, secs.to_bits());
}
crate::swift_entry!(obuntu_fnd_ns_to_date, body_ns_to_date);

extern "C" fn body_uuid_init(f: &mut abi::Frame) {
    let mut bytes = [0u8; 16];
    generic::swift_stdlib_random(bytes.as_mut_ptr() as u64, 16);
    bytes[6] = (bytes[6] & 0x0f) | 0x40; // v4
    bytes[8] = (bytes[8] & 0x3f) | 0x80; // RFC 4122 variant
    let w0 = u64::from_le_bytes(bytes[0..8].try_into().unwrap());
    let w1 = u64::from_le_bytes(bytes[8..16].try_into().unwrap());
    if f.indirect != 0 {
        wr64(f.indirect, w0);
        wr64(f.indirect + 8, w1);
    }
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_fnd_uuid_init, body_uuid_init);

extern "C" fn body_uuid_string(f: &mut abi::Frame) {
    let mut b = [0u8; 16];
    if f.self_ != 0 {
        unsafe { std::ptr::copy_nonoverlapping(f.self_ as *const u8, b.as_mut_ptr(), 16) };
    }
    let s = format!(
        "{:02X}{:02X}{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}",
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
    );
    let (w0, w1) = stdlib::rust_to_string(&s);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_fnd_uuid_string, body_uuid_string);

extern "C" fn body_uuid_init_string(f: &mut abi::Frame) {
    let s = stdlib::string_to_rust(f.arg(0), f.arg(1));
    let hex: String = s.chars().filter(|&c| c != '-').collect();
    if hex.len() == 32 && hex.bytes().all(|c| c.is_ascii_hexdigit()) {
        let mut b = [0u8; 16];
        for i in 0..16 {
            b[i] = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).unwrap_or(0);
        }
        let w0 = u64::from_le_bytes(b[0..8].try_into().unwrap());
        let w1 = u64::from_le_bytes(b[8..16].try_into().unwrap());
        wr64(f.indirect, w0);
        wr64(f.indirect + 8, w1);
        wr8(f.indirect + 16, 0); // Optional.some
    } else {
        wr64(f.indirect, 0);
        wr64(f.indirect + 8, 0);
        wr8(f.indirect + 16, 1); // Optional.none
    }
}
crate::swift_entry!(obuntu_fnd_uuid_init_string, body_uuid_init_string);

extern "C" fn body_uuid_eq(f: &mut abi::Frame) {
    let a = f.arg(0);
    let b = f.arg(1);
    let eq = rd64(a) == rd64(b) && rd64(a + 8) == rd64(b + 8);
    f.ret1(u64::from(eq));
}
crate::swift_entry!(obuntu_fnd_uuid_eq, body_uuid_eq);

// _convertNSErrorToError(_ error: NSError?) -> Error
extern "C" fn body_nserror_to_error(f: &mut abi::Frame) {
    let err = f.arg(0);
    if err != 0 {
        f.ret1(interop::objc_retain(err));
    } else {
        let dom = bridge::str_new("Foundation._GenericObjCError", false) as u64;
        let cls = objc::class_by_name("NSError");
        let e = unsafe { objc::msg_send(cls, "errorWithDomain:code:userInfo:", &[dom, 0, 0]) };
        interop::objc_release(dom);
        f.ret1(interop::objc_retain(e));
    }
}
crate::swift_entry!(obuntu_fnd_nserror_to_error, body_nserror_to_error);

// _convertErrorToNSError(_ error: Error) -> NSError
extern "C" fn body_error_to_nserror(f: &mut abi::Frame) {
    let err = f.arg(0);
    f.ret1(errors::swift_errorRetain(err));
}
crate::swift_entry!(obuntu_fnd_error_to_nserror, body_error_to_nserror);


// NSString.init(stringLiteral: StaticString)
extern "C" fn body_nsstr_literal(f: &mut abi::Frame) {
    let ptr = f.arg(0);
    let len = f.arg(1) as usize;
    let s = if ptr != 0 && len > 0 {
        String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(ptr as *const u8, len.min(64 << 20)) }).into_owned()
    } else {
        String::new()
    };
    f.ret1(bridge::str_new(&s, false) as u64);
}
crate::swift_entry!(obuntu_fnd_nsstr_literal, body_nsstr_literal);

// NSNumber.init(floatLiteral: Double)
extern "C" fn body_nsnum_float_literal(f: &mut abi::Frame) {
    let v = f64::from_bits(f.xmm[0]);
    f.ret1(bridge::num_f64(v) as u64);
}
crate::swift_entry!(obuntu_fnd_nsnum_float_literal, body_nsnum_float_literal);

extern "C" fn ma_const<const TAG: u8>(_req: u64) -> metadata::MetadataResponse {
    let v = match TAG {
        0 => md_url(),
        1 => md_data(),
        2 => md_date(),
        3 => md_uuid(),
        4 => md_locale(),
        5 => md_charset(),
        6 => t_str_encoding().1,
        7 => t_json_encoder().1,
        8 => t_json_decoder().1,
        9 => t_plist_encoder().1,
        10 => t_plist_decoder().1,
        22 => t_nw_path_monitor().1,
        23 => t_nw_path().1,
        24 => t_nw_path_status().1,
        25 => t_wk_control_center().1,
        26 => t_wk_control_info().1,
        27 => t_nw_interface().1,
        28 => t_nw_interface_type().1,
        29 => t_nw_unsatisfied_reason().1,
        _ => 0,
    };
    metadata::MetadataResponse { value: v, state: metadata::STATE_COMPLETE }
}

// ---------------------------------------------------------------- libswiftObjectiveC & libswiftCoreFoundation

fn t_objc_bool() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_value_type("ObjectiveC", "ObjCBool", false, metadata::builtins().i1))
}
fn t_objc_selector() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_value_type("ObjectiveC", "Selector", false, metadata::builtins().raw_ptr))
}

// NSObject.== (ObjectiveC)
extern "C" fn body_nsobject_eq(f: &mut abi::Frame) {
    let (a, b) = (f.arg(0), f.arg(1));
    if a == b {
        f.ret1(1);
        return;
    }
    if a == 0 || b == 0 {
        f.ret1(0);
        return;
    }
    f.ret1((unsafe { objc::msg_send(a, "isEqual:", &[b]) } != 0) as u64);
}
crate::swift_entry!(obuntu_nsobject_eq, body_nsobject_eq);

// NSObject._rawHashValue(seed:)
extern "C" fn body_nsobject_hash(f: &mut abi::Frame) {
    let seed = f.arg(0);
    let obj = f.self_;
    let h = if obj != 0 { unsafe { objc::msg_send(obj, "hash", &[]) } } else { 0 };
    f.ret1(stdlib::siphash13(seed, &h.to_le_bytes()));
}
crate::swift_entry!(obuntu_nsobject_hash, body_nsobject_hash);

// Selector.init(_ str: String)
extern "C" fn body_selector_from_string(f: &mut abi::Frame) {
    let s = stdlib::string_to_rust(f.arg(0), f.arg(1));
    f.ret1(objc::selector(&s));
}
crate::swift_entry!(obuntu_selector_from_string, body_selector_from_string);

// Selector.== (selectors are interned) and Hashable
extern "C" fn body_selector_eq(f: &mut abi::Frame) {
    f.ret1((f.arg(0) == f.arg(1)) as u64);
}
crate::swift_entry!(obuntu_selector_eq, body_selector_eq);
extern "C" fn body_selector_wt_eq(f: &mut abi::Frame) {
    let a = if f.arg(0) != 0 { rd64(f.arg(0)) } else { 0 };
    let b = if f.arg(1) != 0 { rd64(f.arg(1)) } else { 0 };
    f.ret1((a == b) as u64);
}
crate::swift_entry!(obuntu_selector_wt_eq, body_selector_wt_eq);
// Selector.hash(into:) — @frozen 1-word struct: arg(0) = inout Hasher, arg(1) = sel
extern "C" fn body_selector_hash_into(f: &mut abi::Frame) {
    let hasher = f.arg(0);
    let sel = f.arg(1);
    stdlib::hasher_combine_u64(hasher, sel);
}
crate::swift_entry!(obuntu_selector_hash_into, body_selector_hash_into);
extern "C" fn body_selector_wt_hash_into(f: &mut abi::Frame) {
    let hasher = f.arg(0);
    let sel = if f.self_ != 0 { rd64(f.self_) } else { 0 };
    stdlib::hasher_combine_u64(hasher, sel);
}
crate::swift_entry!(obuntu_selector_wt_hash_into, body_selector_wt_hash_into);
// Selector.hashValue — @frozen 1-word struct: arg(0) = sel
extern "C" fn body_selector_hash_val(f: &mut abi::Frame) {
    let sel = f.arg(0);
    f.ret1(stdlib::siphash13(0, &sel.to_le_bytes()));
}
crate::swift_entry!(obuntu_selector_hash_val, body_selector_hash_val);
extern "C" fn body_selector_wt_hash_val(f: &mut abi::Frame) {
    let sel = if f.self_ != 0 { rd64(f.self_) } else { 0 };
    f.ret1(stdlib::siphash13(0, &sel.to_le_bytes()));
}
crate::swift_entry!(obuntu_selector_wt_hash_val, body_selector_wt_hash_val);
// Selector._rawHashValue(seed:) — @frozen 1-word struct: arg(0) = seed, arg(1) = sel
extern "C" fn body_selector_raw_hash(f: &mut abi::Frame) {
    let seed = f.arg(0);
    let sel = f.arg(1);
    f.ret1(stdlib::siphash13(seed, &sel.to_le_bytes()));
}
crate::swift_entry!(obuntu_selector_raw_hash, body_selector_raw_hash);
extern "C" fn body_selector_wt_raw_hash(f: &mut abi::Frame) {
    let seed = f.arg(0);
    let sel = if f.self_ != 0 { rd64(f.self_) } else { 0 };
    f.ret1(stdlib::siphash13(seed, &sel.to_le_bytes()));
}
crate::swift_entry!(obuntu_selector_wt_raw_hash, body_selector_wt_raw_hash);
// Selector.description: the method name
extern "C" fn body_selector_description(f: &mut abi::Frame) {
    let (w0, w1) = stdlib::rust_to_string(&abi::cstr(f.arg(0)));
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_selector_description, body_selector_description);

// CoreFoundation._CFObject protocol & default ==/hash
pub fn proto_cfobject() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| stdlib::make_protocol("CoreFoundation", "_CFObject", 1, true, 0))
}

extern "C" fn body_cfobject_eq(f: &mut abi::Frame) {
    // `_CFObject: AnyObject` passes the CFTypeRef value directly (not indirectly).
    let a = f.arg(0);
    let b = f.arg(1);
    if a == b {
        f.ret1(1);
        return;
    }
    if a == 0 || b == 0 {
        f.ret1(0);
        return;
    }
    let cf_eq: extern "C" fn(u64, u64) -> u8 =
        unsafe { std::mem::transmute(crate::frameworks::corefoundation::resolve("_CFEqual").unwrap()) };
    f.ret1((cf_eq(a, b) != 0) as u64);
}
crate::swift_entry!(obuntu_cfobject_eq, body_cfobject_eq);

extern "C" fn body_cfobject_hash_into(f: &mut abi::Frame) {
    let hasher = f.arg(0);
    let obj = f.self_;
    let cf_hash: extern "C" fn(u64) -> u64 =
        unsafe { std::mem::transmute(crate::frameworks::corefoundation::resolve("_CFHash").unwrap()) };
    stdlib::hasher_combine_u64(hasher, if obj != 0 { cf_hash(obj) } else { 0 });
}
crate::swift_entry!(obuntu_cfobject_hash_into, body_cfobject_hash_into);

extern "C" fn body_cfobject_hash_val(f: &mut abi::Frame) {
    let obj = f.self_;
    let cf_hash: extern "C" fn(u64) -> u64 =
        unsafe { std::mem::transmute(crate::frameworks::corefoundation::resolve("_CFHash").unwrap()) };
    f.ret1(if obj != 0 { cf_hash(obj) } else { 0 });
}
crate::swift_entry!(obuntu_cfobject_hash_val, body_cfobject_hash_val);

// ---------------------------------------------------------------- libswiftCoreGraphics

extern "C" fn body_cgcolor_black(f: &mut abi::Frame) {
    let c = unsafe { crate::frameworks::coregraphics::cg::color::CGColorCreateGenericRGB(0.0, 0.0, 0.0, 1.0) };
    f.ret1(c as u64);
}
crate::swift_entry!(obuntu_cgcolor_black, body_cgcolor_black);

extern "C" fn body_cgcolor_white(f: &mut abi::Frame) {
    let c = unsafe { crate::frameworks::coregraphics::cg::color::CGColorCreateGenericRGB(1.0, 1.0, 1.0, 1.0) };
    f.ret1(c as u64);
}
crate::swift_entry!(obuntu_cgcolor_white, body_cgcolor_white);

extern "C" fn body_cgcolor_clear(f: &mut abi::Frame) {
    let c = unsafe { crate::frameworks::coregraphics::cg::color::CGColorCreateGenericRGB(0.0, 0.0, 0.0, 0.0) };
    f.ret1(c as u64);
}
crate::swift_entry!(obuntu_cgcolor_clear, body_cgcolor_clear);

// CGMutablePath.move(to: CGPoint, transform: CGAffineTransform)
extern "C" fn body_cgpath_move(f: &mut abi::Frame) {
    let path = f.self_;
    let x = f64::from_bits(f.xmm[0]);
    let y = f64::from_bits(f.xmm[1]);
    let func: extern "C" fn(u64, u64, f64, f64) =
        unsafe { std::mem::transmute(crate::frameworks::coregraphics::resolve("_CGPathMoveToPoint").unwrap()) };
    func(path, 0, x, y);
}
crate::swift_entry!(obuntu_cgpath_move, body_cgpath_move);

// CGMutablePath.addLine(to: CGPoint, transform: CGAffineTransform)
extern "C" fn body_cgpath_line(f: &mut abi::Frame) {
    let path = f.self_;
    let x = f64::from_bits(f.xmm[0]);
    let y = f64::from_bits(f.xmm[1]);
    let func: extern "C" fn(u64, u64, f64, f64) =
        unsafe { std::mem::transmute(crate::frameworks::coregraphics::resolve("_CGPathAddLineToPoint").unwrap()) };
    func(path, 0, x, y);
}
crate::swift_entry!(obuntu_cgpath_line, body_cgpath_line);

// CGMutablePath.addRect(_: CGRect, transform: CGAffineTransform)
extern "C" fn body_cgpath_rect(f: &mut abi::Frame) {
    let path = f.self_;
    let x = f64::from_bits(f.xmm[0]);
    let y = f64::from_bits(f.xmm[1]);
    let w = f64::from_bits(f.xmm[2]);
    let h = f64::from_bits(f.xmm[3]);
    #[repr(C)]
    struct Rect { x: f64, y: f64, w: f64, h: f64 }
    let func: extern "C" fn(u64, u64, Rect) =
        unsafe { std::mem::transmute(crate::frameworks::coregraphics::resolve("_CGPathAddRect").unwrap()) };
    func(path, 0, Rect { x, y, w, h });
}
crate::swift_entry!(obuntu_cgpath_rect, body_cgpath_rect);

// ---------------------------------------------------------------- Network overlay (NWPathMonitor, NWPath, NWPath.Status)

extern "C" fn vw_nw_status_get_tag(src: u64, _md: u64) -> u32 {
    rd8(src) as u32
}
extern "C" fn vw_nw_status_proj(_src: u64, _md: u64) {}
extern "C" fn vw_nw_status_inject(dst: u64, tag: u32, _md: u64) {
    wr8(dst, tag as u8);
}

fn nw_status_vwt() -> u64 {
    static V: OnceLock<u64> = OnceLock::new();
    *V.get_or_init(|| {
        let v = super::arena::alloc(metadata::ENUM_VWT_SIZE, 16);
        let mut spec = metadata::pod_spec(1, 0);
        spec.flags_extra = metadata::F_HAS_ENUM_WITNESSES;
        metadata::write_vwt(v, spec);
        wr64(v + metadata::VW_GET_ENUM_TAG, vw_nw_status_get_tag as usize as u64);
        wr64(v + metadata::VW_PROJECT_ENUM, vw_nw_status_proj as usize as u64);
        wr64(v + metadata::VW_INJECT_ENUM, vw_nw_status_inject as usize as u64);
        v
    })
}

fn t_nw_path_status() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_value_type("Network", "NWPath.Status", true, nw_status_vwt()))
}

fn t_nw_path() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_value_type("Network", "NWPath", false, metadata::builtins().i64))
}

// NWPathMonitor object layout (64 bytes):
//   +0:  isa (class metadata)
//   +8:  refCounts
//   +16: handler_fn (0 if nil)
//   +24: handler_ctx (Swift closure context, retained)
//   +32: queue (dispatch_queue_t, retained)
//   +40: cancelled (0 or 1)
const NW_MON_HANDLER_FN: u64 = 16;
const NW_MON_HANDLER_CTX: u64 = 24;
const NW_MON_QUEUE: u64 = 32;
const NW_MON_CANCELLED: u64 = 40;

extern "C" fn body_nw_monitor_destroy(f: &mut abi::Frame) {
    let obj = f.self_;
    if obj == 0 {
        return;
    }
    let ctx = rd64(obj + NW_MON_HANDLER_CTX);
    if ctx != 0 {
        wr64(obj + NW_MON_HANDLER_CTX, 0);
        heap::swift_release(ctx);
    }
    let q = rd64(obj + NW_MON_QUEUE);
    if q != 0 {
        wr64(obj + NW_MON_QUEUE, 0);
        interop::objc_release(q);
    }
    heap::swift_deallocObject(obj, 64, 7);
}
crate::swift_entry!(obuntu_nw_monitor_destroy, body_nw_monitor_destroy);

fn t_nw_path_monitor() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| {
        let m = stdlib::module_desc("Network");
        let d = super::arena::alloc(52, 8);
        wr32(d, super::desc::CK_CLASS | 0x40);
        super::arena::set_rel(d + 4, m);
        super::arena::set_rel(d + 8, super::arena::cstr("NWPathMonitor"));
        super::arena::set_rel(d + 12, 0);
        super::arena::set_rel(d + 16, 0);
        super::arena::set_rel(d + 20, 0); // superclass = SwiftObject
        wr32(d + 24, 2); // metadata_neg_size
        wr32(d + 28, 13); // metadata_pos_size
        wr32(d + 32, 0); // num_immediate_members
        wr32(d + 36, 0); // num_fields
        wr32(d + 40, 0);
        super::sections::register_type_descriptor(d);

        let full = super::arena::alloc(16 + 104, 16);
        wr64(full, crate::entry_addr!(obuntu_nw_monitor_destroy));
        wr64(full + 8, metadata::builtins().native);
        let md = full + 16;
        wr64(md, interop::swift_object_metaclass());
        wr64(md + 8, interop::swift_object_class());
        wr64(md + 32, 2);
        wr32(md + 40, metadata::CF_USES_SWIFT_REFCOUNTING);
        wr32(md + 48, 64); // instanceSize
        abi::wr16(md + 52, 7); // instanceAlignMask
        wr32(md + 56, 104); // classSize
        wr32(md + 60, 16); // classAddressPoint
        wr64(md + 64, d); // type descriptor
        super::generic::register_descriptor_metadata(d, md);
        (d, md)
    })
}

#[inline(never)]
unsafe fn call_swift_closure1(fn_ptr: u64, arg0: u64, ctx: u64) {
    let mut c = abi::SwiftCall {
        func: fn_ptr,
        self_: ctx,
        gpr: [arg0, 0, 0, 0, 0, 0],
        ..Default::default()
    };
    abi::invoke(&mut c);
}

extern "C" fn nw_monitor_fire_initial(raw: *mut c_void) {
    let mon = raw as u64;
    if mon == 0 {
        return;
    }
    if rd64(mon + NW_MON_CANCELLED) == 0 {
        let fptr = rd64(mon + NW_MON_HANDLER_FN);
        let ctx = rd64(mon + NW_MON_HANDLER_CTX);
        if fptr != 0 {
            let mut path: u64 = crate::frameworks::services::nw_current_status() as u64;
            if ctx != 0 {
                heap::swift_retain(ctx);
            }
            unsafe { call_swift_closure1(fptr, &mut path as *mut u64 as u64, ctx) };
            if ctx != 0 {
                heap::swift_release(ctx);
            }
        }
    }
    heap::swift_release(mon);
}

// NWPathMonitor.init()
extern "C" fn body_nw_mon_init(f: &mut abi::Frame) {
    let obj = f.self_;
    if obj != 0 {
        wr64(obj + NW_MON_HANDLER_FN, 0);
        wr64(obj + NW_MON_HANDLER_CTX, 0);
        wr64(obj + NW_MON_QUEUE, 0);
        wr64(obj + NW_MON_CANCELLED, 0);
    }
    f.ret1(obj);
}
crate::swift_entry!(obuntu_nw_mon_init, body_nw_mon_init);

// NWPathMonitor.pathUpdateHandler.setter
extern "C" fn body_nw_mon_set_handler(f: &mut abi::Frame) {
    let obj = f.self_;
    if obj == 0 {
        return;
    }
    let new_fn = f.arg(0);
    let new_ctx = f.arg(1);
    if new_ctx != 0 {
        heap::swift_retain(new_ctx);
    }
    let old_ctx = rd64(obj + NW_MON_HANDLER_CTX);
    wr64(obj + NW_MON_HANDLER_FN, new_fn);
    wr64(obj + NW_MON_HANDLER_CTX, new_ctx);
    if old_ctx != 0 {
        heap::swift_release(old_ctx);
    }
}
crate::swift_entry!(obuntu_nw_mon_set_handler, body_nw_mon_set_handler);

// NWPathMonitor.start(queue:)
extern "C" fn body_nw_mon_start(f: &mut abi::Frame) {
    let obj = f.self_;
    let q = f.arg(0);
    if obj == 0 {
        return;
    }
    wr64(obj + NW_MON_CANCELLED, 0);
    if q != 0 {
        interop::objc_retain(q);
    }
    let old_q = rd64(obj + NW_MON_QUEUE);
    wr64(obj + NW_MON_QUEUE, q);
    if old_q != 0 {
        interop::objc_release(old_q);
    }
    if q != 0 && rd64(obj + NW_MON_HANDLER_FN) != 0 {
        heap::swift_retain(obj);
        if let Some(fp) = dispatch::resolve("_dispatch_async_f") {
            let func: extern "C" fn(u64, *mut c_void, extern "C" fn(*mut c_void)) =
                unsafe { std::mem::transmute(fp) };
            func(q, obj as *mut c_void, nw_monitor_fire_initial);
        } else {
            nw_monitor_fire_initial(obj as *mut c_void);
        }
    }
}
crate::swift_entry!(obuntu_nw_mon_start, body_nw_mon_start);

// NWPathMonitor.cancel()
extern "C" fn body_nw_mon_cancel(f: &mut abi::Frame) {
    let obj = f.self_;
    if obj == 0 {
        return;
    }
    wr64(obj + NW_MON_CANCELLED, 1);
}
crate::swift_entry!(obuntu_nw_mon_cancel, body_nw_mon_cancel);

// NWPathMonitor.currentPath getter -> indirect NWPath in rax
extern "C" fn body_nw_mon_current_path(f: &mut abi::Frame) {
    let st = crate::frameworks::services::nw_current_status() as u64;
    if f.indirect != 0 {
        wr64(f.indirect, st);
    }
    f.ret1(st);
}
crate::swift_entry!(obuntu_nw_mon_current_path, body_nw_mon_current_path);

// NWPath.status getter -> self (*const NWPath) in r13, indirect *mut Status in rax
extern "C" fn body_nw_path_status(f: &mut abi::Frame) {
    let st = if f.self_ != 0 {
        let v = rd64(f.self_) as u32;
        if v != 0 { v } else { crate::frameworks::services::nw_current_status() }
    } else {
        crate::frameworks::services::nw_current_status()
    };
    if f.indirect != 0 {
        wr8(f.indirect, st as u8);
    }
    f.ret1(st as u64);
}
crate::swift_entry!(obuntu_nw_path_status, body_nw_path_status);

// NWPath.Status.==(_:_:) -> rdi = *const Status, rsi = *const Status -> al = bool
extern "C" fn body_nw_status_eq(f: &mut abi::Frame) {
    let a = if f.arg(0) != 0 { rd8(f.arg(0)) } else { 0 };
    let b = if f.arg(1) != 0 { rd8(f.arg(1)) } else { 0 };
    f.ret1(u64::from(a == b));
}
crate::swift_entry!(obuntu_nw_status_eq, body_nw_status_eq);

static NW_STATUS_SATISFIED_TAG: u32 = 1;
static NW_STATUS_UNSATISFIED_TAG: u32 = 2;
static NW_STATUS_REQUIRES_CONN_TAG: u32 = 3;

// NWInterface (8-byte POD: low byte = InterfaceType tag, upper 32 bits = Linux ifindex)
const NW_IF_OTHER: u32 = 0;
const NW_IF_WIFI: u32 = 1;
const NW_IF_CELLULAR: u32 = 2;
const NW_IF_WIRED: u32 = 3;
const NW_IF_LOOPBACK: u32 = 4;

static NW_IF_OTHER_TAG: u32 = NW_IF_OTHER;
static NW_IF_WIFI_TAG: u32 = NW_IF_WIFI;
static NW_IF_CELLULAR_TAG: u32 = NW_IF_CELLULAR;
static NW_IF_WIRED_TAG: u32 = NW_IF_WIRED;
static NW_IF_LOOPBACK_TAG: u32 = NW_IF_LOOPBACK;

static NW_UNSAT_NOT_AVAIL_TAG: u32 = 0;
static NW_UNSAT_CELL_DENIED_TAG: u32 = 1;
static NW_UNSAT_WIFI_DENIED_TAG: u32 = 2;
static NW_UNSAT_LOCAL_DENIED_TAG: u32 = 3;
static NW_UNSAT_VPN_INACTIVE_TAG: u32 = 4;

fn t_nw_interface() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_value_type("Network", "NWInterface", false, metadata::builtins().i64))
}

fn t_nw_interface_type() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_value_type("Network", "NWInterface.InterfaceType", true, nw_status_vwt()))
}

fn t_nw_unsatisfied_reason() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_value_type("Network", "NWPath.UnsatisfiedReason", true, nw_status_vwt()))
}

fn linux_live_interfaces() -> Vec<(u32, u32, String)> {
    let mut out = Vec::new();
    if let Ok(rd) = std::fs::read_dir("/sys/class/net") {
        for entry in rd.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let dir = entry.path();
            let state = std::fs::read_to_string(dir.join("operstate")).unwrap_or_default();
            let state = state.trim();
            if name == "lo" || state == "up" {
                let kind = if name == "lo" {
                    NW_IF_LOOPBACK
                } else if dir.join("wireless").exists() || name.starts_with("wl") {
                    NW_IF_WIFI
                } else if name.starts_with("en") || name.starts_with("eth") {
                    NW_IF_WIRED
                } else {
                    NW_IF_OTHER
                };
                let idx: u32 = std::fs::read_to_string(dir.join("ifindex"))
                    .ok()
                    .and_then(|s| s.trim().parse().ok())
                    .unwrap_or(1);
                out.push((kind, idx, name));
            }
        }
    }
    if out.is_empty() {
        out.push((NW_IF_WIRED, 1, "eth0".into()));
    }
    out
}

extern "C" fn body_nw_path_available_interfaces(f: &mut abi::Frame) {
    let ifs = linux_live_interfaces();
    let elem_md = t_nw_interface().1;
    let (storage, dst) = stdlib::alloc_array_storage(elem_md, ifs.len(), ifs.len());
    for (i, (kind, idx, _)) in ifs.iter().enumerate() {
        let packed = (*kind as u64) | ((*idx as u64) << 32);
        wr64(dst + (i as u64) * 8, packed);
    }
    f.ret1(storage);
}
crate::swift_entry!(obuntu_nw_path_available_interfaces, body_nw_path_available_interfaces);

extern "C" fn body_nw_path_uses_if_type(f: &mut abi::Frame) {
    let want = if f.arg(0) >= 0x1000 { rd8(f.arg(0)) as u32 } else { f.arg(0) as u32 };
    let has = linux_live_interfaces().iter().any(|(k, _, _)| *k == want);
    f.ret1(u64::from(has));
}
crate::swift_entry!(obuntu_nw_path_uses_if_type, body_nw_path_uses_if_type);

extern "C" fn body_nw_path_false(f: &mut abi::Frame) {
    f.ret1(0);
}
crate::swift_entry!(obuntu_nw_path_false, body_nw_path_false);

extern "C" fn body_nw_path_true(f: &mut abi::Frame) {
    f.ret1(1);
}
crate::swift_entry!(obuntu_nw_path_true, body_nw_path_true);

extern "C" fn body_nw_path_unsatisfied_reason(f: &mut abi::Frame) {
    if f.indirect != 0 {
        wr8(f.indirect, NW_UNSAT_NOT_AVAIL_TAG as u8);
    }
    f.ret1(NW_UNSAT_NOT_AVAIL_TAG as u64);
}
crate::swift_entry!(obuntu_nw_path_unsatisfied_reason, body_nw_path_unsatisfied_reason);

extern "C" fn body_nw_if_type(f: &mut abi::Frame) {
    let packed = if f.self_ >= 0x1000 { rd64(f.self_) } else { f.self_ };
    let tag = (packed & 0xff) as u8;
    if f.indirect != 0 {
        wr8(f.indirect, tag);
    }
    f.ret1(tag as u64);
}
crate::swift_entry!(obuntu_nw_if_type, body_nw_if_type);

extern "C" fn body_nw_if_name(f: &mut abi::Frame) {
    let packed = if f.self_ >= 0x1000 { rd64(f.self_) } else { f.self_ };
    let idx = (packed >> 32) as u32;
    let name = linux_live_interfaces()
        .into_iter()
        .find(|(_, i, _)| *i == idx)
        .map(|(_, _, n)| n)
        .unwrap_or_else(|| "en0".into());
    let (w0, w1) = stdlib::rust_to_string(&name);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_nw_if_name, body_nw_if_name);

extern "C" fn body_nw_if_index(f: &mut abi::Frame) {
    let packed = if f.self_ >= 0x1000 { rd64(f.self_) } else { f.self_ };
    f.ret1((packed >> 32) & 0xffff_ffff);
}
crate::swift_entry!(obuntu_nw_if_index, body_nw_if_index);

// ---------------------------------------------------------------- WidgetKit overlay (ControlCenter, ControlInfo)

fn t_wk_control_center() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| {
        let m = stdlib::module_desc("WidgetKit");
        let d = super::arena::alloc(52, 8);
        wr32(d, super::desc::CK_CLASS | 0x40);
        super::arena::set_rel(d + 4, m);
        super::arena::set_rel(d + 8, super::arena::cstr("ControlCenter"));
        super::arena::set_rel(d + 12, 0);
        super::arena::set_rel(d + 16, 0);
        super::arena::set_rel(d + 20, 0);
        wr32(d + 24, 2);
        wr32(d + 28, 13);
        super::sections::register_type_descriptor(d);

        let full = super::arena::alloc(16 + 104, 16);
        wr64(full, crate::entry_addr!(obuntu_nw_monitor_destroy));
        wr64(full + 8, metadata::builtins().native);
        let md = full + 16;
        wr64(md, interop::swift_object_metaclass());
        wr64(md + 8, interop::swift_object_class());
        wr64(md + 32, 2);
        wr32(md + 40, metadata::CF_USES_SWIFT_REFCOUNTING);
        wr32(md + 48, 32);
        abi::wr16(md + 52, 7);
        wr32(md + 56, 104);
        wr32(md + 60, 16);
        wr64(md + 64, d);
        super::generic::register_descriptor_metadata(d, md);
        (d, md)
    })
}

fn t_wk_control_info() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_value_type("WidgetKit", "ControlInfo", false, metadata::builtins().i128))
}

fn wk_shared_center() -> u64 {
    static S: OnceLock<u64> = OnceLock::new();
    *S.get_or_init(|| {
        let obj = heap::swift_allocObject(t_wk_control_center().1, 32, 7);
        wr64(obj + 8, heap::IMMORTAL);
        obj
    })
}

extern "C" fn body_wk_cc_shared(f: &mut abi::Frame) {
    let o = wk_shared_center();
    heap::swift_retain(o);
    f.ret1(o);
}
crate::swift_entry!(obuntu_wk_cc_shared, body_wk_cc_shared);

extern "C" fn body_wk_cc_noop(_f: &mut abi::Frame) {}
crate::swift_entry!(obuntu_wk_cc_noop, body_wk_cc_noop);

extern "C" fn body_wk_ci_kind(f: &mut abi::Frame) {
    let (w0, w1) = if f.self_ != 0 { (rd64(f.self_), rd64(f.self_ + 8)) } else { stdlib::rust_to_string("") };
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_wk_ci_kind, body_wk_ci_kind);

// Async function: ControlCenter.currentControls() async throws -> [ControlInfo]
// Swift async ABI: r14 = AsyncContext { parent: *mut AsyncContext, resume_parent: fn(parent, rdi=result, r12=error) }
extern "C" fn body_wk_cc_current_controls(f: &mut abi::Frame) {
    let ctx = f.async_ctx;
    if ctx == 0 {
        f.ret1(stdlib::empty_array_storage());
        return;
    }
    let resume = rd64(ctx + 8);
    let empty = stdlib::empty_array_storage();
    if resume != 0 {
        let mut call = abi::SwiftCall {
            func: resume,
            self_: 0, // r13 = error (nil)
            async_ctx: ctx, // r14 = child ctx (caller loads parent from *(r14) and deallocs r14)
            error: 0,
            ..Default::default()
        };
        call.gpr[0] = empty;
        abi::invoke(&mut call);
    }
}
crate::swift_entry!(obuntu_wk_cc_current_controls, body_wk_cc_current_controls);

fn wk_current_controls_tu() -> u64 {
    static TU: OnceLock<u64> = OnceLock::new();
    *TU.get_or_init(|| {
        let p = super::arena::alloc(16, 8);
        super::arena::set_rel(p, crate::entry_addr!(obuntu_wk_cc_current_controls));
        wr32(p + 4, 64); // context size
        p
    })
}

// StringProtocol.contains<T: StringProtocol>(_ other: T) -> Bool
fn read_string_protocol(ptr: u64, md: u64) -> String {
    if ptr == 0 {
        return String::new();
    }
    if md == 0 || md == stdlib::md_string() {
        return stdlib::string_to_rust(rd64(ptr), rd64(ptr + 8));
    }
    if let Some(s) = super::string_ext::string_protocol(ptr, md) {
        return s;
    }
    stdlib::describe_value(ptr, md)
}

extern "C" fn body_strproto_contains(f: &mut abi::Frame) {
    let other_ptr = f.arg(0);
    let self_md = f.arg(1);
    let other_md = f.arg(2);
    let hay = read_string_protocol(f.self_, self_md);
    let needle = read_string_protocol(other_ptr, other_md);
    f.ret1(u64::from(!needle.is_empty() && hay.contains(&needle)));
}
crate::swift_entry!(obuntu_strproto_contains, body_strproto_contains);

// AppKit Swift overlay: AppKit.NSApplicationMain(_:_:)
extern "C" fn body_appkit_nsappmain(f: &mut abi::Frame) {
    let argc = f.arg(0) as i32;
    let argv = f.arg(1) as *const *const std::ffi::c_char;
    if let Some(fp) = crate::frameworks::appkit::resolve("_NSApplicationMain") {
        let func: extern "C" fn(i32, *const *const std::ffi::c_char) -> i32 = unsafe { std::mem::transmute(fp) };
        let rc = func(argc, argv);
        f.ret1(rc as u32 as u64);
    } else {
        f.ret1(0);
    }
}
crate::swift_entry!(obuntu_appkit_nsappmain, body_appkit_nsappmain);

extern "C" fn body_nsnumber_int_lit(f: &mut abi::Frame) {
    let v = f.arg(0);
    let cls = objc::class_by_name("NSNumber");
    let obj = unsafe { objc::msg_send(cls, "numberWithLongLong:", &[v]) };
    f.ret1(interop::objc_retain(obj));
}
crate::swift_entry!(obuntu_nsnumber_int_lit, body_nsnumber_int_lit);

extern "C" fn body_nsnumber_bool_lit(f: &mut abi::Frame) {
    let v = f.arg(0) & 1;
    let cls = objc::class_by_name("NSNumber");
    let obj = unsafe { objc::msg_send(cls, "numberWithBool:", &[v]) };
    f.ret1(interop::objc_retain(obj));
}
crate::swift_entry!(obuntu_nsnumber_bool_lit, body_nsnumber_bool_lit);

extern "C" fn body_nsnumber_float_lit(f: &mut abi::Frame) {
    let v = f64::from_bits(f.xmm[0]);
    let cls = objc::class_by_name("NSNumber");
    let sel = objc::selector("numberWithDouble:");
    let msg: unsafe extern "C" fn(u64, u64, f64) -> u64 =
        unsafe { std::mem::transmute(objc::resolve("_objc_msgSend").unwrap() as usize) };
    let obj = unsafe { msg(cls, sel, v) };
    f.ret1(interop::objc_retain(obj));
}
crate::swift_entry!(obuntu_nsnumber_float_lit, body_nsnumber_float_lit);

extern "C" fn body_nsobject_hash_val(f: &mut abi::Frame) {
    let h = if f.self_ != 0 { unsafe { objc::msg_send(f.self_, "hash", &[]) } } else { 0 };
    f.ret1(h);
}
crate::swift_entry!(obuntu_nsobject_hash_val, body_nsobject_hash_val);

extern "C" fn body_nsobject_hash_into(f: &mut abi::Frame) {
    let hasher = f.arg(0);
    let h = if f.self_ != 0 { unsafe { objc::msg_send(f.self_, "hash", &[]) } } else { 0 };
    if hasher != 0 {
        let cur = rd64(hasher);
        wr64(hasher, cur.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ h);
    }
}
crate::swift_entry!(obuntu_nsobject_hash_into, body_nsobject_hash_into);

extern "C" fn body_os_log_init_sub_cat(f: &mut abi::Frame) {
    let sub = stdlib::string_to_rust(f.arg(0), f.arg(1));
    let cat = stdlib::string_to_rust(f.arg(2), f.arg(3));
    let c_sub = std::ffi::CString::new(sub).unwrap_or_default();
    let c_cat = std::ffi::CString::new(cat).unwrap_or_default();
    if let Some(create) = crate::frameworks::dispatch::resolve("_os_log_create") {
        let func: extern "C" fn(*const i8, *const i8) -> u64 = unsafe { std::mem::transmute(create as usize) };
        f.ret1(func(c_sub.as_ptr(), c_cat.as_ptr()));
    } else {
        f.ret1(0);
    }
}
crate::swift_entry!(obuntu_os_log_init_sub_cat, body_os_log_init_sub_cat);

extern "C" fn body_dgroup_wait(f: &mut abi::Frame) {
    if let Some(wait_fn) = crate::frameworks::dispatch::resolve("_dispatch_group_wait") {
        let func: extern "C" fn(u64, u64) -> i64 = unsafe { std::mem::transmute(wait_fn as usize) };
        let _ = func(f.self_, u64::MAX);
    }
}
crate::swift_entry!(obuntu_dgroup_wait, body_dgroup_wait);

extern "C" fn body_nsnotfound(f: &mut abi::Frame) {
    f.ret1(i64::MAX as u64);
}
crate::swift_entry!(obuntu_nsnotfound, body_nsnotfound);

extern "C" {
    fn iconv_open(to: *const std::ffi::c_char, from: *const std::ffi::c_char) -> *mut c_void;
    fn iconv(cd: *mut c_void, inbuf: *mut *mut u8, inleft: *mut usize, outbuf: *mut *mut u8, outleft: *mut usize) -> usize;
    fn iconv_close(cd: *mut c_void) -> i32;
}

/// iconv charset of an `NSStringEncoding`, and whether encoded text starts with a byte order mark.
fn encoding_charset(enc: u64) -> Option<(&'static str, &'static [u8])> {
    Some(match enc {
        1 => ("ASCII", b""),
        3 => ("EUC-JP", b""),
        4 => ("UTF-8", b""),
        5 => ("ISO-8859-1", b""),
        8 => ("CP932", b""),
        9 => ("ISO-8859-2", b""),
        10 => ("UTF-16LE", &[0xff, 0xfe]),
        11 => ("CP1251", b""),
        12 => ("CP1252", b""),
        13 => ("CP1253", b""),
        14 => ("CP1254", b""),
        15 => ("CP1250", b""),
        21 => ("ISO-2022-JP", b""),
        30 => ("MACINTOSH", b""),
        0x8c00_0100 => ("UTF-32LE", &[0xff, 0xfe, 0, 0]),
        0x9000_0100 => ("UTF-16BE", b""),
        0x9400_0100 => ("UTF-16LE", b""),
        0x9800_0100 => ("UTF-32BE", b""),
        0x9c00_0100 => ("UTF-32LE", b""),
        _ => return None,
    })
}

/// Convert `input`, or `None` when a character does not exist in the target charset.
fn iconv_convert(to: &str, from: &str, input: &[u8]) -> Option<Vec<u8>> {
    let (to, from) = (std::ffi::CString::new(to).ok()?, std::ffi::CString::new(from).ok()?);
    let cd = unsafe { iconv_open(to.as_ptr(), from.as_ptr()) };
    if cd as isize == -1 {
        return None;
    }
    let mut out = vec![0u8; input.len() * 4 + 16];
    let (mut ip, mut il) = (input.as_ptr() as *mut u8, input.len());
    let (mut op, mut ol) = (out.as_mut_ptr(), out.len());
    let r = unsafe { iconv(cd, &mut ip, &mut il, &mut op, &mut ol) };
    // return stateful charsets to their initial state
    unsafe { iconv(cd, std::ptr::null_mut(), std::ptr::null_mut(), &mut op, &mut ol) };
    unsafe { iconv_close(cd) };
    if r != 0 || il != 0 {
        return None;
    }
    let used = out.len() - ol;
    out.truncate(used);
    Some(out)
}

const ENC_NONLOSSY_ASCII: u64 = 7;

/// `NSStringEncoding` argument: `String.Encoding` is a resilient struct, so it is passed by address.
fn encoding_arg(p: u64) -> u64 {
    rd64(p)
}

fn encode_string_with_encoding(s: &str, enc: u64) -> Option<Vec<u8>> {
    if enc == ENC_NONLOSSY_ASCII {
        let mut out = String::new();
        for u in s.encode_utf16() {
            match u {
                0x5c => out.push_str("\\\\"),
                0..=0x7f => out.push(u as u8 as char),
                0x80..=0xff => out.push_str(&format!("\\{u:03o}")),
                _ => out.push_str(&format!("\\u{u:04x}")),
            }
        }
        return Some(out.into_bytes());
    }
    let (charset, bom) = encoding_charset(enc)?;
    if charset == "UTF-8" {
        return Some(s.as_bytes().to_vec());
    }
    let mut out = bom.to_vec();
    out.extend(iconv_convert(charset, "UTF-8", s.as_bytes())?);
    Some(out)
}

/// Lossy conversion: characters the encoding lacks become `?`.
fn encode_string_lossy(s: &str, enc: u64) -> Option<Vec<u8>> {
    let mut t = String::with_capacity(s.len());
    let mut buf = [0u8; 4];
    for c in s.chars() {
        t.push(if encode_string_with_encoding(c.encode_utf8(&mut buf), enc).is_some() { c } else { '?' });
    }
    encode_string_with_encoding(&t, enc)
}

fn str_to_data_opt(s: &str, enc: u64, lossy: bool) -> (u64, u64) {
    let bytes = if let Some(b) = encode_string_with_encoding(s, enc) {
        b
    } else if let (true, Some(b)) = (lossy, encode_string_lossy(s, enc)) {
        b
    } else {
        return DATA_NIL;
    };
    data_from_bytes(&bytes)
}

// StringProtocol.data(using:allowLossyConversion:) -> Data?
// Args: enc=arg(0), allowLossy=arg(1), Self_md=arg(2), Self_wt=arg(3), self_ptr=f.self_
extern "C" fn body_strproto_data_using(f: &mut abi::Frame) {
    let enc = encoding_arg(f.arg(0));
    let lossy = f.arg(1) != 0;
    let self_md = f.arg(2);
    let s = read_string_protocol(f.self_, self_md);
    let (w0, w1) = str_to_data_opt(&s, enc, lossy);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_strproto_data_using, body_strproto_data_using);

// String.data(using:allowLossyConversion:) -> Data?  (self: String in the last two arguments)
extern "C" fn body_string_data_using(f: &mut abi::Frame) {
    let s = stdlib::string_to_rust(f.arg(2), f.arg(3));
    let (w0, w1) = str_to_data_opt(&s, encoding_arg(f.arg(0)), f.arg(1) & 1 != 0);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_string_data_using, body_string_data_using);

// StringProtocol.lengthOfBytes(using:) -> Int
extern "C" fn body_strproto_len_bytes(f: &mut abi::Frame) {
    let enc = encoding_arg(f.arg(0));
    let self_md = f.arg(1);
    let s = read_string_protocol(f.self_, self_md);
    let n = encode_string_with_encoding(&s, enc).map(|b| b.len()).unwrap_or(0);
    f.ret1(n as u64);
}
crate::swift_entry!(obuntu_strproto_len_bytes, body_strproto_len_bytes);

// StringProtocol.components<T: StringProtocol>(separatedBy: T) -> [String]
extern "C" fn body_strproto_components_str(f: &mut abi::Frame) {
    let sep_ptr = f.arg(0);
    let self_md = f.arg(1);
    let sep_md = f.arg(2);
    let s = read_string_protocol(f.self_, self_md);
    let sep = read_string_protocol(sep_ptr, sep_md);
    let parts: Vec<String> = if sep.is_empty() {
        vec![s]
    } else {
        s.split(&sep).map(|p| p.to_string()).collect()
    };
    let (storage, elems) = stdlib::alloc_array_storage(stdlib::md_string(), parts.len(), parts.len());
    for (i, p) in parts.iter().enumerate() {
        let (w0, w1) = stdlib::rust_to_string(p);
        wr64(elems + (i as u64) * 16, w0);
        wr64(elems + (i as u64) * 16 + 8, w1);
    }
    f.ret1(storage);
}
crate::swift_entry!(obuntu_strproto_components_str, body_strproto_components_str);

// StringProtocol.replacingOccurrences(of:with:options:range:) -> String
// Args: target_ptr=arg(0), repl_ptr=arg(1), opts=arg(2), r_lo=arg(3), r_hi=arg(4), r_is_nil=arg(5),
//       Self_md=arg(6), T_md=arg(7), U_md=arg(8), ...
extern "C" fn body_strproto_replacing(f: &mut abi::Frame) {
    let tgt_ptr = f.arg(0);
    let repl_ptr = f.arg(1);
    let opts = f.arg(2);
    let self_md = f.arg(6);
    let tgt_md = f.arg(7);
    let repl_md = f.arg(8);
    let s = read_string_protocol(f.self_, self_md);
    let tgt = read_string_protocol(tgt_ptr, tgt_md);
    let repl = read_string_protocol(repl_ptr, repl_md);
    let out = if tgt.is_empty() {
        s
    } else if opts & 1024 != 0 {
        // NSRegularExpressionSearch: use NSString replacingOccurrencesOfString:withString:options:range:
        let ns = bridge::str_new(&s, false) as u64;
        let nt = bridge::str_new(&tgt, false) as u64;
        let nr = bridge::str_new(&repl, false) as u64;
        let len = unsafe { objc::msg_send(ns, "length", &[]) };
        let res = unsafe { objc::msg_send(ns, "stringByReplacingOccurrencesOfString:withString:options:range:", &[nt, nr, opts, 0, len]) };
        let r = nsstring_to_rust(res);
        interop::objc_release(ns);
        interop::objc_release(nt);
        interop::objc_release(nr);
        r
    } else if opts & 1 != 0 {
        // Case-insensitive literal replace
        let lo_s = s.to_lowercase();
        let lo_t = tgt.to_lowercase();
        if lo_s.len() == s.len() {
            let mut out = String::with_capacity(s.len());
            let mut pos = 0;
            while let Some(idx) = lo_s[pos..].find(&lo_t) {
                out.push_str(&s[pos..pos + idx]);
                out.push_str(&repl);
                pos += idx + lo_t.len();
            }
            out.push_str(&s[pos..]);
            out
        } else {
            s.replace(&tgt, &repl)
        }
    } else {
        s.replace(&tgt, &repl)
    };
    let (w0, w1) = stdlib::rust_to_string(&out);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_strproto_replacing, body_strproto_replacing);

// StringProtocol.range(of:options:range:locale:) -> Range<String.Index>? (lo, hi, isNil)
extern "C" fn body_strproto_range_of(f: &mut abi::Frame) {
    let needle_ptr = f.arg(0);
    let opts = f.arg(1);
    let r_lo = f.arg(2);
    let r_hi = f.arg(3);
    let r_is_nil = f.arg(4);
    // arg(5) = locale_ptr, arg(6) = Self_md, arg(7) = T_md
    let self_md = f.arg(6);
    let needle_md = f.arg(7);
    let s = read_string_protocol(f.self_, self_md);
    let needle = read_string_protocol(needle_ptr, needle_md);
    if needle.is_empty() {
        f.ret = [0, 0, 1, 0];
        return;
    }
    let (start_b, end_b) = if r_is_nil == 0 {
        let a = ((r_lo >> 16) as usize).min(s.len());
        let b = ((r_hi >> 16) as usize).min(s.len()).max(a);
        (a, b)
    } else {
        (0, s.len())
    };
    let hay = s.get(start_b..end_b).unwrap_or("");
    let ci = opts & 1 != 0;
    let backwards = opts & 4 != 0;
    let found = if ci {
        let lh = hay.to_lowercase();
        let ln = needle.to_lowercase();
        let idx = if backwards { lh.rfind(&ln) } else { lh.find(&ln) };
        idx.map(|i| (start_b + i, start_b + i + ln.len()))
    } else {
        let idx = if backwards { hay.rfind(&needle) } else { hay.find(&needle) };
        idx.map(|i| (start_b + i, start_b + i + needle.len()))
    };
    if let Some((a, b)) = found {
        let lo = ((a as u64) << 16) | 1;
        let hi = ((b as u64) << 16) | 1;
        f.ret = [lo, hi, 0, 0];
    } else {
        f.ret = [0, 0, 1, 0];
    }
}
crate::swift_entry!(obuntu_strproto_range_of, body_strproto_range_of);

extern "C" fn body_strproto_capitalized(f: &mut abi::Frame) {
    let s = read_string_protocol(f.self_, f.arg(0));
    let mut out = String::with_capacity(s.len());
    let mut cap = true;
    for ch in s.chars() {
        if ch.is_alphanumeric() {
            if cap {
                for uc in ch.to_uppercase() { out.push(uc); }
                cap = false;
            } else {
                for lc in ch.to_lowercase() { out.push(lc); }
            }
        } else {
            out.push(ch);
            cap = true;
        }
    }
    let (w0, w1) = stdlib::rust_to_string(&out);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_strproto_capitalized, body_strproto_capitalized);

extern "C" fn body_strproto_lower(f: &mut abi::Frame) {
    let s = read_string_protocol(f.self_, f.arg(0)).to_lowercase();
    let (w0, w1) = stdlib::rust_to_string(&s);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_strproto_lower, body_strproto_lower);

extern "C" fn body_strproto_upper(f: &mut abi::Frame) {
    let s = read_string_protocol(f.self_, f.arg(0)).to_uppercase();
    let (w0, w1) = stdlib::rust_to_string(&s);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_strproto_upper, body_strproto_upper);

extern "C" fn body_strproto_removing_pct(f: &mut abi::Frame) {
    let s = read_string_protocol(f.self_, f.arg(0));
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            let h = |c: u8| match c {
                b'0'..=b'9' => Some(c - b'0'),
                b'a'..=b'f' => Some(c - b'a' + 10),
                b'A'..=b'F' => Some(c - b'A' + 10),
                _ => None,
            };
            if let (Some(hi), Some(lo)) = (h(b[i + 1]), h(b[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    if let Ok(decoded) = String::from_utf8(out) {
        let (w0, w1) = stdlib::rust_to_string(&decoded);
        f.ret2(w0, w1);
    } else {
        f.ret2(0, 0);
    }
}
crate::swift_entry!(obuntu_strproto_removing_pct, body_strproto_removing_pct);

extern "C" fn body_strproto_compare_ci(f: &mut abi::Frame) {
    let other_ptr = f.arg(0);
    let self_md = f.arg(1);
    let other_md = f.arg(2);
    let a = read_string_protocol(f.self_, self_md).to_lowercase();
    let b = read_string_protocol(other_ptr, other_md).to_lowercase();
    let r: i64 = match a.cmp(&b) {
        std::cmp::Ordering::Less => -1,
        std::cmp::Ordering::Equal => 0,
        std::cmp::Ordering::Greater => 1,
    };
    f.ret1(r as u64);
}
crate::swift_entry!(obuntu_strproto_compare_ci, body_strproto_compare_ci);

extern "C" fn body_strproto_compare_cs(f: &mut abi::Frame) {
    let other_ptr = f.arg(0);
    let self_md = f.arg(1);
    let other_md = f.arg(2);
    let a = read_string_protocol(f.self_, self_md);
    let b = read_string_protocol(other_ptr, other_md);
    let r: i64 = match a.cmp(&b) {
        std::cmp::Ordering::Less => -1,
        std::cmp::Ordering::Equal => 0,
        std::cmp::Ordering::Greater => 1,
    };
    f.ret1(r as u64);
}
crate::swift_entry!(obuntu_strproto_compare_cs, body_strproto_compare_cs);

extern "C" fn body_strproto_contains_ci(f: &mut abi::Frame) {
    let other_ptr = f.arg(0);
    let self_md = f.arg(1);
    let other_md = f.arg(2);
    let a = read_string_protocol(f.self_, self_md).to_lowercase();
    let b = read_string_protocol(other_ptr, other_md).to_lowercase();
    f.ret1(a.contains(&b) as u64);
}
crate::swift_entry!(obuntu_strproto_contains_ci, body_strproto_contains_ci);

// StringProtocol.precomposedStringWithCanonicalMapping / ...CompatibilityMapping
extern "C" fn body_strproto_precomposed<const COMPATIBILITY: bool>(f: &mut abi::Frame) {
    let s = super::string_ext::compose(&read_string_protocol(f.self_, f.arg(0)), COMPATIBILITY);
    let (w0, w1) = stdlib::rust_to_string(&s);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_strproto_nfc, body_strproto_precomposed::<false>);
crate::swift_entry!(obuntu_strproto_precomposed, body_strproto_precomposed::<true>);

extern "C" fn body_strproto_write_url(f: &mut abi::Frame) {
    let url_ptr = f.arg(0);
    let _atomic = f.arg(1);
    let enc = encoding_arg(f.arg(2));
    let self_md = f.arg(3);
    let s = read_string_protocol(f.self_, self_md);
    let ns_url = if url_ptr != 0 { rd64(url_ptr) } else { 0 };
    let path_ns = if ns_url != 0 { unsafe { objc::msg_send(ns_url, "path", &[]) } } else { 0 };
    let path = nsstring_to_rust(path_ns);
    let bytes = encode_string_with_encoding(&s, enc).unwrap_or_else(|| s.as_bytes().to_vec());
    if let Err(e) = std::fs::write(&path, &bytes) {
        f.error = make_posix_error(e.raw_os_error().unwrap_or(5));
    }
}
crate::swift_entry!(obuntu_strproto_write_url, body_strproto_write_url);

extern "C" fn body_strproto_compare_opts(f: &mut abi::Frame) {
    let other_ptr = f.arg(0);
    let opts = f.arg(1);
    let self_md = f.arg(6);
    let other_md = f.arg(7);
    let a = read_string_protocol(f.self_, self_md);
    let b = read_string_protocol(other_ptr, other_md);
    let ord = if opts & 1 != 0 { a.to_lowercase().cmp(&b.to_lowercase()) } else { a.cmp(&b) };
    let r: i64 = match ord {
        std::cmp::Ordering::Less => -1,
        std::cmp::Ordering::Equal => 0,
        std::cmp::Ordering::Greater => 1,
    };
    f.ret1(r as u64);
}
crate::swift_entry!(obuntu_strproto_compare_opts, body_strproto_compare_opts);

extern "C" fn body_strproto_folding(f: &mut abi::Frame) {
    let opts = f.arg(0);
    let self_md = f.arg(2);
    let s = read_string_protocol(f.self_, self_md);
    let out = if opts & 1 != 0 { s.to_lowercase() } else { s };
    let (w0, w1) = stdlib::rust_to_string(&out);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_strproto_folding, body_strproto_folding);

extern "C" fn body_strproto_padding(f: &mut abi::Frame) {
    let new_len = f.arg(0) as usize;
    let pad_ptr = f.arg(1);
    let start_idx = f.arg(2) as usize;
    let self_md = f.arg(3);
    let pad_md = f.arg(4);
    let s = read_string_protocol(f.self_, self_md);
    let pad = read_string_protocol(pad_ptr, pad_md);
    let chars: Vec<char> = s.chars().collect();
    let out = if chars.len() >= new_len {
        chars[..new_len].iter().collect()
    } else if pad.is_empty() {
        s
    } else {
        let pchars: Vec<char> = pad.chars().collect();
        let mut r: String = chars.iter().collect();
        let mut pi = start_idx % pchars.len();
        while r.chars().count() < new_len {
            r.push(pchars[pi]);
            pi = (pi + 1) % pchars.len();
        }
        r
    };
    let (w0, w1) = stdlib::rust_to_string(&out);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_strproto_padding, body_strproto_padding);

// Error.localizedDescription -> String (self is indirect pointer to Error value in f.self_)
extern "C" fn body_error_localized_desc(f: &mut abi::Frame) {
    let err_obj = if f.self_ != 0 { rd64(f.self_) } else { 0 };
    let desc = if err_obj != 0 && !errors::is_native_error_box(err_obj) {
        let d = unsafe { objc::msg_send(err_obj, "localizedDescription", &[]) };
        nsstring_to_rust(d)
    } else {
        "Error".to_string()
    };
    let (w0, w1) = stdlib::rust_to_string(&desc);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_error_localized_desc, body_error_localized_desc);

// Numeric bridging to/from NSNumber
extern "C" fn body_int_to_nsnum(f: &mut abi::Frame) {
    let v = f.arg(0);
    let cls = objc::class_by_name("NSNumber");
    let n = unsafe { objc::msg_send(cls, "numberWithLongLong:", &[v]) };
    f.ret1(interop::objc_retain(n));
}
crate::swift_entry!(obuntu_int_to_nsnum, body_int_to_nsnum);

extern "C" fn body_bool_to_nsnum(f: &mut abi::Frame) {
    let v = f.arg(0) & 1;
    let cls = objc::class_by_name("NSNumber");
    let n = unsafe { objc::msg_send(cls, "numberWithBool:", &[v]) };
    f.ret1(interop::objc_retain(n));
}
crate::swift_entry!(obuntu_bool_to_nsnum, body_bool_to_nsnum);

extern "C" fn body_double_to_nsnum(f: &mut abi::Frame) {
    let bits = f.xmm[0];
    let cls = objc::class_by_name("NSNumber");
    let sel = objc::selector("numberWithDouble:");
    let meta = objc::object_get_class(cls);
    let imp = objc::lookup_imp_and_types(meta, sel).0;
    let n = if imp != 0 {
        let func: unsafe extern "C" fn(u64, u64, f64) -> u64 = unsafe { std::mem::transmute(imp as usize) };
        unsafe { func(cls, sel, f64::from_bits(bits)) }
    } else {
        0
    };
    f.ret1(interop::objc_retain(n));
}
crate::swift_entry!(obuntu_double_to_nsnum, body_double_to_nsnum);

extern "C" fn body_float_to_nsnum(f: &mut abi::Frame) {
    let bits = f.xmm[0] as u32;
    let d = f32::from_bits(bits) as f64;
    let cls = objc::class_by_name("NSNumber");
    let sel = objc::selector("numberWithDouble:");
    let meta = objc::object_get_class(cls);
    let imp = objc::lookup_imp_and_types(meta, sel).0;
    let n = if imp != 0 {
        let func: unsafe extern "C" fn(u64, u64, f64) -> u64 = unsafe { std::mem::transmute(imp as usize) };
        unsafe { func(cls, sel, d) }
    } else {
        0
    };
    f.ret1(interop::objc_retain(n));
}
crate::swift_entry!(obuntu_float_to_nsnum, body_float_to_nsnum);

extern "C" fn body_nsnum_to_int(f: &mut abi::Frame) {
    let n = f.arg(0);
    let v = if n != 0 { unsafe { objc::msg_send(n, "longLongValue", &[]) } } else { 0 };
    f.ret1(v);
}
crate::swift_entry!(obuntu_nsnum_to_int, body_nsnum_to_int);

extern "C" fn body_nsnum_to_int_cond(f: &mut abi::Frame) {
    let n = f.arg(0);
    let out = f.arg(1);
    if n != 0 && out != 0 {
        let v = unsafe { objc::msg_send(n, "longLongValue", &[]) };
        wr64(out, v);
        unsafe { (out as *mut u8).add(8).write(0) }; // Some
        f.ret1(1);
    } else {
        if out != 0 {
            unsafe { (out as *mut u8).add(8).write(1) }; // None
        }
        f.ret1(0);
    }
}
crate::swift_entry!(obuntu_nsnum_to_int_cond, body_nsnum_to_int_cond);

extern "C" fn body_nsnum_to_cgfloat(f: &mut abi::Frame) {
    let n = f.arg(0);
    let d = if n != 0 {
        let sel = objc::selector("doubleValue");
        let cls = objc::object_get_class(n);
        let imp = objc::lookup_imp_and_types(cls, sel).0;
        if imp != 0 {
            let func: unsafe extern "C" fn(u64, u64) -> f64 = unsafe { std::mem::transmute(imp as usize) };
            unsafe { func(n, sel) }
        } else {
            0.0
        }
    } else {
        0.0
    };
    f.fret[0] = d.to_bits();
}
crate::swift_entry!(obuntu_nsnum_to_cgfloat, body_nsnum_to_cgfloat);

extern "C" fn body_nsnum_to_cgfloat_cond(f: &mut abi::Frame) {
    let n = f.arg(0);
    let out = f.arg(1);
    if n != 0 && out != 0 {
        let sel = objc::selector("doubleValue");
        let cls = objc::object_get_class(n);
        let imp = objc::lookup_imp_and_types(cls, sel).0;
        let d = if imp != 0 {
            let func: unsafe extern "C" fn(u64, u64) -> f64 = unsafe { std::mem::transmute(imp as usize) };
            unsafe { func(n, sel) }
        } else {
            0.0
        };
        wr64(out, d.to_bits());
        unsafe { (out as *mut u8).add(8).write(0) };
        f.ret1(1);
    } else {
        if out != 0 {
            unsafe { (out as *mut u8).add(8).write(1) };
        }
        f.ret1(0);
    }
}
crate::swift_entry!(obuntu_nsnum_to_cgfloat_cond, body_nsnum_to_cgfloat_cond);

extern "C" fn body_cgpoint_to_nsval(f: &mut abi::Frame) {
    let x = f64::from_bits(f.xmm[0]);
    let y = f64::from_bits(f.xmm[1]);
    let cls = objc::class_by_name("NSValue");
    let sel = objc::selector("valueWithPoint:");
    let meta = objc::object_get_class(cls);
    let imp = objc::lookup_imp_and_types(meta, sel).0;
    let n = if imp != 0 {
        let func: unsafe extern "C" fn(u64, u64, f64, f64) -> u64 = unsafe { std::mem::transmute(imp as usize) };
        unsafe { func(cls, sel, x, y) }
    } else {
        0
    };
    f.ret1(interop::objc_retain(n));
}
crate::swift_entry!(obuntu_cgpoint_to_nsval, body_cgpoint_to_nsval);

extern "C" fn body_nsrange_desc(f: &mut abi::Frame) {
    let loc = f.arg(0);
    let len = f.arg(1);
    let s = format!("{{{loc}, {len}}}");
    let (w0, w1) = stdlib::rust_to_string(&s);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_nsrange_desc, body_nsrange_desc);

extern "C" fn body_nsfh_read_upto(f: &mut abi::Frame) {
    let count = f.arg(0);
    let fh = f.self_;
    let d = if fh != 0 { unsafe { objc::msg_send(fh, "readDataOfLength:", &[count]) } } else { 0 };
    let (w0, w1) = opt_data_from_ns(d);
    // `read(upToCount:)` is nil at end of file
    let (w0, w1) = if (w0, w1) == DATA_EMPTY { DATA_NIL } else { (w0, w1) };
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_nsfh_read_upto, body_nsfh_read_upto);

extern "C" fn body_nsfh_seek_end(f: &mut abi::Frame) {
    let fh = f.self_;
    let off = if fh != 0 { unsafe { objc::msg_send(fh, "seekToEndOfFile", &[]) } } else { 0 };
    f.ret1(off);
}
crate::swift_entry!(obuntu_nsfh_seek_end, body_nsfh_seek_end);

extern "C" fn body_binary_int_formatted(f: &mut abi::Frame) {
    let v = if f.self_ != 0 { rd64(f.self_) as i64 } else { 0 };
    let (w0, w1) = stdlib::rust_to_string(&v.to_string());
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_binary_int_formatted, body_binary_int_formatted);

extern "C" fn body_float_formatted(f: &mut abi::Frame) {
    let md = f.arg(0);
    let s = if f.self_ != 0 {
        if md == metadata::builtins().f32 {
            format!("{}", f32::from_bits(rd32(f.self_)))
        } else {
            format!("{}", f64::from_bits(rd64(f.self_)))
        }
    } else {
        "0".to_string()
    };
    let (w0, w1) = stdlib::rust_to_string(&s);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_float_formatted, body_float_formatted);

extern "C" fn body_os_logger_sub_cat(f: &mut abi::Frame) {
    let sub = stdlib::string_to_rust(f.arg(0), f.arg(1));
    let cat = stdlib::string_to_rust(f.arg(2), f.arg(3));
    let c_sub = std::ffi::CString::new(sub).unwrap_or_default();
    let c_cat = std::ffi::CString::new(cat).unwrap_or_default();
    let log = if let Some(create) = crate::frameworks::libc_shim::resolve("_os_log_create") {
        let func: extern "C" fn(*const i8, *const i8) -> u64 = unsafe { std::mem::transmute(create as usize) };
        func(c_sub.as_ptr(), c_cat.as_ptr())
    } else {
        1
    };
    f.ret1(log);
}
crate::swift_entry!(obuntu_os_logger_sub_cat, body_os_logger_sub_cat);

fn decode_bytes_with_encoding(bytes: &[u8], enc: u64) -> Option<String> {
    if enc == ENC_NONLOSSY_ASCII {
        let mut units = Vec::new();
        let mut i = 0;
        while i < bytes.len() {
            let rest = &bytes[i..];
            let num = |from: usize, n: usize, radix| {
                rest.get(from..from + n).and_then(|d| std::str::from_utf8(d).ok()).and_then(|d| u16::from_str_radix(d, radix).ok())
            };
            let (u, n) = match rest {
                [b'\\', b'\\', ..] => (0x5c, 2),
                [b'\\', b'u', ..] => (num(2, 4, 16)?, 6),
                [b'\\', ..] => (num(1, 3, 8)?, 4),
                [c, ..] if *c < 0x80 => (*c as u16, 1),
                _ => return None,
            };
            units.push(u);
            i += n;
        }
        return String::from_utf16(&units).ok();
    }
    let (charset, bom) = encoding_charset(enc)?;
    let (charset, body) = match bytes {
        // `.utf16` / `.utf32` honour a byte order mark
        [0xff, 0xfe, 0, 0, ..] if bom.len() == 4 => ("UTF-32LE", &bytes[4..]),
        [0, 0, 0xfe, 0xff, ..] if bom.len() == 4 => ("UTF-32BE", &bytes[4..]),
        [0xff, 0xfe, ..] if bom.len() == 2 => ("UTF-16LE", &bytes[2..]),
        [0xfe, 0xff, ..] if bom.len() == 2 => ("UTF-16BE", &bytes[2..]),
        _ => (charset, bytes),
    };
    String::from_utf8(if charset == "UTF-8" { body.to_vec() } else { iconv_convert("UTF-8", charset, body)? }).ok()
}

extern "C" fn body_string_cstr_enc(f: &mut abi::Frame) {
    let ptr = f.arg(0);
    let enc = encoding_arg(f.arg(1));
    if ptr == 0 {
        f.ret2(0, 0);
        return;
    }
    let bytes = unsafe { std::ffi::CStr::from_ptr(ptr as *const i8) }.to_bytes();
    if let Some(s) = decode_bytes_with_encoding(bytes, enc) {
        let (w0, w1) = stdlib::rust_to_string(&s);
        f.ret2(w0, w1);
    } else {
        f.ret2(0, 0);
    }
}
crate::swift_entry!(obuntu_string_cstr_enc, body_string_cstr_enc);

extern "C" fn body_string_data_enc(f: &mut abi::Frame) {
    // String.init?(data: __shared Data, encoding: String.Encoding): encoding is a resilient
    // struct, passed indirectly.
    let bytes = data_words_to_vec(f.arg(0), f.arg(1));
    let enc = encoding_arg(f.arg(2));
    if let Some(s) = decode_bytes_with_encoding(&bytes, enc) {
        let (w0, w1) = stdlib::rust_to_string(&s);
        f.ret2(w0, w1);
    } else {
        f.ret2(0, 0);
    }
}
crate::swift_entry!(obuntu_string_data_enc, body_string_data_enc);

extern "C" fn body_string_utf16_units(f: &mut abi::Frame) {
    let ptr = f.arg(0);
    let count = f.arg(1) as usize;
    if ptr == 0 || count == 0 || count > (64 << 20) {
        let (w0, w1) = stdlib::rust_to_string("");
        f.ret2(w0, w1);
        return;
    }
    let slice = unsafe { std::slice::from_raw_parts(ptr as *const u16, count) };
    let s = String::from_utf16_lossy(slice);
    let (w0, w1) = stdlib::rust_to_string(&s);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_string_utf16_units, body_string_utf16_units);

fn make_posix_error(code: i32) -> u64 {
    let cls = objc::class_by_name("NSError");
    let dom = bridge::str_new("NSPOSIXErrorDomain", false) as u64;
    let err = unsafe { objc::msg_send(cls, "errorWithDomain:code:userInfo:", &[dom, code as i64 as u64, 0]) };
    interop::objc_release(dom);
    interop::objc_retain(err)
}

extern "C" fn body_string_contents_url_enc(f: &mut abi::Frame) {
    let url_ptr = f.arg(0);
    let enc = encoding_arg(f.arg(1));
    let ns_url = if url_ptr != 0 { rd64(url_ptr) } else { 0 };
    let path_ns = if ns_url != 0 { unsafe { objc::msg_send(ns_url, "path", &[]) } } else { 0 };
    let path = nsstring_to_rust(path_ns);
    match std::fs::read(&path) {
        Ok(bytes) => {
            let s = decode_bytes_with_encoding(&bytes, enc).unwrap_or_else(|| String::from_utf8_lossy(&bytes).into_owned());
            let (w0, w1) = stdlib::rust_to_string(&s);
            f.ret2(w0, w1);
        }
        Err(e) => {
            f.error = make_posix_error(e.raw_os_error().unwrap_or(2));
            f.ret2(0, 0);
        }
    }
}
crate::swift_entry!(obuntu_string_contents_url_enc, body_string_contents_url_enc);

extern "C" fn body_string_contents_url(f: &mut abi::Frame) {
    let url_ptr = f.arg(0);
    let ns_url = if url_ptr != 0 { rd64(url_ptr) } else { 0 };
    let path_ns = if ns_url != 0 { unsafe { objc::msg_send(ns_url, "path", &[]) } } else { 0 };
    let path = nsstring_to_rust(path_ns);
    match std::fs::read_to_string(&path) {
        Ok(s) => {
            let (w0, w1) = stdlib::rust_to_string(&s);
            f.ret2(w0, w1);
        }
        Err(e) => {
            f.error = make_posix_error(e.raw_os_error().unwrap_or(2));
            f.ret2(0, 0);
        }
    }
}
crate::swift_entry!(obuntu_string_contents_url, body_string_contents_url);

extern "C" fn body_string_contents_file(f: &mut abi::Frame) {
    let path = stdlib::string_to_rust(f.arg(0), f.arg(1));
    match std::fs::read_to_string(&path) {
        Ok(s) => {
            let (w0, w1) = stdlib::rust_to_string(&s);
            f.ret2(w0, w1);
        }
        Err(e) => {
            f.error = make_posix_error(e.raw_os_error().unwrap_or(2));
            f.ret2(0, 0);
        }
    }
}
crate::swift_entry!(obuntu_string_contents_file, body_string_contents_file);


extern "C" fn body_string_from_nsstring(f: &mut abi::Frame) {
    let ns = f.arg(0);
    let s = if ns != 0 {
        let cptr = unsafe { objc::msg_send(ns, "UTF8String", &[]) };
        if cptr != 0 { abi::cstr(cptr) } else { String::new() }
    } else {
        String::new()
    };
    let (w0, w1) = stdlib::rust_to_string(&s);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_string_from_nsstring, body_string_from_nsstring);

extern "C" fn body_string_from_utf8_cstr(f: &mut abi::Frame) {
    let ptr = f.arg(0);
    if ptr == 0 {
        f.ret2(0, 0);
        return;
    }
    let s = abi::cstr(ptr);
    let (w0, w1) = stdlib::rust_to_string(&s);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_string_from_utf8_cstr, body_string_from_utf8_cstr);

// String.Encoding static members: resilient struct results are written through the result pointer.
extern "C" fn body_strenc_ascii(f: &mut abi::Frame) {
    wr64(f.indirect, 0x1);
}
crate::swift_entry!(obuntu_strenc_ascii, body_strenc_ascii);
extern "C" fn body_strenc_utf8(f: &mut abi::Frame) {
    wr64(f.indirect, 0x4);
}
crate::swift_entry!(obuntu_strenc_utf8, body_strenc_utf8);
extern "C" fn body_strenc_latin1(f: &mut abi::Frame) {
    wr64(f.indirect, 0x5);
}
crate::swift_entry!(obuntu_strenc_latin1, body_strenc_latin1);
extern "C" fn body_strenc_nonlossy(f: &mut abi::Frame) {
    wr64(f.indirect, 0x7);
}
crate::swift_entry!(obuntu_strenc_nonlossy, body_strenc_nonlossy);
extern "C" fn body_strenc_shiftjis(f: &mut abi::Frame) {
    wr64(f.indirect, 0x8);
}
crate::swift_entry!(obuntu_strenc_shiftjis, body_strenc_shiftjis);
extern "C" fn body_strenc_utf16(f: &mut abi::Frame) {
    wr64(f.indirect, 0xa);
}
crate::swift_entry!(obuntu_strenc_utf16, body_strenc_utf16);
extern "C" fn body_strenc_utf32(f: &mut abi::Frame) {
    wr64(f.indirect, 0x8c000100);
}
crate::swift_entry!(obuntu_strenc_utf32, body_strenc_utf32);
extern "C" fn body_strenc_utf16be(f: &mut abi::Frame) {
    wr64(f.indirect, 0x90000100);
}
crate::swift_entry!(obuntu_strenc_utf16be, body_strenc_utf16be);
extern "C" fn body_strenc_utf16le(f: &mut abi::Frame) {
    wr64(f.indirect, 0x94000100);
}
crate::swift_entry!(obuntu_strenc_utf16le, body_strenc_utf16le);
extern "C" fn body_strenc_utf32be(f: &mut abi::Frame) {
    wr64(f.indirect, 0x98000100);
}
crate::swift_entry!(obuntu_strenc_utf32be, body_strenc_utf32be);
extern "C" fn body_strenc_utf32le(f: &mut abi::Frame) {
    wr64(f.indirect, 0x9c000100);
}
crate::swift_entry!(obuntu_strenc_utf32le, body_strenc_utf32le);
// String.Encoding.init(rawValue:)
extern "C" fn body_strenc_raw(f: &mut abi::Frame) {
    wr64(f.indirect, f.arg(0));
}
crate::swift_entry!(obuntu_strenc_raw, body_strenc_raw);
extern "C" fn body_strenc_raw_get(f: &mut abi::Frame) {
    f.ret1(rd64(f.self_));
}
crate::swift_entry!(obuntu_strenc_raw_get, body_strenc_raw_get);
extern "C" fn body_strenc_eq(f: &mut abi::Frame) {
    f.ret1(u64::from(rd64(f.arg(0)) == rd64(f.arg(1))));
}
crate::swift_entry!(obuntu_strenc_eq, body_strenc_eq);
extern "C" fn body_strenc_hash_into(f: &mut abi::Frame) {
    stdlib::hasher_combine_u64(f.arg(0), rd64(f.self_));
}
crate::swift_entry!(obuntu_strenc_hash_into, body_strenc_hash_into);
fn strenc_hash(v: u64, seed: u64) -> u64 {
    let mut h = [0u64; 12];
    let p = h.as_mut_ptr() as u64;
    stdlib::hasher_init(p, seed);
    stdlib::hasher_combine_u64(p, v);
    stdlib::hasher_finalize(p)
}
extern "C" fn body_strenc_hash_value(f: &mut abi::Frame) {
    f.ret1(strenc_hash(rd64(f.self_), 0));
}
crate::swift_entry!(obuntu_strenc_hash_value, body_strenc_hash_value);
extern "C" fn body_strenc_raw_hash(f: &mut abi::Frame) {
    f.ret1(strenc_hash(rd64(f.self_), f.arg(0)));
}
crate::swift_entry!(obuntu_strenc_raw_hash, body_strenc_raw_hash);

fn strenc_equatable_wt() -> u64 {
    static W: OnceLock<u64> = OnceLock::new();
    *W.get_or_init(|| stdlib::make_witness_table(stdlib::proto_equatable(), t_str_encoding().0, &[crate::entry_addr!(obuntu_strenc_eq)]))
}
fn strenc_hashable_wt() -> u64 {
    static W: OnceLock<u64> = OnceLock::new();
    *W.get_or_init(|| {
        stdlib::make_witness_table(
            stdlib::proto_hashable(),
            t_str_encoding().0,
            &[
                strenc_equatable_wt(),
                crate::entry_addr!(obuntu_strenc_hash_value),
                crate::entry_addr!(obuntu_strenc_hash_into),
                crate::entry_addr!(obuntu_strenc_raw_hash),
            ],
        )
    })
}

extern "C" fn body_runloop_stride_ms(f: &mut abi::Frame) {
    let ms = f.arg(0) as i64 as f64;
    let secs = ms / 1000.0;
    f.fret[0] = secs.to_bits();
    if f.indirect != 0 {
        wr64(f.indirect, secs.to_bits());
    }
}
crate::swift_entry!(obuntu_runloop_stride_ms, body_runloop_stride_ms);

// ---------------------------------------------------------------- Resolution

// ---- Foundation.NSLocalizedString & Foundation.__DataStorage ----

extern "C" fn body_ns_localized_string(f: &mut abi::Frame) {
    // (key: String, tableName: String?, bundle: NSBundle, value: String, comment: String) -> String
    let key = stdlib::string_to_rust(f.arg(0), f.arg(1));
    let tbl_w0 = f.arg(2);
    let tbl_w1 = f.arg(3);
    let table_opt = if tbl_w1 != 0 { Some(stdlib::string_to_rust(tbl_w0, tbl_w1)) } else { None };
    let bundle = f.arg(4);
    let val = stdlib::string_to_rust(f.arg(5), f.arg(6));
    let result = if bundle >= 0x1000 {
        let k_ns = bridge::str_new(&key, false) as u64;
        let v_ns = if val.is_empty() { 0 } else { bridge::str_new(&val, false) as u64 };
        let t_ns = table_opt.as_ref().map(|t| bridge::str_new(t, false) as u64).unwrap_or(0);
        let loc = unsafe { objc::msg_send(bundle, "localizedStringForKey:value:table:", &[k_ns, v_ns, t_ns]) };
        let out = if loc != 0 {
            let utf8 = unsafe { objc::msg_send(loc, "UTF8String", &[]) };
            let s = abi::cstr(utf8);
            if !s.is_empty() { s } else if !val.is_empty() { val } else { key }
        } else if !val.is_empty() {
            val
        } else {
            key
        };
        bridge::release(k_ns as _);
        if v_ns != 0 { bridge::release(v_ns as _); }
        if t_ns != 0 { bridge::release(t_ns as _); }
        out
    } else if !val.is_empty() {
        val
    } else {
        key
    };
    let (r0, r1) = stdlib::rust_to_string(&result);
    f.ret2(r0, r1);
}
crate::swift_entry!(obuntu_ns_localized_string, body_ns_localized_string);

// Foundation.__DataStorage class layout:
// +0: isa, +8: refCounts, +16: _bytes (*mut u8), +24: _length (usize), +32: _capacity (usize),
// +40: _offset (usize), +48: _dealloc_fn, +56: _dealloc_ctx, +64: _owns (u8)
extern "C" fn body_ds_destroy(f: &mut abi::Frame) {
    let obj = f.self_;
    if obj >= 0x1000 {
        let bytes = rd64(obj + 16);
        let len = rd64(obj + 24);
        let dfn = rd64(obj + 48);
        let dctx = rd64(obj + 56);
        let owns = rd8(obj + 64);
        if bytes != 0 {
            if dfn != 0 {
                let mut c = abi::SwiftCall { func: dfn, self_: dctx, gpr: [bytes, len, 0, 0, 0, 0], ..Default::default() };
                abi::invoke(&mut c);
            } else if owns != 0 {
                heap::swift_slowDealloc(bytes, len as usize, 7);
            }
        }
        heap::swift_deallocObject(obj, 72, 7);
    }
}
crate::swift_entry!(obuntu_ds_destroy, body_ds_destroy);

extern "C" fn body_data_range_destroy(f: &mut abi::Frame) {
    heap::swift_deallocObject(f.self_, 32, 7);
}
crate::swift_entry!(obuntu_data_range_destroy, body_data_range_destroy);

/// `Data.RangeReference`: final class { lowerBound: Int, upperBound: Int }
extern "C" fn ma_data_range_reference(_req: u64) -> metadata::MetadataResponse {
    static MD: OnceLock<u64> = OnceLock::new();
    let m = *MD.get_or_init(|| {
        let full = super::arena::alloc(16 + 80, 16);
        wr64(full, crate::entry_addr!(obuntu_data_range_destroy));
        wr64(full + 8, metadata::builtins().native);
        let md = full + 16;
        wr64(md, interop::swift_object_metaclass());
        wr64(md + 8, interop::swift_object_class());
        wr64(md + 32, 2);
        wr32(md + 40, metadata::CF_USES_SWIFT_REFCOUNTING);
        wr32(md + 48, 32);
        abi::wr16(md + 52, 7);
        wr32(md + 56, 96);
        wr32(md + 60, 16);
        md
    });
    metadata::MetadataResponse { value: m, state: metadata::STATE_COMPLETE }
}

extern "C" fn ma_data_storage(_req: u64) -> metadata::MetadataResponse {
    static MD: OnceLock<u64> = OnceLock::new();
    let m = *MD.get_or_init(|| {
        let full = super::arena::alloc(16 + 80, 16);
        wr64(full, crate::entry_addr!(obuntu_ds_destroy));
        wr64(full + 8, metadata::builtins().native);
        let md = full + 16;
        wr64(md, interop::swift_object_metaclass());
        wr64(md + 8, interop::swift_object_class());
        wr64(md + 32, 2);
        wr32(md + 40, metadata::CF_USES_SWIFT_REFCOUNTING);
        wr32(md + 48, 72);
        abi::wr16(md + 52, 7);
        wr32(md + 56, 80);
        wr32(md + 60, 16);
        md
    });
    metadata::MetadataResponse { value: m, state: metadata::STATE_COMPLETE }
}

fn ds_init_common(obj: u64, src: u64, len: usize, cap: usize, copy: bool, dfn: u64, dctx: u64, offset: usize) -> u64 {
    let real_cap = cap.max(len);
    let (ptr, owns) = if copy || (src == 0 && real_cap > 0) {
        let p = if real_cap > 0 {
            let p = heap::swift_slowAlloc(real_cap, 7);
            unsafe { std::ptr::write_bytes(p as *mut u8, 0, real_cap) };
            if src != 0 && len > 0 {
                unsafe { std::ptr::copy_nonoverlapping(src as *const u8, p as *mut u8, len) };
            }
            p
        } else {
            0
        };
        (p, 1u8)
    } else {
        (src, 0u8)
    };
    wr64(obj + 16, ptr);
    wr64(obj + 24, len as u64);
    wr64(obj + 32, real_cap as u64);
    wr64(obj + 40, offset as u64);
    wr64(obj + 48, if copy { 0 } else { dfn });
    wr64(obj + 56, if copy { 0 } else { dctx });
    wr8(obj + 64, owns);
    obj
}

extern "C" fn body_ds_init_bytes_len(f: &mut abi::Frame) {
    let obj = if f.self_ >= 0x1000 { f.self_ } else { heap::swift_allocObject(ma_data_storage(0).value, 72, 7) };
    let src = f.arg(0);
    let len = (f.arg(1) as i64).max(0) as usize;
    f.ret1(ds_init_common(obj, src, len, len, true, 0, 0, 0));
}
crate::swift_entry!(obuntu_ds_init_bytes_len, body_ds_init_bytes_len);

extern "C" fn body_ds_init_full(f: &mut abi::Frame) {
    let obj = if f.self_ >= 0x1000 { f.self_ } else { heap::swift_allocObject(ma_data_storage(0).value, 72, 7) };
    let src = f.arg(0);
    let len = (f.arg(1) as i64).max(0) as usize;
    let copy = (f.arg(2) & 1) != 0;
    let dfn = f.arg(3);
    let dctx = f.arg(4);
    let offset = (f.arg(5) as i64).max(0) as usize;
    f.ret1(ds_init_common(obj, src, len, len, copy, dfn, dctx, offset));
}
crate::swift_entry!(obuntu_ds_init_full, body_ds_init_full);

extern "C" fn body_ds_init_len(f: &mut abi::Frame) {
    let obj = if f.self_ >= 0x1000 { f.self_ } else { heap::swift_allocObject(ma_data_storage(0).value, 72, 7) };
    let len = (f.arg(0) as i64).max(0) as usize;
    f.ret1(ds_init_common(obj, 0, len, len, true, 0, 0, 0));
}
crate::swift_entry!(obuntu_ds_init_len, body_ds_init_len);

extern "C" fn body_ds_init_cap(f: &mut abi::Frame) {
    let obj = if f.self_ >= 0x1000 { f.self_ } else { heap::swift_allocObject(ma_data_storage(0).value, 72, 7) };
    let cap = (f.arg(0) as i64).max(0) as usize;
    f.ret1(ds_init_common(obj, 0, 0, cap, true, 0, 0, 0));
}
crate::swift_entry!(obuntu_ds_init_cap, body_ds_init_cap);

extern "C" fn body_ds_bytes(f: &mut abi::Frame) {
    f.ret1(if f.self_ >= 0x1000 { rd64(f.self_ + 16) } else { 0 });
}
crate::swift_entry!(obuntu_ds_bytes, body_ds_bytes);

extern "C" fn body_ds_length(f: &mut abi::Frame) {
    f.ret1(if f.self_ >= 0x1000 { rd64(f.self_ + 24) } else { 0 });
}
crate::swift_entry!(obuntu_ds_length, body_ds_length);

extern "C" fn body_ds_offset(f: &mut abi::Frame) {
    f.ret1(if f.self_ >= 0x1000 { rd64(f.self_ + 40) } else { 0 });
}
crate::swift_entry!(obuntu_ds_offset, body_ds_offset);

extern "C" fn body_ds_cap_resume(_f: &mut abi::Frame) {}
crate::swift_entry!(obuntu_ds_cap_resume, body_ds_cap_resume);

extern "C" fn body_ds_cap_modify(f: &mut abi::Frame) {
    // Modify coroutine: returns (continuation_fn, ptr_to_capacity)
    let ptr = if f.self_ >= 0x1000 { f.self_ + 32 } else { 0 };
    f.ret2(crate::entry_addr!(obuntu_ds_cap_resume), ptr);
}
// DeveloperToolsSupport.ImageResource / ColorResource: 24-byte struct (name: String (16B), bundle: NSBundle (8B))
fn t_dts_image_resource() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| {
        stdlib::make_struct_type("DeveloperToolsSupport", "ImageResource", &[stdlib::md_string(), metadata::any_object_metadata()])
    })
}
fn desc_dts_image_resource() -> u64 { t_dts_image_resource().0 }
fn md_dts_image_resource() -> u64 { t_dts_image_resource().1 }
extern "C" fn ma_dts_image_resource(_req: u64) -> metadata::MetadataResponse {
    metadata::MetadataResponse { value: md_dts_image_resource(), state: 0 }
}
fn t_dts_color_resource() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| {
        stdlib::make_struct_type("DeveloperToolsSupport", "ColorResource", &[stdlib::md_string(), metadata::any_object_metadata()])
    })
}
fn desc_dts_color_resource() -> u64 { t_dts_color_resource().0 }
fn md_dts_color_resource() -> u64 { t_dts_color_resource().1 }
extern "C" fn ma_dts_color_resource(_req: u64) -> metadata::MetadataResponse {
    metadata::MetadataResponse { value: md_dts_color_resource(), state: 0 }
}
extern "C" fn body_dts_resource_init(f: &mut abi::Frame) {
    // init(name: __owned String, bundle: __owned Bundle): resilient result through the result pointer
    for i in 0..3 {
        wr64(f.indirect + 8 * i, f.arg(i as usize));
    }
}
crate::swift_entry!(obuntu_dts_resource_init, body_dts_resource_init);

// NSMenuItem.sectionHeader(title: String) -> NSMenuItem
extern "C" fn body_nsmenuitem_section_header(f: &mut abi::Frame) {
    let title = stdlib::string_to_rust(f.arg(0), f.arg(1));
    let cls = if f.self_ >= 0x10000 { metadata::class_object_of(f.self_) } else { objc::class_by_name("NSMenuItem") };
    let ns_title = bridge::str_new(&title, false) as u64;
    let item = if cls != 0 {
        unsafe { objc::msg_send(cls, "sectionHeaderWithTitle:", &[ns_title]) }
    } else {
        0
    };
    interop::objc_release(ns_title);
    f.ret1(if item != 0 { interop::objc_retain(item) } else { 0 });
}
crate::swift_entry!(obuntu_nsmenuitem_section_header, body_nsmenuitem_section_header);

// NSImage.init(resource: DeveloperToolsSupport.ImageResource) -> NSImage
extern "C" fn body_nsimage_init_resource(f: &mut abi::Frame) {
    // the resource is a resilient struct: passed by address, consumed here
    let resource = f.arg(0);
    let name = stdlib::string_to_rust(rd64(resource), rd64(resource + 8));
    let bundle = rd64(resource + 16);
    let cls = if f.self_ >= 0x10000 { metadata::class_object_of(f.self_) } else { objc::class_by_name("NSImage") };
    let ns_name = bridge::str_new(&name, false) as u64;
    let mut img = 0u64;
    if bundle >= 0x10000 {
        img = unsafe { objc::msg_send(bundle, "imageForResource:", &[ns_name]) };
        if img == 0 {
            for ext in ["png", "pdf", "tiff", "icns", "jpg", "jpeg", "svg"] {
                let ns_ext = bridge::str_new(ext, false) as u64;
                let path = unsafe { objc::msg_send(bundle, "pathForResource:ofType:", &[ns_name, ns_ext]) };
                interop::objc_release(ns_ext);
                if path != 0 {
                    let alloc = unsafe { objc::msg_send(cls, "alloc", &[]) };
                    img = unsafe { objc::msg_send(alloc, "initWithContentsOfFile:", &[path]) };
                    if img != 0 {
                        break;
                    }
                }
            }
        }
    }
    if img == 0 && cls != 0 {
        img = unsafe { objc::msg_send(cls, "imageNamed:", &[ns_name]) };
    }
    interop::objc_release(ns_name);
    if img == 0 && cls != 0 {
        let alloc = unsafe { objc::msg_send(cls, "alloc", &[]) };
        img = unsafe { objc::msg_send(alloc, "init", &[]) };
    }
    metadata::vwt_destroy(md_dts_image_resource(), resource);
    f.ret1(if img != 0 { interop::objc_retain(img) } else { 0 });
}
crate::swift_entry!(obuntu_nsimage_init_resource, body_nsimage_init_resource);

// NSColor.init(resource: DeveloperToolsSupport.ColorResource) -> NSColor
extern "C" fn body_nscolor_init_resource(f: &mut abi::Frame) {
    // the resource is a resilient struct: passed by address, consumed here
    let resource = f.arg(0);
    let name = stdlib::string_to_rust(rd64(resource), rd64(resource + 8));
    let bundle = rd64(resource + 16);
    let cls = if f.self_ >= 0x10000 { metadata::class_object_of(f.self_) } else { objc::class_by_name("NSColor") };
    let ns_name = bridge::str_new(&name, false) as u64;
    let mut col = if cls != 0 {
        unsafe { objc::msg_send(cls, "colorNamed:bundle:", &[ns_name, bundle]) }
    } else {
        0
    };
    interop::objc_release(ns_name);
    if col == 0 && cls != 0 {
        col = unsafe { objc::msg_send(cls, "labelColor", &[]) };
    }
    metadata::vwt_destroy(md_dts_color_resource(), resource);
    f.ret1(if col != 0 { interop::objc_retain(col) } else { 0 });
}
crate::swift_entry!(obuntu_nscolor_init_resource, body_nscolor_init_resource);

extern "C" fn body_appintents_update_shortcuts(_f: &mut abi::Frame) {
    let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
    let dir = std::path::PathBuf::from(home).join(".local/share/obuntu-mac/shortcuts");
    let _ = std::fs::create_dir_all(&dir);
    let app = crate::frameworks::corefoundation::cf::bridge::bundle_identifier_string()
        .unwrap_or_else(|| "app".into());
    let _ = std::fs::write(dir.join(format!("{app}.synced")), b"ok\n");
}
crate::swift_entry!(obuntu_appintents_update_shortcuts, body_appintents_update_shortcuts);

crate::swift_entry!(obuntu_ds_cap_modify, body_ds_cap_modify);

extern "C" fn body_string_bytes_enc(f: &mut abi::Frame) {
    // String.init?<S: Sequence>(bytes: S, encoding: String.Encoding) where S.Element == UInt8
    // arg(0) = ptr to S, arg(1) = encoding rawValue, arg(2) = S metadata, arg(3) = S:Sequence wt
    let s_ptr = f.arg(0);
    let enc = encoding_arg(f.arg(1));
    let s_md = f.arg(2);
    let mut bytes: Vec<u8> = Vec::new();
    if s_ptr >= 0x1000 {
        let tname = if s_md >= 0x1000 { generic::type_name(s_md, false) } else { String::new() };
        if tname.contains("Data") {
            bytes = data_words_to_vec(rd64(s_ptr), rd64(s_ptr + 8));
        } else if tname.contains("UnsafeRawBufferPointer") || tname.contains("UnsafeMutableRawBufferPointer") {
            let start = rd64(s_ptr);
            let end = rd64(s_ptr + 8);
            if start >= 0x1000 && end > start {
                let n = ((end - start) as usize).min(64 << 20);
                bytes.extend_from_slice(unsafe { std::slice::from_raw_parts(start as *const u8, n) });
            }
        } else if tname.contains("UnsafeBufferPointer") || tname.contains("UnsafeMutableBufferPointer") {
            let base = rd64(s_ptr);
            let count = (rd64(s_ptr + 8) as usize).min(64 << 20);
            if base >= 0x1000 && count > 0 {
                bytes.extend_from_slice(unsafe { std::slice::from_raw_parts(base as *const u8, count) });
            }
        } else {
            // Array<UInt8> / ContiguousArray<UInt8> / ArraySlice<UInt8>
            let storage = rd64(s_ptr);
            if storage >= 0x1000 && storage != stdlib::empty_array_storage() {
                if !interop::is_native_object(storage) {
                    let n = unsafe { objc::msg_send(storage, "count", &[]) } as usize;
                    for i in 0..n.min(64 << 20) {
                        let o = unsafe { objc::msg_send(storage, "objectAtIndex:", &[i as u64]) };
                        let b = unsafe { objc::msg_send(o, "unsignedCharValue", &[]) } as u8;
                        bytes.push(b);
                    }
                } else {
                    let count = (rd64(storage + 16) as usize).min(64 << 20);
                    let base = storage + 32;
                    bytes.extend_from_slice(unsafe { std::slice::from_raw_parts(base as *const u8, count) });
                }
            }
        }
    }
    let decoded = match enc {
        1 | 4 => String::from_utf8(bytes).ok(), // ASCII / UTF-8
        5 => Some(bytes.iter().map(|&b| b as char).collect()), // ISO Latin-1
        10 => {
            // UTF-16
            let u16s: Vec<u16> = bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
            String::from_utf16(&u16s).ok()
        }
        _ => Some(String::from_utf8_lossy(&bytes).into_owned()),
    };
    match decoded {
        Some(s) => {
            let (w0, w1) = stdlib::rust_to_string(&s);
            f.ret2(w0, w1);
        }
        None => f.ret2(0, 0),
    }
}
crate::swift_entry!(obuntu_string_bytes_enc, body_string_bytes_enc);

// ---------------------------------------------------------------- NSFileManager Swift Foundation overlay

/// `NSFileManager.enumerator(at:includingPropertiesForKeys:options:errorHandler:) -> NSDirectoryEnumerator?`
/// self_ = NSFileManager, arg(0) = *const URL (*const NSURL), arg(1) = [URLResourceKey]? (Swift Array or 0),
/// arg(2) = DirectoryEnumerationOptions (u64), arg(3..4) = errorHandler closure?
extern "C" fn body_fm_enumerator_at_url(f: &mut abi::Frame) {
    let fm = f.self_;
    let url_ptr = f.arg(0);
    let _keys_arr = f.arg(1);
    let opts = f.arg(2);
    let ns_url = if url_ptr >= 0x10000 { rd64(url_ptr) } else { 0 };
    if fm == 0 || ns_url == 0 {
        f.ret1(0);
        return;
    }
    let res = unsafe {
        objc::msg_send(
            fm,
            "enumeratorAtURL:includingPropertiesForKeys:options:errorHandler:",
            &[ns_url, 0, opts, 0],
        )
    };
    let owned = if res != 0 { interop::objc_retain(res) } else { 0 };
    f.ret1(owned);
}
crate::swift_entry!(obuntu_fm_enumerator_at_url, body_fm_enumerator_at_url);

/// `NSFileManager.replaceItemAt(_:withItemAt:backupItemName:options:) throws -> URL?`
extern "C" fn body_fm_replace_item_at(f: &mut abi::Frame) {
    let fm = f.self_;
    let orig_ptr = f.arg(0);
    let new_ptr = f.arg(1);
    let backup_ns = if f.arg(3) != 0 {
        let s = stdlib::string_to_rust(f.arg(2), f.arg(3));
        bridge::str_new(&s, false) as u64
    } else {
        0
    };
    let opts = f.arg(4);
    let orig_url = if orig_ptr >= 0x10000 { rd64(orig_ptr) } else { 0 };
    let new_url = if new_ptr >= 0x10000 { rd64(new_ptr) } else { 0 };
    let mut out_url: u64 = 0;
    let mut err_obj: u64 = 0;
    let ok = if fm != 0 && orig_url != 0 && new_url != 0 {
        unsafe {
            objc::msg_send(
                fm,
                "replaceItemAtURL:withItemAtURL:backupItemName:options:resultingItemURL:error:",
                &[
                    orig_url,
                    new_url,
                    backup_ns,
                    opts,
                    &mut out_url as *mut u64 as u64,
                    &mut err_obj as *mut u64 as u64,
                ],
            )
        }
    } else {
        0
    };
    if backup_ns != 0 {
        interop::objc_release(backup_ns);
    }
    if ok != 0 {
        let ret_url = if out_url != 0 { out_url } else { orig_url };
        let owned = if ret_url != 0 { interop::objc_retain(ret_url) } else { 0 };
        if f.indirect != 0 {
            wr64(f.indirect, owned);
        }
        f.ret1(owned);
    } else {
        if err_obj != 0 {
            f.error = interop::objc_retain(err_obj);
        } else {
            f.error = make_posix_error(5);
        }
        if f.indirect != 0 {
            wr64(f.indirect, 0);
        }
        f.ret1(0);
    }
}
crate::swift_entry!(obuntu_fm_replace_item_at, body_fm_replace_item_at);

// ---------------------------------------------------------------- Foundation.PredicateExpressions

/// `PredicateExpressions.build_Arg<T>(_ v: T) -> PredicateExpressions.Value<T>`
extern "C" fn body_pred_build_arg_value(f: &mut abi::Frame) {
    let val_ptr = f.arg(0);
    let val_md = f.arg(1);
    if f.indirect != 0 {
        if val_ptr >= 0x10000 && val_md >= 0x10000 {
            let sz = metadata::size_of(val_md).min(64);
            if sz > 0 {
                unsafe { std::ptr::copy_nonoverlapping(val_ptr as *const u8, f.indirect as *mut u8, sz) };
            }
        } else {
            wr64(f.indirect, val_ptr);
        }
    }
}
crate::swift_entry!(obuntu_pred_build_arg_value, body_pred_build_arg_value);

/// `PredicateExpressions.build_Arg<E: PredicateExpression>(_ e: E) -> E`
extern "C" fn body_pred_build_arg_expr(f: &mut abi::Frame) {
    let expr_ptr = f.arg(0);
    let expr_md = f.arg(1);
    if f.indirect != 0 && expr_ptr >= 0x10000 {
        if expr_md >= 0x10000 {
            metadata::vwt_init_with_take(expr_md, f.indirect, expr_ptr);
        } else {
            wr64(f.indirect, rd64(expr_ptr));
        }
    }
}
crate::swift_entry!(obuntu_pred_build_arg_expr, body_pred_build_arg_expr);

/// `PredicateExpressions.build_Equal<LHS, RHS>(lhs: LHS, rhs: RHS) -> PredicateExpressions.Equal<LHS, RHS>`
extern "C" fn body_pred_build_equal(f: &mut abi::Frame) {
    let lhs_ptr = f.arg(0);
    let rhs_ptr = f.arg(1);
    if f.indirect != 0 {
        wr64(f.indirect, if lhs_ptr >= 0x10000 { rd64(lhs_ptr) } else { lhs_ptr });
        wr64(f.indirect + 8, if rhs_ptr >= 0x10000 { rd64(rhs_ptr) } else { rhs_ptr });
    }
}
crate::swift_entry!(obuntu_pred_build_equal, body_pred_build_equal);

pub fn resolve(name: &str) -> Option<u64> {
    let hit = match name {
        // Foundation bridging: String, Array, Dictionary, Set, Data, URL, Error
        "_$sSS10FoundationE19_bridgeToObjectiveCSo8NSStringCyF" => crate::entry_addr!(obuntu_fnd_str_to_ns),
        "_$sSS10FoundationE36_unconditionallyBridgeFromObjectiveCySSSo8NSStringCSgFZ" => crate::entry_addr!(obuntu_fnd_ns_to_str),
        "_$sSS10FoundationE34_conditionallyBridgeFromObjectiveC_6resultSbSo8NSStringC_SSSgztFZ" => crate::entry_addr!(obuntu_fnd_ns_to_str_cond),
        "_$sSS10FoundationE26_forceBridgeFromObjectiveC_6resultySo8NSStringC_SSSgztFZ" => crate::entry_addr!(obuntu_fnd_ns_to_str_force),
        "_$sSa10FoundationE19_bridgeToObjectiveCSo7NSArrayCyF" => crate::entry_addr!(obuntu_fnd_arr_to_ns),
        "_$sSa10FoundationE36_unconditionallyBridgeFromObjectiveCySayxGSo7NSArrayCSgFZ" => crate::entry_addr!(obuntu_fnd_ns_to_arr),
        "_$sSD10FoundationE19_bridgeToObjectiveCSo12NSDictionaryCyF" => crate::entry_addr!(obuntu_fnd_dict_to_ns),
        "_$sSD10FoundationE36_unconditionallyBridgeFromObjectiveCySDyxq_GSo12NSDictionaryCSgFZ" => crate::entry_addr!(obuntu_fnd_ns_to_dict),
        "_$sSh10FoundationE19_bridgeToObjectiveCSo5NSSetCyF" => crate::entry_addr!(obuntu_fnd_set_to_ns),
        "_$sSh10FoundationE36_unconditionallyBridgeFromObjectiveCyShyxGSo5NSSetCSgFZ" => crate::entry_addr!(obuntu_fnd_ns_to_set),
        "_$s10Foundation4DataV19_bridgeToObjectiveCSo6NSDataCyF" => crate::entry_addr!(obuntu_fnd_data_to_ns),
        "_$s10Foundation4DataV36_unconditionallyBridgeFromObjectiveCyACSo6NSDataCSgFZ" => crate::entry_addr!(obuntu_fnd_ns_to_data),
        "_$s10Foundation3URLV19_bridgeToObjectiveCSo5NSURLCyF" => crate::entry_addr!(obuntu_fnd_url_to_ns),
        "_$s10Foundation3URLV36_unconditionallyBridgeFromObjectiveCyACSo5NSURLCSgFZ" => crate::entry_addr!(obuntu_fnd_ns_to_url),
        "_$s10Foundation3URLV6stringACSgSSh_tcfC" => crate::entry_addr!(obuntu_fnd_url_init_string),
        "_$s10Foundation3URLV15fileURLWithPathACSSh_tcfC"
        | "_$s10Foundation3URLV15fileURLWithPath11isDirectoryACSSh_SbtcfC" => crate::entry_addr!(obuntu_fnd_url_init_file_path),
        "_$s10Foundation3URLV19appendPathComponent_11isDirectoryySS_SbtF" => crate::entry_addr!(obuntu_fnd_url_mut_append_path_dir),
        "_$s10Foundation3URLV22appendingPathComponent_11isDirectoryACSS_SbtF" => crate::entry_addr!(obuntu_fnd_url_append_path_dir),
        "_$s10Foundation3URLV22appendingPathComponentyACSSF" => crate::entry_addr!(obuntu_fnd_url_append_path),
        "_$s10Foundation3URLV25deletingLastPathComponentACyF" => crate::entry_addr!(obuntu_fnd_url_del_last),
        "_$s10Foundation3URLV14absoluteStringSSvg" => crate::entry_addr!(obuntu_fnd_url_abs_string),
        "_$s10Foundation3URLV4pathSSvg" => crate::entry_addr!(obuntu_fnd_url_path),
        "_$s10Foundation4DateVACycfC" | "_$s10Foundation4DateV3nowACvgZ" => crate::entry_addr!(obuntu_fnd_date_init_now),
        "_$s10Foundation4DateV11distantPastACvgZ" => crate::entry_addr!(obuntu_fnd_date_distant_past),
        "_$s10Foundation4DateV13distantFutureACvgZ" => crate::entry_addr!(obuntu_fnd_date_distant_future),
        "_$s10Foundation4DateV026timeIntervalSinceReferenceB0SdvgZ" => crate::entry_addr!(obuntu_fnd_date_static_ref),
        "_$s10Foundation4DateV035timeIntervalBetween1970AndReferenceB0SdvgZ" => crate::entry_addr!(obuntu_fnd_date_1970_to_ref),
        "_$s10Foundation4DateV026timeIntervalSinceReferenceB0ACSd_tcfC" => crate::entry_addr!(obuntu_fnd_date_init_ref),
        "_$s10Foundation4DateV21timeIntervalSince1970ACSd_tcfC" => crate::entry_addr!(obuntu_fnd_date_init_1970),
        "_$s10Foundation4DateV20timeIntervalSinceNowACSd_tcfC" => crate::entry_addr!(obuntu_fnd_date_init_since_now),
        "_$s10Foundation4DateV026timeIntervalSinceReferenceB0Sdvg" => crate::entry_addr!(obuntu_fnd_date_get_ref),
        "_$s10Foundation4DateV21timeIntervalSince1970Sdvg" => crate::entry_addr!(obuntu_fnd_date_get_1970),
        "_$s10Foundation4DateV20timeIntervalSinceNowSdvg" => crate::entry_addr!(obuntu_fnd_date_get_since_now),
        "_$s10Foundation4DateV17timeIntervalSinceySdACF" => crate::entry_addr!(obuntu_fnd_date_since_other),
        "_$s10Foundation4DateV8distance2toSdAC_tF" => crate::entry_addr!(obuntu_fnd_date_distance_to),
        "_$s10Foundation4DateV18addingTimeIntervalyACSdF"
        | "_$s10Foundation4DateV8advanced2byACSd_tF" => crate::entry_addr!(obuntu_fnd_date_adding),
        "_$s10Foundation4DateV2eeoiySbAC_ACtFZ" => crate::entry_addr!(obuntu_fnd_date_eq),
        "_$s10Foundation4DateV1loiySbAC_ACtFZ" => crate::entry_addr!(obuntu_fnd_date_lt),
        "_$s10Foundation4DateV1goiySbAC_ACtFZ" => crate::entry_addr!(obuntu_fnd_date_gt),
        "_$s10Foundation4DateV7compareySo18NSComparisonResultVACF" => crate::entry_addr!(obuntu_fnd_date_compare),
        "_$s10Foundation4DateV19_bridgeToObjectiveCSo6NSDateCyF" => crate::entry_addr!(obuntu_fnd_date_to_ns),
        "_$s10Foundation4DateV36_unconditionallyBridgeFromObjectiveCyACSo6NSDateCSgFZ" => crate::entry_addr!(obuntu_fnd_ns_to_date),
        "_$s10Foundation4UUIDVACycfC" => crate::entry_addr!(obuntu_fnd_uuid_init),
        "_$s10Foundation4UUIDV10uuidStringSSvg" => crate::entry_addr!(obuntu_fnd_uuid_string),
        "_$s10Foundation4UUIDV10uuidStringACSgSSh_tcfC" => crate::entry_addr!(obuntu_fnd_uuid_init_string),
        "_$s10Foundation4UUIDV2eeoiySbAC_ACtFZ" => crate::entry_addr!(obuntu_fnd_uuid_eq),
        "_$s10Foundation22_convertNSErrorToErrorys0E0_pSo0C0CSgF" => crate::entry_addr!(obuntu_fnd_nserror_to_error),
        "_$s10Foundation22_convertErrorToNSErrorySo0E0Cs0C0_pF" => crate::entry_addr!(obuntu_fnd_error_to_nserror),
        "_$sSS10FoundationE8EncodingVMa" => ma_const::<6> as *const () as u64,
        "_$sSo8NSStringC10FoundationE13stringLiteralABs12StaticStringV_tcfC" => crate::entry_addr!(obuntu_fnd_nsstr_literal),
        "_$sSo8NSNumberC10FoundationE12floatLiteralABSd_tcfC" => crate::entry_addr!(obuntu_fnd_nsnum_float_literal),
        "_$sSo7NSErrorCs5Error10FoundationMc" => rd64(stdlib::nserror_error_witness_table()),
        "_$sSSs7CVarArg10FoundationMc" => stdlib::make_conformance_desc(stdlib::proto_cvararg(), stdlib::desc_string(), &[]),
        // Foundation metadata & descriptors
        "_$s10Foundation3URLVMa" => ma_const::<0> as *const () as u64,
        "_$s10Foundation3URLVMn" => desc_url(),
        "_$s10Foundation3URLVN" => md_url(),
        "_$s10Foundation4DataV14RangeReferenceCMa" => ma_data_range_reference as *const () as u64,
        "_$s10Foundation4DataVMa" => ma_const::<1> as *const () as u64,
        "_$s10Foundation4DataVMn" => desc_data(),
        "_$s10Foundation4DataVN" => md_data(),
        "_$s10Foundation4DateVMa" => ma_const::<2> as *const () as u64,
        "_$s10Foundation4DateVMn" => desc_date(),
        "_$s10Foundation4DateVN" => md_date(),
        "_$s10Foundation4UUIDVMa" => ma_const::<3> as *const () as u64,
        "_$s10Foundation4UUIDVMn" => desc_uuid(),
        "_$s10Foundation4UUIDVN" => md_uuid(),
        "_$s10Foundation6LocaleVMa" => ma_const::<4> as *const () as u64,
        "_$s10Foundation6LocaleVMn" => desc_locale(),
        "_$s10Foundation12CharacterSetVMa" => ma_const::<5> as *const () as u64,
        "_$s10Foundation12CharacterSetVMn" => desc_charset(),
        "_$s10Foundation11JSONEncoderCMa" => ma_const::<7> as *const () as u64,
        "_$s10Foundation11JSONEncoderCMn" => t_json_encoder().0,
        "_$s10Foundation11JSONDecoderCMa" => ma_const::<8> as *const () as u64,
        "_$s10Foundation11JSONDecoderCMn" => t_json_decoder().0,
        "_$s10Foundation19PropertyListEncoderCMa" => ma_const::<9> as *const () as u64,
        "_$s10Foundation19PropertyListEncoderCMn" => t_plist_encoder().0,
        "_$s10Foundation19PropertyListEncoderCN" => t_plist_encoder().1,
        "_$s10Foundation19PropertyListDecoderCMa" => ma_const::<10> as *const () as u64,
        "_$s10Foundation19PropertyListDecoderCMn" => t_plist_decoder().0,
        "_$s10Foundation19PropertyListDecoderCN" => t_plist_decoder().1,
        // Dispatch overlay
        // ObjectiveC overlay
        "_$s10ObjectiveC8ObjCBoolVMn" => t_objc_bool().0,
        "_$s10ObjectiveC8ObjCBoolVN" => t_objc_bool().1,
        "_$s10ObjectiveC8SelectorVMn" => t_objc_selector().0,
        "_$s10ObjectiveC8SelectorVN" => t_objc_selector().1,
        "_$s10ObjectiveC8SelectorV2eeoiySbAC_ACtFZ" => crate::entry_addr!(obuntu_selector_eq),
        "_$s10ObjectiveC8SelectorV4hash4intoys6HasherVz_tF" => crate::entry_addr!(obuntu_selector_hash_into),
        "_$s10ObjectiveC8SelectorV9hashValueSivg" => crate::entry_addr!(obuntu_selector_hash_val),
        "_$s10ObjectiveC8SelectorV13_rawHashValue4seedS2i_tF" => crate::entry_addr!(obuntu_selector_raw_hash),
        "_$s10ObjectiveC8SelectorV11descriptionSSvg" => crate::entry_addr!(obuntu_selector_description),
        "_$s10ObjectiveC8SelectorVyACSScfC"
        | "_$s10ObjectiveC8SelectorV13stringLiteralACSS_tcfC" => crate::entry_addr!(obuntu_selector_from_string),
        "_$s10ObjectiveC8SelectorVSQAAWP" => {
            stdlib::make_witness_table(
                stdlib::proto_equatable(),
                t_objc_selector().0,
                &[crate::entry_addr!(obuntu_selector_wt_eq)],
            )
        }
        "_$s10ObjectiveC8SelectorVSQAAMc" => {
            stdlib::make_conformance_desc(stdlib::proto_equatable(), t_objc_selector().0, &[crate::entry_addr!(obuntu_selector_wt_eq)])
        }
        "_$s10ObjectiveC8SelectorVSHAAWP" => {
            let eq_wt = stdlib::make_witness_table(
                stdlib::proto_equatable(),
                t_objc_selector().0,
                &[crate::entry_addr!(obuntu_selector_wt_eq)],
            );
            stdlib::make_witness_table(
                stdlib::proto_hashable(),
                t_objc_selector().0,
                &[
                    eq_wt,
                    crate::entry_addr!(obuntu_selector_wt_hash_val),
                    crate::entry_addr!(obuntu_selector_wt_hash_into),
                    crate::entry_addr!(obuntu_selector_wt_raw_hash),
                ],
            )
        }
        "_$s10ObjectiveC8SelectorVSHAAMc" => {
            let eq_wt = stdlib::make_witness_table(
                stdlib::proto_equatable(),
                t_objc_selector().0,
                &[crate::entry_addr!(obuntu_selector_wt_eq)],
            );
            stdlib::make_conformance_desc(
                stdlib::proto_hashable(),
                t_objc_selector().0,
                &[
                    eq_wt,
                    crate::entry_addr!(obuntu_selector_wt_hash_val),
                    crate::entry_addr!(obuntu_selector_wt_hash_into),
                    crate::entry_addr!(obuntu_selector_wt_raw_hash),
                ],
            )
        }
        "_$sSo8NSObjectC10ObjectiveCE2eeoiySbAB_ABtFZ" => crate::entry_addr!(obuntu_nsobject_eq),
        "_$sSo8NSObjectC10ObjectiveCE13_rawHashValue4seedS2i_tF" => crate::entry_addr!(obuntu_nsobject_hash),
        "_$sSo8NSObjectCSQ10ObjectiveCMc" => {
            stdlib::make_conformance_desc(stdlib::proto_equatable(), 0, &[crate::entry_addr!(obuntu_nsobject_eq)])
        }
        "_$sSo8NSObjectCSH10ObjectiveCMc" => {
            stdlib::make_conformance_desc(stdlib::proto_hashable(), 0, &[0, 0, 0, crate::entry_addr!(obuntu_nsobject_hash)])
        }
        "_$sSo8NSObjectCs7CVarArg10ObjectiveCMc" => stdlib::make_conformance_desc(stdlib::proto_cvararg(), 0, &[]),
        // CoreFoundation overlay
        "_$s14CoreFoundation9_CFObjectMp" => proto_cfobject(),
        "_$s14CoreFoundation9_CFObjectPSHTb" => super::desc::protocol_requirements_start(proto_cfobject()),
        "_$s14CoreFoundation9_CFObjectPAAE2eeoiySbx_xtFZ" => crate::entry_addr!(obuntu_cfobject_eq),
        "_$s14CoreFoundation9_CFObjectPAAE4hash4intoys6HasherVz_tF" => crate::entry_addr!(obuntu_cfobject_hash_into),
        "_$s14CoreFoundation9_CFObjectPAAE9hashValueSivg" => crate::entry_addr!(obuntu_cfobject_hash_val),
        // CoreGraphics overlay
        "_$sSo10CGColorRefa12CoreGraphicsE5blackABvgZ" => crate::entry_addr!(obuntu_cgcolor_black),
        "_$sSo10CGColorRefa12CoreGraphicsE5whiteABvgZ" => crate::entry_addr!(obuntu_cgcolor_white),
        "_$sSo10CGColorRefa12CoreGraphicsE5clearABvgZ" => crate::entry_addr!(obuntu_cgcolor_clear),
        "_$sSo16CGMutablePathRefa12CoreGraphicsE4move2to9transformySo7CGPointV_So17CGAffineTransformVtF" => {
            crate::entry_addr!(obuntu_cgpath_move)
        }
        "_$sSo16CGMutablePathRefa12CoreGraphicsE7addLine2to9transformySo7CGPointV_So17CGAffineTransformVtF" => {
            crate::entry_addr!(obuntu_cgpath_line)
        }
        "_$sSo16CGMutablePathRefa12CoreGraphicsE7addRect_9transformySo6CGRectV_So17CGAffineTransformVtF" => {
            crate::entry_addr!(obuntu_cgpath_rect)
        }
        // Network overlay
        "_$s7Network13NWPathMonitorCMa" => ma_const::<22> as *const () as u64,
        "_$s7Network13NWPathMonitorCMn" => t_nw_path_monitor().0,
        "_$s7Network13NWPathMonitorCACycfc" => crate::entry_addr!(obuntu_nw_mon_init),
        "_$s7Network13NWPathMonitorC17pathUpdateHandleryAA0B0VcSgvs" => crate::entry_addr!(obuntu_nw_mon_set_handler),
        "_$s7Network13NWPathMonitorC5start5queueySo012OS_dispatch_E0C_tF" => crate::entry_addr!(obuntu_nw_mon_start),
        "_$s7Network13NWPathMonitorC6cancelyyF" => crate::entry_addr!(obuntu_nw_mon_cancel),
        "_$s7Network13NWPathMonitorC11currentPathAA0B0Vvg" => crate::entry_addr!(obuntu_nw_mon_current_path),
        "_$s7Network6NWPathVMa" => ma_const::<23> as *const () as u64,
        "_$s7Network6NWPathVMn" => t_nw_path().0,
        "_$s7Network6NWPathV6statusAC6StatusOvg" => crate::entry_addr!(obuntu_nw_path_status),
        "_$s7Network6NWPathV6StatusOMa" => ma_const::<24> as *const () as u64,
        "_$s7Network6NWPathV6StatusOMn" => t_nw_path_status().0,
        "_$s7Network6NWPathV6StatusO9satisfiedyA2EmFWC" => &NW_STATUS_SATISFIED_TAG as *const u32 as u64,
        "_$s7Network6NWPathV6StatusO11unsatisfiedyA2EmFWC" => &NW_STATUS_UNSATISFIED_TAG as *const u32 as u64,
        "_$s7Network6NWPathV6StatusO18requiresConnectionyA2EmFWC" => &NW_STATUS_REQUIRES_CONN_TAG as *const u32 as u64,
        "_$s7Network6NWPathV6StatusO2eeoiySbAE_AEtFZ" => crate::entry_addr!(obuntu_nw_status_eq),
        "_$s7Network6NWPathV19availableInterfacesSayAA11NWInterfaceVGvg" => {
            crate::entry_addr!(obuntu_nw_path_available_interfaces)
        }
        "_$s7Network6NWPathV17usesInterfaceTypeySbAA11NWInterfaceV0dE0OF" => {
            crate::entry_addr!(obuntu_nw_path_uses_if_type)
        }
        "_$s7Network6NWPathV11isExpensiveSbvg" | "_$s7Network6NWPathV13isConstrainedSbvg" => {
            crate::entry_addr!(obuntu_nw_path_false)
        }
        "_$s7Network6NWPathV12supportsIPv4Sbvg" | "_$s7Network6NWPathV12supportsIPv6Sbvg" => {
            crate::entry_addr!(obuntu_nw_path_true)
        }
        "_$s7Network6NWPathV17unsatisfiedReasonAC011UnsatisfiedD0Ovg" => {
            crate::entry_addr!(obuntu_nw_path_unsatisfied_reason)
        }
        "_$s7Network6NWPathV17UnsatisfiedReasonOMa" => ma_const::<29> as *const () as u64,
        "_$s7Network6NWPathV17UnsatisfiedReasonOMn" => t_nw_unsatisfied_reason().0,
        "_$s7Network6NWPathV17UnsatisfiedReasonO12notAvailableyA2EmFWC" => &NW_UNSAT_NOT_AVAIL_TAG as *const u32 as u64,
        "_$s7Network6NWPathV17UnsatisfiedReasonO14cellularDeniedyA2EmFWC" => &NW_UNSAT_CELL_DENIED_TAG as *const u32 as u64,
        "_$s7Network6NWPathV17UnsatisfiedReasonO10wifiDeniedyA2EmFWC" => &NW_UNSAT_WIFI_DENIED_TAG as *const u32 as u64,
        "_$s7Network6NWPathV17UnsatisfiedReasonO05localA6DeniedyA2EmFWC" => &NW_UNSAT_LOCAL_DENIED_TAG as *const u32 as u64,
        "_$s7Network6NWPathV17UnsatisfiedReasonO11vpnInactiveyA2EmFWC" => &NW_UNSAT_VPN_INACTIVE_TAG as *const u32 as u64,
        "_$s7Network11NWInterfaceVMa" => ma_const::<27> as *const () as u64,
        "_$s7Network11NWInterfaceVMn" => t_nw_interface().0,
        "_$s7Network11NWInterfaceV4typeAC13InterfaceTypeOvg" => crate::entry_addr!(obuntu_nw_if_type),
        "_$s7Network11NWInterfaceV4nameSSvg" => crate::entry_addr!(obuntu_nw_if_name),
        "_$s7Network11NWInterfaceV5indexSivg" => crate::entry_addr!(obuntu_nw_if_index),
        "_$s7Network11NWInterfaceV13InterfaceTypeOMa" => ma_const::<28> as *const () as u64,
        "_$s7Network11NWInterfaceV13InterfaceTypeOMn" => t_nw_interface_type().0,
        "_$s7Network11NWInterfaceV13InterfaceTypeO5otheryA2EmFWC" => &NW_IF_OTHER_TAG as *const u32 as u64,
        "_$s7Network11NWInterfaceV13InterfaceTypeO4wifiyA2EmFWC" => &NW_IF_WIFI_TAG as *const u32 as u64,
        "_$s7Network11NWInterfaceV13InterfaceTypeO8cellularyA2EmFWC" => &NW_IF_CELLULAR_TAG as *const u32 as u64,
        "_$s7Network11NWInterfaceV13InterfaceTypeO13wiredEthernetyA2EmFWC" => &NW_IF_WIRED_TAG as *const u32 as u64,
        "_$s7Network11NWInterfaceV13InterfaceTypeO8loopbackyA2EmFWC" => &NW_IF_LOOPBACK_TAG as *const u32 as u64,
        // WidgetKit overlay
        "_$s9WidgetKit13ControlCenterCMa" => ma_const::<25> as *const () as u64,
        "_$s9WidgetKit13ControlCenterC6sharedACvgZ" => crate::entry_addr!(obuntu_wk_cc_shared),
        "_$s9WidgetKit13ControlCenterC17reloadAllControlsyyFTj"
        | "_$s9WidgetKit13ControlCenterC14reloadControls6ofKindySS_tFTj" => crate::entry_addr!(obuntu_wk_cc_noop),
        "_$s9WidgetKit13ControlCenterC15currentControlsSayAA0C4InfoVGyYaKFTjTu" => wk_current_controls_tu(),
        "_$s9WidgetKit11ControlInfoVMa" => ma_const::<26> as *const () as u64,
        "_$s9WidgetKit11ControlInfoV4kindSSvg" => crate::entry_addr!(obuntu_wk_ci_kind),
        // AppKit overlay
        "_$s6AppKit17NSApplicationMainys5Int32VAD_SpySpys4Int8VGSgGtF" => crate::entry_addr!(obuntu_appkit_nsappmain),
        // Foundation StringProtocol & ObjC literal / overlay extensions
        "_$sSy10FoundationE8containsySbqd__SyRd__lF" => crate::entry_addr!(obuntu_strproto_contains),
        "_$sSy10FoundationE4data5using20allowLossyConversionAA4DataVSgSSAAE8EncodingV_SbtF" => {
            crate::entry_addr!(obuntu_strproto_data_using)
        }
        "_$sSS10FoundationE4data5using20allowLossyConversionAA4DataVSgSSAAE8EncodingV_SbtF" => {
            crate::entry_addr!(obuntu_string_data_using)
        }
        "_$sSy10FoundationE13lengthOfBytes5usingSiSSAAE8EncodingV_tF" => crate::entry_addr!(obuntu_strproto_len_bytes),
        "_$sSy10FoundationE10components11separatedBySaySSGqd___tSyRd__lF" => {
            crate::entry_addr!(obuntu_strproto_components_str)
        }
        "_$sSy10FoundationE20replacingOccurrences2of4with7options5rangeSSqd___qd_0_So22NSStringCompareOptionsVSnySS5IndexVGSgtSyRd__SyRd_0_r0_lF" => {
            crate::entry_addr!(obuntu_strproto_replacing)
        }
        "_$sSy10FoundationE5range2of7optionsAB6localeSnySS5IndexVGSgqd___So22NSStringCompareOptionsVAiA6LocaleVSgtSyRd__lF" => {
            crate::entry_addr!(obuntu_strproto_range_of)
        }
        "_$sSy10FoundationE11capitalizedSSvg" | "_$sSy10FoundationE20localizedCapitalizedSSvg" => {
            crate::entry_addr!(obuntu_strproto_capitalized)
        }
        "_$sSy10FoundationE18localizedLowercaseSSvg" => crate::entry_addr!(obuntu_strproto_lower),
        "_$sSy10FoundationE18localizedUppercaseSSvg" => crate::entry_addr!(obuntu_strproto_upper),
        "_$sSy10FoundationE23removingPercentEncodingSSSgvg" => crate::entry_addr!(obuntu_strproto_removing_pct),
        "_$sSy10FoundationE22caseInsensitiveCompareySo18NSComparisonResultVqd__SyRd__lF"
        | "_$sSy10FoundationE31localizedCaseInsensitiveCompareySo18NSComparisonResultVqd__SyRd__lF" => {
            crate::entry_addr!(obuntu_strproto_compare_ci)
        }
        "_$sSy10FoundationE16localizedCompareySo18NSComparisonResultVqd__SyRd__lF"
        | "_$sSy10FoundationE24localizedStandardCompareySo18NSComparisonResultVqd__SyRd__lF" => {
            crate::entry_addr!(obuntu_strproto_compare_cs)
        }
        "_$sSy10FoundationE32localizedCaseInsensitiveContainsySbqd__SyRd__lF" => {
            crate::entry_addr!(obuntu_strproto_contains_ci)
        }
        "_$sSy10FoundationE37precomposedStringWithCanonicalMappingSSvg" => crate::entry_addr!(obuntu_strproto_nfc),
        "_$sSy10FoundationE41precomposedStringWithCompatibilityMappingSSvg" => {
            crate::entry_addr!(obuntu_strproto_precomposed)
        }
        "_$sSy10FoundationE5write2to10atomically8encodingyAA3URLV_SbSSAAE8EncodingVtKF" => {
            crate::entry_addr!(obuntu_strproto_write_url)
        }
        "_$sSy10FoundationE7compare_7options5range6localeSo18NSComparisonResultVqd___So22NSStringCompareOptionsVSnySS5IndexVGSgAA6LocaleVSgtSyRd__lF" => {
            crate::entry_addr!(obuntu_strproto_compare_opts)
        }
        "_$sSy10FoundationE7folding7options6localeSSSo22NSStringCompareOptionsV_AA6LocaleVSgtF" => {
            crate::entry_addr!(obuntu_strproto_folding)
        }
        "_$sSy10FoundationE7padding8toLength7withPad10startingAtSSSi_qd__SitSyRd__lF" => {
            crate::entry_addr!(obuntu_strproto_padding)
        }
        "_$ss5ErrorP10FoundationE20localizedDescriptionSSvg" => crate::entry_addr!(obuntu_error_localized_desc),
        "_$sSi10FoundationE19_bridgeToObjectiveCSo8NSNumberCyF" => crate::entry_addr!(obuntu_int_to_nsnum),
        "_$sSb10FoundationE19_bridgeToObjectiveCSo8NSNumberCyF" => crate::entry_addr!(obuntu_bool_to_nsnum),
        "_$sSd10FoundationE19_bridgeToObjectiveCSo8NSNumberCyF"
        | "_$s12CoreGraphics7CGFloatV10FoundationE19_bridgeToObjectiveCSo8NSNumberCyF" => {
            crate::entry_addr!(obuntu_double_to_nsnum)
        }
        "_$sSf10FoundationE19_bridgeToObjectiveCSo8NSNumberCyF" => crate::entry_addr!(obuntu_float_to_nsnum),
        "_$sSi10FoundationE36_unconditionallyBridgeFromObjectiveCySiSo8NSNumberCSgFZ"
        | "_$ss6UInt32V10FoundationE10truncatingABSo8NSNumberCh_tcfC" => crate::entry_addr!(obuntu_nsnum_to_int),
        "_$sSi10FoundationE34_conditionallyBridgeFromObjectiveC_6resultSbSo8NSNumberC_SiSgztFZ"
        | "_$sSi10FoundationE26_forceBridgeFromObjectiveC_6resultySo8NSNumberC_SiSgztFZ" => {
            crate::entry_addr!(obuntu_nsnum_to_int_cond)
        }
        "_$s12CoreGraphics7CGFloatV10FoundationE36_unconditionallyBridgeFromObjectiveCyACSo8NSNumberCSgFZ"
        | "_$s12CoreGraphics7CGFloatV10FoundationE10truncatingACSo8NSNumberCh_tcfC" => {
            crate::entry_addr!(obuntu_nsnum_to_cgfloat)
        }
        "_$s12CoreGraphics7CGFloatV10FoundationE34_conditionallyBridgeFromObjectiveC_6resultSbSo8NSNumberC_ACSgztFZ"
        | "_$s12CoreGraphics7CGFloatV10FoundationE26_forceBridgeFromObjectiveC_6resultySo8NSNumberC_ACSgztFZ" => {
            crate::entry_addr!(obuntu_nsnum_to_cgfloat_cond)
        }
        "_$sSo7CGPointV10FoundationE19_bridgeToObjectiveCSo7NSValueCyF" => crate::entry_addr!(obuntu_cgpoint_to_nsval),
        "_$sSo8_NSRangeV10FoundationE11descriptionSSvg" => crate::entry_addr!(obuntu_nsrange_desc),
        "_$sSo12NSFileHandleC10FoundationE4read9upToCountAC4DataVSgSi_tKF" => crate::entry_addr!(obuntu_nsfh_read_upto),
        "_$sSo12NSFileHandleC10FoundationE9seekToEnds6UInt64VyKF" => crate::entry_addr!(obuntu_nsfh_seek_end),
        "_$sSo13NSFileManagerC10FoundationE10enumerator2at26includingPropertiesForKeys7options12errorHandlerSo21NSDirectoryEnumeratorCSgAC3URLV_SaySo16NSURLResourceKeyaGSgSo0M18EnumerationOptionsVSbAM_s5Error_ptcSgtF" => {
            crate::entry_addr!(obuntu_fm_enumerator_at_url)
        }
        "_$sSo13NSFileManagerC10FoundationE13replaceItemAt_04witheF006backupE4Name7optionsAC3URLVSgAI_AISSSgSo0abE18ReplacementOptionsVtKF" => {
            crate::entry_addr!(obuntu_fm_replace_item_at)
        }
        "_$s10Foundation20PredicateExpressionsO9build_ArgyAC5ValueVy_xGxlFZ" => {
            crate::entry_addr!(obuntu_pred_build_arg_value)
        }
        "_$s10Foundation20PredicateExpressionsO9build_ArgyxxAA0B10ExpressionRzlFZ" => {
            crate::entry_addr!(obuntu_pred_build_arg_expr)
        }
        "_$s10Foundation20PredicateExpressionsO11build_Equal3lhs3rhsAC0E0Vy_xq_Gx_q_tAA0B10ExpressionRzAaJR_SQ6OutputRpzAKQy_ALRSr0_lFZ" => {
            crate::entry_addr!(obuntu_pred_build_equal)
        }
        "_$sSz10FoundationE9formattedSSyF" => crate::entry_addr!(obuntu_binary_int_formatted),
        "_$sSB10FoundationE9formattedSSyF" => crate::entry_addr!(obuntu_float_formatted),
        "_$sSo8NSNumberC10FoundationE14integerLiteralABSi_tcfC" => crate::entry_addr!(obuntu_nsnumber_int_lit),
        "_$sSo8NSNumberC10FoundationE14booleanLiteralABSb_tcfC" => crate::entry_addr!(obuntu_nsnumber_bool_lit),
        "_$sSo8NSNumberC10FoundationE12floatLiteralABSd_tcfC" => crate::entry_addr!(obuntu_nsnumber_float_lit),
        "_$sSo8NSObjectC10ObjectiveCE9hashValueSivg" => crate::entry_addr!(obuntu_nsobject_hash_val),
        "_$sSo8NSObjectC10ObjectiveCE4hash4intoys6HasherVz_tF" => crate::entry_addr!(obuntu_nsobject_hash_into),
        "_$sSo9OS_os_logC0B0E9subsystem8categoryABSS_SStcfC" => crate::entry_addr!(obuntu_os_log_init_sub_cat),
        "_$sSo17OS_dispatch_groupC8DispatchE4waityyF" => crate::entry_addr!(obuntu_dgroup_wait),
        "_$s10Foundation10NSNotFoundSivg" => crate::entry_addr!(obuntu_nsnotfound),
        "_$sSS10FoundationEySSSo8NSStringCcfC" => crate::entry_addr!(obuntu_string_from_nsstring),
        "_$sSS10FoundationE10utf8StringSSSgSPys4Int8VG_tcfC" => crate::entry_addr!(obuntu_string_from_utf8_cstr),
        "_$sSS10FoundationE7cString8encodingSSSgSPys4Int8VG_SSAAE8EncodingVtcfC" => crate::entry_addr!(obuntu_string_cstr_enc),
        "_$sSS10FoundationE4data8encodingSSSgAA4DataVh_SSAAE8EncodingVtcfC" => crate::entry_addr!(obuntu_string_data_enc),
        "_$sSS10FoundationE5bytes8encodingSSSgxh_SSAAE8EncodingVtcSTRzs5UInt8V7ElementRtzlufC" => {
            crate::entry_addr!(obuntu_string_bytes_enc)
        }
        "_$sSS10FoundationE14utf16CodeUnits5countSSSPys6UInt16VG_SitcfC" => crate::entry_addr!(obuntu_string_utf16_units),
        "_$sSS10FoundationE10contentsOf8encodingSSAA3URLVh_SSAAE8EncodingVtKcfC" => crate::entry_addr!(obuntu_string_contents_url_enc),
        "_$sSS10FoundationE10contentsOfSSAA3URLVh_tKcfC" => crate::entry_addr!(obuntu_string_contents_url),
        "_$sSS10FoundationE14contentsOfFileS2Sh_tKcfC" => crate::entry_addr!(obuntu_string_contents_file),
        "_$sSS10FoundationE8EncodingV5asciiACvgZ" => crate::entry_addr!(obuntu_strenc_ascii),
        "_$sSS10FoundationE8EncodingV4utf8ACvgZ" => crate::entry_addr!(obuntu_strenc_utf8),
        "_$sSS10FoundationE8EncodingV9isoLatin1ACvgZ" => crate::entry_addr!(obuntu_strenc_latin1),
        "_$sSS10FoundationE8EncodingV13nonLossyASCIIACvgZ" => crate::entry_addr!(obuntu_strenc_nonlossy),
        "_$sSS10FoundationE8EncodingV8shiftJISACvgZ" => crate::entry_addr!(obuntu_strenc_shiftjis),
        "_$sSS10FoundationE8EncodingV5utf16ACvgZ" => crate::entry_addr!(obuntu_strenc_utf16),
        "_$sSS10FoundationE8EncodingV7unicodeACvgZ" => crate::entry_addr!(obuntu_strenc_utf16),
        "_$sSS10FoundationE8EncodingV5utf32ACvgZ" => crate::entry_addr!(obuntu_strenc_utf32),
        "_$sSS10FoundationE8EncodingV14utf16BigEndianACvgZ" => crate::entry_addr!(obuntu_strenc_utf16be),
        "_$sSS10FoundationE8EncodingV17utf16LittleEndianACvgZ" => crate::entry_addr!(obuntu_strenc_utf16le),
        "_$sSS10FoundationE8EncodingV14utf32BigEndianACvgZ" => crate::entry_addr!(obuntu_strenc_utf32be),
        "_$sSS10FoundationE8EncodingV17utf32LittleEndianACvgZ" => crate::entry_addr!(obuntu_strenc_utf32le),
        "_$sSS10FoundationE8EncodingVMn" => t_str_encoding().0,
        "_$sSS10FoundationE8EncodingVSQAAMc" => rd64(strenc_equatable_wt()),
        "_$sSS10FoundationE8EncodingVSHAAMc" => rd64(strenc_hashable_wt()),
        "_$sSS10FoundationE8EncodingV8rawValueACSu_tcfC" => crate::entry_addr!(obuntu_strenc_raw),
        "_$sSS10FoundationE8EncodingV8rawValueSuvg" => crate::entry_addr!(obuntu_strenc_raw_get),
        "_$sSS10FoundationE8EncodingV2eeoiySbAC_ACtFZ" => crate::entry_addr!(obuntu_strenc_eq),
        "_$sSo9NSRunLoopC10FoundationE17SchedulerTimeTypeV6StrideV12millisecondsyAGSiFZ" => {
            crate::entry_addr!(obuntu_runloop_stride_ms)
        }
        "_$s10Foundation17NSLocalizedString_9tableName6bundle5value7commentS2S_SSSgSo8NSBundleCS2StF" => {
            crate::entry_addr!(obuntu_ns_localized_string)
        }
        "_$s10Foundation13__DataStorageCMa" => ma_data_storage as usize as u64,
        "_$s10Foundation13__DataStorageC5bytes6lengthACSVSg_Sitcfc" => crate::entry_addr!(obuntu_ds_init_bytes_len),
        "_$s10Foundation13__DataStorageC5bytes6length4copy11deallocator6offsetACSvSg_SiSbySv_SitcSgSitcfc" => {
            crate::entry_addr!(obuntu_ds_init_full)
        }
        "_$s10Foundation13__DataStorageC6lengthACSi_tcfc" => crate::entry_addr!(obuntu_ds_init_len),
        "_$s10Foundation13__DataStorageC8capacityACSi_tcfc" => crate::entry_addr!(obuntu_ds_init_cap),
        "_$s10Foundation13__DataStorageC6_bytesSvSgvg" => crate::entry_addr!(obuntu_ds_bytes),
        "_$s10Foundation13__DataStorageC7_lengthSivg" => crate::entry_addr!(obuntu_ds_length),
        "_$s10Foundation13__DataStorageC7_offsetSivg" => crate::entry_addr!(obuntu_ds_offset),
        "_$s10Foundation13__DataStorageC9_capacitySivM" => crate::entry_addr!(obuntu_ds_cap_modify),
        "_$s10AppIntents0A17ShortcutsProviderPAAE06updateA18ShortcutParametersyyFZ" => {
            crate::entry_addr!(obuntu_appintents_update_shortcuts)
        }
        "_$s21DeveloperToolsSupport13ImageResourceVMn" => desc_dts_image_resource(),
        "_$s21DeveloperToolsSupport13ImageResourceVMa" => ma_dts_image_resource as *const () as u64,
        "_$s21DeveloperToolsSupport13ImageResourceVN" => md_dts_image_resource(),
        "_$s21DeveloperToolsSupport13ImageResourceV4name6bundleACSS_So8NSBundleCtcfC" => {
            crate::entry_addr!(obuntu_dts_resource_init)
        }
        "_$s21DeveloperToolsSupport13ColorResourceVMn" => desc_dts_color_resource(),
        "_$s21DeveloperToolsSupport13ColorResourceVMa" => ma_dts_color_resource as *const () as u64,
        "_$s21DeveloperToolsSupport13ColorResourceVN" => md_dts_color_resource(),
        "_$s21DeveloperToolsSupport13ColorResourceV4name6bundleACSS_So8NSBundleCtcfC" => {
            crate::entry_addr!(obuntu_dts_resource_init)
        }
        "_$sSo7NSImageC6AppKitE8resourceAB21DeveloperToolsSupport13ImageResourceV_tcfC" => {
            crate::entry_addr!(obuntu_nsimage_init_resource)
        }
        "_$sSo7NSColorC6AppKitE8resourceAB21DeveloperToolsSupport13ColorResourceV_tcfC" => {
            crate::entry_addr!(obuntu_nscolor_init_resource)
        }
        "_$sSo10NSMenuItemC6AppKitE13sectionHeader5titleABSS_tFZ" => {
            crate::entry_addr!(obuntu_nsmenuitem_section_header)
        }
        _ => return None,
    };
    Some(hit)
}
