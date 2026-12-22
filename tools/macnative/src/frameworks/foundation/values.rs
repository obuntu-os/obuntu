//! NSNumber, NSValue, NSData, NSDate, NSUUID, NSNull and NSError.

use super::super::corefoundation::cf::bridge;
use super::super::objc;
use super::support::*;
use std::sync::{LazyLock, Mutex};

pub fn register() {
    reg_value();
    reg_number();
    reg_data();
    reg_date();
    reg_uuid();
    reg_null();
    reg_error();
}

fn reg_number() {
    let _ = Class::new("NSNumber", "NSValue")
        .toll()
        .inst("isEqual:", num_equal as *const (), "B@:@")
        .inst("isEqualToNumber:", num_equal as *const (), "B@:@")
        .meta("numberWithBool:", num_bool as *const (), "@@:B")
        .meta("numberWithChar:", num_i64m as *const (), "@@:c")
        .meta("numberWithShort:", num_i64m as *const (), "@@:s")
        .meta("numberWithInt:", num_i64m as *const (), "@@:i")
        .meta("numberWithInteger:", num_i64m as *const (), "@@:q")
        .meta("numberWithLong:", num_i64m as *const (), "@@:q")
        .meta("numberWithLongLong:", num_i64m as *const (), "@@:q")
        .meta("numberWithUnsignedChar:", num_i64m as *const (), "@@:C")
        .meta("numberWithUnsignedShort:", num_i64m as *const (), "@@:S")
        .meta("numberWithUnsignedInt:", num_i64m as *const (), "@@:I")
        .meta("numberWithUnsignedInteger:", num_i64m as *const (), "@@:Q")
        .meta("numberWithUnsignedLong:", num_i64m as *const (), "@@:Q")
        .meta("numberWithUnsignedLongLong:", num_i64m as *const (), "@@:Q")
        .meta("numberWithFloat:", num_f32 as *const (), "@@:f")
        .meta("numberWithDouble:", num_f64 as *const (), "@@:d")
        .inst("initWithBool:", num_init_bool as *const (), "@@:B")
        .inst("initWithChar:", num_init_i64 as *const (), "@@:c")
        .inst("initWithShort:", num_init_i64 as *const (), "@@:s")
        .inst("initWithInt:", num_init_i64 as *const (), "@@:i")
        .inst("initWithInteger:", num_init_i64 as *const (), "@@:q")
        .inst("initWithLong:", num_init_i64 as *const (), "@@:q")
        .inst("initWithLongLong:", num_init_i64 as *const (), "@@:q")
        .inst("initWithUnsignedChar:", num_init_i64 as *const (), "@@:C")
        .inst("initWithUnsignedShort:", num_init_i64 as *const (), "@@:S")
        .inst("initWithUnsignedInt:", num_init_i64 as *const (), "@@:I")
        .inst("initWithUnsignedInteger:", num_init_i64 as *const (), "@@:Q")
        .inst("initWithUnsignedLong:", num_init_i64 as *const (), "@@:Q")
        .inst("initWithUnsignedLongLong:", num_init_i64 as *const (), "@@:Q")
        .inst("initWithFloat:", num_init_f32 as *const (), "@@:f")
        .inst("initWithDouble:", num_init_f64 as *const (), "@@:d")
        .inst("boolValue", num_bool_value as *const (), "B@:")
        .inst("charValue", num_i64v as *const (), "c@:")
        .inst("shortValue", num_i64v as *const (), "s@:")
        .inst("intValue", num_i64v as *const (), "i@:")
        .inst("integerValue", num_i64v as *const (), "q@:")
        .inst("longValue", num_i64v as *const (), "q@:")
        .inst("longLongValue", num_i64v as *const (), "q@:")
        .inst("unsignedCharValue", num_i64v as *const (), "C@:")
        .inst("unsignedShortValue", num_i64v as *const (), "S@:")
        .inst("unsignedIntValue", num_i64v as *const (), "I@:")
        .inst("unsignedIntegerValue", num_i64v as *const (), "Q@:")
        .inst("unsignedLongValue", num_i64v as *const (), "Q@:")
        .inst("unsignedLongLongValue", num_i64v as *const (), "Q@:")
        .inst("floatValue", num_f64v as *const (), "f@:")
        .inst("doubleValue", num_f64v as *const (), "d@:")
        .inst("stringValue", num_string as *const (), "@@:")
        .inst("compare:", num_cmp as *const (), "q@:@")
        .inst("description", num_string as *const (), "@@:")
        .inst("objCType", num_type as *const (), "*@:")
        .inst("copy", num_copy as *const (), "@@:");
}

fn reg_value() {
    let _ = Class::new("NSValue", "NSObject")
        .inst("dealloc", val_dealloc as *const (), "v@:")
        .meta("valueWithPointer:", val_ptr as *const (), "@@:^v")
        .meta("valueWithNonretainedObject:", val_ptr as *const (), "@@:@")
        .meta("valueWithRange:", val_range as *const (), "@@:{_NSRange=QQ}")
        .meta("valueWithPoint:", val_point as *const (), "@@:{CGPoint=dd}")
        .meta("valueWithSize:", val_size as *const (), "@@:{CGSize=dd}")
        .meta("valueWithRect:", val_rect as *const (), "@@:{CGRect=dddd}")
        .meta("valueWithEdgeInsets:", val_insets as *const (), "@@:{NSEdgeInsets=dddd}")
        .meta("valueWithBytes:objCType:", val_bytes as *const (), "@@:r^vr*")
        .meta("value:withObjCType:", val_bytes as *const (), "@@:r^vr*")
        .inst("pointerValue", val_ptr_get as *const (), "^v@:")
        .inst("nonretainedObjectValue", val_ptr_get as *const (), "@@:")
        .inst("rangeValue", val_range_get as *const (), "{_NSRange=QQ}@:")
        .inst("pointValue", val_f2_get as *const (), "{CGPoint=dd}@:")
        .inst("sizeValue", val_f2_get as *const (), "{CGSize=dd}@:")
        .inst("rectValue", val_f4_get as *const (), "{CGRect=dddd}@:")
        .inst("edgeInsetsValue", val_f4_get as *const (), "{NSEdgeInsets=dddd}@:")
        .inst("getValue:", val_get_bytes as *const (), "v@:^v")
        .inst("getValue:size:", val_get_bytes_sz as *const (), "v@:^vQ")
        .inst("objCType", val_type as *const (), "*@:")
        .inst("copy", val_copy as *const (), "@@:")
        .inst("copyWithZone:", val_copy_z as *const (), "@@:^v")
        .inst("isEqual:", val_equal as *const (), "B@:@")
        .inst("isEqualToValue:", val_equal as *const (), "B@:@");
}

#[repr(C)]
#[derive(Clone, Copy)]
struct F2(f64, f64);

