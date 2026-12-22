//! CFDate and CFAbsoluteTime. Absolute time is seconds since 2001-01-01 00:00:00 UTC.

use super::{alloc_obj, hash_bytes, header, CFTypeRef, TYPE_DATE};
use std::time::{SystemTime, UNIX_EPOCH};

const UNIX_TO_ABSOLUTE: f64 = 978307200.0;

#[repr(C)]
struct Obj {
    _hdr: super::Header,
    at: f64,
}

pub(super) fn absolute_now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0) - UNIX_TO_ABSOLUTE
}

fn make(at: f64) -> CFTypeRef {
    alloc_obj(Obj { _hdr: header(TYPE_DATE, false, false), at }) as CFTypeRef
}
pub(super) fn at_of(p: CFTypeRef) -> Option<f64> {
    if super::type_id(p) != TYPE_DATE as usize {
        return None;
    }
    Some(unsafe { (*(p as *const Obj)).at })
}
pub(super) fn equal(a: CFTypeRef, b: CFTypeRef) -> bool {
    match (at_of(a), at_of(b)) {
        (Some(x), Some(y)) => x == y,
        _ => false,
    }
}
pub(super) fn hash(p: CFTypeRef) -> u64 {
    at_of(p).map(|t| hash_bytes(&t.to_bits().to_le_bytes())).unwrap_or(0)
}
pub(super) fn describe(p: CFTypeRef) -> String {
    format!("<CFDate {}>", at_of(p).unwrap_or(0.0))
}
pub(super) fn destroy(p: CFTypeRef) {
    unsafe { drop(Box::from_raw(p as *mut Obj)) }
}

static INTERVAL_SINCE_1970: f64 = 978_307_200.0;
static INTERVAL_SINCE_1904: f64 = 3_061_152_000.0;

pub(super) fn lookup(n: &str) -> Option<u64> {
    match n {
        "CFDateGetTypeID" => Some(cf_date_get_type_id as u64),
        "CFDateCreate" => Some(cf_date_create as u64),
        "CFDateGetAbsoluteTime" => Some(cf_date_get_absolute_time as u64),
        "CFDateGetTimeIntervalSinceDate" => Some(cf_date_get_interval as u64),
        "CFDateCompare" => Some(cf_date_compare as u64),
        "CFAbsoluteTimeGetCurrent" => Some(cf_absolute_time_get_current as u64),
        // Data symbols: seconds between the Unix / 1904 epochs and 2001-01-01.
        "kCFAbsoluteTimeIntervalSince1970" => Some(&INTERVAL_SINCE_1970 as *const f64 as u64),
        "kCFAbsoluteTimeIntervalSince1904" => Some(&INTERVAL_SINCE_1904 as *const f64 as u64),
        _ => None,
    }
}

pub(super) unsafe extern "C" fn cf_date_get_type_id() -> usize {
    TYPE_DATE as usize
}
pub(super) unsafe extern "C" fn cf_date_create(_a: CFTypeRef, at: f64) -> CFTypeRef {
    make(at)
}
pub(super) unsafe extern "C" fn cf_date_get_absolute_time(p: CFTypeRef) -> f64 {
    at_of(p).unwrap_or(0.0)
}
pub(super) unsafe extern "C" fn cf_date_get_interval(a: CFTypeRef, b: CFTypeRef) -> f64 {
    at_of(a).unwrap_or(0.0) - at_of(b).unwrap_or(0.0)
}
pub(super) unsafe extern "C" fn cf_date_compare(a: CFTypeRef, b: CFTypeRef, _ctx: *const u8) -> i64 {
    let (x, y) = (at_of(a).unwrap_or(0.0), at_of(b).unwrap_or(0.0));
    if x < y { -1 } else if x > y { 1 } else { 0 }
}
pub(super) unsafe extern "C" fn cf_absolute_time_get_current() -> f64 {
    absolute_now()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn now_and_compare() {
        let now = unsafe { cf_absolute_time_get_current() };
        assert!(now > 700_000_000.0 && now < 2_000_000_000.0);
        let a = unsafe { cf_date_create(std::ptr::null(), 10.0) };
        let b = unsafe { cf_date_create(std::ptr::null(), 10.0) };
        assert!(super::super::equal(a, b));
        assert_eq!(unsafe { cf_date_compare(a, unsafe { cf_date_create(std::ptr::null(), 11.0) }, std::ptr::null()) }, -1);
        assert!((unsafe { cf_date_get_absolute_time(a) } - 10.0).abs() < 1e-9);
        super::super::release(a);
        super::super::release(b);
    }
}
