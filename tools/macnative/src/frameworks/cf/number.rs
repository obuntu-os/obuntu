//! CFNumber. Values are stored as an integer when the source type is integral, otherwise as f64.

use super::{alloc_obj, export_cell, hash_bytes, header, CFTypeRef, TYPE_NUMBER};
use std::sync::atomic::AtomicU64;
use std::sync::OnceLock;

pub const SINT8: i64 = 1;
pub const SINT16: i64 = 2;
pub const SINT32: i64 = 3;
pub const SINT64: i64 = 4;
pub const FLOAT32: i64 = 5;
pub const FLOAT64: i64 = 6;
pub const CHAR: i64 = 7;
pub const SHORT: i64 = 8;
pub const INT: i64 = 9;
pub const LONG: i64 = 10;
pub const LONGLONG: i64 = 11;
pub const FLOAT: i64 = 12;
pub const DOUBLE: i64 = 13;
pub const CFINDEX: i64 = 14;
pub const NSINTEGER: i64 = 15;
pub const CGFLOAT: i64 = 16;

#[derive(Clone, Copy)]
enum Num {
    I(i64),
    F(f64),
}

#[repr(C)]
struct Obj {
    _hdr: super::Header,
    stored: i64,
    value: Num,
}

fn is_float_type(t: i64) -> bool {
    matches!(t, FLOAT32 | FLOAT64 | FLOAT | DOUBLE | CGFLOAT)
}

fn read_num(t: i64, ptr: *const u8) -> Option<Num> {
    if ptr.is_null() {
        return None;
    }
    unsafe {
        Some(match t {
            SINT8 | CHAR => Num::I(*ptr as i8 as i64),
            SINT16 | SHORT => Num::I(std::ptr::read_unaligned(ptr as *const i16) as i64),
            SINT32 | INT => Num::I(std::ptr::read_unaligned(ptr as *const i32) as i64),
            SINT64 | LONG | LONGLONG | CFINDEX | NSINTEGER => Num::I(std::ptr::read_unaligned(ptr as *const i64)),
            FLOAT32 | FLOAT => Num::F(std::ptr::read_unaligned(ptr as *const f32) as f64),
            FLOAT64 | DOUBLE | CGFLOAT => Num::F(std::ptr::read_unaligned(ptr as *const f64)),
            _ => return None,
        })
    }
}

fn make(stored: i64, value: Num, immortal: bool) -> CFTypeRef {
    alloc_obj(Obj { _hdr: header(TYPE_NUMBER, immortal, false), stored, value }) as CFTypeRef
}

fn obj(p: CFTypeRef) -> Option<ObjView> {
    if super::type_id(p) != TYPE_NUMBER as usize {
        return None;
    }
    let o = unsafe { &*(p as *const Obj) };
    Some(ObjView { stored: o.stored, value: o.value })
}

struct ObjView {
    stored: i64,
    value: Num,
}

fn int_float_eq(i: i64, f: f64) -> bool {
    f.is_finite() && f == i as f64 && f as i64 == i
}

fn as_f64(n: Num) -> f64 {
    match n {
        Num::I(i) => i as f64,
        Num::F(f) => f,
    }
}

pub(super) fn equal(a: CFTypeRef, b: CFTypeRef) -> bool {
    let (Some(a), Some(b)) = (obj(a), obj(b)) else { return false };
    match (a.value, b.value) {
        (Num::I(x), Num::I(y)) => x == y,
        (Num::F(x), Num::F(y)) => x == y,
        (Num::I(x), Num::F(y)) => int_float_eq(x, y),
        (Num::F(y), Num::I(x)) => int_float_eq(x, y),
    }
}

pub(super) fn hash(p: CFTypeRef) -> u64 {
    match obj(p).map(|o| o.value) {
        Some(Num::I(i)) => hash_bytes(&i.to_le_bytes()),
        Some(Num::F(f)) => hash_bytes(&f.to_bits().to_le_bytes()),
        None => 0,
    }
}