#[repr(C)]
#[derive(Clone, Copy)]
struct F4(f64, f64, f64, f64);

struct ValueSlot {
    bytes: Vec<u8>,
    objc_type: Vec<u8>,
}
static VALUES: LazyLock<Mutex<std::collections::HashMap<u64, ValueSlot>>> = LazyLock::new(|| Mutex::new(std::collections::HashMap::new()));

fn reg_data() {
    let _ = Class::new("NSData", "NSObject")
        .toll()
        .meta("alloc", data_alloc as *const (), "@@:")
        .meta("new", alloc_then_init as *const (), "@@:")
        .meta("data", data_empty as *const (), "@@:")
        .meta("dataWithBytes:length:", data_bytes as *const (), "@@:^vQ")
        .meta("dataWithBytesNoCopy:length:", data_bytes as *const (), "@@:^vQ")
        .meta("dataWithBytesNoCopy:length:freeWhenDone:", data_bytes as *const (), "@@:^vQB")
        .meta("dataWithData:", data_copy_m as *const (), "@@:@")
        .meta("dataWithContentsOfFile:", data_file as *const (), "@@:@")
        .meta("dataWithContentsOfFile:options:error:", data_file_err as *const (), "@@:@Q^@")
        .meta("dataWithContentsOfURL:", data_url as *const (), "@@:@")
        .meta("dataWithContentsOfURL:options:error:", data_url_err as *const (), "@@:@Q^@")
        .inst("initWithBytes:length:", data_init_bytes as *const (), "@@:^vQ")
        .inst("initWithBytesNoCopy:length:", data_init_bytes as *const (), "@@:^vQ")
        .inst("initWithBytesNoCopy:length:freeWhenDone:", data_init_bytes_free as *const (), "@@:^vQB")
        .inst("initWithData:", data_init_data as *const (), "@@:@")
        .inst("initWithContentsOfFile:", data_init_file as *const (), "@@:@")
        .inst("initWithContentsOfFile:options:error:", data_init_file_err as *const (), "@@:@Q^@")
        .inst("initWithContentsOfURL:", data_init_url as *const (), "@@:@")
        .inst("initWithContentsOfURL:options:error:", data_init_url_err as *const (), "@@:@Q^@")
        .inst("initWithBase64EncodedString:options:", data_init_b64_str as *const (), "@@:@Q")
        .inst("initWithBase64EncodedData:options:", data_init_b64_data as *const (), "@@:@Q")
        .inst("base64EncodedStringWithOptions:", data_to_b64_str as *const (), "@@:Q")
        .inst("base64EncodedDataWithOptions:", data_to_b64_data as *const (), "@@:Q")
        .inst("length", data_len as *const (), "Q@:")
        .inst("bytes", data_ptr as *const (), "^v@:")
        .inst("getBytes:length:", data_get as *const (), "v@:^vQ")
        .inst("getBytes:range:", data_get_range as *const (), "v@:^v{_NSRange=QQ}")
        .inst("subdataWithRange:", data_sub as *const (), "@@:{_NSRange=QQ}")
        .inst("writeToFile:atomically:", data_write as *const (), "B@:@B")
        .inst("writeToFile:options:error:", data_write_err as *const (), "B@:@Q^@")
        .inst("writeToURL:atomically:", data_write_url as *const (), "B@:@B")
        .inst("writeToURL:options:error:", data_write_url_err as *const (), "B@:@Q^@")
        .inst("decompressedDataUsingAlgorithm:error:", data_decompressed as *const (), "@@:q^@")
        .inst("compressedDataUsingAlgorithm:error:", data_compressed as *const (), "@@:q^@")
        .inst("copy", data_copy as *const (), "@@:")
        .inst("mutableCopy", data_mut_copy as *const (), "@@:");
    let _ = Class::new("NSMutableData", "NSData")
        .meta("alloc", data_alloc as *const (), "@@:")
        .meta("data", data_empty as *const (), "@@:")
        .meta("dataWithCapacity:", data_empty as *const (), "@@:Q")
        .meta("dataWithLength:", data_len_m as *const (), "@@:Q")
        .inst("appendData:", data_append_data as *const (), "v@:@")
        .inst("appendBytes:length:", data_append_bytes as *const (), "v@:^vQ")
        .inst("setLength:", data_set_len as *const (), "v@:Q")
        .inst("replaceBytesInRange:withBytes:length:", data_replace_range_len as *const (), "v@:{_NSRange=QQ}^vQ")
        .inst("replaceBytesInRange:withBytes:", data_replace_range as *const (), "v@:{_NSRange=QQ}^v")
        .inst("resetBytesInRange:", data_reset_range as *const (), "v@:{_NSRange=QQ}")
        .inst("decompressUsingAlgorithm:error:", data_mut_decompress as *const (), "B@:q^@")
        .inst("compressUsingAlgorithm:error:", data_mut_compress as *const (), "B@:q^@")
        .inst("mutableBytes", data_ptr as *const (), "^v@:");
}

fn reg_date() {
    let _ = Class::new("NSDate", "NSObject")
        .toll()
        .meta("alloc", date_alloc as *const (), "@@:")
        .meta("new", alloc_then_init as *const (), "@@:")
        .meta("date", date_now_m as *const (), "@@:")
        .meta("now", date_now_m as *const (), "@@:")
        .meta("dateWithTimeIntervalSinceNow:", date_since_now as *const (), "@@:d")
        .meta("dateWithTimeIntervalSince1970:", date_since_1970 as *const (), "@@:d")
        .meta("dateWithTimeIntervalSinceReferenceDate:", date_since_ref as *const (), "@@:d")
        .meta("dateWithTimeInterval:sinceDate:", date_with_interval_since as *const (), "@@:d@")
        .meta("timeIntervalSinceReferenceDate", date_ref_class as *const (), "d@:")
        .meta("distantPast", date_past as *const (), "@@:")
        .meta("distantFuture", date_future as *const (), "@@:")
        .inst("init", date_init as *const (), "@@:")
        .inst("initWithTimeIntervalSinceReferenceDate:", date_init_ref as *const (), "@@:d")
        .inst("initWithTimeIntervalSince1970:", date_init_1970 as *const (), "@@:d")
        .inst("initWithTimeIntervalSinceNow:", date_init_since_now as *const (), "@@:d")
        .inst("initWithTimeInterval:sinceDate:", date_init_since_date as *const (), "@@:d@")
        .inst("timeIntervalSinceReferenceDate", date_ref as *const (), "d@:")
        .inst("timeIntervalSince1970", date_unix as *const (), "d@:")
        .inst("timeIntervalSinceNow", date_since_now_i as *const (), "d@:")
        .inst("timeIntervalSinceDate:", date_since as *const (), "d@:@")
        .inst("dateByAddingTimeInterval:", date_by_adding as *const (), "@@:d")
        .inst("addTimeInterval:", date_by_adding as *const (), "@@:d")
        .inst("earlierDate:", date_earlier as *const (), "@@:@")
        .inst("laterDate:", date_later as *const (), "@@:@")
        .inst("compare:", date_cmp as *const (), "q@:@")
        .inst("isEqualToDate:", date_eq as *const (), "B@:@")
        .inst("description", date_desc as *const (), "@@:")
        .inst("copy", date_copy as *const (), "@@:")
        .inst("copyWithZone:", date_copy_zone as *const (), "@@:^v");
}

