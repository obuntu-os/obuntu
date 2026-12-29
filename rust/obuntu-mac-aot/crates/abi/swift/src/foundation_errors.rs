//! Foundation stored-NSError Swift overlay structs: `MachError`, `POSIXError`, `CocoaError`,
//! and `URLError` (each a 1-word struct wrapping `NSError`), plus their `Code` structs and
//! `URLError.NetworkUnavailableReason`.

use crate::conformance;
use crate::metadata::{
    alloc_nominal_descriptor, alloc_protocol_descriptor, intern_mangled_type,
    lookup_known_protocol, register_known_protocol, MetadataResponse, NominalTypeDescriptor,
    KIND_ENUM, KIND_STRUCT,
};
use crate::rt::{rd64, wr64};
use crate::swiftcc::SwiftFrame;
use obuntu_abi_objc::runtime::{objc_msgSend, objc_retain};
use obuntu_abi_objc::selector::intern_sel;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::OnceLock;

struct TypeRec {
    meta: *const c_void,
    desc: *const NominalTypeDescriptor,
}
unsafe impl Sync for TypeRec {}
unsafe impl Send for TypeRec {}

struct ErrorTypes {
    mach_error: TypeRec,
    posix_error: TypeRec,
    cocoa_error: TypeRec,
    cocoa_code: TypeRec,
    url_error: TypeRec,
    url_code: TypeRec,
    net_unavail_reason: TypeRec,
    p_bridged_stored: usize,
    c_bridged: [usize; 4],
    c_error: [usize; 4],
    c_code_proto: [usize; 2],
    c_eq: [usize; 3],
}

fn make_type(mangled: &str, name: &'static str, kind: usize, size: usize, align: usize) -> TypeRec {
    let flags = if kind == KIND_ENUM { 0x0000_0052 } else { 0x0000_0051 };
    let desc = alloc_nominal_descriptor(flags, name);
    let (meta, _) = intern_mangled_type(mangled, kind, size, align, desc as *const c_void);
    TypeRec { meta, desc }
}

/// An error is one reference to an `NSError`, which each copy of it holds.
fn make_error_type(mangled: &str, name: &'static str) -> TypeRec {
    let r = crate::foundation_overlay::make_owning_type(mangled, name);
    TypeRec { meta: r.meta, desc: r.desc }
}

extern "C" fn body_code_eq_witness(f: &mut SwiftFrame) {
    let a = if f.arg(0) >= 0x1000 { rd64(f.arg(0)) } else { 0 };
    let b = if f.arg(1) >= 0x1000 { rd64(f.arg(1)) } else { 0 };
    f.ret1(u64::from(a == b));
}
crate::swift_entry!(obuntu_aot_error_code_eq_witness, body_code_eq_witness);

extern "C" fn body_byte_eq_witness(f: &mut SwiftFrame) {
    let a = if f.arg(0) >= 0x1000 { unsafe { *(f.arg(0) as *const u8) } } else { 0 };
    let b = if f.arg(1) >= 0x1000 { unsafe { *(f.arg(1) as *const u8) } } else { 0 };
    f.ret1(u64::from(a == b));
}
crate::swift_entry!(obuntu_aot_error_byte_eq_witness, body_byte_eq_witness);

fn error_types() -> &'static ErrorTypes {
    static TYPES: OnceLock<ErrorTypes> = OnceLock::new();
    TYPES.get_or_init(|| {
        let mach_error = make_error_type("10Foundation9MachErrorV", "MachError");
        let posix_error = make_error_type("10Foundation10POSIXErrorV", "POSIXError");
        let cocoa_error = make_error_type("10Foundation10CocoaErrorV", "CocoaError");
        let cocoa_code = make_type("10Foundation10CocoaErrorV4CodeV", "Code", KIND_STRUCT, 8, 8);
        let url_error = make_error_type("10Foundation8URLErrorV", "URLError");
        let url_code = make_type("10Foundation8URLErrorV4CodeV", "Code", KIND_STRUCT, 8, 8);
        let net_unavail_reason = make_type(
            "10Foundation8URLErrorV24NetworkUnavailableReasonO",
            "NetworkUnavailableReason",
            KIND_ENUM,
            1,
            1,
        );
        let p_bridged = alloc_protocol_descriptor("_BridgedStoredNSError", 4) as usize;
        let p_code_proto = alloc_protocol_descriptor("_ErrorCodeProtocol", 1) as usize;
        register_known_protocol("10Foundation21_BridgedStoredNSErrorP", p_bridged as *const _);
        register_known_protocol("10Foundation18_ErrorCodeProtocolP", p_code_proto as *const _);
        let p_err = lookup_known_protocol("s5ErrorP").expect("Error protocol registered") as u64;
        let p_eq = lookup_known_protocol("SQ").expect("Equatable protocol registered") as u64;

        let errs = [&mach_error, &posix_error, &cocoa_error, &url_error];
        let c_error = std::array::from_fn(|i| {
            conformance::define(errs[i].desc as u64, p_err, None, |_| {
                vec![
                    (1, crate::swift_entry_addr!(obuntu_aot_bridged_error_domain) as u64),
                    (2, crate::swift_entry_addr!(obuntu_aot_bridged_error_code) as u64),
                    (3, crate::swift_entry_addr!(obuntu_aot_bridged_user_info) as u64),
                    (4, crate::swift_entry_addr!(obuntu_aot_bridged_embedded) as u64),
                ]
            }) as usize
        });
        let c_bridged = std::array::from_fn(|i| {
            conformance::define(errs[i].desc as u64, p_bridged as u64, None, |ty| {
                vec![
                    (1, crate::rt::conforms(ty, crate::rt::known_protocol("s5ErrorP"))),
                    (2, crate::swift_entry_addr!(obuntu_aot_bridged_embedded) as u64),
                ]
            }) as usize
        });
        let c_code_proto = [
            conformance::define(cocoa_code.desc as u64, p_code_proto as u64, None, |_| {
                vec![(1, error_types().cocoa_error.meta as u64)]
            }) as usize,
            conformance::define(url_code.desc as u64, p_code_proto as u64, None, |_| {
                vec![(1, error_types().url_error.meta as u64)]
            }) as usize,
        ];
        let c_eq = [
            conformance::define(cocoa_code.desc as u64, p_eq, None, |_| {
                vec![(1, crate::swift_entry_addr!(obuntu_aot_error_code_eq_witness) as u64)]
            }) as usize,
            conformance::define(url_code.desc as u64, p_eq, None, |_| {
                vec![(1, crate::swift_entry_addr!(obuntu_aot_error_code_eq_witness) as u64)]
            }) as usize,
            conformance::define(net_unavail_reason.desc as u64, p_eq, None, |_| {
                vec![(1, crate::swift_entry_addr!(obuntu_aot_error_byte_eq_witness) as u64)]
            }) as usize,
        ];
        ErrorTypes {
            mach_error,
            posix_error,
            cocoa_error,
            cocoa_code,
            url_error,
            url_code,
            net_unavail_reason,
            p_bridged_stored: p_bridged,
            c_bridged,
            c_error,
            c_code_proto,
            c_eq,
        }
    })
}

