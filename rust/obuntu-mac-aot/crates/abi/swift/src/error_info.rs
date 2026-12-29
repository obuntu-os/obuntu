//! What a Swift error says of itself to Cocoa: the words of a `LocalizedError`, the details of a
//! `CustomNSError`, and the ways out of a `RecoverableError`.

use crate::bridge_values::{bridge_array_storage, bridge_dict_storage};
use crate::rt;
use crate::stdlib::{box_swift_value, unbox_swift_value, SwiftString};
use crate::swiftcc::SwiftFrame;
use obuntu_abi_foundation::support::*;
use std::ffi::c_void;

/// Where a requirement is in a witness table: after the conformance itself and `Error`.
const fn requirement(n: u64) -> u64 {
    16 + 8 * n
}
/// Gets a property an error has by one of these protocols.
fn get(table: u64, n: u64, value: u64, ty: u64) -> crate::swiftcc::SwiftReturn {
    rt::call(rt::rd64(table + requirement(n)), value, 0, &[ty, table])
}
fn table(ty: u64, protocol: &str) -> Option<u64> {
    Some(rt::conforms(ty, rt::known_protocol(protocol))).filter(|&t| t != 0)
}

fn let_go(object: u64) {
    crate::heap::swift_bridgeObjectRelease(object as *mut c_void);
}

const RECOVERY: &str = "ObuntuErrorRecovery";
/// Tries the way out a person chose, by asking the error itself.
extern "C-unwind" fn attempt(this: Id, _: Sel, _error: Id, option: usize) -> bool {
    let held = with::<Held, _>(this, |h| h.clone());
    let Some((value, ty)) = unbox_swift_value(held.get()) else { return false };
    let (value, ty) = (value as u64, ty as u64);
    const ATTEMPT: u64 = 2;
    table(ty, "10Foundation16RecoverableErrorP").is_some_and(|t| rt::call(rt::rd64(t + requirement(ATTEMPT)), value, 0, &[option as u64, ty, t]).ints[0] & 1 != 0)
}

/// `_getErrorDefaultUserInfo(_:)`: the `userInfo` of the error at `value`, with a reference for
/// the caller.
pub fn user_info(value: u64, ty: u64) -> Id {
    let all = send(class("NSMutableDictionary"), "dictionary", &[]);
    let set = |key: &str, v: Id| {
        send(all, "setObject:forKey:", &[v as usize, text(key) as usize]);
    };
    if let Some(t) = table(ty, "10Foundation13CustomNSErrorP") {
        const USER_INFO: u64 = 2;
        let own = get(t, USER_INFO, value, ty).ints[0];
        let (key, any) = (rt::known_type("SS"), rt::known_type("yp"));
        let d = Held::owned(bridge_dict_storage(own as *const c_void, key as *const c_void, any as *const c_void));
        send(all, "addEntriesFromDictionary:", &[d.get() as usize]);
        let_go(own);
    }
    if let Some(t) = table(ty, "10Foundation14LocalizedErrorP") {
        for (n, key) in ["NSLocalizedDescription", "NSLocalizedFailureReason", "NSLocalizedRecoverySuggestion", "NSHelpAnchor"].into_iter().enumerate() {
            let r = get(t, n as u64, value, ty);
            // Without words it is all nought.
            if r.ints[1] != 0 {
                let s = SwiftString { count_and_flags: r.ints[0], object: r.ints[1] };
                set(key, text(&s.to_utf8_string()));
                let_go(r.ints[1]);
            }
        }
    }
    if let Some(t) = table(ty, "10Foundation16RecoverableErrorP") {
        const OPTIONS: u64 = 0;
        let options = get(t, OPTIONS, value, ty).ints[0];
        let list = Held::owned(bridge_array_storage(options as *const c_void, rt::known_type("SS") as *const c_void));
        let_go(options);
        set("NSLocalizedRecoveryOptions", list.get());
        let error = Held::owned(box_swift_value(value as *const c_void, ty as *const c_void));
        set("NSRecoveryAttempter", make(class(RECOVERY), error));
    }
    objc_retain(all)
}
extern "C" fn body(f: &mut SwiftFrame) {
    f.ret1(user_info(f.arg(0), f.arg(1)) as u64);
}
crate::swift_entry!(obuntu_aot_error_user_info, body);