pub(super) fn describe(p: CFTypeRef) -> String {
    match obj(p).map(|o| o.value) {
        Some(Num::I(i)) => i.to_string(),
        Some(Num::F(f)) => {
            if f.is_nan() {
                "nan".into()
            } else if f.is_infinite() {
                if f.is_sign_positive() { "+inf".into() } else { "-inf".into() }
            } else {
                let s = format!("{f}");
                if s.contains('.') || s.contains('e') || s.contains('E') { s } else { format!("{s}.0") }
            }
        }
        None => "nan".into(),
    }
}

pub(super) fn destroy(p: CFTypeRef) {
    unsafe { drop(Box::from_raw(p as *mut Obj)) }
}

fn special(bits: u64) -> CFTypeRef {
    static POS: OnceLock<usize> = OnceLock::new();
    static NEG: OnceLock<usize> = OnceLock::new();
    static NAN: OnceLock<usize> = OnceLock::new();
    let (slot, value) = if bits == f64::INFINITY.to_bits() {
        (&POS, f64::INFINITY)
    } else if bits == f64::NEG_INFINITY.to_bits() {
        (&NEG, f64::NEG_INFINITY)
    } else {
        (&NAN, f64::NAN)
    };
    *slot.get_or_init(|| make(FLOAT64, Num::F(value), true) as usize) as CFTypeRef
}

fn write_int(out: *mut u8, v: i64, width: usize) -> bool {
    if out.is_null() {
        return false;
    }
    let ok = match width {
        1 => i8::try_from(v).is_ok(),
        2 => i16::try_from(v).is_ok(),
        4 => i32::try_from(v).is_ok(),
        _ => true,
    };
    unsafe {
        match width {
            1 => std::ptr::write_unaligned(out, v as i8 as u8),
            2 => std::ptr::write_unaligned(out as *mut i16, v as i16),
            4 => std::ptr::write_unaligned(out as *mut i32, v as i32),
            _ => std::ptr::write_unaligned(out as *mut i64, v),
        }
    }
    ok
}

pub(crate) fn make_f64(v: f64) -> CFTypeRef {
    if !v.is_finite() {
        return special(v.to_bits());
    }
    make(FLOAT64, Num::F(v), false)
}
pub(crate) fn make_i64(v: i64) -> CFTypeRef {
    make(SINT64, Num::I(v), false)
}
pub(crate) fn get_f64(p: CFTypeRef) -> Option<f64> {
    obj(p).map(|o| as_f64(o.value))
}

pub(super) fn lookup(n: &str) -> Option<u64> {
    match n {
        "kCFNumberPositiveInfinity" => {
            static C: AtomicU64 = AtomicU64::new(0);
            Some(export_cell(&C, special(f64::INFINITY.to_bits())))
        }
        "kCFNumberNegativeInfinity" => {
            static C: AtomicU64 = AtomicU64::new(0);
            Some(export_cell(&C, special(f64::NEG_INFINITY.to_bits())))
        }
        "kCFNumberNaN" => {
            static C: AtomicU64 = AtomicU64::new(0);
            Some(export_cell(&C, special(f64::NAN.to_bits())))
        }
        "CFNumberGetTypeID" => Some(cf_number_get_type_id as u64),
        "CFNumberCreate" => Some(cf_number_create as u64),
        "CFNumberGetValue" => Some(cf_number_get_value as u64),
        "CFNumberGetType" => Some(cf_number_get_type as u64),
        "CFNumberGetByteSize" => Some(cf_number_get_byte_size as u64),
        "CFNumberIsFloatType" => Some(cf_number_is_float as u64),
        "CFNumberCompare" => Some(cf_number_compare as u64),
        _ => None,
    }
}