extern "C" fn ma_mach_error(_: usize) -> MetadataResponse {
    MetadataResponse { value: error_types().mach_error.meta, state: 0 }
}
extern "C" fn ma_posix_error(_: usize) -> MetadataResponse {
    MetadataResponse { value: error_types().posix_error.meta, state: 0 }
}
extern "C" fn ma_cocoa_error(_: usize) -> MetadataResponse {
    MetadataResponse { value: error_types().cocoa_error.meta, state: 0 }
}
extern "C" fn ma_cocoa_code(_: usize) -> MetadataResponse {
    MetadataResponse { value: error_types().cocoa_code.meta, state: 0 }
}
extern "C" fn ma_url_error(_: usize) -> MetadataResponse {
    MetadataResponse { value: error_types().url_error.meta, state: 0 }
}
extern "C" fn ma_url_code(_: usize) -> MetadataResponse {
    MetadataResponse { value: error_types().url_code.meta, state: 0 }
}
extern "C" fn ma_net_unavail_reason(_: usize) -> MetadataResponse {
    MetadataResponse { value: error_types().net_unavail_reason.meta, state: 0 }
}

// The error types of Foundation and their codes may grow, so apps pass and are given them by
// their address, never in a register.

/// `_nsError` of any `_BridgedStoredNSError`: the one object it is made of.
extern "C" fn body_ns_error_getter(f: &mut SwiftFrame) {
    let err = rd64(f.self_);
    objc_retain(err as *mut c_void);
    f.ret1(err);
}
crate::swift_entry!(obuntu_aot_stored_nserror_get, body_ns_error_getter);

/// `Code.rawValue`.
extern "C" fn body_code_raw(f: &mut SwiftFrame) {
    f.ret1(rd64(f.self_));
}
crate::swift_entry!(obuntu_aot_error_code_raw, body_code_raw);
/// `Code.init(rawValue:)`.
extern "C" fn body_code_from_raw(f: &mut SwiftFrame) {
    wr64(f.indirect, f.arg(0));
}
crate::swift_entry!(obuntu_aot_error_code_from_raw, body_code_from_raw);

/// `CocoaError.error(_ code: Code, userInfo: [AnyHashable: Any]?, url: URL?) -> Error`
extern "C" fn body_cocoa_error_make(f: &mut SwiftFrame) {
    use obuntu_abi_foundation::support::{class, send, text, Held};
    let code = rd64(f.arg(0)) as isize;
    let info = send(class("NSMutableDictionary"), "dictionary", &[]);
    if f.arg(1) != 0 {
        let (key, any) = (crate::rt::known_type("s11AnyHashableV"), crate::rt::known_type("yp"));
        let own = Held::owned(crate::bridge_values::bridge_dict_storage(f.arg(1) as *const c_void, key as *const c_void, any as *const c_void));
        send(info, "addEntriesFromDictionary:", &[own.get() as usize]);
    }
    let url_type = crate::rt::known_type("10Foundation3URLV");
    if f.arg(2) >= 0x1000 && !crate::rt::is_nil(url_type, f.arg(2)) {
        let url = Held::owned(crate::bridge_values::bridge_value_at(f.arg(2) as *const c_void, url_type as *const c_void));
        send(info, "setObject:forKey:", &[url.get() as usize, text("NSURL") as usize]);
        let path = send(url.get(), "path", &[]);
        if !path.is_null() {
            send(info, "setObject:forKey:", &[path as usize, text("NSFilePath") as usize]);
        }
    }
    let e = send(class("NSError"), "errorWithDomain:code:userInfo:", &[text("NSCocoaErrorDomain") as usize, code as usize, info as usize]);
    f.ret1(e as u64);
}
crate::swift_entry!(obuntu_aot_cocoa_error_make, body_cocoa_error_make);

/// `URLError.networkUnavailableReason -> NetworkUnavailableReason?`: returns `.none` (`3` for 3-case enum).
extern "C" fn body_url_error_net_reason(f: &mut SwiftFrame) {
    // 3 cases: cellular = 0, expensive = 1, constrained = 2; Optional.none = 3.
    f.ret1(3);
}
crate::swift_entry!(obuntu_aot_url_error_net_reason, body_url_error_net_reason);

