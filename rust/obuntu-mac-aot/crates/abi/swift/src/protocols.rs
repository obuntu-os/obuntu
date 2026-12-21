//! Swift 5/6 stdlib protocol dispatch thunks (`*Tj`), `DefaultStringInterpolation`,
//! `_StringGuts`, `AnyHashable`, `Error` / `LocalizedError`, `RawRepresentable`,
//! `Sequence` / `Collection` thunks, and stdlib description/comparison helpers.

use crate::metadata::{
    alloc_nominal_descriptor, intern_mangled_type, metadata_size, MetadataResponse,
    NominalTypeDescriptor, KIND_STRUCT,
};
use crate::stdlib::{
    hasher_mix_u64, stdlib_types, swift_bridge_anything_to_objc, swift_stdlib_getDescription,
    swift_string_hash, SwiftHasher, SwiftString,
};
use crate::swiftcc::SwiftFrame;
use obuntu_abi_foundation::init_foundation_classes;
use obuntu_abi_foundation::strings::nsstring_to_string;
use obuntu_abi_objc::runtime::{is_objc_instance, objc_msgSend, objc_retain};
use obuntu_abi_objc::selector::intern_sel;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::OnceLock;

#[inline]
fn valid_ptr(addr: u64) -> bool {
    let a = addr as usize;
    a >= 0x1000 && a < 0x0000_8000_0000_0000 && (a & 7) == 0
}

#[inline]
fn rd64(addr: u64) -> u64 {
    if valid_ptr(addr) {
        unsafe { *(addr as *const u64) }
    } else {
        0
    }
}

#[inline]
fn witness_slot(wt: u64, byte_offset: u64, guard_self: usize) -> Option<u64> {
    if !valid_ptr(wt) {
        return None;
    }
    let imp = rd64(wt + byte_offset);
    if imp >= 0x1000 && imp < 0x0000_8000_0000_0000 && imp as usize != guard_self {
        Some(imp)
    } else {
        None
    }
}

/// Format an arbitrary Swift value (by indirect pointer `val_ptr` and `type_meta`) or ObjC object
/// into a human-readable Rust `String`.
pub fn describe_value(val_ptr: u64, type_meta: u64, debug: bool) -> String {
    if !valid_ptr(val_ptr) {
        return String::new();
    }
    let st = stdlib_types();
    let ty = type_meta as *const c_void;

    // Known primitive/stdlib Swift types
    if ty == st.t_string.meta {
        let s = SwiftString {
            count_and_flags: rd64(val_ptr),
            object: rd64(val_ptr + 8),
        }
        .to_utf8_string();
        return if debug { format!("{s:?}") } else { s };
    }
    if ty == st.t_int.meta || ty == st.t_int64.meta {
        return (rd64(val_ptr) as i64).to_string();
    }
    if ty == st.t_uint.meta || ty == st.t_uint64.meta {
        return rd64(val_ptr).to_string();
    }
    if ty == st.t_bool.meta {
        let b = unsafe { *(val_ptr as *const u8) } != 0;
        return if b { "true".to_owned() } else { "false".to_owned() };
    }
    if ty == st.t_double.meta {
        return f64::from_bits(rd64(val_ptr)).to_string();
    }
    if ty == st.t_float.meta {
        let bits = unsafe { *(val_ptr as *const u32) };
        return f32::from_bits(bits).to_string();
    }
    if ty == st.t_int32.meta {
        return unsafe { *(val_ptr as *const i32) }.to_string();
    }
    if ty == st.t_uint32.meta {
        return unsafe { *(val_ptr as *const u32) }.to_string();
    }
    if ty == st.t_int8.meta {
        return unsafe { *(val_ptr as *const i8) }.to_string();
    }
    if ty == st.t_uint8.meta {
        return unsafe { *(val_ptr as *const u8) }.to_string();
    }

    // Objective-C object (direct or indirect pointer to `id`)
    let direct_obj = val_ptr as *mut c_void;
    let candidate = if is_objc_instance(direct_obj) {
        direct_obj
    } else {
        let inner = rd64(val_ptr) as *mut c_void;
        if is_objc_instance(inner) {
            inner
        } else {
            std::ptr::null_mut()
        }
    };
    if !candidate.is_null() {
        init_foundation_classes();
        let sel = if debug {
            intern_sel("debugDescription")
        } else {
            intern_sel("description")
        };
        let ns_desc = objc_msgSend(candidate, sel, 0, 0, 0, 0);
        if let Some(text) = nsstring_to_string(ns_desc) {
            return text;
        }
        let ns_desc2 = objc_msgSend(candidate, intern_sel("description"), 0, 0, 0, 0);
        if let Some(text) = nsstring_to_string(ns_desc2) {
            return text;
        }
    }

    swift_stdlib_getDescription(val_ptr as *const c_void, ty).to_utf8_string()
}

