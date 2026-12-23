//! CFError. Domain constants use the NSError domain strings they bridge to.

use super::{alloc_obj, export_cell, header, release, retain, CFTypeRef, TYPE_ERROR};
use std::sync::atomic::AtomicU64;
use std::sync::OnceLock;

#[repr(C)]
struct Obj {
    _hdr: super::Header,
    domain: CFTypeRef,
    code: i64,
    info: CFTypeRef,
}

fn immortal(text: &str) -> CFTypeRef {
    super::string::immortal(text)
}

fn constant(slot: &'static OnceLock<usize>, text: &'static str) -> CFTypeRef {
    *slot.get_or_init(|| immortal(text) as usize) as CFTypeRef
}

pub(super) fn domain_posix() -> CFTypeRef {
    static S: OnceLock<usize> = OnceLock::new();
    constant(&S, "NSPOSIXErrorDomain")
}
pub(super) fn domain_osstatus() -> CFTypeRef {
    static S: OnceLock<usize> = OnceLock::new();
    constant(&S, "NSOSStatusErrorDomain")
}
pub(super) fn domain_mach() -> CFTypeRef {
    static S: OnceLock<usize> = OnceLock::new();
    constant(&S, "NSMachErrorDomain")
}
pub(super) fn domain_cocoa() -> CFTypeRef {
    static S: OnceLock<usize> = OnceLock::new();
    constant(&S, "NSCocoaErrorDomain")
}
pub(super) fn key_description() -> CFTypeRef {
    static S: OnceLock<usize> = OnceLock::new();
    constant(&S, "NSLocalizedDescription")
}
fn key_failure() -> CFTypeRef {
    static S: OnceLock<usize> = OnceLock::new();
    constant(&S, "NSLocalizedFailureReason")
}
fn key_recovery() -> CFTypeRef {
    static S: OnceLock<usize> = OnceLock::new();
    constant(&S, "NSLocalizedRecoverySuggestion")
}
fn key_debug() -> CFTypeRef {
    static S: OnceLock<usize> = OnceLock::new();
    constant(&S, "NSDebugDescription")
}

fn cell(slot: &'static AtomicU64, obj: CFTypeRef) -> u64 {
    export_cell(slot, obj)
}

fn make(domain: CFTypeRef, code: i64, info: CFTypeRef) -> CFTypeRef {
    if domain.is_null() {
        return std::ptr::null();
    }
    retain(domain);
    if !info.is_null() {
        retain(info);
    }
    alloc_obj(Obj { _hdr: header(TYPE_ERROR, false, false), domain, code, info }) as CFTypeRef
}

fn obj(p: CFTypeRef) -> Option<&'static Obj> {
    if super::type_id(p) != TYPE_ERROR as usize {
        return None;
    }
    Some(unsafe { &*(p as *const Obj) })
}

pub(super) fn create_simple(domain: CFTypeRef, code: i64, message: &str) -> CFTypeRef {
    let msg = super::string::from_str(message);
    let keys = [key_description()];
    let vals = [msg];
    let info = super::dict::create_typed(&keys, &vals);
    let err = make(domain, code, info);
    release(info);
    release(msg);
    err
}

pub(super) fn equal(a: CFTypeRef, b: CFTypeRef) -> bool {
    match (obj(a), obj(b)) {
        (Some(x), Some(y)) => x.code == y.code && super::equal(x.domain, y.domain) && super::equal(x.info, y.info),
        _ => false,
    }
}
pub(super) fn describe(p: CFTypeRef) -> String {
    let Some(o) = obj(p) else { return "<CFError>".into() };
    if !o.info.is_null() {
        let text = super::dict::get(o.info, key_description());
        if super::type_id(text) == super::TYPE_STRING as usize {
            if let Some(s) = super::string::to_string(text) {
                return s;
            }
        }
    }
    let domain = super::string::to_string(o.domain).unwrap_or_else(|| "CFError".into());
    format!("{domain} {}", o.code)
}
pub(super) fn destroy(p: CFTypeRef) {
    let o = unsafe { Box::from_raw(p as *mut Obj) };
    release(o.domain);
    if !o.info.is_null() {
        release(o.info);
    }
}

