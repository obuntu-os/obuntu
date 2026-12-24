//! Swift 5/6 stdlib protocol dispatch thunks (`*Tj`), `DefaultStringInterpolation`,
//! `_StringGuts`, `AnyHashable`, `Error` / `LocalizedError`, `RawRepresentable`,
//! `Sequence` / `Collection` thunks, and stdlib description/comparison helpers.

use crate::metadata::{
    alloc_nominal_descriptor, intern_mangled_type, MetadataResponse,
    NominalTypeDescriptor, KIND_STRUCT,
};
use crate::stdlib::{
    stdlib_types, swift_stdlib_getDescription, SwiftString,
};
use crate::swiftcc::SwiftFrame;
use obuntu_abi_foundation::init_foundation_classes;
use obuntu_abi_foundation::strings::nsstring_to_string;
use obuntu_abi_objc::runtime::{is_objc_instance, objc_msgSend};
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
    })
}

pub extern "C" fn ma_default_interp(_req: usize) -> MetadataResponse {
    MetadataResponse {
        value: proto_stdlib_types().t_default_interp.meta,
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

/// The domain of an error that gives none: its type's full name.
pub fn default_error_domain(ty: u64) -> String {
    crate::type_names::qualified_name(ty as usize)
}

/// The code of an error that gives none: which case it is, or 1 for a type without cases.
pub fn default_error_code(value: u64, ty: u64) -> i64 {
    use crate::metadata::{metadata_kind, metadata_vwt, KIND_ENUM};
    const HAS_ENUM_WITNESSES: u32 = 0x0020_0000;
    let ty = ty as *const c_void;
    if metadata_kind(ty) != KIND_ENUM {
        return 1;
    }
    let vwt = metadata_vwt(ty);
    if vwt.is_null() || unsafe { (*vwt).flags } & HAS_ENUM_WITNESSES == 0 {
        return 1;
    }
    let f = unsafe { (*vwt).get_enum_tag } as usize;
    crate::metadata::invoke_generic_callback(f, value as usize, ty as usize, 0).map_or(1, |(tag, _)| tag as u32 as i64)
}

extern "C" fn body_error_default_domain(f: &mut SwiftFrame) {
    let sw = SwiftString::from_bytes(default_error_domain(f.arg(0)).as_bytes());
    f.ret2(sw.count_and_flags, sw.object);
}

extern "C" fn body_error_default_code(f: &mut SwiftFrame) {
    let code = default_error_code(f.self_, f.arg(0));
    f.ret1(code as u64);
}

extern "C" fn body_default_domain(f: &mut SwiftFrame) {
    let s = SwiftString::from_bytes(default_error_domain(f.arg(0)).as_bytes());
    f.ret2(s.count_and_flags, s.object);
}
crate::swift_entry!(obuntu_aot_default_error_domain, body_default_domain);
extern "C" fn body_default_code(f: &mut SwiftFrame) {
    f.ret1(default_error_code(f.self_, f.arg(0)) as u64);
}
crate::swift_entry!(obuntu_aot_default_error_code, body_default_code);

/// Makes the types `descriptor` describes errors, with the domain and code every Swift error
/// has by default; returns the conformance.
pub fn define_error(descriptor: u64) -> u64 {
    crate::conformance::define(descriptor, stdlib_types().p_error as u64, None, |_| {
        vec![(1, crate::swift_entry_addr!(obuntu_aot_default_error_domain) as u64), (2, crate::swift_entry_addr!(obuntu_aot_default_error_code) as u64)]
    })
}

/// What an error's own conformance says its domain and code are.
pub fn error_domain_and_code(value: u64, ty: u64, wt: u64) -> (String, i64) {
    let call = |offset| witness_slot(wt, offset, 0).map(|imp| crate::swiftcc::call_swift_thunk(imp, value, 0, ty, wt, 0, 0));
    let domain = call(8).map(|(a, b, _)| SwiftString { count_and_flags: a, object: b }.to_utf8_string());
    let code = call(16).map(|(a, ..)| a as i64);
    (domain.unwrap_or_else(|| default_error_domain(ty)), code.unwrap_or_else(|| default_error_code(value, ty)))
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








// --- Sequence / Collection / LosslessStringConvertible / Assertion helpers ---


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
crate::swift_entry!(obuntu_aot_err_domain_thunk, body_error_domain);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_err_code_thunk, body_error_code);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_err_default_domain, body_error_default_domain);
crate::swift_entry!(obuntu_aot_err_default_code, body_error_default_code);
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
crate::swift_entry!(obuntu_aot_lossless_init_thunk, body_lossless_init_thunk);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_assertion_failure, body_assertion_failure);