fn reg_uuid() {
    let _ = Class::new("NSUUID", "NSObject")
        .toll()
        .meta("alloc", uuid_alloc as *const (), "@@:")
        .meta("new", alloc_then_init as *const (), "@@:")
        .meta("UUID", uuid_new as *const (), "@@:")
        .inst("init", uuid_init as *const (), "@@:")
        .inst("initWithUUIDString:", uuid_init_str as *const (), "@@:@")
        .inst("initWithUUIDBytes:", uuid_init_bytes as *const (), "@@:^c")
        .inst("UUIDString", uuid_str as *const (), "@@:")
        .inst("getUUIDBytes:", uuid_get as *const (), "v@:^c")
        .inst("copy", uuid_copy as *const (), "@@:");
}

fn reg_null() {
    let _ = Class::new("NSNull", "NSObject")
        .toll()
        .meta("null", null_get as *const (), "@@:")
        .inst("description", null_desc as *const (), "@@:")
        .inst("copy", null_get as *const (), "@@:")
        .inst("copyWithZone:", null_get as *const (), "@@:^v")
        .inst("mutableCopyWithZone:", null_get as *const (), "@@:^v")
        .inst("count", null_zero as *const (), "Q@:")
        .inst("length", null_zero as *const (), "Q@:");
}

fn reg_error() {
    let _ = Class::new("NSError", "NSObject")
        .toll()
        .meta("errorWithDomain:code:userInfo:", err_make as *const (), "@@:@q@")
        .inst("initWithDomain:code:userInfo:", err_init as *const (), "@@:@q@")
        .inst("domain", err_domain as *const (), "@@:")
        .inst("code", err_code as *const (), "q@:")
        .inst("userInfo", err_info as *const (), "@@:")
        .inst("localizedDescription", err_desc as *const (), "@@:")
        .inst("localizedFailureReason", err_reason as *const (), "@@:")
        .inst("localizedRecoverySuggestion", err_nil as *const (), "@@:")
        .inst("localizedRecoveryOptions", err_nil as *const (), "@@:")
        .inst("helpAnchor", err_nil as *const (), "@@:")
        .inst("recoveryAttempter", err_nil as *const (), "@@:")
        .inst("underlyingErrors", err_underlying as *const (), "@@:")
        .inst("copy", err_copy as *const (), "@@:");
}

unsafe extern "C" fn num_bool(_c: u64, _: u64, v: u64) -> u64 {
    autorelease(bridge::num_bool(v != 0) as u64)
}
unsafe extern "C" fn num_i64m(_c: u64, _: u64, v: i64) -> u64 {
    autorelease(bridge::num_i64(v) as u64)
}
unsafe extern "C" fn num_f32(_c: u64, _: u64, v: f32) -> u64 {
    autorelease(bridge::num_f64(v as f64) as u64)
}
unsafe extern "C" fn num_f64(_c: u64, _: u64, v: f64) -> u64 {
    autorelease(bridge::num_f64(v) as u64)
}
unsafe extern "C" fn num_init_bool(this: u64, _: u64, v: u64) -> u64 {
    if this != 0 { release_msg(this); }
    bridge::num_bool(v != 0) as u64
}
unsafe extern "C" fn num_init_i64(this: u64, _: u64, v: i64) -> u64 {
    if this != 0 { release_msg(this); }
    bridge::num_i64(v) as u64
}
unsafe extern "C" fn num_init_f32(this: u64, _: u64, v: f32) -> u64 {
    if this != 0 { release_msg(this); }
    bridge::num_f64(v as f64) as u64
}
unsafe extern "C" fn num_init_f64(this: u64, _: u64, v: f64) -> u64 {
    if this != 0 { release_msg(this); }
    bridge::num_f64(v) as u64
}
unsafe extern "C" fn num_bool_value(this: u64, _: u64) -> u64 {
    yes(bridge::bool_of(this as _))
}
unsafe extern "C" fn num_i64v(this: u64, _: u64) -> u64 {
    bridge::num_as_i64(this as _).unwrap_or(0) as u64
}
unsafe extern "C" fn num_f64v(this: u64, _: u64) -> f64 {
    bridge::num_as_f64(this as _).unwrap_or(0.0)
}
unsafe extern "C" fn num_string(this: u64, _: u64) -> u64 {
    ns(&bridge::describe(this as _))
}
unsafe extern "C" fn num_equal(this: u64, _: u64, other: u64) -> u64 {
    match (bridge::num_as_f64(this as _), bridge::num_as_f64(other as _)) {
        (Some(a), Some(b)) => yes(a == b),
        _ => yes(this == other),
    }
}
unsafe extern "C" fn num_cmp(this: u64, _: u64, other: u64) -> u64 {
    let a = bridge::num_as_f64(this as _).unwrap_or(0.0);
    let b = bridge::num_as_f64(other as _).unwrap_or(0.0);
    (if a < b { -1 } else if a > b { 1 } else { 0i64 }) as u64
}
unsafe extern "C" fn num_type(_this: u64, _: u64) -> u64 {
    b"q\0".as_ptr() as u64
}
unsafe extern "C" fn num_copy(this: u64, _: u64) -> u64 {
    bridge::retain(this as _) as u64
}