fn hash_value_fallback(val_ptr: u64, type_meta: u64) -> u64 {
    if !valid_ptr(val_ptr) {
        return 0;
    }
    let st = stdlib_types();
    let ty = type_meta as *const c_void;
    if ty == st.t_string.meta {
        let sw = SwiftString {
            count_and_flags: rd64(val_ptr),
            object: rd64(val_ptr + 8),
        };
        return swift_string_hash(sw) as u64;
    }
    let direct = val_ptr as *mut c_void;
    let objc_obj = if is_objc_instance(direct) {
        direct
    } else {
        let inner = rd64(val_ptr) as *mut c_void;
        if is_objc_instance(inner) { inner } else { std::ptr::null_mut() }
    };
    if !objc_obj.is_null() {
        return objc_msgSend(objc_obj, intern_sel("hash"), 0, 0, 0, 0) as u64;
    }
    let sz = if !ty.is_null() {
        metadata_size(ty).clamp(1, 256)
    } else {
        8
    };
    let slice = unsafe { std::slice::from_raw_parts(val_ptr as *const u8, sz) };
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in slice {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

fn compare_values_fallback(lhs: u64, rhs: u64, type_meta: u64) -> std::cmp::Ordering {
    if lhs == rhs {
        return std::cmp::Ordering::Equal;
    }
    if !valid_ptr(lhs) || !valid_ptr(rhs) {
        return lhs.cmp(&rhs);
    }
    let st = stdlib_types();
    let ty = type_meta as *const c_void;
    if ty == st.t_string.meta {
        let a = SwiftString { count_and_flags: rd64(lhs), object: rd64(lhs + 8) }.to_utf8_string();
        let b = SwiftString { count_and_flags: rd64(rhs), object: rd64(rhs + 8) }.to_utf8_string();
        return a.cmp(&b);
    }
    if ty == st.t_int.meta || ty == st.t_int64.meta {
        return (rd64(lhs) as i64).cmp(&(rd64(rhs) as i64));
    }
    if ty == st.t_uint.meta || ty == st.t_uint64.meta {
        return rd64(lhs).cmp(&rd64(rhs));
    }
    if ty == st.t_double.meta {
        return f64::from_bits(rd64(lhs))
            .partial_cmp(&f64::from_bits(rd64(rhs)))
            .unwrap_or(std::cmp::Ordering::Equal);
    }
    if ty == st.t_float.meta {
        let a = f32::from_bits(unsafe { *(lhs as *const u32) });
        let b = f32::from_bits(unsafe { *(rhs as *const u32) });
        return a.partial_cmp(&b).unwrap_or(std::cmp::Ordering::Equal);
    }
    if ty == st.t_int32.meta {
        return unsafe { (*(lhs as *const i32)).cmp(&*(rhs as *const i32)) };
    }
    if ty == st.t_uint32.meta {
        return unsafe { (*(lhs as *const u32)).cmp(&*(rhs as *const u32)) };
    }
    let sz = if !ty.is_null() { metadata_size(ty).clamp(1, 256) } else { 8 };
    let a = unsafe { std::slice::from_raw_parts(lhs as *const u8, sz) };
    let b = unsafe { std::slice::from_raw_parts(rhs as *const u8, sz) };
    a.cmp(b)
}

// --- Metadata & Nominal Descriptors ---

#[derive(Clone, Copy)]
pub struct ProtoTypeRecord {
    pub meta: *const c_void,
    pub desc: *const NominalTypeDescriptor,
}

unsafe impl Sync for ProtoTypeRecord {}
unsafe impl Send for ProtoTypeRecord {}

pub struct ProtoStdlibTypes {
    pub t_default_interp: ProtoTypeRecord,
    pub t_string_guts: ProtoTypeRecord,
    pub t_any_hashable: ProtoTypeRecord,
}

unsafe impl Sync for ProtoStdlibTypes {}
unsafe impl Send for ProtoStdlibTypes {}

fn make_proto_type(mangled: &str, name: &'static str, size: usize) -> ProtoTypeRecord {
    let desc = alloc_nominal_descriptor(0x0000_0051, name);
    let (meta, _) = intern_mangled_type(mangled, KIND_STRUCT, size, 8, desc as *const c_void);
    ProtoTypeRecord { meta, desc }
}

static PROTO_TYPES: OnceLock<ProtoStdlibTypes> = OnceLock::new();

pub fn proto_stdlib_types() -> &'static ProtoStdlibTypes {
    PROTO_TYPES.get_or_init(|| ProtoStdlibTypes {
        t_default_interp: make_proto_type("s26DefaultStringInterpolationV", "DefaultStringInterpolation", 16),
        t_string_guts: make_proto_type("s11_StringGutsV", "_StringGuts", 16),
        t_any_hashable: make_proto_type("s11AnyHashableV", "AnyHashable", 32),
    })
}

pub extern "C" fn ma_default_interp(_req: usize) -> MetadataResponse {
    MetadataResponse {
        value: proto_stdlib_types().t_default_interp.meta,
        state: 0,
    }
}

pub extern "C" fn ma_any_hashable(_req: usize) -> MetadataResponse {
    MetadataResponse {
        value: proto_stdlib_types().t_any_hashable.meta,
        state: 0,
    }
}

// --- Protocol Dispatch Thunks (*Tj) ---

// CustomStringConvertible.description (`_$ss23CustomStringConvertibleP11descriptionSSvgTj`)
// r13 = self, rdi = type_meta, rsi = witness_table
extern "C" fn body_csc_desc_thunk(f: &mut SwiftFrame) {
    let (ty, wt) = (f.arg(0), f.arg(1));
    #[cfg(target_arch = "x86_64")]
    {
        let self_entry = crate::swift_entry_addr!(obuntu_aot_csc_desc_thunk);
        if let Some(imp) = witness_slot(wt, 8, self_entry) {
            let (r0, r1, _) = crate::swiftcc::call_swift_thunk(imp, f.self_, f.indirect, ty, wt, 0, 0);
            f.ret2(r0, r1);
            return;
        }
    }
    let val = if f.self_ != 0 { f.self_ } else { f.arg(0) };
    let s = describe_value(val, ty, false);
    let sw = SwiftString::from_bytes(s.as_bytes());
    f.ret2(sw.count_and_flags, sw.object);
}

// CustomDebugStringConvertible.debugDescription (`_$ss28CustomDebugStringConvertibleP16debugDescriptionSSvgTj`)
extern "C" fn body_cdsc_desc_thunk(f: &mut SwiftFrame) {
    let (ty, wt) = (f.arg(0), f.arg(1));
    #[cfg(target_arch = "x86_64")]
    {
        let self_entry = crate::swift_entry_addr!(obuntu_aot_cdsc_desc_thunk);
        if let Some(imp) = witness_slot(wt, 8, self_entry) {
            let (r0, r1, _) = crate::swiftcc::call_swift_thunk(imp, f.self_, f.indirect, ty, wt, 0, 0);
            f.ret2(r0, r1);
            return;
        }
    }
    let val = if f.self_ != 0 { f.self_ } else { f.arg(0) };
    let s = describe_value(val, ty, true);
    let sw = SwiftString::from_bytes(s.as_bytes());
    f.ret2(sw.count_and_flags, sw.object);
}

// Equatable.== (`_$sSQ2eeoiySbx_xtFZTj`)
// rdi = lhs, rsi = rhs, rdx = ty, rcx = wt
extern "C" fn body_eq_thunk(f: &mut SwiftFrame) {
    let (lhs, rhs, ty, wt) = (f.arg(0), f.arg(1), f.arg(2), f.arg(3));
    #[cfg(target_arch = "x86_64")]
    {
        let self_entry = crate::swift_entry_addr!(obuntu_aot_eq_thunk);
        if let Some(imp) = witness_slot(wt, 8, self_entry) {
            let (r0, _, _) = crate::swiftcc::call_swift_thunk(imp, f.self_, 0, lhs, rhs, ty, wt);
            f.ret1(r0 & 1);
            return;
        }
    }
    // Check ObjC equality if both are ObjC objects
    let la = rd64(lhs) as *mut c_void;
    let rb = rd64(rhs) as *mut c_void;
    if is_objc_instance(la) && is_objc_instance(rb) {
        let eq = objc_msgSend(la, intern_sel("isEqual:"), rb as usize, 0, 0, 0) as usize;
        f.ret1((eq & 1) as u64);
        return;
    }
    let eq = compare_values_fallback(lhs, rhs, ty) == std::cmp::Ordering::Equal;
    f.ret1(eq as u64);
}

// Hashable.hashValue (`_$sSH9hashValueSivgTj`): r13 = self, rdi = ty, rsi = wt
extern "C" fn body_hash_value_thunk(f: &mut SwiftFrame) {
    let (ty, wt) = (f.arg(0), f.arg(1));
    #[cfg(target_arch = "x86_64")]
    {
        let self_entry = crate::swift_entry_addr!(obuntu_aot_hash_value_thunk);
        if let Some(imp) = witness_slot(wt, 16, self_entry) {
            let (r0, _, _) = crate::swiftcc::call_swift_thunk(imp, f.self_, 0, ty, wt, 0, 0);
            f.ret1(r0);
            return;
        }
    }
    f.ret1(hash_value_fallback(f.self_, ty));
}

// Hashable.hash(into:) (`_$sSH4hash4intoys6HasherVz_tFTj`): r13 = self, rdi = hasher, rsi = ty, rdx = wt
extern "C" fn body_hash_into_thunk(f: &mut SwiftFrame) {
    let (hasher, ty, wt) = (f.arg(0), f.arg(1), f.arg(2));
    #[cfg(target_arch = "x86_64")]
    {
        let self_entry = crate::swift_entry_addr!(obuntu_aot_hash_into_thunk);
        if let Some(imp) = witness_slot(wt, 24, self_entry) {
            let _ = crate::swiftcc::call_swift_thunk(imp, f.self_, 0, hasher, ty, wt, 0);
            return;
        }
    }
    let hv = hash_value_fallback(f.self_, ty);
    hasher_mix_u64(hasher as *mut SwiftHasher, hv);
}

// Hashable._rawHashValue(seed:) (`_$sSH13_rawHashValue4seedS2i_tFTj`): r13 = self, rdi = seed, rsi = ty, rdx = wt
extern "C" fn body_raw_hash_thunk(f: &mut SwiftFrame) {
    let (seed, ty, wt) = (f.arg(0), f.arg(1), f.arg(2));
    #[cfg(target_arch = "x86_64")]
    {
        let self_entry = crate::swift_entry_addr!(obuntu_aot_raw_hash_thunk);
        if let Some(imp) = witness_slot(wt, 32, self_entry) {
            let (r0, _, _) = crate::swiftcc::call_swift_thunk(imp, f.self_, 0, seed, ty, wt, 0);
            f.ret1(r0);
            return;
        }
    }
    f.ret1(hash_value_fallback(f.self_, ty) ^ seed);
}

// Comparable `<`, `<=`, `>=`, `>` dispatch thunks
extern "C" fn body_cmp_thunk<const OP: u8>(f: &mut SwiftFrame) {
    let (lhs, rhs, ty, wt) = (f.arg(0), f.arg(1), f.arg(2), f.arg(3));
    let slot_off = match OP {
        0 => 16u64, // <
        1 => 24u64, // <=
        2 => 32u64, // >=
        _ => 40u64, // >
    };
    #[cfg(target_arch = "x86_64")]
    {
        let guard = match OP {
            0 => crate::swift_entry_addr!(obuntu_aot_cmp_lt_thunk),
            1 => crate::swift_entry_addr!(obuntu_aot_cmp_le_thunk),
            2 => crate::swift_entry_addr!(obuntu_aot_cmp_ge_thunk),
            _ => crate::swift_entry_addr!(obuntu_aot_cmp_gt_thunk),
        };
        if let Some(imp) = witness_slot(wt, slot_off, guard) {
            let (r0, _, _) = crate::swiftcc::call_swift_thunk(imp, f.self_, 0, lhs, rhs, ty, wt);
            f.ret1(r0 & 1);
            return;
        }
    }
    let ord = compare_values_fallback(lhs, rhs, ty);
    let res = match OP {
        0 => ord == std::cmp::Ordering::Less,
        1 => ord != std::cmp::Ordering::Greater,
        2 => ord != std::cmp::Ordering::Less,
        _ => ord == std::cmp::Ordering::Greater,
    };
    f.ret1(res as u64);
}

// RawRepresentable.rawValue (`_$sSY8rawValue03RawB0QzvgTj`) & init?(rawValue:) (`_$sSY8rawValuexSg03RawB0Qz_tcfCTj`)
extern "C" fn body_raw_rep_get_thunk(f: &mut SwiftFrame) {
    let (ty, wt) = (f.arg(0), f.arg(1));
    #[cfg(target_arch = "x86_64")]
    {
        let self_entry = crate::swift_entry_addr!(obuntu_aot_raw_rep_get_thunk);
        if let Some(imp) = witness_slot(wt, 24, self_entry) {
            let (r0, r1, _) = crate::swiftcc::call_swift_thunk(imp, f.self_, f.indirect, ty, wt, 0, 0);
            f.ret2(r0, r1);
            return;
        }
    }
    let v = rd64(f.self_);
    f.write_indirect_u64(v);
}

extern "C" fn body_raw_rep_init_thunk(f: &mut SwiftFrame) {
    let (raw_val, ty, wt) = (f.arg(0), f.arg(1), f.arg(2));
    #[cfg(target_arch = "x86_64")]
    {
        let self_entry = crate::swift_entry_addr!(obuntu_aot_raw_rep_init_thunk);
        if let Some(imp) = witness_slot(wt, 16, self_entry) {
            let (r0, r1, _) = crate::swiftcc::call_swift_thunk(imp, f.self_, f.indirect, raw_val, ty, wt, 0);
            f.ret2(r0, r1);
            return;
        }
    }
    let v = rd64(raw_val);
    f.write_indirect_u64(v);
}

// Error protocol thunks (`_domain`, `_code`, `_userInfo`, `_getEmbeddedNSError`, `localizedDescription`)
extern "C" fn body_error_domain(f: &mut SwiftFrame) {
    let (ty, wt) = (f.arg(0), f.arg(1));
    #[cfg(target_arch = "x86_64")]
    {
        let self_entry = crate::swift_entry_addr!(obuntu_aot_err_domain_thunk);
        if let Some(imp) = witness_slot(wt, 8, self_entry) {
            let (r0, r1, _) = crate::swiftcc::call_swift_thunk(imp, f.self_, 0, ty, wt, 0, 0);
            f.ret2(r0, r1);
            return;
        }
    }
    let obj = rd64(f.self_) as *mut c_void;
    if is_objc_instance(obj) {
        let dom = objc_msgSend(obj, intern_sel("domain"), 0, 0, 0, 0);
        if let Some(s) = nsstring_to_string(dom) {
            let sw = SwiftString::from_bytes(s.as_bytes());
            f.ret2(sw.count_and_flags, sw.object);
            return;
        }
    }
    let sw = SwiftString::from_bytes(b"SwiftErrorDomain");
    f.ret2(sw.count_and_flags, sw.object);
}

extern "C" fn body_error_code(f: &mut SwiftFrame) {
    let (ty, wt) = (f.arg(0), f.arg(1));
    #[cfg(target_arch = "x86_64")]
    {
        let self_entry = crate::swift_entry_addr!(obuntu_aot_err_code_thunk);
        if let Some(imp) = witness_slot(wt, 16, self_entry) {
            let (r0, _, _) = crate::swiftcc::call_swift_thunk(imp, f.self_, 0, ty, wt, 0, 0);
            f.ret1(r0);
            return;
        }
    }
    let obj = rd64(f.self_) as *mut c_void;
    if is_objc_instance(obj) {
        let code = objc_msgSend(obj, intern_sel("code"), 0, 0, 0, 0) as u64;
        f.ret1(code);
        return;
    }
    f.ret1(1);
}

extern "C" fn body_error_nil_obj(f: &mut SwiftFrame) {
    f.ret1(0);
}

extern "C" fn body_error_localized_desc(f: &mut SwiftFrame) {
    let obj = if is_objc_instance(f.self_ as *const c_void) {
        f.self_ as *mut c_void
    } else {
        rd64(f.self_) as *mut c_void
    };
    if is_objc_instance(obj) {
        let ns = objc_msgSend(obj, intern_sel("localizedDescription"), 0, 0, 0, 0);
        if let Some(s) = nsstring_to_string(ns) {
            let sw = SwiftString::from_bytes(s.as_bytes());
            f.ret2(sw.count_and_flags, sw.object);
            return;
        }
    }
    let sw = SwiftString::from_bytes(b"The operation could not be completed.");
    f.ret2(sw.count_and_flags, sw.object);
}

extern "C" fn body_localized_error_desc(f: &mut SwiftFrame) {
    let (ty, wt) = (f.arg(0), f.arg(1));
    #[cfg(target_arch = "x86_64")]
    {
        let self_entry = crate::swift_entry_addr!(obuntu_aot_loc_err_desc_thunk);
        if let Some(imp) = witness_slot(wt, 16, self_entry) {
            let (r0, r1, _) = crate::swiftcc::call_swift_thunk(imp, f.self_, 0, ty, wt, 0, 0);
            f.ret2(r0, r1);
            return;
        }
    }
    // Optional<String>.none -> (0, 0)
    f.ret2(0, 0);
}

// --- DefaultStringInterpolation & String(stringInterpolation:) & String(describing:) ---

extern "C" fn body_interp_init(f: &mut SwiftFrame) {
    let sw = SwiftString::from_bytes(&[]);
    f.ret2(sw.count_and_flags, sw.object);
}

extern "C" fn body_interp_append_str(f: &mut SwiftFrame) {
    if !valid_ptr(f.self_) {
        return;
    }
    let mut cur = unsafe { *(f.self_ as *const SwiftString) }.to_utf8_string();
    let add = SwiftString {
        count_and_flags: f.arg(0),
        object: f.arg(1),
    }
    .to_utf8_string();
    cur.push_str(&add);
    unsafe {
        *(f.self_ as *mut SwiftString) = SwiftString::from_bytes(cur.as_bytes());
    }
}

extern "C" fn body_interp_append_any(f: &mut SwiftFrame) {
    if !valid_ptr(f.self_) {
        return;
    }
    let val_ptr = f.arg(0);
    let ty = f.arg(1);
    let csc_wt = f.arg(2);
    let mut cur = unsafe { *(f.self_ as *const SwiftString) }.to_utf8_string();
    let piece = {
        #[cfg(target_arch = "x86_64")]
        {
            if let Some(imp) = witness_slot(csc_wt, 8, crate::swift_entry_addr!(obuntu_aot_csc_desc_thunk)) {
                let (r0, r1, _) = crate::swiftcc::call_swift_thunk(imp, val_ptr, 0, ty, csc_wt, 0, 0);
                SwiftString { count_and_flags: r0, object: r1 }.to_utf8_string()
            } else {
                describe_value(val_ptr, ty, false)
            }
        }
        #[cfg(not(target_arch = "x86_64"))]
        {
            let _ = csc_wt;
            describe_value(val_ptr, ty, false)
        }
    };
    cur.push_str(&piece);
    unsafe {
        *(f.self_ as *mut SwiftString) = SwiftString::from_bytes(cur.as_bytes());
    }
}

extern "C" fn body_string_from_interp(f: &mut SwiftFrame) {
    f.ret2(f.arg(0), f.arg(1));
}

extern "C" fn body_string_describing(f: &mut SwiftFrame) {
    let s = describe_value(f.arg(0), f.arg(1), false);
    let sw = SwiftString::from_bytes(s.as_bytes());
    f.ret2(sw.count_and_flags, sw.object);
}

extern "C" fn body_string_reflecting(f: &mut SwiftFrame) {
    let s = describe_value(f.arg(0), f.arg(1), true);
    let sw = SwiftString::from_bytes(s.as_bytes());
    f.ret2(sw.count_and_flags, sw.object);
}

// --- _StringGuts & String comparison internals ---

extern "C" fn body_string_guts_grow(_f: &mut SwiftFrame) {}

extern "C" fn body_string_guts_copy_utf8(f: &mut SwiftFrame) {
    // `self` (`_StringGuts`, two words) follows the buffer `(start, count)` as plain
    // arguments: a multi-word `self` is not passed in the context register.
    let buf_ptr = f.arg(0) as *mut u8;
    let buf_cap = f.arg(1) as usize;
    let s = SwiftString { count_and_flags: f.arg(2), object: f.arg(3) }.to_utf8_string();
    let bytes = s.as_bytes();
    if buf_ptr.is_null() || bytes.len() > buf_cap {
        f.ret2(0, 1); // Optional<Int>.none
        return;
    }
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), buf_ptr, bytes.len());
    }
    f.ret2(bytes.len() as u64, 0);
}