#[cfg(target_arch = "x86_64")]
fn shared_witness_tables() -> &'static [usize; 4] {
    static WTS: OnceLock<[usize; 4]> = OnceLock::new();
    WTS.get_or_init(|| {
        use crate::swift_entry_addr as addr;
        let table = |words: &[usize]| Box::leak([&[0], words].concat().into_boxed_slice()).as_ptr() as usize;
        let description = table(&[addr!(obuntu_aot_csc_desc_thunk)]);
        let none = addr!(obuntu_aot_err_nil_obj);
        [
            table(&[addr!(obuntu_aot_interp_append_str)]),
            description,
            table(&[description, addr!(obuntu_aot_lossless_init_thunk)]),
            table(&[addr!(obuntu_aot_err_domain_thunk), addr!(obuntu_aot_err_code_thunk), none, none]),
        ]
    })
}

/// Witness table for `any Error: Swift.Error` self-conformance (and standard `Error` boxes).
pub fn error_existential_witness_table() -> usize {
    #[cfg(target_arch = "x86_64")]
    {
        shared_witness_tables()[3]
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        0
    }
}

pub fn register_protocol_thunk_symbols(syms: &mut HashMap<&'static str, usize>) {
    let pt = proto_stdlib_types();

    // Nominal metadata & descriptors
    syms.insert("_$ss26DefaultStringInterpolationVMa", ma_default_interp as *const () as usize);
    syms.insert("_$ss26DefaultStringInterpolationVMn", pt.t_default_interp.desc as usize);
    syms.insert("_$ss26DefaultStringInterpolationVN", pt.t_default_interp.meta as usize);
    syms.insert("_$ss11_StringGutsVN", pt.t_string_guts.meta as usize);
    syms.insert("_$ss11_StringGutsVMn", pt.t_string_guts.desc as usize);

    // Witness tables of conformances whose witnesses work for any type: they read the type
    // they are passed, or are the same function for each.
    #[cfg(target_arch = "x86_64")]
    {
        let &[text_output, description, lossless, error] = shared_witness_tables();
        syms.insert("_$ss26DefaultStringInterpolationVs16TextOutputStreamsWP", text_output);
        syms.insert("_$sSSs16TextOutputStreamsWP", text_output);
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
            syms.insert(sym, description);
        }
        for sym in [
            "_$sSSs25LosslessStringConvertiblesWP",
            "_$sSbs25LosslessStringConvertiblesWP",
            "_$sSss25LosslessStringConvertiblesWP",
        ] {
            syms.insert(sym, lossless);
        }
        for sym in [
            "_$ss5NeverOs5ErrorsWP",
            "_$ss5Error_psABsWP",
            "_$ss11_MergeErrorOs0B0sWP",
            "_$ss13DecodingErrorOs0B0sWP",
            "_$ss13EncodingErrorOs0B0sWP",
        ] {
            syms.insert(sym, error);
        }
    }

    // Additional protocol descriptors (stdlib & Foundation overlays).
    static EXTRA_PROTOS: OnceLock<Vec<(&'static str, usize)>> = OnceLock::new();
    let extra = EXTRA_PROTOS.get_or_init(|| {
        use crate::metadata::{
            alloc_protocol_descriptor, alloc_protocol_with_requirements, lookup_known_protocol,
            register_known_protocol, set_associated_conformance_protocol, ProtocolDescriptor,
            REQ_ASSOCIATED_CONFORMANCE, REQ_ASSOCIATED_TYPE, REQ_BASE_PROTOCOL, REQ_GETTER, REQ_INIT,
            REQ_INSTANCE, REQ_METHOD,
        };
        let p_cdsc = crate::stdlib_collections::protocol("s28CustomDebugStringConvertibleP");
        let p_lossless = alloc_protocol_descriptor("LosslessStringConvertible", 2);
        register_known_protocol("s28CustomDebugStringConvertibleP", p_cdsc);
        register_known_protocol("s25LosslessStringConvertibleP", p_lossless);
        let mut out = vec![
            ("_$ss28CustomDebugStringConvertibleMp", p_cdsc as usize),
            ("_$ss25LosslessStringConvertibleMp", p_lossless as usize),
        ];
        // Register a Foundation protocol with its requirement descriptors (`Mp`, `TL`, `Tq`/`Tl`/`Tn`/`Tb`).
        let mut reg = |mangled: &'static str, name: &'static str, reqs: &[(&'static str, u32, Option<&'static str>)]| {
            let flags: Vec<(u32, usize)> = reqs.iter().map(|&(_, f, _)| (f, 0)).collect();
            let assoc_names: Vec<&str> = reqs.iter().filter(|&&(s, _, _)| s.ends_with("Tl")).filter_map(|&(s, _, _)| {
                let r = s.strip_prefix("_$s")?;
                let d = r.bytes().take_while(u8::is_ascii_digit).count();
                let n: usize = r[..d].parse().ok()?;
                r.get(d..d + n)
            }).collect();
            let (proto, addrs) = alloc_protocol_with_requirements(name, &flags, &assoc_names);
            register_known_protocol(mangled, proto);
            let stem = mangled.strip_suffix('P').unwrap_or(mangled);
            out.push((Box::leak(format!("_$s{stem}Mp").into_boxed_str()), proto as usize));
            if let Some(&first) = addrs.first() {
                out.push((Box::leak(format!("_$s{stem}TL").into_boxed_str()), first - 8));
            }
            for (&(sym, _, target), &addr) in reqs.iter().zip(addrs.iter()) {
                out.push((sym, addr));
                if let Some(t) = target {
                    if let Some(tp) = lookup_known_protocol(t) {
                        set_associated_conformance_protocol(addr, tp as *const ProtocolDescriptor);
                    }
                }
            }
        };

        reg("10Foundation14LocalizedErrorP", "LocalizedError", &[
            ("_$s10Foundation14LocalizedErrorPs0C0Tb", REQ_BASE_PROTOCOL, Some("s5ErrorP")),
            ("_$s10Foundation14LocalizedErrorP16errorDescriptionSSSgvgTq", REQ_GETTER | REQ_INSTANCE, None),
            ("_$s10Foundation14LocalizedErrorP13failureReasonSSSgvgTq", REQ_GETTER | REQ_INSTANCE, None),
            ("_$s10Foundation14LocalizedErrorP18recoverySuggestionSSSgvgTq", REQ_GETTER | REQ_INSTANCE, None),
            ("_$s10Foundation14LocalizedErrorP10helpAnchorSSSgvgTq", REQ_GETTER | REQ_INSTANCE, None),
        ]);
        reg("10Foundation13CustomNSErrorP", "CustomNSError", &[
            ("_$s10Foundation13CustomNSErrorPs5ErrorTb", REQ_BASE_PROTOCOL, Some("s5ErrorP")),
            ("_$s10Foundation13CustomNSErrorP11errorDomainSSvgZTq", REQ_GETTER, None),
            ("_$s10Foundation13CustomNSErrorP9errorCodeSivgTq", REQ_GETTER | REQ_INSTANCE, None),
            ("_$s10Foundation13CustomNSErrorP13errorUserInfoSDySSypGvgTq", REQ_GETTER | REQ_INSTANCE, None),
        ]);
        reg("10Foundation16RecoverableErrorP", "RecoverableError", &[
            ("_$s10Foundation16RecoverableErrorPs0C0Tb", REQ_BASE_PROTOCOL, Some("s5ErrorP")),
            ("_$s10Foundation16RecoverableErrorP15recoveryOptionsSaySSGvgTq", REQ_GETTER | REQ_INSTANCE, None),
            ("_$s10Foundation16RecoverableErrorP15attemptRecovery11optionIndex13resultHandlerySi_ySbctFTq", REQ_METHOD | REQ_INSTANCE, None),
            ("_$s10Foundation16RecoverableErrorP15attemptRecovery11optionIndexSbSi_tFTq", REQ_METHOD | REQ_INSTANCE, None),
        ]);
        reg("10Foundation15ContiguousBytesP", "ContiguousBytes", &[]);
        reg("10Foundation26_ObjectiveCBridgeableErrorP", "_ObjectiveCBridgeableError", &[
            ("_$s10Foundation26_ObjectiveCBridgeableErrorPs0D0Tb", REQ_BASE_PROTOCOL, Some("s5ErrorP")),
            ("_$s10Foundation26_ObjectiveCBridgeableErrorP15_bridgedNSErrorxSgSo0F0Ch_tcfCTq", REQ_INIT, None),
        ]);
        reg("10Foundation21_BridgedStoredNSErrorP", "_BridgedStoredNSError", &[
            ("_$s10Foundation21_BridgedStoredNSErrorPAA26_ObjectiveCBridgeableErrorTb", REQ_BASE_PROTOCOL, Some("10Foundation26_ObjectiveCBridgeableErrorP")),
            ("_$s10Foundation21_BridgedStoredNSErrorPAA06CustomD0Tb", REQ_BASE_PROTOCOL, Some("10Foundation13CustomNSErrorP")),
            ("_$s10Foundation21_BridgedStoredNSErrorPSHTb", REQ_BASE_PROTOCOL, Some("SH")),
            ("_$s4Code10Foundation21_BridgedStoredNSErrorPTl", REQ_ASSOCIATED_TYPE, None),
            ("_$s10Foundation21_BridgedStoredNSErrorP4CodeAC_AA06_ErrorE8ProtocolTn", REQ_ASSOCIATED_CONFORMANCE, None),
            ("_$s10Foundation21_BridgedStoredNSErrorP4CodeAC_SYTn", REQ_ASSOCIATED_CONFORMANCE, Some("SY")),
            ("_$s10Foundation21_BridgedStoredNSErrorP4CodeAC_8RawValueSYs17FixedWidthIntegerTn", REQ_ASSOCIATED_CONFORMANCE, None),
            ("_$s10Foundation21_BridgedStoredNSErrorP8_nsErrorSo0D0CvgTq", REQ_GETTER | REQ_INSTANCE, None),
            ("_$s10Foundation21_BridgedStoredNSErrorP8_nsErrorxSo0D0C_tcfCTq", REQ_INIT, None),
        ]);
        reg("10Foundation18_ErrorCodeProtocolP", "_ErrorCodeProtocol", &[
            ("_$s10Foundation18_ErrorCodeProtocolPSQTb", REQ_BASE_PROTOCOL, Some("SQ")),
            ("_$s10_ErrorType10Foundation01_A12CodeProtocolPTl", REQ_ASSOCIATED_TYPE, None),
            ("_$s10Foundation18_ErrorCodeProtocolP01_B4TypeAC_AA21_BridgedStoredNSErrorTn", REQ_ASSOCIATED_CONFORMANCE, Some("10Foundation21_BridgedStoredNSErrorP")),
        ]);
        reg("10Foundation40CustomLocalizedStringResourceConvertibleP", "CustomLocalizedStringResourceConvertible", &[
            ("_$s10Foundation40CustomLocalizedStringResourceConvertibleP09localizeddE0AA0cdE0VvgTq", REQ_GETTER | REQ_INSTANCE, None),
        ]);
        out
    });
    for &(sym, addr) in extra {
        syms.insert(sym, addr);
    }

    #[cfg(target_arch = "x86_64")]
    {
        static CONFORMANCES_REGISTERED: OnceLock<()> = OnceLock::new();
        CONFORMANCES_REGISTERED.get_or_init(|| {
            crate::metadata::register_host_conformance_lookup(shared_protocol_conformance_lookup);
        });
    }

    #[cfg(target_arch = "x86_64")]
    let entries: &[(&'static str, usize)] = &[
        // CustomStringConvertible & CustomDebugStringConvertible
        ("_$ss23CustomStringConvertibleP11descriptionSSvgTj", crate::swift_entry_addr!(obuntu_aot_csc_desc_thunk)),
        ("_$ss28CustomDebugStringConvertibleP16debugDescriptionSSvgTj", crate::swift_entry_addr!(obuntu_aot_cdsc_desc_thunk)),
        // LosslessStringConvertible
        ("_$ss25LosslessStringConvertiblePyABSgSSh_tcfCTj", crate::swift_entry_addr!(obuntu_aot_lossless_init_thunk)),
        ("_$ss25LosslessStringConvertiblePyABSgSS_tcfCTj", crate::swift_entry_addr!(obuntu_aot_lossless_init_thunk)),
        // Error & LocalizedError
        ("_$ss5ErrorP7_domainSSvgTj", crate::swift_entry_addr!(obuntu_aot_err_domain_thunk)),
        ("_$ss5ErrorPsE7_domainSSvg", crate::swift_entry_addr!(obuntu_aot_err_default_domain)),
        ("_$ss5ErrorP5_codeSivgTj", crate::swift_entry_addr!(obuntu_aot_err_code_thunk)),
        ("_$ss5ErrorPsE5_codeSivg", crate::swift_entry_addr!(obuntu_aot_err_default_code)),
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
        // `String(_:)` of something that is text already, a `Character` or `Substring`, or can be written losslessly.
        ("_$sSSySSxcs25LosslessStringConvertibleRzSTRzSJ7ElementSTRtzlufC", crate::swift_entry_addr!(obuntu_aot_str_describing)),
        ("_$sSSySSxcs25LosslessStringConvertibleRzlufC", crate::swift_entry_addr!(obuntu_aot_str_describing)),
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

#[cfg(target_arch = "x86_64")]
fn shared_protocol_conformance_lookup(ty: usize, proto: usize) -> Option<usize> {
    let &[_, description, lossless, error] = shared_witness_tables();
    let ty_ptr = ty as *const c_void;
    if crate::metadata::lookup_known_protocol("s5ErrorP") == Some(proto) {
        const ERROR_TYPES: &[&str] = &["s5NeverO", "s11_MergeErrorO", "s13DecodingErrorO", "s13EncodingErrorO"];
        if ERROR_TYPES.iter().any(|n| crate::metadata::lookup_known_mangled_type(n) == Some(ty_ptr)) {
            return Some(error);
        }
    }
    if crate::metadata::lookup_known_protocol("s23CustomStringConvertibleP") == Some(proto) {
        const CSC_TYPES: &[&str] = &[
            "Si", "Su", "SS", "Sb", "Sd", "Sf", "s4Int8V", "s5Int16V", "s5Int32V", "s5Int64V",
            "s5UInt8V", "s6UInt16V", "s6UInt32V", "s6UInt64V",
        ];
        if CSC_TYPES.iter().any(|n| crate::metadata::lookup_known_mangled_type(n) == Some(ty_ptr)) {
            return Some(description);
        }
    }
    if crate::metadata::lookup_known_protocol("s25LosslessStringConvertibleP") == Some(proto) {
        const LOSSLESS_TYPES: &[&str] = &["SS", "Sb", "Ss"];
        if LOSSLESS_TYPES.iter().any(|n| crate::metadata::lookup_known_mangled_type(n) == Some(ty_ptr)) {
            return Some(lossless);
        }
    }
    None
}

#[cfg(all(test, target_arch = "x86_64"))]
mod tests {
    use super::*;
    use crate::metadata::{lookup_known_mangled_type, lookup_known_protocol, swift_conformsToProtocol};

    #[test]
    fn shared_stdlib_conformances_resolve_at_runtime() {
        let mut syms = HashMap::new();
        crate::stdlib::register_stdlib_symbols(&mut syms);
        register_protocol_thunk_symbols(&mut syms);

        let never_ty = lookup_known_mangled_type("s5NeverO").unwrap();
        let err_proto = lookup_known_protocol("s5ErrorP").unwrap() as *const c_void;
        let wt = swift_conformsToProtocol(never_ty, err_proto);
        assert_eq!(wt as usize, syms["_$ss5NeverOs5ErrorsWP"]);

        let int_ty = lookup_known_mangled_type("Si").unwrap();
        let csc_proto = lookup_known_protocol("s23CustomStringConvertibleP").unwrap() as *const c_void;
        let csc_wt = swift_conformsToProtocol(int_ty, csc_proto);
        assert_eq!(csc_wt as usize, syms["_$sSis23CustomStringConvertiblesWP"]);
    }
}