fn put_value(bytes: Vec<u8>, ty: &[u8]) -> u64 {
    let obj = unsafe { objc::msg_send(class("NSValue"), "alloc", &[]) };
    let obj = unsafe { objc::msg_send(obj, "init", &[]) };
    let mut objc_type = ty.to_vec();
    if objc_type.last().copied() != Some(0) {
        objc_type.push(0);
    }
    VALUES.lock().unwrap_or_else(|e| e.into_inner()).insert(obj, ValueSlot { bytes, objc_type });
    obj
}
fn objc_type_size(ty: &[u8]) -> usize {
    let s = std::str::from_utf8(ty).unwrap_or("").trim_start_matches(|c| matches!(c, 'r' | 'n' | 'N' | 'o' | 'O' | 'R' | 'V'));
    match s.as_bytes().first().copied() {
        Some(b'c' | b'C' | b'B') => 1,
        Some(b's' | b'S') => 2,
        Some(b'i' | b'I' | b'f') => 4,
        Some(b'l' | b'L' | b'q' | b'Q' | b'd' | b'*' | b'@' | b'#' | b':' | b'^') => 8,
        Some(b'{') => {
            if let Some(eq) = s.find('=') {
                let inner = &s[eq + 1..];
                let mut total = 0usize;
                let mut i = 0;
                let b = inner.as_bytes();
                while i < b.len() && b[i] != b'}' {
                    match b[i] {
                        b'c' | b'C' | b'B' => { total += 1; i += 1; }
                        b's' | b'S' => { total = (total + 1) & !1; total += 2; i += 1; }
                        b'i' | b'I' | b'f' => { total = (total + 3) & !3; total += 4; i += 1; }
                        b'l' | b'L' | b'q' | b'Q' | b'd' | b'@' | b'*' | b'#' | b':' => { total = (total + 7) & !7; total += 8; i += 1; }
                        b'^' => { total = (total + 7) & !7; total += 8; i += 2; }
                        b'{' => {
                            let mut depth = 1;
                            let start = i;
                            i += 1;
                            while i < b.len() && depth > 0 {
                                if b[i] == b'{' { depth += 1; } else if b[i] == b'}' { depth -= 1; }
                                i += 1;
                            }
                            let sub = objc_type_size(&b[start..i]);
                            total = (total + 7) & !7;
                            total += sub;
                        }
                        _ => { i += 1; }
                    }
                }
                total.max(8)
            } else {
                8
            }
        }
        _ => 8,
    }
}
unsafe extern "C" fn val_ptr(_c: u64, _: u64, p: u64) -> u64 {
    autorelease(put_value(p.to_le_bytes().to_vec(), b"^v"))
}
unsafe extern "C" fn val_range(_c: u64, _: u64, loc: u64, len: u64) -> u64 {
    let mut b = Vec::with_capacity(16);
    b.extend_from_slice(&loc.to_le_bytes());
    b.extend_from_slice(&len.to_le_bytes());
    autorelease(put_value(b, b"{_NSRange=QQ}"))
}
unsafe extern "C" fn val_point(_c: u64, _: u64, p: F2) -> u64 {
    let mut b = Vec::with_capacity(16);
    b.extend_from_slice(&p.0.to_le_bytes());
    b.extend_from_slice(&p.1.to_le_bytes());
    autorelease(put_value(b, b"{CGPoint=dd}"))
}
unsafe extern "C" fn val_size(_c: u64, _: u64, s: F2) -> u64 {
    let mut b = Vec::with_capacity(16);
    b.extend_from_slice(&s.0.to_le_bytes());
    b.extend_from_slice(&s.1.to_le_bytes());
    autorelease(put_value(b, b"{CGSize=dd}"))
}
unsafe extern "C" fn val_rect(_c: u64, _: u64, r: F4) -> u64 {
    let mut b = Vec::with_capacity(32);
    for v in [r.0, r.1, r.2, r.3] { b.extend_from_slice(&v.to_le_bytes()); }
    autorelease(put_value(b, b"{CGRect={CGPoint=dd}{CGSize=dd}}"))
}
unsafe extern "C" fn val_insets(_c: u64, _: u64, e: F4) -> u64 {
    let mut b = Vec::with_capacity(32);
    for v in [e.0, e.1, e.2, e.3] { b.extend_from_slice(&v.to_le_bytes()); }
    autorelease(put_value(b, b"{NSEdgeInsets=dddd}"))
}
unsafe extern "C" fn val_bytes(_c: u64, _: u64, ptr: *const u8, ty: *const std::ffi::c_char) -> u64 {
    let tbytes = if ty.is_null() { b"^v".to_vec() } else { unsafe { std::ffi::CStr::from_ptr(ty).to_bytes().to_vec() } };
    let sz = objc_type_size(&tbytes).min(4096);
    let data = if ptr.is_null() { vec![0u8; sz] } else { unsafe { std::slice::from_raw_parts(ptr, sz).to_vec() } };
    autorelease(put_value(data, &tbytes))
}
unsafe extern "C" fn val_ptr_get(this: u64, _: u64) -> u64 {
    VALUES.lock().unwrap_or_else(|e| e.into_inner()).get(&this)
        .and_then(|s| s.bytes.get(..8))
        .map(|b| u64::from_le_bytes(b.try_into().unwrap()))
        .unwrap_or(0)
}
unsafe extern "C" fn val_range_get(this: u64, _: u64) -> NSRange {
    let g = VALUES.lock().unwrap_or_else(|e| e.into_inner());
    match g.get(&this).filter(|s| s.bytes.len() >= 16) {
        Some(s) => NSRange::new(
            u64::from_le_bytes(s.bytes[0..8].try_into().unwrap()),
            u64::from_le_bytes(s.bytes[8..16].try_into().unwrap()),
        ),
        None => NSRange::new(0, 0),
    }
}
unsafe extern "C" fn val_f2_get(this: u64, _: u64) -> F2 {
    let g = VALUES.lock().unwrap_or_else(|e| e.into_inner());
    match g.get(&this).filter(|s| s.bytes.len() >= 16) {
        Some(s) => F2(
            f64::from_le_bytes(s.bytes[0..8].try_into().unwrap()),
            f64::from_le_bytes(s.bytes[8..16].try_into().unwrap()),
        ),
        None => F2(0.0, 0.0),
    }
}
unsafe extern "C" fn val_f4_get(this: u64, _: u64) -> F4 {
    let g = VALUES.lock().unwrap_or_else(|e| e.into_inner());
    match g.get(&this).filter(|s| s.bytes.len() >= 32) {
        Some(s) => F4(
            f64::from_le_bytes(s.bytes[0..8].try_into().unwrap()),
            f64::from_le_bytes(s.bytes[8..16].try_into().unwrap()),
            f64::from_le_bytes(s.bytes[16..24].try_into().unwrap()),
            f64::from_le_bytes(s.bytes[24..32].try_into().unwrap()),
        ),
        None => F4(0.0, 0.0, 0.0, 0.0),
    }
}
unsafe extern "C" fn val_get_bytes(this: u64, _: u64, dst: *mut u8) {
    if dst.is_null() { return; }
    if let Some(s) = VALUES.lock().unwrap_or_else(|e| e.into_inner()).get(&this) {
        unsafe { std::ptr::copy_nonoverlapping(s.bytes.as_ptr(), dst, s.bytes.len()) };
    }
}
unsafe extern "C" fn val_get_bytes_sz(this: u64, _: u64, dst: *mut u8, sz: usize) {
    if dst.is_null() { return; }
    if let Some(s) = VALUES.lock().unwrap_or_else(|e| e.into_inner()).get(&this) {
        let n = s.bytes.len().min(sz);
        unsafe { std::ptr::copy_nonoverlapping(s.bytes.as_ptr(), dst, n) };
    }
}
unsafe extern "C" fn val_type(this: u64, _: u64) -> u64 {
    let g = VALUES.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(s) = g.get(&this) {
        s.objc_type.as_ptr() as u64
    } else {
        b"^v\0".as_ptr() as u64
    }
}
unsafe extern "C" fn val_copy(this: u64, _: u64) -> u64 {
    unsafe { objc::msg_send(this, "retain", &[]) }
}
unsafe extern "C" fn val_copy_z(this: u64, _: u64, _: u64) -> u64 {
    unsafe { objc::msg_send(this, "retain", &[]) }
}
unsafe extern "C" fn val_dealloc(this: u64, _: u64) {
    VALUES.lock().unwrap_or_else(|e| e.into_inner()).remove(&this);
    objc::call_super_dealloc(this, val_dealloc as *const ());
}
unsafe extern "C" fn val_equal(this: u64, _: u64, other: u64) -> u64 {
    if this == other {
        return 1;
    }
    let g = VALUES.lock().unwrap_or_else(|e| e.into_inner());
    match (g.get(&this), g.get(&other)) {
        (Some(a), Some(b)) => yes(a.bytes == b.bytes),
        _ => yes(bridge::equal(this as _, other as _)),
    }
}