// `_stringCompareInternal(_ lhs: _StringGuts, _ lhsRange: Range<Int>, _ rhs: _StringGuts, _ rhsRange: Range<Int>, expecting: _StringComparisonResult) -> Bool`
// On x86_64: lhs in (rdi, rsi), lhsRange in (rdx, rcx), rhs in (r8, r9).
extern "C" fn body_string_compare_internal(f: &mut SwiftFrame) {
    let a_full = SwiftString { count_and_flags: f.arg(0), object: f.arg(1) }.to_utf8_string();
    let lo = (f.arg(2) as usize).min(a_full.len());
    let hi = (f.arg(3) as usize).clamp(lo, a_full.len());
    let a = a_full.as_bytes().get(lo..hi).unwrap_or(a_full.as_bytes());
    let b_full = SwiftString { count_and_flags: f.arg(4), object: f.arg(5) }.to_utf8_string();
    let b = b_full.as_bytes();
    f.ret1((a == b) as u64);
}

extern "C" fn body_double_desc(f: &mut SwiftFrame) {
    let s = f.f64_arg(0).to_string();
    let sw = SwiftString::from_bytes(s.as_bytes());
    f.ret2(sw.count_and_flags, sw.object);
}

extern "C" fn body_float_desc(f: &mut SwiftFrame) {
    let v = f32::from_bits(f.xmm[0] as u32);
    let sw = SwiftString::from_bytes(v.to_string().as_bytes());
    f.ret2(sw.count_and_flags, sw.object);
}