pub(super) unsafe extern "C" fn cf_number_get_type_id() -> usize {
    TYPE_NUMBER as usize
}
pub(super) unsafe extern "C" fn cf_number_create(_a: CFTypeRef, t: i64, ptr: *const u8) -> CFTypeRef {
    match read_num(t, ptr) {
        Some(v) => make(t, v, false),
        None => std::ptr::null(),
    }
}
pub(super) unsafe extern "C" fn cf_number_get_value(p: CFTypeRef, t: i64, out: *mut u8) -> u8 {
    let Some(o) = obj(p) else { return 0 };
    if out.is_null() {
        return 0;
    }
    let lossy = match (o.value, is_float_type(t)) {
        (Num::I(i), false) => {
            let width = match t {
                SINT8 | CHAR => 1,
                SINT16 | SHORT => 2,
                SINT32 | INT => 4,
                _ => 8,
            };
            !write_int(out, i, width)
        }
        (Num::I(i), true) => {
            let f = i as f64;
            if is_float32(t) {
                std::ptr::write_unaligned(out as *mut f32, f as f32);
            } else {
                std::ptr::write_unaligned(out as *mut f64, f);
            }
            f as i64 != i
        }
        (Num::F(f), true) => {
            if is_float32(t) {
                std::ptr::write_unaligned(out as *mut f32, f as f32);
                (f as f32) as f64 != f
            } else {
                std::ptr::write_unaligned(out as *mut f64, f);
                false
            }
        }
        (Num::F(f), false) => {
            let i = f as i64;
            let width = match t {
                SINT8 | CHAR => 1,
                SINT16 | SHORT => 2,
                SINT32 | INT => 4,
                _ => 8,
            };
            let fit = write_int(out, i, width);
            !(fit && i as f64 == f)
        }
    };
    u8::from(!lossy)
}
fn is_float32(t: i64) -> bool {
    matches!(t, FLOAT32 | FLOAT)
}
pub(super) unsafe extern "C" fn cf_number_get_type(p: CFTypeRef) -> i64 {
    obj(p).map(|o| o.stored).unwrap_or(0)
}
pub(super) unsafe extern "C" fn cf_number_get_byte_size(p: CFTypeRef) -> i64 {
    let Some(o) = obj(p) else { return 0 };
    match o.stored {
        SINT8 | CHAR => 1,
        SINT16 | SHORT => 2,
        SINT32 | INT | FLOAT32 | FLOAT => 4,
        _ => 8,
    }
}
pub(super) unsafe extern "C" fn cf_number_is_float(p: CFTypeRef) -> u8 {
    u8::from(obj(p).is_some_and(|o| matches!(o.value, Num::F(_))))
}
pub(super) unsafe extern "C" fn cf_number_compare(a: CFTypeRef, b: CFTypeRef, _ctx: *const u8) -> i64 {
    let (Some(a), Some(b)) = (obj(a), obj(b)) else { return 0 };
    let (x, y) = (as_f64(a.value), as_f64(b.value));
    if x < y {
        -1
    } else if x > y {
        1
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn create_roundtrip_and_compare() {
        let mut n = 42i32;
        let a = unsafe { cf_number_create(std::ptr::null(), INT, &n as *const i32 as *const u8) };
        let mut out = 0i64;
        assert_eq!(unsafe { cf_number_get_value(a, SINT64, &mut out as *mut i64 as *mut u8) }, 1);
        assert_eq!(out, 42);
        let mut f = 1.5f64;
        let b = unsafe { cf_number_create(std::ptr::null(), FLOAT64, &f as *const f64 as *const u8) };
        assert_eq!(unsafe { cf_number_compare(a, b, std::ptr::null()) }, 1);
        let mut one = 1i64;
        let c = unsafe { cf_number_create(std::ptr::null(), SINT64, &one as *const i64 as *const u8) };
        f = 1.0;
        let d = unsafe { cf_number_create(std::ptr::null(), DOUBLE, &f as *const f64 as *const u8) };
        assert!(super::super::equal(c, d));
        assert!(super::super::resolve("_CFNumberCreate").is_some());
        assert!(super::super::resolve("_kCFNumberNaN").is_some());
        super::super::release(a);
        super::super::release(b);
        super::super::release(c);
        super::super::release(d);
    }
}