fn domain_for_error_meta(meta: u64) -> &'static str {
    let t = error_types();
    if meta == t.mach_error.meta as u64 {
        "NSMachErrorDomain"
    } else if meta == t.posix_error.meta as u64 {
        "NSPOSIXErrorDomain"
    } else if meta == t.url_error.meta as u64 {
        "NSURLErrorDomain"
    } else {
        "NSCocoaErrorDomain"
    }
}

fn nserror_code_of(self_ptr: u64) -> isize {
    if self_ptr < 0x1000 {
        return 0;
    }
    let err = rd64(self_ptr) as *mut c_void;
    if err.is_null() {
        return 0;
    }
    objc_msgSend(err, intern_sel("code"), 0, 0, 0, 0) as isize
}

/// `_BridgedStoredNSError.init(_ code: Code, userInfo: [String: Any])`:
/// `f.indirect` = `@out Self` (`*mut NSError*`), `arg(0)` = `@in Code` (`*const isize`),
/// `arg(1)` = `userInfo` (+1 owned), `arg(2)` = `Self.Type`.
extern "C" fn body_bridged_init_code_userinfo(f: &mut SwiftFrame) {
    let code = if f.arg(0) >= 0x1000 { rd64(f.arg(0)) as isize } else { 0 };
    let user_info = f.arg(1);
    let domain = domain_for_error_meta(f.arg(2));
    let err = {
        use obuntu_abi_foundation::support::{class, send, text, Held};
        let (key, any) = (crate::rt::known_type("SS"), crate::rt::known_type("yp"));
        let info = if user_info < 0x1000 { Held::default() } else { Held::owned(crate::bridge_values::bridge_dict_storage(user_info as *const c_void, key as *const c_void, any as *const c_void)) };
        send(class("NSError"), "errorWithDomain:code:userInfo:", &[text(domain) as usize, code as usize, info.get() as usize])
    };
    if f.indirect >= 0x1000 {
        wr64(f.indirect, err as u64);
    }
    if user_info >= 0x1000 {
        crate::heap::swift_bridgeObjectRelease(user_info as *mut c_void);
    }
}
crate::swift_entry!(obuntu_aot_bridged_init_code_ui, body_bridged_init_code_userinfo);

extern "C" fn body_bridged_code_get(f: &mut SwiftFrame) {
    let code = nserror_code_of(f.self_);
    if f.indirect >= 0x1000 {
        wr64(f.indirect, code as u64);
    }
}
crate::swift_entry!(obuntu_aot_bridged_code_get, body_bridged_code_get);

extern "C" fn body_bridged_error_domain(f: &mut SwiftFrame) {
    let err = if f.self_ >= 0x1000 { rd64(f.self_) as *mut c_void } else { std::ptr::null_mut() };
    let dom = if !err.is_null() {
        let ns = objc_msgSend(err, intern_sel("domain"), 0, 0, 0, 0);
        obuntu_abi_foundation::strings::nsstring_to_string(ns).unwrap_or_default()
    } else {
        String::new()
    };
    let s = crate::stdlib::SwiftString::from_bytes(dom.as_bytes());
    f.ret2(s.count_and_flags, s.object);
}
crate::swift_entry!(obuntu_aot_bridged_error_domain, body_bridged_error_domain);

extern "C" fn body_bridged_error_code(f: &mut SwiftFrame) {
    f.ret1(nserror_code_of(f.self_) as u64);
}
crate::swift_entry!(obuntu_aot_bridged_error_code, body_bridged_error_code);

extern "C" fn body_bridged_embedded_error(f: &mut SwiftFrame) {
    let err = if f.self_ >= 0x1000 { rd64(f.self_) } else { 0 };
    if err >= 0x1000 {
        objc_retain(err as *mut c_void);
    }
    f.ret1(err);
}
crate::swift_entry!(obuntu_aot_bridged_embedded, body_bridged_embedded_error);

extern "C" fn body_bridged_user_info(f: &mut SwiftFrame) {
    f.ret1(crate::stdlib::empty_dictionary_singleton_ptr() as u64);
}
crate::swift_entry!(obuntu_aot_bridged_user_info, body_bridged_user_info);

extern "C" fn body_bridged_from_nserror(f: &mut SwiftFrame) {
    let err = f.arg(0);
    if f.indirect >= 0x1000 {
        if err >= 0x1000 {
            objc_retain(err as *mut c_void);
            wr64(f.indirect, err);
        } else {
            wr64(f.indirect, 0);
        }
    }
}
crate::swift_entry!(obuntu_aot_bridged_from_nserror, body_bridged_from_nserror);

extern "C" fn body_bridged_eq(f: &mut SwiftFrame) {
    let eq = nserror_code_of(f.arg(0)) == nserror_code_of(f.arg(1));
    f.ret1(u64::from(eq));
}
crate::swift_entry!(obuntu_aot_bridged_eq, body_bridged_eq);

extern "C" fn body_bridged_hash_into(f: &mut SwiftFrame) {
    let code = nserror_code_of(f.self_) as u64;
    if f.arg(0) >= 0x1000 {
        let h = unsafe { &mut *(f.arg(0) as *mut crate::hasher::SwiftHasher) };
        h.u64(code);
    }
}
crate::swift_entry!(obuntu_aot_bridged_hash_into, body_bridged_hash_into);

/// `_ErrorCodeProtocol.~=(lhs: Self, rhs: Error) -> Bool`:
/// `arg(0)` = `&lhs` (8-byte `rawValue` code), `arg(1)` = `rhs` (`Error` box / `NSError*`).
extern "C" fn body_error_code_match(f: &mut SwiftFrame) {
    let lhs = if f.arg(0) >= 0x1000 { rd64(f.arg(0)) as isize } else { 0 };
    let rhs_code = nserror_code_of(f.arg(1));
    f.ret1(u64::from(lhs == rhs_code));
}
crate::swift_entry!(obuntu_aot_error_code_match, body_error_code_match);