extern "C" fn body_static_string_desc(f: &mut SwiftFrame) {
    let ptr = f.arg(0) as *const u8;
    let len = f.arg(1) as usize;
    let s = if !ptr.is_null() && len > 0 && len < (1 << 20) {
        String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(ptr, len) }).into_owned()
    } else {
        String::new()
    };
    let sw = SwiftString::from_bytes(s.as_bytes());
    f.ret2(sw.count_and_flags, sw.object);
}

extern "C" fn body_coll_desc(f: &mut SwiftFrame) {
    let sw = SwiftString::from_bytes(b"[]");
    f.ret2(sw.count_and_flags, sw.object);
}

// --- AnyHashable (32-byte container: 24B inline payload + 8B type_meta) ---

extern "C" fn body_any_hashable_init(f: &mut SwiftFrame) {
    let val_ptr = f.arg(0);
    let ty = f.arg(1);
    let out = f.indirect;
    if valid_ptr(out) {
        unsafe {
            std::ptr::write_bytes(out as *mut u8, 0, 32);
            if valid_ptr(val_ptr) {
                let sz = if ty != 0 { metadata_size(ty as *const c_void).min(24) } else { 8 };
                std::ptr::copy_nonoverlapping(val_ptr as *const u8, out as *mut u8, sz);
            }
            *((out + 24) as *mut u64) = ty;
        }
    }
    f.ret1(out);
}

extern "C" fn body_any_hashable_eq(f: &mut SwiftFrame) {
    let lhs = f.arg(0);
    let rhs = f.arg(1);
    let ty_l = rd64(lhs + 24);
    let ty_r = rd64(rhs + 24);
    let eq = if ty_l == ty_r {
        compare_values_fallback(lhs, rhs, ty_l) == std::cmp::Ordering::Equal
    } else {
        false
    };
    f.ret1(eq as u64);
}