pub(super) fn lookup(n: &str) -> Option<u64> {
    match n {
        "kCFErrorDomainPOSIX" => {
            static C: AtomicU64 = AtomicU64::new(0);
            Some(cell(&C, domain_posix()))
        }
        "kCFErrorDomainOSStatus" => {
            static C: AtomicU64 = AtomicU64::new(0);
            Some(cell(&C, domain_osstatus()))
        }
        "kCFErrorDomainMach" => {
            static C: AtomicU64 = AtomicU64::new(0);
            Some(cell(&C, domain_mach()))
        }
        "kCFErrorDomainCocoa" => {
            static C: AtomicU64 = AtomicU64::new(0);
            Some(cell(&C, domain_cocoa()))
        }
        "kCFErrorLocalizedDescriptionKey" => {
            static C: AtomicU64 = AtomicU64::new(0);
            Some(cell(&C, key_description()))
        }
        "kCFErrorLocalizedFailureReasonKey" => {
            static C: AtomicU64 = AtomicU64::new(0);
            Some(cell(&C, key_failure()))
        }
        "kCFErrorLocalizedRecoverySuggestionKey" => {
            static C: AtomicU64 = AtomicU64::new(0);
            Some(cell(&C, key_recovery()))
        }
        "kCFErrorDescriptionKey" => {
            static C: AtomicU64 = AtomicU64::new(0);
            Some(cell(&C, key_debug()))
        }
        "CFErrorGetTypeID" => Some(cf_error_get_type_id as u64),
        "CFErrorCreate" => Some(cf_error_create as u64),
        "CFErrorGetDomain" => Some(cf_error_get_domain as u64),
        "CFErrorGetCode" => Some(cf_error_get_code as u64),
        "CFErrorCopyUserInfo" => Some(cf_error_copy_user_info as u64),
        "CFErrorCopyDescription" => Some(cf_error_copy_description as u64),
        "CFErrorCopyFailureReason" => Some(cf_error_copy_failure_reason as u64),
        "CFErrorCopyRecoverySuggestion" => Some(cf_error_copy_recovery as u64),
        _ => None,
    }
}

fn copy_info_string(p: CFTypeRef, key: CFTypeRef) -> CFTypeRef {
    let Some(o) = obj(p) else { return std::ptr::null() };
    if o.info.is_null() {
        return std::ptr::null();
    }
    let v = super::dict::get(o.info, key);
    if v.is_null() {
        std::ptr::null()
    } else {
        retain(v)
    }
}

pub(super) unsafe extern "C" fn cf_error_get_type_id() -> usize {
    TYPE_ERROR as usize
}
pub(super) unsafe extern "C" fn cf_error_create(_a: CFTypeRef, domain: CFTypeRef, code: i64, info: CFTypeRef) -> CFTypeRef {
    make(domain, code, info)
}
pub(super) unsafe extern "C" fn cf_error_get_domain(p: CFTypeRef) -> CFTypeRef {
    obj(p).map(|o| o.domain).unwrap_or(std::ptr::null())
}
pub(super) unsafe extern "C" fn cf_error_get_code(p: CFTypeRef) -> i64 {
    obj(p).map(|o| o.code).unwrap_or(0)
}
pub(super) unsafe extern "C" fn cf_error_copy_user_info(p: CFTypeRef) -> CFTypeRef {
    let Some(o) = obj(p) else { return std::ptr::null() };
    if o.info.is_null() {
        std::ptr::null()
    } else {
        retain(o.info)
    }
}
pub(super) unsafe extern "C" fn cf_error_copy_description(p: CFTypeRef) -> CFTypeRef {
    let owned = copy_info_string(p, key_description());
    if !owned.is_null() {
        return owned;
    }
    super::string::from_str(&describe(p))
}
pub(super) unsafe extern "C" fn cf_error_copy_failure_reason(p: CFTypeRef) -> CFTypeRef {
    copy_info_string(p, key_failure())
}
pub(super) unsafe extern "C" fn cf_error_copy_recovery(p: CFTypeRef) -> CFTypeRef {
    copy_info_string(p, key_recovery())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn create_reads_domain_code_and_description() {
        let err = create_simple(domain_posix(), 2, "no such file");
        assert_eq!(unsafe { cf_error_get_code(err) }, 2);
        assert!(super::super::equal(unsafe { cf_error_get_domain(err) }, domain_posix()));
        let desc = unsafe { cf_error_copy_description(err) };
        assert_eq!(super::super::string::to_string(desc).as_deref(), Some("no such file"));
        super::super::release(desc);
        super::super::release(err);
        assert!(super::super::resolve("_CFErrorCreate").is_some());
        assert!(super::super::resolve("_kCFErrorDomainPOSIX").is_some());
    }
}