/// `Error.localizedDescription`: its own words, or else its domain and code.
extern "C" fn body_words(f: &mut SwiftFrame) {
    let (value, ty, table) = (f.self_, f.arg(0), f.arg(1));
    let is_error = |o: u64| obuntu_abi_objc::runtime::is_objc_instance(o as *const c_void) && is_a(o as Id, "NSError");
    // An `NSError`, or a value that holds one.
    let own = [value, if value < 0x1000 || rt::size_of(ty) < 8 { 0 } else { rt::rd64(value) }].into_iter().find(|&o| is_error(o));
    let words = pooled(|| match own {
        Some(o) => string(send(o as Id, "localizedDescription", &[])),
        None => {
            let info = Held::owned(user_info(value, ty));
            string(send(info.get(), "objectForKey:", &[text("NSLocalizedDescription") as usize]))
        }
    });
    let words = words.unwrap_or_else(|| {
        let (domain, code) = crate::protocols::error_domain_and_code(value, ty, table);
        obuntu_abi_foundation::extras::plain_error_words(&domain, code as isize)
    });
    let s = SwiftString::from_bytes(words.as_bytes());
    f.ret2(s.count_and_flags, s.object);
}
crate::swift_entry!(obuntu_aot_error_words, body_words);

/// A default of the protocols that has nothing to say.
extern "C" fn body_none(f: &mut SwiftFrame) {
    f.ret2(0, 0);
}
crate::swift_entry!(obuntu_aot_error_no_words, body_none);
/// `CustomNSError.errorCode`, as of any error.
extern "C" fn body_code(f: &mut SwiftFrame) {
    f.ret1(crate::protocols::default_error_code(f.self_, f.arg(0)) as u64);
}
crate::swift_entry!(obuntu_aot_error_code, body_code);
/// `_getErrorEmbeddedNSError(_:)`: the `NSError` an error is or holds, if it does.
extern "C" fn body_embedded(f: &mut SwiftFrame) {
    // After the conformance: `_domain`, `_code`, `_userInfo`.
    const EMBEDDED: u64 = 4;
    let (value, ty) = (f.arg(0), f.arg(1));
    let table = if f.arg(2) != 0 { f.arg(2) } else { rt::conforms(ty, rt::known_protocol("s5ErrorP")) };
    let get = if table == 0 { 0 } else { rt::rd64(table + 8 * EMBEDDED) };
    if get != 0 {
        let o = rt::call(get, value, 0, &[ty, table]).ints[0];
        return f.ret1(o);
    }
    // `any Error` itself: the reference may be to an `NSError`.
    let o = if rt::size_of(ty) == 8 { rt::rd64(value) } else { 0 };
    let is_one = obuntu_abi_objc::runtime::is_objc_instance(o as *const c_void) && is_a(o as Id, "NSError");
    f.ret1(if is_one { objc_retain(o as Id) as u64 } else { 0 });
}
crate::swift_entry!(obuntu_aot_error_embedded, body_embedded);
// The same of an error by its address.
crate::swift_entry!(obuntu_aot_error_embedded_at, body_embedded);
/// A protocol's getter called through its table.
extern "C" fn body_suggestion(f: &mut SwiftFrame) {
    const SUGGESTION: u64 = 2;
    let r = get(f.arg(1), SUGGESTION, f.self_, f.arg(0));
    f.ret2(r.ints[0], r.ints[1]);
}
crate::swift_entry!(obuntu_aot_error_suggestion, body_suggestion);

pub fn register() {
    let c = define::<Held>(RECOVERY, "NSObject");
    methods(c, &[("attemptRecoveryFromError:optionIndex:", attempt as P)]);
}
pub fn symbols(syms: &mut std::collections::HashMap<&'static str, usize>) {
    syms.insert("_$s10Foundation24_getErrorDefaultUserInfoyyXlSgxs0C0RzlF", crate::swift_entry_addr!(obuntu_aot_error_user_info));
    syms.insert("_$s10Foundation14LocalizedErrorP18recoverySuggestionSSSgvgTj", crate::swift_entry_addr!(obuntu_aot_error_suggestion));
    syms.insert("_$ss24_getErrorEmbeddedNSErroryyXlSgxs0B0RzlF", crate::swift_entry_addr!(obuntu_aot_error_embedded));
    syms.insert("_$ss32_getErrorEmbeddedNSErrorIndirectyyXlSgSPyxGs0B0RzlF", crate::swift_entry_addr!(obuntu_aot_error_embedded_at));
    syms.insert("_$ss5ErrorP10FoundationE20localizedDescriptionSSvg", crate::swift_entry_addr!(obuntu_aot_error_words));
    for (what, f) in [
        ("16errorDescriptionSSSgvg", crate::swift_entry_addr!(obuntu_aot_error_no_words)),
        ("13failureReasonSSSgvg", crate::swift_entry_addr!(obuntu_aot_error_no_words)),
        ("18recoverySuggestionSSSgvg", crate::swift_entry_addr!(obuntu_aot_error_no_words)),
        ("10helpAnchorSSSgvg", crate::swift_entry_addr!(obuntu_aot_error_no_words)),
    ] {
        syms.insert(Box::leak(format!("_$s10Foundation14LocalizedErrorPAAE{what}").into_boxed_str()), f);
    }
    syms.insert("_$s10Foundation13CustomNSErrorPAAE9errorCodeSivg", crate::swift_entry_addr!(obuntu_aot_error_code));
}