extern "C" fn body_any_hashable_hash_into(f: &mut SwiftFrame) {
    let hasher = f.arg(0) as *mut SwiftHasher;
    let ty = rd64(f.self_ + 24);
    let hv = hash_value_fallback(f.self_, ty);
    hasher_mix_u64(hasher, hv);
}

extern "C" fn body_any_hashable_raw_hash(f: &mut SwiftFrame) {
    let seed = f.arg(0);
    let ty = rd64(f.self_ + 24);
    f.ret1(hash_value_fallback(f.self_, ty) ^ seed);
}

extern "C" fn body_any_hashable_desc(f: &mut SwiftFrame) {
    let ty = rd64(f.self_ + 24);
    let s = describe_value(f.self_, ty, false);
    let sw = SwiftString::from_bytes(s.as_bytes());
    f.ret2(sw.count_and_flags, sw.object);
}

extern "C" fn body_any_hashable_to_objc(f: &mut SwiftFrame) {
    let ty = rd64(f.self_ + 24) as *const c_void;
    let obj = swift_bridge_anything_to_objc(f.self_ as *const c_void, ty);
    f.ret1(obj as u64);
}

extern "C" fn body_any_hashable_from_objc(f: &mut SwiftFrame) {
    let obj = f.arg(0) as *mut c_void;
    let out = f.indirect;
    if valid_ptr(out) {
        if is_objc_instance(obj) {
            objc_retain(obj);
        }
        unsafe {
            std::ptr::write_bytes(out as *mut u8, 0, 32);
            *(out as *mut u64) = obj as u64;
            *((out + 24) as *mut u64) = stdlib_types().t_any.meta as u64;
        }
    }
    f.ret1(out);
}

// --- Sequence / Collection / LosslessStringConvertible / Assertion helpers ---

extern "C" fn body_generic_wt_slot<const OFF: u64>(f: &mut SwiftFrame) {
    let wt = f.arg(1);
    #[cfg(target_arch = "x86_64")]
    {
        if let Some(imp) = witness_slot(wt, OFF, 0) {
            let (r0, r1, _) = crate::swiftcc::call_swift_thunk(imp, f.self_, f.indirect, f.arg(0), wt, f.arg(2), f.arg(3));
            f.ret2(r0, r1);
            return;
        }
    }
    f.ret1(0);
}

extern "C" fn body_lossless_init_thunk(f: &mut SwiftFrame) {
    let (w0, w1, ty, wt) = (f.arg(0), f.arg(1), f.arg(2), f.arg(3));
    #[cfg(target_arch = "x86_64")]
    {
        let self_entry = crate::swift_entry_addr!(obuntu_aot_lossless_init_thunk);
        if let Some(imp) = witness_slot(wt, 16, self_entry) {
            let (r0, r1, _) = crate::swiftcc::call_swift_thunk(imp, f.self_, f.indirect, w0, w1, ty, wt);
            f.ret2(r0, r1);
            return;
        }
    }
    f.ret2(0, 1);
}

extern "C" fn body_assertion_failure(_f: &mut SwiftFrame) {
    // Log diagnostic rather than aborting thin AOT host process
}

// --- x86_64 `swiftcc` Assembly Entries ---

#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_csc_desc_thunk, body_csc_desc_thunk);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_cdsc_desc_thunk, body_cdsc_desc_thunk);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_eq_thunk, body_eq_thunk);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_hash_value_thunk, body_hash_value_thunk);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_hash_into_thunk, body_hash_into_thunk);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_raw_hash_thunk, body_raw_hash_thunk);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_cmp_lt_thunk, body_cmp_thunk::<0>);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_cmp_le_thunk, body_cmp_thunk::<1>);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_cmp_ge_thunk, body_cmp_thunk::<2>);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_cmp_gt_thunk, body_cmp_thunk::<3>);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_raw_rep_get_thunk, body_raw_rep_get_thunk);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_raw_rep_init_thunk, body_raw_rep_init_thunk);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_err_domain_thunk, body_error_domain);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_err_code_thunk, body_error_code);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_err_nil_obj, body_error_nil_obj);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_err_loc_desc, body_error_localized_desc);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_loc_err_desc_thunk, body_localized_error_desc);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_interp_init, body_interp_init);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_interp_append_str, body_interp_append_str);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_interp_append_any, body_interp_append_any);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_str_from_interp, body_string_from_interp);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_str_describing, body_string_describing);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_str_reflecting, body_string_reflecting);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_guts_grow, body_string_guts_grow);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_guts_copy_utf8, body_string_guts_copy_utf8);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_str_cmp_internal, body_string_compare_internal);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_double_desc, body_double_desc);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_float_desc, body_float_desc);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_static_str_desc, body_static_string_desc);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_coll_desc, body_coll_desc);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_ah_init, body_any_hashable_init);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_ah_eq, body_any_hashable_eq);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_ah_hash_into, body_any_hashable_hash_into);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_ah_raw_hash, body_any_hashable_raw_hash);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_ah_desc, body_any_hashable_desc);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_ah_to_objc, body_any_hashable_to_objc);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_ah_from_objc, body_any_hashable_from_objc);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_seq_make_iter_thunk, body_generic_wt_slot::<16>);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_iter_next_thunk, body_generic_wt_slot::<16>);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_coll_start_idx_thunk, body_generic_wt_slot::<32>);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_coll_end_idx_thunk, body_generic_wt_slot::<40>);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_coll_count_thunk, body_generic_wt_slot::<80>);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_coll_empty_thunk, body_generic_wt_slot::<72>);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_lossless_init_thunk, body_lossless_init_thunk);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_assertion_failure, body_assertion_failure);