fn data_is_mut(cls: u64) -> bool {
    inherits(cls, "NSMutableData")
}
unsafe extern "C" fn data_alloc(cls: u64, _: u64) -> u64 {
    stamp(bridge::data_new(&[], data_is_mut(cls)) as u64, cls)
}
unsafe extern "C" fn data_empty(cls: u64, _: u64) -> u64 {
    autorelease(data_alloc(cls, 0))
}
unsafe extern "C" fn data_bytes(c: u64, _: u64, ptr: *const u8, n: u64) -> u64 {
    let b = if ptr.is_null() || n == 0 { &[][..] } else { std::slice::from_raw_parts(ptr, n as usize) };
    autorelease(stamp(bridge::data_new(b, data_is_mut(c)) as u64, c))
}
unsafe extern "C" fn data_copy_m(c: u64, _: u64, other: u64) -> u64 {
    let b = bridge::data_bytes(other as _).unwrap_or_default();
    autorelease(stamp(bridge::data_new(&b, data_is_mut(c)) as u64, c))
}
unsafe extern "C" fn data_file(c: u64, _: u64, path: u64) -> u64 {
    match std::fs::read(rewrite_mac_path(&text(path))) {
        Ok(b) => autorelease(stamp(bridge::data_new(&b, data_is_mut(c)) as u64, c)),
        Err(_) => 0,
    }
}
unsafe extern "C" fn data_file_err(c: u64, _: u64, path: u64, _opt: u64, err: *mut u64) -> u64 {
    match std::fs::read(rewrite_mac_path(&text(path))) {
        Ok(b) => autorelease(stamp(bridge::data_new(&b, data_is_mut(c)) as u64, c)),
        Err(e) => {
            write_io(err, &e);
            0
        }
    }
}
unsafe extern "C" fn data_url(c: u64, _: u64, url: u64) -> u64 {
    let path = bridge::url_fs_path(url as _).unwrap_or_else(|| text(url));
    let s = ns_kept(&path);
    let made = data_file(c, 0, s);
    release_msg(s);
    made
}
unsafe extern "C" fn data_url_err(c: u64, _: u64, url: u64, opts: u64, err: *mut u64) -> u64 {
    let path = bridge::url_fs_path(url as _).unwrap_or_else(|| text(url));
    let s = ns_kept(&path);
    let made = data_file_err(c, 0, s, opts, err);
    release_msg(s);
    made
}
unsafe extern "C" fn data_init_bytes_free(this: u64, sel: u64, ptr: *const u8, n: u64, _free: u8) -> u64 {
    data_init_bytes(this, sel, ptr, n)
}
unsafe extern "C" fn data_init_file(this: u64, _: u64, path: u64) -> u64 {
    let cls = objc::object_get_class(this);
    let made = match std::fs::read(text(path)) {
        Ok(b) => stamp(bridge::data_new(&b, data_is_mut(cls)) as u64, cls),
        Err(_) => 0,
    };
    if this != made { release_msg(this); }
    made
}
unsafe extern "C" fn data_init_file_err(this: u64, _: u64, path: u64, _opts: u64, err: *mut u64) -> u64 {
    if !err.is_null() { *err = 0; }
    let cls = objc::object_get_class(this);
    let made = match std::fs::read(text(path)) {
        Ok(b) => stamp(bridge::data_new(&b, data_is_mut(cls)) as u64, cls),
        Err(e) => {
            if !err.is_null() {
                *err = objc::msg_send(class("NSError"), "errorWithDomain:code:userInfo:", &[ns("NSCocoaErrorDomain"), e.raw_os_error().unwrap_or(260) as u64, 0]);
            }
            0
        }
    };
    if this != made { release_msg(this); }
    made
}
unsafe extern "C" fn data_init_url(this: u64, _: u64, url: u64) -> u64 {
    let p = bridge::url_fs_path(url as _).unwrap_or_else(|| text(url));
    let s = ns_kept(&p);
    let r = data_init_file(this, 0, s);
    release_msg(s);
    r
}
unsafe extern "C" fn data_init_url_err(this: u64, _: u64, url: u64, opts: u64, err: *mut u64) -> u64 {
    let p = bridge::url_fs_path(url as _).unwrap_or_else(|| text(url));
    let s = ns_kept(&p);
    let r = data_init_file_err(this, 0, s, opts, err);
    release_msg(s);
    r
}
unsafe extern "C" fn data_decompressed(this: u64, _: u64, alg: i64, err: *mut u64) -> u64 {
    if !err.is_null() { *err = 0; }
    let bytes = bridge::data_bytes(this as _).unwrap_or_default();
    if let Some(out) = crate::frameworks::compression::decompress_nsdata(alg, &bytes) {
        return autorelease(stamp(bridge::data_new(&out, false) as u64, class("NSData")));
    }
    if !err.is_null() {
        *err = objc::msg_send(class("NSError"), "errorWithDomain:code:userInfo:", &[ns("NSCocoaErrorDomain"), 5377, 0]);
    }
    0
}
unsafe extern "C" fn data_compressed(this: u64, _: u64, alg: i64, err: *mut u64) -> u64 {
    if !err.is_null() { *err = 0; }
    let bytes = bridge::data_bytes(this as _).unwrap_or_default();
    if let Some(out) = crate::frameworks::compression::compress_nsdata(alg, &bytes) {
        return autorelease(stamp(bridge::data_new(&out, false) as u64, class("NSData")));
    }
    if !err.is_null() {
        *err = objc::msg_send(class("NSError"), "errorWithDomain:code:userInfo:", &[ns("NSCocoaErrorDomain"), 5376, 0]);
    }
    0
}
unsafe extern "C" fn data_mut_decompress(this: u64, _: u64, alg: i64, err: *mut u64) -> u64 {
    if !err.is_null() { *err = 0; }
    let bytes = bridge::data_bytes(this as _).unwrap_or_default();
    if let Some(out) = crate::frameworks::compression::decompress_nsdata(alg, &bytes) {
        bridge::data_set_len(this as _, 0);
        bridge::data_append(this as _, &out);
        return 1;
    }
    if !err.is_null() {
        *err = objc::msg_send(class("NSError"), "errorWithDomain:code:userInfo:", &[ns("NSCocoaErrorDomain"), 5377, 0]);
    }
    0
}
unsafe extern "C" fn data_mut_compress(this: u64, _: u64, alg: i64, err: *mut u64) -> u64 {
    if !err.is_null() { *err = 0; }
    let bytes = bridge::data_bytes(this as _).unwrap_or_default();
    if let Some(out) = crate::frameworks::compression::compress_nsdata(alg, &bytes) {
        bridge::data_set_len(this as _, 0);
        bridge::data_append(this as _, &out);
        return 1;
    }
    if !err.is_null() {
        *err = objc::msg_send(class("NSError"), "errorWithDomain:code:userInfo:", &[ns("NSCocoaErrorDomain"), 5376, 0]);
    }
    0
}
unsafe extern "C" fn data_write_url(this: u64, _: u64, url: u64, atom: u8) -> u64 {
    let p = bridge::url_fs_path(url as _).unwrap_or_else(|| text(url));
    let s = ns_kept(&p);
    let r = data_write(this, 0, s, atom as u64);
    release_msg(s);
    r
}
unsafe extern "C" fn data_write_url_err(this: u64, _: u64, url: u64, opts: u64, err: *mut u64) -> u64 {
    let p = bridge::url_fs_path(url as _).unwrap_or_else(|| text(url));
    let s = ns_kept(&p);
    let r = data_write_err(this, 0, s, opts, err);
    release_msg(s);
    r
}
unsafe extern "C" fn data_init_bytes(this: u64, _: u64, ptr: *const u8, n: u64) -> u64 {
    let cls = objc::object_get_class(this);
    let b = if ptr.is_null() || n == 0 { &[][..] } else { std::slice::from_raw_parts(ptr, n as usize) };
    let made = stamp(bridge::data_new(b, data_is_mut(cls)) as u64, cls);
    if this != made {
        release_msg(this);
    }
    made
}
unsafe extern "C" fn data_init_data(this: u64, _: u64, other: u64) -> u64 {
    let b = bridge::data_bytes(other as _).unwrap_or_default();
    let cls = objc::object_get_class(this);
    let made = stamp(bridge::data_new(&b, data_is_mut(cls)) as u64, cls);
    if this != made {
        release_msg(this);
    }
    made
}
unsafe extern "C" fn data_len(this: u64, _: u64) -> u64 {
    bridge::data_len(this as _) as u64
}
unsafe extern "C" fn data_ptr(this: u64, _: u64) -> u64 {
    bridge::data_ptr(this as _) as u64
}
unsafe extern "C" fn data_get(this: u64, _: u64, buf: *mut u8, n: u64) {
    if buf.is_null() {
        return;
    }
    let b = bridge::data_bytes(this as _).unwrap_or_default();
    let n = (n as usize).min(b.len());
    std::ptr::copy_nonoverlapping(b.as_ptr(), buf, n);
}
unsafe extern "C" fn data_get_range(this: u64, _: u64, buf: *mut u8, loc: u64, len: u64) {
    if buf.is_null() {
        return;
    }
    let b = bridge::data_bytes(this as _).unwrap_or_default();
    let s = loc as usize;
    let n = len as usize;
    if s <= b.len() && n <= b.len() - s {
        std::ptr::copy_nonoverlapping(b.as_ptr().add(s), buf, n);
    }
}
unsafe extern "C" fn data_sub(this: u64, _: u64, loc: u64, len: u64) -> u64 {
    let b = bridge::data_bytes(this as _).unwrap_or_default();
    let s = loc as usize;
    let n = len as usize;
    let slice = if s <= b.len() && n <= b.len() - s { &b[s..s + n] } else { &[] };
    autorelease(bridge::data_new(slice, false) as u64)
}
unsafe extern "C" fn data_write(this: u64, _: u64, path: u64, _atom: u64) -> u64 {
    let b = bridge::data_bytes(this as _).unwrap_or_default();
    yes(std::fs::write(rewrite_mac_path(&text(path)), b).is_ok())
}
unsafe extern "C" fn data_write_err(this: u64, _: u64, path: u64, _opt: u64, err: *mut u64) -> u64 {
    let b = bridge::data_bytes(this as _).unwrap_or_default();
    match std::fs::write(rewrite_mac_path(&text(path)), b) {
        Ok(()) => 1,
        Err(e) => {
            write_io(err, &e);
            0
        }
    }
}
unsafe extern "C" fn data_copy(this: u64, _: u64) -> u64 {
    if bridge::is_mutable(this as _) { bridge::data_copy(this as _) as u64 } else { bridge::retain(this as _) as u64 }
}
unsafe extern "C" fn data_mut_copy(this: u64, _: u64) -> u64 {
    bridge::data_mut_copy(this as _) as u64
}
unsafe extern "C" fn data_len_m(_c: u64, _: u64, n: u64) -> u64 {
    autorelease(bridge::data_new(&vec![0u8; n as usize], true) as u64)
}
unsafe extern "C" fn data_append_data(this: u64, _: u64, other: u64) {
    let b = bridge::data_bytes(other as _).unwrap_or_default();
    bridge::data_append(this as _, &b);
}
unsafe extern "C" fn data_append_bytes(this: u64, _: u64, ptr: *const u8, n: u64) {
    if ptr.is_null() || n == 0 {
        return;
    }
    bridge::data_append(this as _, std::slice::from_raw_parts(ptr, n as usize));
}
unsafe extern "C" fn data_set_len(this: u64, _: u64, n: u64) {
    bridge::data_set_len(this as _, n as i64);
}
unsafe extern "C" fn data_replace_range_len(this: u64, _: u64, loc: u64, len: u64, bytes: *const u8, rep_len: u64) {
    let mut cur = bridge::data_bytes(this as _).unwrap_or_default();
    let s = (loc as usize).min(cur.len());
    let e = (s.saturating_add(len as usize)).min(cur.len());
    let rep = if bytes.is_null() || rep_len == 0 {
        &[][..]
    } else {
        std::slice::from_raw_parts(bytes, rep_len as usize)
    };
    cur.splice(s..e, rep.iter().copied());
    bridge::data_set_len(this as _, 0);
    if !cur.is_empty() {
        bridge::data_append(this as _, &cur);
    }
}
unsafe extern "C" fn data_replace_range(this: u64, cmd: u64, loc: u64, len: u64, bytes: *const u8) {
    data_replace_range_len(this, cmd, loc, len, bytes, len);
}
unsafe extern "C" fn data_reset_range(this: u64, _: u64, loc: u64, len: u64) {
    let mut cur = bridge::data_bytes(this as _).unwrap_or_default();
    let s = (loc as usize).min(cur.len());
    let e = (s.saturating_add(len as usize)).min(cur.len());
    for b in &mut cur[s..e] {
        *b = 0;
    }
    bridge::data_set_len(this as _, 0);
    if !cur.is_empty() {
        bridge::data_append(this as _, &cur);
    }
}