macro_rules! code_const {
    ($fn_name:ident, $entry_name:ident, $val:expr) => {
        extern "C" fn $fn_name(f: &mut SwiftFrame) {
            wr64(f.indirect, ($val as isize) as u64);
        }
        crate::swift_entry!($entry_name, $fn_name);
    };
}

// Standard CocoaError.Code values (NSFoundationErrors.h)
code_const!(c_cocoa_file_no_such_file, e_cocoa_file_no_such_file, 4);
code_const!(c_cocoa_file_read_no_such_file, e_cocoa_file_read_no_such_file, 260);
code_const!(c_cocoa_file_read_corrupt_file, e_cocoa_file_read_corrupt_file, 259);
code_const!(c_cocoa_file_write_file_exists, e_cocoa_file_write_file_exists, 516);
code_const!(c_cocoa_user_cancelled, e_cocoa_user_cancelled, 3072);
code_const!(c_cocoa_handoff_failed, e_cocoa_handoff_failed, 4608);

code_const!(c_cocoa_file_read_unknown, e_cocoa_file_read_unknown, 256);
code_const!(c_cocoa_file_read_no_permission, e_cocoa_file_read_no_permission, 257);
code_const!(c_cocoa_file_read_invalid_name, e_cocoa_file_read_invalid_name, 258);
code_const!(c_cocoa_file_read_inapplicable, e_cocoa_file_read_inapplicable, 261);
code_const!(c_cocoa_file_read_scheme, e_cocoa_file_read_scheme, 262);
code_const!(c_cocoa_file_read_too_large, e_cocoa_file_read_too_large, 263);
code_const!(c_cocoa_file_read_encoding, e_cocoa_file_read_encoding, 264);
code_const!(c_cocoa_file_locking, e_cocoa_file_locking, 255);
code_const!(c_cocoa_file_write_unknown, e_cocoa_file_write_unknown, 512);
code_const!(c_cocoa_file_write_no_permission, e_cocoa_file_write_no_permission, 513);
code_const!(c_cocoa_file_write_invalid_name, e_cocoa_file_write_invalid_name, 514);
code_const!(c_cocoa_file_write_encoding, e_cocoa_file_write_encoding, 517);
code_const!(c_cocoa_file_write_scheme, e_cocoa_file_write_scheme, 518);
code_const!(c_cocoa_file_write_no_space, e_cocoa_file_write_no_space, 640);
code_const!(c_cocoa_file_write_read_only, e_cocoa_file_write_read_only, 642);
code_const!(c_cocoa_key_value_validation, e_cocoa_key_value_validation, 1024);
code_const!(c_cocoa_formatting, e_cocoa_formatting, 2048);
code_const!(c_cocoa_feature_unsupported, e_cocoa_feature_unsupported, 3328);
code_const!(c_cocoa_executable_not_loadable, e_cocoa_executable_not_loadable, 3584);
code_const!(c_cocoa_plist_read_corrupt, e_cocoa_plist_read_corrupt, 3840);
code_const!(c_cocoa_plist_read_version, e_cocoa_plist_read_version, 3841);
code_const!(c_cocoa_plist_read_stream, e_cocoa_plist_read_stream, 3842);
code_const!(c_cocoa_plist_write_stream, e_cocoa_plist_write_stream, 3851);
code_const!(c_cocoa_plist_write_invalid, e_cocoa_plist_write_invalid, 3852);
code_const!(c_cocoa_coder_read_corrupt, e_cocoa_coder_read_corrupt, 4864);
code_const!(c_cocoa_coder_value_missing, e_cocoa_coder_value_missing, 4865);
code_const!(c_cocoa_coder_invalid_value, e_cocoa_coder_invalid_value, 4866);

// Standard URLError.Code values (NSURLError.h)
code_const!(c_url_cancelled, e_url_cancelled, -999);
code_const!(c_url_bad_url, e_url_bad_url, -1000);
code_const!(c_url_timed_out, e_url_timed_out, -1001);
code_const!(c_url_unsupported_url, e_url_unsupported_url, -1002);
code_const!(c_url_cannot_find_host, e_url_cannot_find_host, -1003);
code_const!(c_url_cannot_connect_to_host, e_url_cannot_connect_to_host, -1004);
code_const!(c_url_network_connection_lost, e_url_network_connection_lost, -1005);
code_const!(c_url_dns_lookup_failed, e_url_dns_lookup_failed, -1006);
code_const!(c_url_resource_unavailable, e_url_resource_unavailable, -1008);
code_const!(c_url_not_connected_to_internet, e_url_not_connected_to_internet, -1009);
code_const!(c_url_bad_server_response, e_url_bad_server_response, -1011);
code_const!(c_url_international_roaming_off, e_url_international_roaming_off, -1018);
code_const!(c_url_call_is_active, e_url_call_is_active, -1019);
code_const!(c_url_data_not_allowed, e_url_data_not_allowed, -1020);
code_const!(c_url_file_does_not_exist, e_url_file_does_not_exist, -1100);
code_const!(c_url_cannot_create_file, e_url_cannot_create_file, -3000);