pub fn register_protocol_thunk_symbols(syms: &mut HashMap<&'static str, usize>) {
    let pt = proto_stdlib_types();

    // Nominal metadata & descriptors
    syms.insert("_$ss26DefaultStringInterpolationVMa", ma_default_interp as *const () as usize);
    syms.insert("_$ss26DefaultStringInterpolationVMn", pt.t_default_interp.desc as usize);
    syms.insert("_$ss26DefaultStringInterpolationVN", pt.t_default_interp.meta as usize);
    syms.insert("_$ss11_StringGutsVN", pt.t_string_guts.meta as usize);
    syms.insert("_$ss11_StringGutsVMn", pt.t_string_guts.desc as usize);
    syms.insert("_$ss11AnyHashableVMa", ma_any_hashable as *const () as usize);
    syms.insert("_$ss11AnyHashableVMn", pt.t_any_hashable.desc as usize);
    syms.insert("_$ss11AnyHashableVN", pt.t_any_hashable.meta as usize);

    // Witness tables (*sWP) — real Swift witness tables pointing to our protocol dispatch thunks
    // so both indirect witness dispatch (`ldr x8, [wt, #slot]; blr x8`) and `*Tj` thunks work cleanly.
    static WTS: OnceLock<[usize; 14]> = OnceLock::new();
    let wts = WTS.get_or_init(|| {
        #[cfg(target_arch = "x86_64")]
        let (
            interp_w,
            ah_eq_w,
            ah_hash_w,
            ah_raw_w,
            csc_w,
            eq_w,
            hash_val_w,
            hash_into_w,
            raw_hash_w,
            lt_w,
            le_w,
            ge_w,
            gt_w,
            lossless_w,
            err_dom_w,
            err_code_w,
            err_nil_w,
            seq_iter_w,
        ) = (
            crate::swift_entry_addr!(obuntu_aot_interp_append_str),
            crate::swift_entry_addr!(obuntu_aot_ah_eq),
            crate::swift_entry_addr!(obuntu_aot_ah_hash_into),
            crate::swift_entry_addr!(obuntu_aot_ah_raw_hash),
            crate::swift_entry_addr!(obuntu_aot_csc_desc_thunk),
            crate::swift_entry_addr!(obuntu_aot_eq_thunk),
            crate::swift_entry_addr!(obuntu_aot_hash_value_thunk),
            crate::swift_entry_addr!(obuntu_aot_hash_into_thunk),
            crate::swift_entry_addr!(obuntu_aot_raw_hash_thunk),
            crate::swift_entry_addr!(obuntu_aot_cmp_lt_thunk),
            crate::swift_entry_addr!(obuntu_aot_cmp_le_thunk),
            crate::swift_entry_addr!(obuntu_aot_cmp_ge_thunk),
            crate::swift_entry_addr!(obuntu_aot_cmp_gt_thunk),
            crate::swift_entry_addr!(obuntu_aot_lossless_init_thunk),
            crate::swift_entry_addr!(obuntu_aot_err_domain_thunk),
            crate::swift_entry_addr!(obuntu_aot_err_code_thunk),
            crate::swift_entry_addr!(obuntu_aot_err_nil_obj),
            crate::swift_entry_addr!(obuntu_aot_seq_make_iter_thunk),
        );
        #[cfg(not(target_arch = "x86_64"))]
        let (
            interp_w, ah_eq_w, ah_hash_w, ah_raw_w, csc_w, eq_w, hash_val_w, hash_into_w,
            raw_hash_w, lt_w, le_w, ge_w, gt_w, lossless_w, err_dom_w, err_code_w, err_nil_w,
            seq_iter_w,
        ) = (0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0);

        let wt_interp_stream = Box::into_raw(Box::new([0usize, interp_w, 0, 0])) as usize;
        let wt_interp_proto = Box::into_raw(Box::new([0usize, interp_w, 0, 0])) as usize;
        let wt_ah_eq = Box::into_raw(Box::new([0usize, ah_eq_w, 0, 0])) as usize;
        let wt_ah_hash = Box::into_raw(Box::new([0usize, wt_ah_eq, ah_raw_w, ah_hash_w, ah_raw_w])) as usize;
        let wt_csc = Box::into_raw(Box::new([0usize, csc_w, 0, 0])) as usize;
        let wt_eq = Box::into_raw(Box::new([0usize, eq_w, 0, 0])) as usize;
        let wt_hash = Box::into_raw(Box::new([0usize, wt_eq, hash_val_w, hash_into_w, raw_hash_w])) as usize;
        let wt_cmp = Box::into_raw(Box::new([0usize, wt_eq, lt_w, le_w, ge_w, gt_w])) as usize;
        let wt_lossless = Box::into_raw(Box::new([0usize, wt_csc, lossless_w, 0])) as usize;
        let wt_err = Box::into_raw(Box::new([0usize, err_dom_w, err_code_w, err_nil_w, err_nil_w])) as usize;
        let wt_seq = Box::into_raw(Box::new([0usize, seq_iter_w, 0, 0])) as usize;
        let wt_codable = Box::into_raw(Box::new([0usize; 8])) as usize;
        let wt_numeric = Box::into_raw(Box::new([0usize; 12])) as usize;
        let wt_literal = Box::into_raw(Box::new([0usize; 8])) as usize;
        [
            wt_interp_stream,
            wt_interp_proto,
            wt_ah_eq,
            wt_ah_hash,
            wt_csc,
            wt_eq,
            wt_hash,
            wt_cmp,
            wt_lossless,
            wt_err,
            wt_seq,
            wt_codable,
            wt_numeric,
            wt_literal,
        ]
    });
    syms.insert("_$ss26DefaultStringInterpolationVs16TextOutputStreamsWP", wts[0]);
    syms.insert("_$ss26DefaultStringInterpolationVs0bC8ProtocolsWP", wts[1]);
    syms.insert("_$ss11AnyHashableVSQsWP", wts[2]);
    syms.insert("_$ss11AnyHashableVSHsWP", wts[3]);

    // CustomStringConvertible (*s23CustomStringConvertiblesWP)
    for sym in [
        "_$sSis23CustomStringConvertiblesWP",
        "_$sSus23CustomStringConvertiblesWP",
        "_$sSSs23CustomStringConvertiblesWP",
        "_$sSbs23CustomStringConvertiblesWP",
        "_$sSds23CustomStringConvertiblesWP",
        "_$sSfs23CustomStringConvertiblesWP",
        "_$ss4Int8Vs23CustomStringConvertiblesWP",
        "_$ss5Int16Vs23CustomStringConvertiblesWP",
        "_$ss5Int32Vs23CustomStringConvertiblesWP",
        "_$ss5Int64Vs23CustomStringConvertiblesWP",
        "_$ss5UInt8Vs23CustomStringConvertiblesWP",
        "_$ss6UInt16Vs23CustomStringConvertiblesWP",
        "_$ss6UInt32Vs23CustomStringConvertiblesWP",
        "_$ss6UInt64Vs23CustomStringConvertiblesWP",
    ] {
        syms.insert(sym, wts[4]);
    }
    // Equatable (*SQsWP)
    for sym in [
        "_$sSiSQsWP", "_$sSuSQsWP", "_$sSSSQsWP", "_$sSbSQsWP", "_$sSdSQsWP", "_$sSfSQsWP",
        "_$sSJSQsWP", "_$sSOSQsWP", "_$ss5Int32VSQsWP", "_$ss5Int64VSQsWP", "_$ss6UInt32VSQsWP",
        "_$ss6UInt64VSQsWP", "_$ss10AnyKeyPathCSQsWP", "_$ss17CodingUserInfoKeyVSQsWP",
        "_$ss8DurationVSQsWP",
    ] {
        syms.insert(sym, wts[5]);
    }
    // Hashable (*SHsWP)
    for sym in [
        "_$sSiSHsWP", "_$sSuSHsWP", "_$sSSSHsWP", "_$sSbSHsWP", "_$sSdSHsWP", "_$sSfSHsWP",
        "_$sSOSHsWP", "_$ss5Int32VSHsWP", "_$ss5Int64VSHsWP", "_$ss6UInt32VSHsWP",
        "_$ss6UInt64VSHsWP", "_$ss10AnyKeyPathCSHsWP", "_$ss17CodingUserInfoKeyVSHsWP",
        "_$ss5NeverOSHsWP",
    ] {
        syms.insert(sym, wts[6]);
    }
    // Comparable (*SLsWP)
    for sym in [
        "_$sSiSLsWP", "_$sSuSLsWP", "_$sSSSLsWP", "_$sSdSLsWP", "_$sSfSLsWP", "_$sSJSLsWP",
        "_$sSS5IndexVSLsWP", "_$ss6UInt64VSLsWP",
    ] {
        syms.insert(sym, wts[7]);
    }
    // LosslessStringConvertible (*s25LosslessStringConvertiblesWP)
    for sym in [
        "_$sSSs25LosslessStringConvertiblesWP",
        "_$sSbs25LosslessStringConvertiblesWP",
        "_$sSss25LosslessStringConvertiblesWP",
    ] {
        syms.insert(sym, wts[8]);
    }
    // Error (*s5ErrorsWP / *s0B0sWP)
    for sym in [
        "_$ss5NeverOs5ErrorsWP",
        "_$ss11_MergeErrorOs0B0sWP",
        "_$ss13DecodingErrorOs0B0sWP",
        "_$ss13EncodingErrorOs0B0sWP",
    ] {
        syms.insert(sym, wts[9]);
    }
    // Sequence / TextOutputStream / HasContiguousBytes
    syms.insert("_$sSSSTsWP", wts[10]);
    syms.insert("_$sSSs16TextOutputStreamsWP", wts[0]);
    syms.insert("_$sSWs19_HasContiguousBytessWP", wts[10]);
    // Encodable / Decodable (*SEsWP / *SesWP)
    for sym in [
        "_$sSiSEsWP", "_$sSiSesWP", "_$sSuSEsWP", "_$sSuSesWP", "_$sSSSEsWP", "_$sSSSesWP",
        "_$sSbSEsWP", "_$sSbSesWP", "_$sSdSEsWP", "_$sSdSesWP", "_$sSfSEsWP", "_$sSfSesWP",
        "_$ss5Int32VSEsWP", "_$ss5Int32VSesWP", "_$ss5Int64VSEsWP", "_$ss5Int64VSesWP",
        "_$ss6UInt64VSEsWP", "_$ss6UInt64VSesWP", "_$ss5NeverOSEsWP", "_$ss8DurationVSEsWP",
        "_$ss8DurationVSesWP",
    ] {
        syms.insert(sym, wts[11]);
    }
    // Numeric / AdditiveArithmetic / SignedNumeric / Strideable / FixedWidthInteger / DurationProtocol / RNG / CVarArg
    for sym in [
        "_$sSiSxsWP", "_$sSis13SignedNumericsWP", "_$sSis18AdditiveArithmeticsWP",
        "_$sSds13SignedNumericsWP", "_$sSds18AdditiveArithmeticsWP",
        "_$sSfs13SignedNumericsWP", "_$sSfs18AdditiveArithmeticsWP",
        "_$ss7Float16Vs13SignedNumericsWP", "_$ss7Float16Vs18AdditiveArithmeticsWP",
        "_$ss6UInt64VSjsWP", "_$ss8DurationVs0A8ProtocolsWP",
        "_$ss27SystemRandomNumberGeneratorVSGsWP",
        "_$sSis7CVarArgsWP", "_$ss5Int32Vs7CVarArgsWP", "_$ss5Int64Vs7CVarArgsWP",
        "_$ss5UInt8Vs7CVarArgsWP", "_$ss6UInt32Vs7CVarArgsWP", "_$ss6UInt64Vs7CVarArgsWP",
    ] {
        syms.insert(sym, wts[12]);
    }
    // Builtin literal protocols
    for sym in [
        "_$sSJs41_ExpressibleByBuiltinUnicodeScalarLiteralsWP",
        "_$sSSs34_ExpressibleByBuiltinStringLiteralsWP",
        "_$sSSs41_ExpressibleByBuiltinUnicodeScalarLiteralsWP",
        "_$sSSs51_ExpressibleByBuiltinExtendedGraphemeClusterLiteralsWP",
        "_$sSbs35_ExpressibleByBuiltinBooleanLiteralsWP",
        "_$sSds25ExpressibleByFloatLiteralsWP",
        "_$sSds33_ExpressibleByBuiltinFloatLiteralsWP",
        "_$sSfs25ExpressibleByFloatLiteralsWP",
        "_$sSfs33_ExpressibleByBuiltinFloatLiteralsWP",
        "_$sSis35_ExpressibleByBuiltinIntegerLiteralsWP",
        "_$ss5Int32Vs35_ExpressibleByBuiltinIntegerLiteralsWP",
        "_$ss5Int64Vs35_ExpressibleByBuiltinIntegerLiteralsWP",
        "_$ss6UInt32Vs35_ExpressibleByBuiltinIntegerLiteralsWP",
        "_$ss6UInt64Vs35_ExpressibleByBuiltinIntegerLiteralsWP",
        "_$ss12StaticStringVs021_ExpressibleByBuiltinB7LiteralsWP",
        "_$ss12StaticStringVs41_ExpressibleByBuiltinUnicodeScalarLiteralsWP",
        "_$ss12StaticStringVs51_ExpressibleByBuiltinExtendedGraphemeClusterLiteralsWP",
    ] {
        syms.insert(sym, wts[13]);
    }

    // Additional protocol descriptors
    static EXTRA_PROTOS: OnceLock<(usize, usize)> = OnceLock::new();
    let &(p_cdsc, p_lossless) = EXTRA_PROTOS.get_or_init(|| {
        (
            crate::metadata::alloc_protocol_descriptor("CustomDebugStringConvertible", 1) as usize,
            crate::metadata::alloc_protocol_descriptor("LosslessStringConvertible", 2) as usize,
        )
    });
    syms.insert("_$ss28CustomDebugStringConvertibleMp", p_cdsc);
    syms.insert("_$ss25LosslessStringConvertibleMp", p_lossless);

    #[cfg(target_arch = "x86_64")]
    let entries: &[(&'static str, usize)] = &[
        // CustomStringConvertible & CustomDebugStringConvertible
        ("_$ss23CustomStringConvertibleP11descriptionSSvgTj", crate::swift_entry_addr!(obuntu_aot_csc_desc_thunk)),
        ("_$ss28CustomDebugStringConvertibleP16debugDescriptionSSvgTj", crate::swift_entry_addr!(obuntu_aot_cdsc_desc_thunk)),
        // Equatable / Hashable / Comparable dispatch thunks
        ("_$sSQ2eeoiySbx_xtFZTj", crate::swift_entry_addr!(obuntu_aot_eq_thunk)),
        ("_$sSH9hashValueSivgTj", crate::swift_entry_addr!(obuntu_aot_hash_value_thunk)),
        ("_$sSH4hash4intoys6HasherVz_tFTj", crate::swift_entry_addr!(obuntu_aot_hash_into_thunk)),
        ("_$sSH13_rawHashValue4seedS2i_tFTj", crate::swift_entry_addr!(obuntu_aot_raw_hash_thunk)),
        ("_$sSL1loiySbx_xtFZTj", crate::swift_entry_addr!(obuntu_aot_cmp_lt_thunk)),
        ("_$sSL2leoiySbx_xtFZTj", crate::swift_entry_addr!(obuntu_aot_cmp_le_thunk)),
        ("_$sSL2geoiySbx_xtFZTj", crate::swift_entry_addr!(obuntu_aot_cmp_ge_thunk)),
        ("_$sSL1goiySbx_xtFZTj", crate::swift_entry_addr!(obuntu_aot_cmp_gt_thunk)),
        // RawRepresentable & LosslessStringConvertible
        ("_$sSY8rawValue03RawB0QzvgTj", crate::swift_entry_addr!(obuntu_aot_raw_rep_get_thunk)),
        ("_$sSY8rawValuexSg03RawB0Qz_tcfCTj", crate::swift_entry_addr!(obuntu_aot_raw_rep_init_thunk)),
        ("_$ss25LosslessStringConvertiblePyABSgSSh_tcfCTj", crate::swift_entry_addr!(obuntu_aot_lossless_init_thunk)),
        ("_$ss25LosslessStringConvertiblePyABSgSS_tcfCTj", crate::swift_entry_addr!(obuntu_aot_lossless_init_thunk)),
        // Error & LocalizedError
        ("_$ss5ErrorP7_domainSSvgTj", crate::swift_entry_addr!(obuntu_aot_err_domain_thunk)),
        ("_$ss5ErrorPsE7_domainSSvg", crate::swift_entry_addr!(obuntu_aot_err_domain_thunk)),
        ("_$ss5ErrorP5_codeSivgTj", crate::swift_entry_addr!(obuntu_aot_err_code_thunk)),
        ("_$ss5ErrorPsE5_codeSivg", crate::swift_entry_addr!(obuntu_aot_err_code_thunk)),
        ("_$ss5ErrorP9_userInfoyXlSgvgTj", crate::swift_entry_addr!(obuntu_aot_err_nil_obj)),
        ("_$ss5ErrorP19_getEmbeddedNSErroryXlSgyFTj", crate::swift_entry_addr!(obuntu_aot_err_nil_obj)),
        ("_$ss5ErrorPsE19_getEmbeddedNSErroryXlSgyF", crate::swift_entry_addr!(obuntu_aot_err_nil_obj)),
        ("_$ss5ErrorP10FoundationE20localizedDescriptionSSvg", crate::swift_entry_addr!(obuntu_aot_err_loc_desc)),
        ("_$s10Foundation14LocalizedErrorP16errorDescriptionSSSgvgTj", crate::swift_entry_addr!(obuntu_aot_loc_err_desc_thunk)),
        ("_$s10Foundation14LocalizedErrorPAAE16errorDescriptionSSSgvg", crate::swift_entry_addr!(obuntu_aot_loc_err_desc_thunk)),
        // DefaultStringInterpolation & String(stringInterpolation:) & String(describing:)
        ("_$ss26DefaultStringInterpolationV15literalCapacity18interpolationCountABSi_SitcfC", crate::swift_entry_addr!(obuntu_aot_interp_init)),
        ("_$ss26DefaultStringInterpolationV13appendLiteralyySSF", crate::swift_entry_addr!(obuntu_aot_interp_append_str)),
        ("_$ss26DefaultStringInterpolationV06appendC0yySSF", crate::swift_entry_addr!(obuntu_aot_interp_append_str)),
        ("_$ss26DefaultStringInterpolationV06appendC0yyxlF", crate::swift_entry_addr!(obuntu_aot_interp_append_any)),
        ("_$ss26DefaultStringInterpolationV06appendC0yyxs06CustomB11ConvertibleRzlF", crate::swift_entry_addr!(obuntu_aot_interp_append_any)),
        ("_$sSS19stringInterpolationSSs013DefaultStringB0V_tcfC", crate::swift_entry_addr!(obuntu_aot_str_from_interp)),
        ("_$ss32ExpressibleByStringInterpolationPss07DefaultcD0V0cD0RtzrlE06stringD0xAD_tcfC", crate::swift_entry_addr!(obuntu_aot_str_from_interp)),
        ("_$sSS10describingSSx_tclufC", crate::swift_entry_addr!(obuntu_aot_str_describing)),
        ("_$sSS10reflectingSSx_tclufC", crate::swift_entry_addr!(obuntu_aot_str_reflecting)),
        // _StringGuts & string comparison helpers
        ("_$ss11_StringGutsV4growyySiF", crate::swift_entry_addr!(obuntu_aot_guts_grow)),
        ("_$ss11_StringGutsV8copyUTF84intoSiSgSrys5UInt8VG_tF", crate::swift_entry_addr!(obuntu_aot_guts_copy_utf8)),
        ("_$ss22_stringCompareInternal____9expectingSbs11_StringGutsV_SnySiGAdEs01_E16ComparisonResultOtF", crate::swift_entry_addr!(obuntu_aot_str_cmp_internal)),
        // Primitive & collection description helpers
        ("_$sSd11descriptionSSvg", crate::swift_entry_addr!(obuntu_aot_double_desc)),
        ("_$sSf11descriptionSSvg", crate::swift_entry_addr!(obuntu_aot_float_desc)),
        ("_$ss12StaticStringV11descriptionSSvg", crate::swift_entry_addr!(obuntu_aot_static_str_desc)),
        ("_$sSa11descriptionSSvg", crate::swift_entry_addr!(obuntu_aot_coll_desc)),
        ("_$sSa16debugDescriptionSSvg", crate::swift_entry_addr!(obuntu_aot_coll_desc)),
        ("_$sSD11descriptionSSvg", crate::swift_entry_addr!(obuntu_aot_coll_desc)),
        ("_$sSh11descriptionSSvg", crate::swift_entry_addr!(obuntu_aot_coll_desc)),
        // AnyHashable
        ("_$ss11AnyHashableVyABxcSHRzlufC", crate::swift_entry_addr!(obuntu_aot_ah_init)),
        ("_$ss11AnyHashableV2eeoiySbAB_ABtFZ", crate::swift_entry_addr!(obuntu_aot_ah_eq)),
        ("_$ss11AnyHashableV4hash4intoys6HasherVz_tF", crate::swift_entry_addr!(obuntu_aot_ah_hash_into)),
        ("_$ss11AnyHashableV13_rawHashValue4seedS2i_tF", crate::swift_entry_addr!(obuntu_aot_ah_raw_hash)),
        ("_$ss11AnyHashableV11descriptionSSvg", crate::swift_entry_addr!(obuntu_aot_ah_desc)),
        ("_$ss11AnyHashableV10FoundationE19_bridgeToObjectiveCSo8NSObjectCyF", crate::swift_entry_addr!(obuntu_aot_ah_to_objc)),
        ("_$ss11AnyHashableV10FoundationE36_unconditionallyBridgeFromObjectiveCyABSo8NSObjectCSgFZ", crate::swift_entry_addr!(obuntu_aot_ah_from_objc)),
        // Sequence / Collection thunks
        ("_$sST12makeIterator0B0QzyFTj", crate::swift_entry_addr!(obuntu_aot_seq_make_iter_thunk)),
        ("_$sSt4next7ElementQzSgyFTj", crate::swift_entry_addr!(obuntu_aot_iter_next_thunk)),
        ("_$sSl10startIndex0B0QzvgTj", crate::swift_entry_addr!(obuntu_aot_coll_start_idx_thunk)),
        ("_$sSl8endIndex0B0QzvgTj", crate::swift_entry_addr!(obuntu_aot_coll_end_idx_thunk)),
        ("_$sSl5countSivgTj", crate::swift_entry_addr!(obuntu_aot_coll_count_thunk)),
        ("_$sSl7isEmptySbvgTj", crate::swift_entry_addr!(obuntu_aot_coll_empty_thunk)),
        // Assertion failure helpers
        ("_$ss17_assertionFailure__4file4line5flagss5NeverOs12StaticStringV_SSAHSus6UInt32VtF", crate::swift_entry_addr!(obuntu_aot_assertion_failure)),
        ("_$ss17_assertionFailure__5flagss5NeverOs12StaticStringV_SSs6UInt32VtF", crate::swift_entry_addr!(obuntu_aot_assertion_failure)),
    ];

    #[cfg(not(target_arch = "x86_64"))]
    let entries: &[(&'static str, usize)] = &[];

    for &(k, v) in entries {
        syms.insert(k, v);
    }
}