fn b64_decode(input: &[u8], ignore_unknown: bool) -> Option<Vec<u8>> {
    let mut vals = Vec::with_capacity(input.len());
    for &b in input {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => 64,
            b' ' | b'\t' | b'\r' | b'\n' if ignore_unknown => continue,
            _ if ignore_unknown => continue,
            _ => return None,
        };
        vals.push(v);
    }
    if vals.len() % 4 != 0 && !ignore_unknown {
        return None;
    }
    let mut out = Vec::with_capacity(vals.len() * 3 / 4);
    let mut i = 0;
    while i + 1 < vals.len() {
        let a = vals[i];
        let b = vals[i + 1];
        if a == 64 || b == 64 {
            break;
        }
        out.push((a << 2) | (b >> 4));
        if i + 2 < vals.len() && vals[i + 2] != 64 {
            let c = vals[i + 2];
            out.push((b << 4) | (c >> 2));
            if i + 3 < vals.len() && vals[i + 3] != 64 {
                let d = vals[i + 3];
                out.push((c << 6) | d);
            }
        }
        i += 4;
    }
    Some(out)
}

fn b64_encode(bytes: &[u8], opts: u64) -> String {
    const TAB: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut raw = Vec::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        raw.push(TAB[((n >> 18) & 63) as usize]);
        raw.push(TAB[((n >> 12) & 63) as usize]);
        raw.push(if chunk.len() > 1 { TAB[((n >> 6) & 63) as usize] } else { b'=' });
        raw.push(if chunk.len() > 2 { TAB[(n & 63) as usize] } else { b'=' });
    }
    let line_len = if (opts & 1) != 0 { 64 } else if (opts & 2) != 0 { 76 } else { 0 };
    if line_len == 0 || raw.len() <= line_len {
        return String::from_utf8(raw).unwrap_or_default();
    }
    let sep = match (opts & 16 != 0, opts & 32 != 0) {
        (true, false) => "\r",
        (false, true) => "\n",
        _ => "\r\n",
    };
    let mut s = String::with_capacity(raw.len() + (raw.len() / line_len) * 2);
    for (idx, chunk) in raw.chunks(line_len).enumerate() {
        if idx > 0 { s.push_str(sep); }
        s.push_str(std::str::from_utf8(chunk).unwrap_or(""));
    }
    s
}