static NET_REASON_CONSTRAINED_TAG: u32 = 2;

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    use crate::swift_entry_addr as addr;
    let t = error_types();

    syms.extend([
        // _BridgedStoredNSError protocol & extension methods
        ("_$s10Foundation21_BridgedStoredNSErrorMp", t.p_bridged_stored),
        ("_$s10Foundation21_BridgedStoredNSErrorPAAE_8userInfox4CodeQz_SDySSypGtcfC", addr!(obuntu_aot_bridged_init_code_ui)),
        ("_$s10Foundation21_BridgedStoredNSErrorPAAE4code4CodeQzvg", addr!(obuntu_aot_bridged_code_get)),
        ("_$s10Foundation21_BridgedStoredNSErrorPAAE9errorCodeSivg", addr!(obuntu_aot_bridged_error_code)),
        ("_$s10Foundation21_BridgedStoredNSErrorPAAE012_getEmbeddedD0yXlSgyF", addr!(obuntu_aot_bridged_embedded)),
        ("_$s10Foundation21_BridgedStoredNSErrorPAAE13errorUserInfoSDySSypGvg", addr!(obuntu_aot_bridged_user_info)),
        ("_$s10Foundation21_BridgedStoredNSErrorPAAE08_bridgedD0xSgSo0D0C_tcfC", addr!(obuntu_aot_bridged_from_nserror)),
        ("_$s10Foundation21_BridgedStoredNSErrorPAAE2eeoiySbx_xtFZ", addr!(obuntu_aot_bridged_eq)),
        ("_$s10Foundation21_BridgedStoredNSErrorPAAE4hash4intoys6HasherVz_tF", addr!(obuntu_aot_bridged_hash_into)),
        ("_$s10Foundation18_ErrorCodeProtocolPAAE2teoiySbx_s0B0_ptFZ", addr!(obuntu_aot_error_code_match)),
        // MachError
        ("_$s10Foundation9MachErrorVMa", ma_mach_error as *const () as usize),
        ("_$s10Foundation9MachErrorVMn", t.mach_error.desc as usize),
        ("_$s10Foundation9MachErrorVN", t.mach_error.meta as usize),
        ("_$s10Foundation9MachErrorV03_nsC0So7NSErrorCvg", addr!(obuntu_aot_stored_nserror_get)),
        ("_$s10Foundation9MachErrorVAA21_BridgedStoredNSErrorAAMc", t.c_bridged[0]),
        ("_$s10Foundation9MachErrorVs5ErrorAAMc", t.c_error[0]),
        // POSIXError
        ("_$s10Foundation10POSIXErrorVMa", ma_posix_error as *const () as usize),
        ("_$s10Foundation10POSIXErrorVMn", t.posix_error.desc as usize),
        ("_$s10Foundation10POSIXErrorVN", t.posix_error.meta as usize),
        ("_$s10Foundation10POSIXErrorV8_nsErrorSo7NSErrorCvg", addr!(obuntu_aot_stored_nserror_get)),
        ("_$s10Foundation10POSIXErrorVAA21_BridgedStoredNSErrorAAMc", t.c_bridged[1]),
        ("_$s10Foundation10POSIXErrorVs5ErrorAAMc", t.c_error[1]),
        // CocoaError
        ("_$s10Foundation10CocoaErrorVMa", ma_cocoa_error as *const () as usize),
        ("_$s10Foundation10CocoaErrorVMn", t.cocoa_error.desc as usize),
        ("_$s10Foundation10CocoaErrorVN", t.cocoa_error.meta as usize),
        ("_$s10Foundation10CocoaErrorV03_nsC0So7NSErrorCvg", addr!(obuntu_aot_stored_nserror_get)),
        ("_$s10Foundation10CocoaErrorVAA21_BridgedStoredNSErrorAAMc", t.c_bridged[2]),
        ("_$s10Foundation10CocoaErrorVs5ErrorAAMc", t.c_error[2]),
        ("_$s10Foundation10CocoaErrorVs0C0AAMc", t.c_error[2]),
        ("_$s10Foundation10CocoaErrorV4CodeVMa", ma_cocoa_code as *const () as usize),
        ("_$s10Foundation10CocoaErrorV4CodeVMn", t.cocoa_code.desc as usize),
        ("_$s10Foundation10CocoaErrorV4CodeVN", t.cocoa_code.meta as usize),
        ("_$s10Foundation10CocoaErrorV4CodeV8rawValueSivg", addr!(obuntu_aot_error_code_raw)),
        ("_$s10Foundation10CocoaErrorV4CodeV8rawValueAESi_tcfC", addr!(obuntu_aot_error_code_from_raw)),
        ("_$s10Foundation10CocoaErrorV4CodeVAA01_cD8ProtocolAAMc", t.c_code_proto[0]),
        ("_$s10Foundation10CocoaErrorV4CodeVSQAAMc", t.c_eq[0]),
        ("_$s10Foundation10CocoaErrorV14fileNoSuchFileAC4CodeVvgZ", addr!(e_cocoa_file_no_such_file)),
        ("_$s10Foundation10CocoaErrorV18fileReadNoSuchFileAC4CodeVvgZ", addr!(e_cocoa_file_read_no_such_file)),
        ("_$s10Foundation10CocoaErrorV19fileWriteFileExistsAC4CodeVvgZ", addr!(e_cocoa_file_write_file_exists)),
        ("_$s10Foundation10CocoaErrorV4CodeV13userCancelledAEvgZ", addr!(e_cocoa_user_cancelled)),
        ("_$s10Foundation10CocoaErrorV4CodeV14fileNoSuchFileAEvgZ", addr!(e_cocoa_file_no_such_file)),
        ("_$s10Foundation10CocoaErrorV4CodeV19fileReadCorruptFileAEvgZ", addr!(e_cocoa_file_read_corrupt_file)),
        ("_$s10Foundation10CocoaErrorV4CodeV25userActivityHandoffFailedAEvgZ", addr!(e_cocoa_handoff_failed)),
        ("_$s10Foundation10CocoaErrorV15fileReadUnknownAC4CodeVvgZ", addr!(e_cocoa_file_read_unknown)),
        ("_$s10Foundation10CocoaErrorV4CodeV15fileReadUnknownAEvgZ", addr!(e_cocoa_file_read_unknown)),
        ("_$s10Foundation10CocoaErrorV20fileReadNoPermissionAC4CodeVvgZ", addr!(e_cocoa_file_read_no_permission)),
        ("_$s10Foundation10CocoaErrorV4CodeV20fileReadNoPermissionAEvgZ", addr!(e_cocoa_file_read_no_permission)),
        ("_$s10Foundation10CocoaErrorV23fileReadInvalidFileNameAC4CodeVvgZ", addr!(e_cocoa_file_read_invalid_name)),
        ("_$s10Foundation10CocoaErrorV4CodeV23fileReadInvalidFileNameAEvgZ", addr!(e_cocoa_file_read_invalid_name)),
        ("_$s10Foundation10CocoaErrorV34fileReadInapplicableStringEncodingAC4CodeVvgZ", addr!(e_cocoa_file_read_inapplicable)),
        ("_$s10Foundation10CocoaErrorV4CodeV34fileReadInapplicableStringEncodingAEvgZ", addr!(e_cocoa_file_read_inapplicable)),
        ("_$s10Foundation10CocoaErrorV25fileReadUnsupportedSchemeAC4CodeVvgZ", addr!(e_cocoa_file_read_scheme)),
        ("_$s10Foundation10CocoaErrorV4CodeV25fileReadUnsupportedSchemeAEvgZ", addr!(e_cocoa_file_read_scheme)),
        ("_$s10Foundation10CocoaErrorV16fileReadTooLargeAC4CodeVvgZ", addr!(e_cocoa_file_read_too_large)),
        ("_$s10Foundation10CocoaErrorV4CodeV16fileReadTooLargeAEvgZ", addr!(e_cocoa_file_read_too_large)),
        ("_$s10Foundation10CocoaErrorV29fileReadUnknownStringEncodingAC4CodeVvgZ", addr!(e_cocoa_file_read_encoding)),
        ("_$s10Foundation10CocoaErrorV4CodeV29fileReadUnknownStringEncodingAEvgZ", addr!(e_cocoa_file_read_encoding)),
        ("_$s10Foundation10CocoaErrorV11fileLockingAC4CodeVvgZ", addr!(e_cocoa_file_locking)),
        ("_$s10Foundation10CocoaErrorV4CodeV11fileLockingAEvgZ", addr!(e_cocoa_file_locking)),
        ("_$s10Foundation10CocoaErrorV16fileWriteUnknownAC4CodeVvgZ", addr!(e_cocoa_file_write_unknown)),
        ("_$s10Foundation10CocoaErrorV4CodeV16fileWriteUnknownAEvgZ", addr!(e_cocoa_file_write_unknown)),
        ("_$s10Foundation10CocoaErrorV21fileWriteNoPermissionAC4CodeVvgZ", addr!(e_cocoa_file_write_no_permission)),
        ("_$s10Foundation10CocoaErrorV4CodeV21fileWriteNoPermissionAEvgZ", addr!(e_cocoa_file_write_no_permission)),
        ("_$s10Foundation10CocoaErrorV24fileWriteInvalidFileNameAC4CodeVvgZ", addr!(e_cocoa_file_write_invalid_name)),
        ("_$s10Foundation10CocoaErrorV4CodeV24fileWriteInvalidFileNameAEvgZ", addr!(e_cocoa_file_write_invalid_name)),
        ("_$s10Foundation10CocoaErrorV35fileWriteInapplicableStringEncodingAC4CodeVvgZ", addr!(e_cocoa_file_write_encoding)),
        ("_$s10Foundation10CocoaErrorV4CodeV35fileWriteInapplicableStringEncodingAEvgZ", addr!(e_cocoa_file_write_encoding)),
        ("_$s10Foundation10CocoaErrorV26fileWriteUnsupportedSchemeAC4CodeVvgZ", addr!(e_cocoa_file_write_scheme)),
        ("_$s10Foundation10CocoaErrorV4CodeV26fileWriteUnsupportedSchemeAEvgZ", addr!(e_cocoa_file_write_scheme)),
        ("_$s10Foundation10CocoaErrorV19fileWriteOutOfSpaceAC4CodeVvgZ", addr!(e_cocoa_file_write_no_space)),
        ("_$s10Foundation10CocoaErrorV4CodeV19fileWriteOutOfSpaceAEvgZ", addr!(e_cocoa_file_write_no_space)),
        ("_$s10Foundation10CocoaErrorV23fileWriteVolumeReadOnlyAC4CodeVvgZ", addr!(e_cocoa_file_write_read_only)),
        ("_$s10Foundation10CocoaErrorV4CodeV23fileWriteVolumeReadOnlyAEvgZ", addr!(e_cocoa_file_write_read_only)),
        ("_$s10Foundation10CocoaErrorV18keyValueValidationAC4CodeVvgZ", addr!(e_cocoa_key_value_validation)),
        ("_$s10Foundation10CocoaErrorV4CodeV18keyValueValidationAEvgZ", addr!(e_cocoa_key_value_validation)),
        ("_$s10Foundation10CocoaErrorV10formattingAC4CodeVvgZ", addr!(e_cocoa_formatting)),
        ("_$s10Foundation10CocoaErrorV4CodeV10formattingAEvgZ", addr!(e_cocoa_formatting)),
        ("_$s10Foundation10CocoaErrorV18featureUnsupportedAC4CodeVvgZ", addr!(e_cocoa_feature_unsupported)),
        ("_$s10Foundation10CocoaErrorV4CodeV18featureUnsupportedAEvgZ", addr!(e_cocoa_feature_unsupported)),
        ("_$s10Foundation10CocoaErrorV21executableNotLoadableAC4CodeVvgZ", addr!(e_cocoa_executable_not_loadable)),
        ("_$s10Foundation10CocoaErrorV4CodeV21executableNotLoadableAEvgZ", addr!(e_cocoa_executable_not_loadable)),
        ("_$s10Foundation10CocoaErrorV23propertyListReadCorruptAC4CodeVvgZ", addr!(e_cocoa_plist_read_corrupt)),
        ("_$s10Foundation10CocoaErrorV4CodeV23propertyListReadCorruptAEvgZ", addr!(e_cocoa_plist_read_corrupt)),
        ("_$s10Foundation10CocoaErrorV30propertyListReadUnknownVersionAC4CodeVvgZ", addr!(e_cocoa_plist_read_version)),
        ("_$s10Foundation10CocoaErrorV4CodeV30propertyListReadUnknownVersionAEvgZ", addr!(e_cocoa_plist_read_version)),
        ("_$s10Foundation10CocoaErrorV22propertyListReadStreamAC4CodeVvgZ", addr!(e_cocoa_plist_read_stream)),
        ("_$s10Foundation10CocoaErrorV4CodeV22propertyListReadStreamAEvgZ", addr!(e_cocoa_plist_read_stream)),
        ("_$s10Foundation10CocoaErrorV23propertyListWriteStreamAC4CodeVvgZ", addr!(e_cocoa_plist_write_stream)),
        ("_$s10Foundation10CocoaErrorV4CodeV23propertyListWriteStreamAEvgZ", addr!(e_cocoa_plist_write_stream)),
        ("_$s10Foundation10CocoaErrorV24propertyListWriteInvalidAC4CodeVvgZ", addr!(e_cocoa_plist_write_invalid)),
        ("_$s10Foundation10CocoaErrorV4CodeV24propertyListWriteInvalidAEvgZ", addr!(e_cocoa_plist_write_invalid)),
        ("_$s10Foundation10CocoaErrorV16coderReadCorruptAC4CodeVvgZ", addr!(e_cocoa_coder_read_corrupt)),
        ("_$s10Foundation10CocoaErrorV4CodeV16coderReadCorruptAEvgZ", addr!(e_cocoa_coder_read_corrupt)),
        ("_$s10Foundation10CocoaErrorV18coderValueNotFoundAC4CodeVvgZ", addr!(e_cocoa_coder_value_missing)),
        ("_$s10Foundation10CocoaErrorV4CodeV18coderValueNotFoundAEvgZ", addr!(e_cocoa_coder_value_missing)),
        ("_$s10Foundation10CocoaErrorV17coderInvalidValueAC4CodeVvgZ", addr!(e_cocoa_coder_invalid_value)),
        ("_$s10Foundation10CocoaErrorV4CodeV17coderInvalidValueAEvgZ", addr!(e_cocoa_coder_invalid_value)),
        ("_$s10Foundation10CocoaErrorV4CodeV18fileReadNoSuchFileAEvgZ", addr!(e_cocoa_file_read_no_such_file)),
        ("_$s10Foundation10CocoaErrorV19fileReadCorruptFileAC4CodeVvgZ", addr!(e_cocoa_file_read_corrupt_file)),
        ("_$s10Foundation10CocoaErrorV4CodeV19fileWriteFileExistsAEvgZ", addr!(e_cocoa_file_write_file_exists)),
        ("_$s10Foundation10CocoaErrorV13userCancelledAC4CodeVvgZ", addr!(e_cocoa_user_cancelled)),
        ("_$s10Foundation10CocoaErrorV25userActivityHandoffFailedAC4CodeVvgZ", addr!(e_cocoa_handoff_failed)),
        ("_$s10Foundation10CocoaErrorV5error_8userInfo3urls0C0_pAC4CodeV_SDys11AnyHashableVypGSgAA3URLVSgtFZ", addr!(obuntu_aot_cocoa_error_make)),
        // URLError
        ("_$s10Foundation8URLErrorVMa", ma_url_error as *const () as usize),
        ("_$s10Foundation8URLErrorVMn", t.url_error.desc as usize),
        ("_$s10Foundation8URLErrorVN", t.url_error.meta as usize),
        ("_$s10Foundation8URLErrorV8_nsErrorSo7NSErrorCvg", addr!(obuntu_aot_stored_nserror_get)),
        ("_$s10Foundation8URLErrorVAA21_BridgedStoredNSErrorAAMc", t.c_bridged[3]),
        ("_$s10Foundation8URLErrorVs5ErrorAAMc", t.c_error[3]),
        ("_$s10Foundation8URLErrorV4CodeVMa", ma_url_code as *const () as usize),
        ("_$s10Foundation8URLErrorV4CodeVMn", t.url_code.desc as usize),
        ("_$s10Foundation8URLErrorV4CodeVN", t.url_code.meta as usize),
        ("_$s10Foundation8URLErrorV4CodeV8rawValueSivg", addr!(obuntu_aot_error_code_raw)),
        ("_$s10Foundation8URLErrorV4CodeV8rawValueAESi_tcfC", addr!(obuntu_aot_error_code_from_raw)),
        ("_$s10Foundation8URLErrorV4CodeVAA06_ErrorC8ProtocolAAMc", t.c_code_proto[1]),
        ("_$s10Foundation8URLErrorV4CodeVSQAAMc", t.c_eq[1]),
        ("_$s10Foundation8URLErrorV9cancelledAC4CodeVvgZ", addr!(e_url_cancelled)),
        ("_$s10Foundation8URLErrorV21networkConnectionLostAC4CodeVvgZ", addr!(e_url_network_connection_lost)),
        ("_$s10Foundation8URLErrorV22notConnectedToInternetAC4CodeVvgZ", addr!(e_url_not_connected_to_internet)),
        ("_$s10Foundation8URLErrorV4CodeV6badURLAEvgZ", addr!(e_url_bad_url)),
        ("_$s10Foundation8URLErrorV4CodeV8timedOutAEvgZ", addr!(e_url_timed_out)),
        ("_$s10Foundation8URLErrorV4CodeV14unsupportedURLAEvgZ", addr!(e_url_unsupported_url)),
        ("_$s10Foundation8URLErrorV4CodeV14cannotFindHostAEvgZ", addr!(e_url_cannot_find_host)),
        ("_$s10Foundation8URLErrorV4CodeV19cannotConnectToHostAEvgZ", addr!(e_url_cannot_connect_to_host)),
        ("_$s10Foundation8URLErrorV4CodeV21networkConnectionLostAEvgZ", addr!(e_url_network_connection_lost)),
        ("_$s10Foundation8URLErrorV4CodeV15dnsLookupFailedAEvgZ", addr!(e_url_dns_lookup_failed)),
        ("_$s10Foundation8URLErrorV4CodeV19resourceUnavailableAEvgZ", addr!(e_url_resource_unavailable)),
        ("_$s10Foundation8URLErrorV4CodeV22notConnectedToInternetAEvgZ", addr!(e_url_not_connected_to_internet)),
        ("_$s10Foundation8URLErrorV4CodeV17badServerResponseAEvgZ", addr!(e_url_bad_server_response)),
        ("_$s10Foundation8URLErrorV4CodeV23internationalRoamingOffAEvgZ", addr!(e_url_international_roaming_off)),
        ("_$s10Foundation8URLErrorV4CodeV12callIsActiveAEvgZ", addr!(e_url_call_is_active)),
        ("_$s10Foundation8URLErrorV4CodeV14dataNotAllowedAEvgZ", addr!(e_url_data_not_allowed)),
        ("_$s10Foundation8URLErrorV4CodeV16fileDoesNotExistAEvgZ", addr!(e_url_file_does_not_exist)),
        ("_$s10Foundation8URLErrorV4CodeV16cannotCreateFileAEvgZ", addr!(e_url_cannot_create_file)),
        ("_$s10Foundation8URLErrorV24NetworkUnavailableReasonOMa", ma_net_unavail_reason as *const () as usize),
        ("_$s10Foundation8URLErrorV24NetworkUnavailableReasonOMn", t.net_unavail_reason.desc as usize),
        ("_$s10Foundation8URLErrorV24NetworkUnavailableReasonON", t.net_unavail_reason.meta as usize),
        ("_$s10Foundation8URLErrorV24NetworkUnavailableReasonOSQAAMc", t.c_eq[2]),
        ("_$s10Foundation8URLErrorV24NetworkUnavailableReasonO11constrainedyA2EmFWC", &NET_REASON_CONSTRAINED_TAG as *const u32 as usize),
        ("_$s10Foundation8URLErrorV24networkUnavailableReasonAC07NetworkdE0OSgvg", addr!(obuntu_aot_url_error_net_reason)),
    ]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::combine::tests::BOTH;

    #[test]
    fn foundation_error_types_and_codes_work() {
        let mut syms = HashMap::new();
        crate::stdlib::register_stdlib_symbols(&mut syms);
        register_symbols(&mut syms);
        assert!(!ma_mach_error(0).value.is_null());
        assert!(!ma_posix_error(0).value.is_null());
        assert!(!ma_cocoa_error(0).value.is_null());
        assert!(!ma_url_error(0).value.is_null());
        let p_err = crate::rt::known_protocol("s5ErrorP");
        let p_bridged = crate::rt::known_protocol("10Foundation21_BridgedStoredNSErrorP");
        assert_ne!(crate::rt::conforms(ma_mach_error(0).value as u64, p_err), 0);
        assert_ne!(crate::rt::conforms(ma_mach_error(0).value as u64, p_bridged), 0);
        assert_ne!(crate::rt::conforms(ma_url_error(0).value as u64, p_err), 0);
        assert_ne!(crate::rt::conforms(ma_url_error(0).value as u64, p_bridged), 0);
        for arch in BOTH {
            let code = |name: &str| {
                let mut out = 0isize;
                arch.call(name, 0, &mut out as *mut isize as u64, &[]);
                out
            };
            assert_eq!(code("_$s10Foundation8URLErrorV4CodeV8timedOutAEvgZ"), -1001);
            assert_eq!(code("_$s10Foundation10CocoaErrorV14fileNoSuchFileAC4CodeVvgZ"), 4);
            assert_eq!(code("_$s10Foundation10CocoaErrorV4CodeV15fileReadUnknownAEvgZ"), 256);
            let mut code_in = -1001isize as u64;
            let mut err_out = 0u64;
            arch.call(
                "_$s10Foundation21_BridgedStoredNSErrorPAAE_8userInfox4CodeQz_SDySSypGtcfC",
                0,
                &mut err_out as *mut u64 as u64,
                &[&mut code_in as *mut u64 as u64, 0, ma_url_error(0).value as u64, 0],
            );
            assert_ne!(err_out, 0);
            let got = arch.call(
                "_$s10Foundation21_BridgedStoredNSErrorPAAE9errorCodeSivg",
                &err_out as *const u64 as u64,
                0,
                &[],
            ).ints[0] as isize;
            assert_eq!(got, -1001);
        }
    }
}
