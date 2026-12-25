//! Text produced from values: string interpolation, format arguments and dates.

use crate::swift::read_string;
use obuntu_abi_swift::metadata::lookup_known_mangled_type;
use std::ffi::c_void;

fn known(key: &str) -> usize {
    lookup_known_mangled_type(key).map(|m| m as usize).unwrap_or(usize::MAX)
}

/// Text for an interpolated value, like `String(describing:)` for common types.
pub fn describe_value(ptr: usize, meta: usize) -> String {
    if ptr < 0x1000 {
        return String::new();
    }
    let read = |n: usize| unsafe { std::slice::from_raw_parts(ptr as *const u8, n) };
    match meta {
        m if m == known("SS") => read_string(ptr),
        m if m == known("Si") || m == known("s5Int64V") => unsafe { *(ptr as *const i64) }.to_string(),
        m if m == known("Su") || m == known("s6UInt64V") => unsafe { *(ptr as *const u64) }.to_string(),
        m if m == known("s5Int32V") => unsafe { *(ptr as *const i32) }.to_string(),
        m if m == known("s6UInt32V") => unsafe { *(ptr as *const u32) }.to_string(),
        m if m == known("s5UInt8V") => read(1)[0].to_string(),
        m if m == known("Sd") || m == known("12CoreGraphics7CGFloatV") => format_double(unsafe { *(ptr as *const f64) }),
        m if m == known("Sf") => format_double(unsafe { *(ptr as *const f32) } as f64),
        m if m == known("Sb") => (read(1)[0] & 1 != 0).to_string(),
        _ => {
            if let Some(s) = crate::types::type_of(meta).filter(|t| *t == crate::core_types::TEXT) {
                let _ = s;
                return crate::values::read_text(ptr).into_iter().map(|r| r.text).collect();
            }
            let obj = unsafe { *(ptr as *const usize) };
            if obuntu_abi_objc::runtime::is_objc_instance(obj as *const c_void) {
                return objc_description(obj);
            }
            obuntu_abi_swift::type_names::descriptor_name(
                obuntu_abi_swift::metadata::swift_getTypeContextDescriptor(meta as *const c_void) as usize,
            )
            .unwrap_or_default()
        }
    }
}

fn objc_description(obj: usize) -> String {
    let sel = obuntu_abi_objc::selector::intern_sel("description");
    let s = obuntu_abi_objc::runtime::objc_msgSend(obj as *mut c_void, sel, 0, 0, 0, 0);
    if s.is_null() {
        String::new()
    } else {
        obuntu_abi_foundation::strings::nsstring_to_string(s).unwrap_or_default()
    }
}

/// `Double` as Swift prints it: integral values keep one decimal (`3.0`).
pub fn format_double(v: f64) -> String {
    if v.is_finite() && v.fract() == 0.0 && v.abs() < 1e16 {
        format!("{v:.1}")
    } else {
        format!("{v}")
    }
}

/// A value formatted by an `NSFormatter` (`Date` and numbers are bridged first).
pub fn describe_with_formatter(ptr: usize, meta: usize, formatter: usize) -> String {
    use obuntu_abi_objc::runtime::{objc_getClass, objc_msgSend};
    use obuntu_abi_objc::selector::intern_sel;
    if formatter < 0x1000 {
        return describe_value(ptr, meta);
    }
    let obj = if meta == known("10Foundation4DateV") {
        let t = unsafe { *(ptr as *const f64) };
        let cls = objc_getClass(c"NSDate".as_ptr()) as *mut c_void;
        obuntu_abi_objc::dispatch::set_msg_fp_and_rect([t, 0.0, 0.0, 0.0], [t, 0.0, 0.0, 0.0]);
        objc_msgSend(cls, intern_sel("dateWithTimeIntervalSinceReferenceDate:"), 0, 0, 0, 0)
    } else {
        let text = describe_value(ptr, meta);
        obuntu_abi_foundation::strings::nsstring_from_str(&text)
    };
    let s = objc_msgSend(formatter as *mut c_void, intern_sel("stringForObjectValue:"), obj as usize, 0, 0, 0);
    if s.is_null() {
        describe_value(ptr, meta)
    } else {
        obuntu_abi_foundation::strings::nsstring_to_string(s).unwrap_or_default()
    }
}

/// Replaces printf-style placeholders (`%@`, `%lld`, `%d`, `%f`, `%1$@`, `%%`) in order.
pub fn substitute(format: &str, args: &[String]) -> String {
    let mut out = String::new();
    let mut next = 0usize;
    let b = format.as_bytes();
    let mut i = 0usize;
    while i < b.len() {
        if b[i] != b'%' {
            let ch = format[i..].chars().next().unwrap_or(' ');
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }
        if b.get(i + 1) == Some(&b'%') {
            out.push('%');
            i += 2;
            continue;
        }
        let mut j = i + 1;
        let mut index = None;
        let digits = b[j..].iter().take_while(|c| c.is_ascii_digit()).count();
        if digits > 0 && b.get(j + digits) == Some(&b'$') {
            index = format[j..j + digits].parse::<usize>().ok().map(|n| n.saturating_sub(1));
            j += digits + 1;
        }
        while j < b.len() && !b[j].is_ascii_alphabetic() && b[j] != b'@' {
            j += 1;
        }
        while j < b.len() && matches!(b[j], b'l' | b'h' | b'q' | b'z' | b't' | b'j') {
            j += 1;
        }
        let k = index.unwrap_or_else(|| {
            next += 1;
            next - 1
        });
        out.push_str(args.get(k).map(String::as_str).unwrap_or(""));
        i = j + 1;
    }
    out
}

/// A date (seconds since 1970) in the user's locale format.
pub fn format_date(secs: f64) -> String {
    #[repr(C)]
    struct Tm([i32; 9], i64, *const i8);
    extern "C" {
        fn localtime_r(t: *const i64, tm: *mut Tm) -> *mut Tm;
        fn strftime(s: *mut u8, max: usize, fmt: *const i8, tm: *const Tm) -> usize;
    }
    let t = secs as i64;
    let mut tm = Tm([0; 9], 0, std::ptr::null());
    let mut buf = [0u8; 128];
    let n = unsafe {
        localtime_r(&t, &mut tm);
        strftime(buf.as_mut_ptr(), buf.len(), c"%x %X".as_ptr(), &tm)
    };
    String::from_utf8_lossy(&buf[..n]).into_owned()
}

#[cfg(test)]
mod tests {
    #[test]
    fn substitutes_placeholders_in_order_and_by_position() {
        let a = vec!["one".to_owned(), "2".to_owned()];
        assert_eq!(super::substitute("%@ and %lld", &a), "one and 2");
        assert_eq!(super::substitute("%2$@ then %1$@ 100%%", &a), "2 then one 100%");
    }
}