unsafe extern "C" fn data_init_b64_str(this: u64, _: u64, s: u64, opts: u64) -> u64 {
    let raw = text(s);
    let Some(dec) = b64_decode(raw.as_bytes(), (opts & 1) != 0) else {
        if this != 0 { release_msg(this); }
        return 0;
    };
    let mutbl = this != 0 && bridge::is_mutable(this as _);
    let made = bridge::data_new(&dec, mutbl) as u64;
    if this != 0 && this != made { release_msg(this); }
    made
}
unsafe extern "C" fn data_init_b64_data(this: u64, _: u64, d: u64, opts: u64) -> u64 {
    let raw = bridge::data_bytes(d as _).unwrap_or_default();
    let Some(dec) = b64_decode(&raw, (opts & 1) != 0) else {
        if this != 0 { release_msg(this); }
        return 0;
    };
    let mutbl = this != 0 && bridge::is_mutable(this as _);
    let made = bridge::data_new(&dec, mutbl) as u64;
    if this != 0 && this != made { release_msg(this); }
    made
}
unsafe extern "C" fn data_to_b64_str(this: u64, _: u64, opts: u64) -> u64 {
    let b = bridge::data_bytes(this as _).unwrap_or_default();
    ns(&b64_encode(&b, opts))
}
unsafe extern "C" fn data_to_b64_data(this: u64, _: u64, opts: u64) -> u64 {
    let b = bridge::data_bytes(this as _).unwrap_or_default();
    let enc = b64_encode(&b, opts);
    autorelease(bridge::data_new(enc.as_bytes(), false) as u64)
}

const UNIX_TO_ABS: f64 = 978307200.0;
unsafe extern "C" fn date_alloc(_c: u64, _: u64) -> u64 {
    bridge::date_new(bridge::date_now()) as u64
}
unsafe extern "C" fn date_now_m(_c: u64, _: u64) -> u64 {
    autorelease(bridge::date_new(bridge::date_now()) as u64)
}
unsafe extern "C" fn date_since_now(_c: u64, _: u64, secs: f64) -> u64 {
    autorelease(bridge::date_new(bridge::date_now() + secs) as u64)
}
unsafe extern "C" fn date_since_1970(_c: u64, _: u64, secs: f64) -> u64 {
    autorelease(bridge::date_new(secs - UNIX_TO_ABS) as u64)
}
unsafe extern "C" fn date_since_ref(_c: u64, _: u64, secs: f64) -> u64 {
    autorelease(bridge::date_new(secs) as u64)
}
unsafe extern "C" fn date_with_interval_since(_c: u64, _: u64, secs: f64, other: u64) -> u64 {
    let base = if other != 0 { bridge::date_abs(other as _) } else { 0.0 };
    autorelease(bridge::date_new(base + secs) as u64)
}
unsafe extern "C" fn date_ref_class(_c: u64, _: u64) -> f64 {
    bridge::date_now()
}
unsafe extern "C" fn date_past(_c: u64, _: u64) -> u64 {
    autorelease(bridge::date_new(-63113904000.0) as u64)
}
unsafe extern "C" fn date_future(_c: u64, _: u64) -> u64 {
    autorelease(bridge::date_new(252423993600.0) as u64)
}
unsafe extern "C" fn date_init(this: u64, _: u64) -> u64 {
    let made = bridge::date_new(bridge::date_now()) as u64;
    if this != made {
        release_msg(this);
    }
    made
}
unsafe extern "C" fn date_init_ref(this: u64, _: u64, secs: f64) -> u64 {
    let made = bridge::date_new(secs) as u64;
    if this != made {
        release_msg(this);
    }
    made
}
unsafe extern "C" fn date_init_1970(this: u64, _: u64, secs: f64) -> u64 {
    date_init_ref(this, 0, secs - UNIX_TO_ABS)
}
unsafe extern "C" fn date_init_since_now(this: u64, _: u64, secs: f64) -> u64 {
    date_init_ref(this, 0, bridge::date_now() + secs)
}
unsafe extern "C" fn date_init_since_date(this: u64, _: u64, secs: f64, other: u64) -> u64 {
    let base = if other != 0 { bridge::date_abs(other as _) } else { 0.0 };
    date_init_ref(this, 0, base + secs)
}
unsafe extern "C" fn date_by_adding(this: u64, _: u64, secs: f64) -> u64 {
    autorelease(bridge::date_new(bridge::date_abs(this as _) + secs) as u64)
}
unsafe extern "C" fn date_eq(this: u64, _: u64, other: u64) -> u8 {
    if other == 0 { return 0; }
    u8::from((bridge::date_abs(this as _) - bridge::date_abs(other as _)).abs() < 1e-9)
}
unsafe extern "C" fn date_copy_zone(this: u64, _: u64, _zone: u64) -> u64 {
    bridge::retain(this as _) as u64
}
unsafe extern "C" fn date_ref(this: u64, _: u64) -> f64 {
    bridge::date_abs(this as _)
}
unsafe extern "C" fn date_unix(this: u64, _: u64) -> f64 {
    bridge::date_abs(this as _) + UNIX_TO_ABS
}
unsafe extern "C" fn date_since_now_i(this: u64, _: u64) -> f64 {
    bridge::date_abs(this as _) - bridge::date_now()
}
unsafe extern "C" fn date_since(this: u64, _: u64, other: u64) -> f64 {
    bridge::date_abs(this as _) - bridge::date_abs(other as _)
}
unsafe extern "C" fn date_earlier(this: u64, _: u64, other: u64) -> u64 {
    if bridge::date_abs(this as _) <= bridge::date_abs(other as _) { this } else { other }
}
unsafe extern "C" fn date_later(this: u64, _: u64, other: u64) -> u64 {
    if bridge::date_abs(this as _) >= bridge::date_abs(other as _) { this } else { other }
}
unsafe extern "C" fn date_cmp(this: u64, _: u64, other: u64) -> u64 {
    let a = bridge::date_abs(this as _);
    let b = bridge::date_abs(other as _);
    (if a < b { -1 } else if a > b { 1 } else { 0i64 }) as u64
}
unsafe extern "C" fn date_desc(this: u64, _: u64) -> u64 {
    ns(&bridge::describe(this as _))
}
unsafe extern "C" fn date_copy(this: u64, _: u64) -> u64 {
    bridge::retain(this as _) as u64
}

unsafe extern "C" fn uuid_alloc(_c: u64, _: u64) -> u64 {
    bridge::uuid_new() as u64
}
unsafe extern "C" fn uuid_new(_c: u64, _: u64) -> u64 {
    autorelease(bridge::uuid_new() as u64)
}
unsafe extern "C" fn uuid_init(this: u64, _: u64) -> u64 {
    let made = bridge::uuid_new() as u64;
    if this != made {
        release_msg(this);
    }
    made
}
unsafe extern "C" fn uuid_init_str(this: u64, _: u64, s: u64) -> u64 {
    let made = bridge::uuid_from_string(s as _) as u64;
    if made == 0 {
        return 0;
    }
    if this != made {
        release_msg(this);
    }
    made
}
unsafe extern "C" fn uuid_init_bytes(this: u64, _: u64, p: *const u8) -> u64 {
    if p.is_null() {
        release_msg(this);
        return 0;
    }
    let b = std::slice::from_raw_parts(p, 16);
    let hex = b.iter().map(|x| format!("{x:02x}")).collect::<String>();
    let s = bridge::str_new(&format!("{}-{}-{}-{}-{}", &hex[0..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..32]), false);
    let made = bridge::uuid_from_string(s) as u64;
    bridge::release(s);
    if this != made {
        release_msg(this);
    }
    made
}
unsafe extern "C" fn uuid_str(this: u64, _: u64) -> u64 {
    autorelease(bridge::uuid_string(this as _) as u64)
}
unsafe extern "C" fn uuid_get(this: u64, _: u64, p: *mut u8) {
    if p.is_null() {
        return;
    }
    let b = bridge::uuid_bytes(this as _);
    std::ptr::copy_nonoverlapping(b.as_ptr(), p, 16);
}
unsafe extern "C" fn uuid_copy(this: u64, _: u64) -> u64 {
    bridge::retain(this as _) as u64
}

unsafe extern "C" fn null_get(_c: u64, _: u64) -> u64 {
    bridge::null_obj() as u64
}
unsafe extern "C" fn null_desc(_c: u64, _: u64) -> u64 {
    ns("<null>")
}
unsafe extern "C" fn null_zero(_c: u64, _: u64) -> u64 {
    0
}

unsafe extern "C" fn err_make(_c: u64, _: u64, domain: u64, code: i64, info: u64) -> u64 {
    autorelease(bridge::err_new(domain as _, code, info as _) as u64)
}
unsafe extern "C" fn err_init(this: u64, _: u64, domain: u64, code: i64, info: u64) -> u64 {
    let made = bridge::err_new(domain as _, code, info as _) as u64;
    if this != made {
        release_msg(this);
    }
    made
}
unsafe extern "C" fn err_domain(this: u64, _: u64) -> u64 {
    bridge::err_domain(this as _) as u64
}
unsafe extern "C" fn err_code(this: u64, _: u64) -> u64 {
    bridge::err_code(this as _) as u64
}
unsafe extern "C" fn err_info(this: u64, _: u64) -> u64 {
    let info = bridge::err_info(this as _);
    if info.is_null() { 0 } else { autorelease(info as u64) }
}
unsafe extern "C" fn err_desc(this: u64, _: u64) -> u64 {
    autorelease(bridge::err_desc(this as _) as u64)
}
unsafe extern "C" fn err_reason(this: u64, _: u64) -> u64 {
    let info = bridge::err_info(this as _);
    if info.is_null() {
        return 0;
    }
    let key = ns_kept("NSLocalizedFailureReason");
    let v = bridge::dict_get(info, key as _);
    bridge::release(info);
    release_msg(key);
    if v.is_null() { 0 } else { bridge::retain(v) as u64 }
}
unsafe extern "C" fn err_nil(_this: u64, _: u64) -> u64 { 0 }
unsafe extern "C" fn err_underlying(this: u64, _: u64) -> u64 {
    let info = bridge::err_info(this as _);
    let mut items: Vec<bridge::Obj> = Vec::new();
    if !info.is_null() {
        let k1 = ns_kept("NSUnderlyingError");
        let v1 = bridge::dict_get(info, k1 as _);
        release_msg(k1);
        if !v1.is_null() {
            items.push(v1);
        }
        bridge::release(info);
    }
    autorelease(bridge::arr_new(&items, false) as u64)
}
unsafe extern "C" fn err_copy(this: u64, _: u64) -> u64 {
    bridge::retain(this as _) as u64
}
