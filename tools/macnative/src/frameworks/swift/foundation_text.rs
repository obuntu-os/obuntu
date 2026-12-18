//! Foundation text formatting: `String(format:)` with `CVarArg` arguments, and localized string
//! interpolation (`String.LocalizationValue`, `String(localized:...)`).

#![allow(non_snake_case)]

use super::abi::{self, rd16, rd32, rd64, rd8, wr64};
use super::{generic, heap, interop, metadata, overlays, stdlib};
use crate::frameworks::corefoundation::cf::bridge;
use crate::frameworks::objc;
use std::ffi::c_void;
use std::sync::OnceLock;

// ---------------------------------------------------------------- printf-style formatting

/// A format argument in the form C varargs (and `CVarArg`) hand it over.
#[derive(Clone, Copy, Debug)]
pub enum Arg {
    Int(u64),
    Double(f64),
    /// An Objective-C object (borrowed, may be null).
    Object(u64),
}

/// `CVarArg` value `(ptr, type)` as a format argument; objects it creates are added to `owned`.
fn cvararg(p: u64, ty: u64, owned: &mut Vec<u64>) -> Arg {
    if ty == stdlib::md_double() || generic::type_name(ty, true) == "CoreGraphics.CGFloat" {
        return Arg::Double(f64::from_bits(rd64(p)));
    }
    if ty == stdlib::md_float() {
        return Arg::Double(f32::from_bits(rd32(p)) as f64);
    }
    if matches!(metadata::kind(ty), metadata::K_CLASS | metadata::K_OBJC_WRAPPER | metadata::K_FOREIGN_CLASS) {
        return Arg::Object(rd64(p));
    }
    let signed = [
        (stdlib::md_int8(), 1),
        (stdlib::md_int16(), 2),
        (stdlib::md_int32(), 4),
    ];
    if let Some(&(_, n)) = signed.iter().find(|s| s.0 == ty) {
        let v = match n {
            1 => rd8(p) as i8 as i64,
            2 => rd16(p) as i16 as i64,
            _ => rd32(p) as i32 as i64,
        };
        return Arg::Int(v as u64);
    }
    if metadata::kind(ty) == metadata::K_STRUCT && (ty == stdlib::md_string() || generic::type_name(ty, true).starts_with("Foundation.")) {
        // bridged to its Objective-C class
        if let Some(o) = overlays::bridge_value_to_objc(p, ty) {
            owned.push(o);
            return Arg::Object(o);
        }
    }
    Arg::Int(match metadata::size_of(ty) {
        1 => rd8(p) as u64,
        2 => rd16(p) as u64,
        4 => rd32(p) as u64,
        _ => rd64(p),
    })
}

fn object_description(o: u64) -> String {
    if o == 0 {
        return "(null)".into();
    }
    if interop::is_subclass_of(objc::object_get_class(o), objc::class_by_name("NSString")) {
        return overlays::nsstring_to_rust(o);
    }
    overlays::nsstring_to_rust(unsafe { objc::msg_send(o, "description", &[]) })
}

extern "C" {
    fn snprintf(buf: *mut u8, n: usize, fmt: *const std::ffi::c_char, ...) -> i32;
}

/// Format with the C library's own conversion for one `%` directive.
fn c_format(spec: &str, v: Arg) -> String {
    let Ok(fmt) = std::ffi::CString::new(spec) else { return String::new() };
    let mut buf = vec![0u8; 128];
    loop {
        let n = unsafe {
            match v {
                Arg::Int(i) | Arg::Object(i) => snprintf(buf.as_mut_ptr(), buf.len(), fmt.as_ptr(), i),
                Arg::Double(d) => snprintf(buf.as_mut_ptr(), buf.len(), fmt.as_ptr(), d),
            }
        };
        if n < 0 {
            return String::new();
        }
        if (n as usize) < buf.len() {
            buf.truncate(n as usize);
            return String::from_utf8_lossy(&buf).into_owned();
        }
        buf.resize(n as usize + 1, 0);
    }
}

/// Number carried by an argument whatever its class: localized interpolations pass `NSNumber`s.
fn as_int(a: Arg) -> u64 {
    match a {
        Arg::Int(i) => i,
        Arg::Double(d) => d as i64 as u64,
        Arg::Object(0) => 0,
        Arg::Object(o) => unsafe { objc::msg_send(o, "longLongValue", &[]) },
    }
}
fn as_double(a: Arg) -> f64 {
    match a {
        Arg::Int(i) => i as i64 as f64,
        Arg::Double(d) => d,
        Arg::Object(o) => bridge::num_as_f64(o as *const c_void).unwrap_or(0.0),
    }
}

/// `NSString`-style format: C directives plus `%@`, with `%n$` positions and `*` fields.
pub fn format(fmt: &str, args: &[Arg]) -> String {
    let b = fmt.as_bytes();
    let mut out = String::with_capacity(fmt.len() + 16);
    let (mut i, mut next) = (0, 0);
    while let Some(p) = fmt[i..].find('%') {
        out.push_str(&fmt[i..i + p]);
        let start = i + p;
        let mut j = start + 1;
        let digits = |j: &mut usize| {
            let s = *j;
            while *j < b.len() && b[*j].is_ascii_digit() {
                *j += 1;
            }
            fmt[s..*j].parse::<usize>().ok()
        };
        let mut position = None;
        let mut k = j;
        if let Some(n) = digits(&mut k) {
            if b.get(k) == Some(&b'$') {
                position = Some(n.saturating_sub(1));
                j = k + 1;
            }
        }
        let mut spec = String::from("%");
        let mut take = |next: &mut usize| {
            let v = args.get(*next).copied();
            *next += 1;
            v
        };
        while j < b.len() && matches!(b[j], b'-' | b'+' | b' ' | b'#' | b'0' | b'\'') {
            spec.push(b[j] as char);
            j += 1;
        }
        while j < b.len() && (b[j].is_ascii_digit() || b[j] == b'.' || b[j] == b'*') {
            if b[j] == b'*' {
                spec.push_str(&(take(&mut next).map(as_int).unwrap_or(0) as i32).to_string());
            } else {
                spec.push(b[j] as char);
            }
            j += 1;
        }
        let len_start = j;
        while j < b.len() && matches!(b[j], b'h' | b'l' | b'q' | b'L' | b'z' | b'j' | b't') {
            j += 1;
        }
        let length = &fmt[len_start..j];
        let Some(&conv) = b.get(j) else {
            i = start;
            break;
        };
        i = j + 1;
        if conv == b'%' {
            out.push('%');
            continue;
        }
        if !conv.is_ascii() {
            // not a directive: keep the text
            out.push_str(&fmt[start..j]);
            i = j;
            continue;
        }
        let arg = match position {
            Some(n) => args.get(n).copied(),
            None => take(&mut next),
        };
        let Some(arg) = arg else { continue };
        match conv {
            b'@' => {
                let s = match arg {
                    Arg::Object(o) => object_description(o),
                    Arg::Int(v) => (v as i64).to_string(),
                    Arg::Double(d) => d.to_string(),
                };
                let pad = spec.trim_start_matches(['%', '-', '+', ' ', '#', '0']).split('.').next().and_then(|w| w.parse::<usize>().ok()).unwrap_or(0);
                let fill = " ".repeat(pad.saturating_sub(s.chars().count()));
                if spec.contains('-') {
                    out.push_str(&s);
                    out.push_str(&fill);
                } else {
                    out.push_str(&fill);
                    out.push_str(&s);
                }
            }
            b'd' | b'i' | b'D' => {
                let v = as_int(arg) as i64;
                let v = match length {
                    "hh" => v as i8 as i64,
                    "h" => v as i16 as i64,
                    "" if conv != b'D' => v as i32 as i64,
                    _ => v,
                };
                out.push_str(&c_format(&format!("{spec}lld"), Arg::Int(v as u64)));
            }
            b'u' | b'x' | b'X' | b'o' | b'U' | b'O' => {
                let v = as_int(arg);
                let v = match length {
                    "hh" => v as u8 as u64,
                    "h" => v as u16 as u64,
                    "" if !matches!(conv, b'U' | b'O') => v as u32 as u64,
                    _ => v,
                };
                out.push_str(&c_format(&format!("{spec}ll{}", (conv as char).to_ascii_lowercase_unless_x()), Arg::Int(v)));
            }
            b'f' | b'F' | b'e' | b'E' | b'g' | b'G' | b'a' | b'A' => {
                out.push_str(&c_format(&format!("{spec}{}", conv as char), Arg::Double(as_double(arg))));
            }
            b'c' | b'C' => {
                if let Some(c) = char::from_u32(as_int(arg) as u32) {
                    out.push(c);
                }
            }
            b's' => {
                let p = as_int(arg);
                if p != 0 {
                    out.push_str(&c_format(&format!("{spec}s"), Arg::Int(p)));
                }
            }
            b'S' => {
                let mut p = as_int(arg);
                let mut units = Vec::new();
                while p != 0 && rd16(p) != 0 {
                    units.push(rd16(p));
                    p += 2;
                }
                out.push_str(&String::from_utf16_lossy(&units));
            }
            b'p' => out.push_str(&format!("{:#x}", as_int(arg))),
            _ => out.push_str(&fmt[start..i]),
        }
    }
    out.push_str(&fmt[i..]);
    out
}

trait LowerUnlessX {
    fn to_ascii_lowercase_unless_x(self) -> char;
}
impl LowerUnlessX for char {
    fn to_ascii_lowercase_unless_x(self) -> char {
        if self == 'X' { 'X' } else { self.to_ascii_lowercase() }
    }
}

/// Format with the elements of a Swift `[any CVarArg]` (40-byte existentials).
pub fn format_cvarargs(fmt: &str, array: u64) -> String {
    let mut owned = Vec::new();
    let mut args = Vec::new();
    if array != 0 {
        let a = heap::bridge_pointer(array);
        for i in 0..rd64(a + 16) {
            let e = a + 32 + 40 * i;
            let ty = rd64(e + 24);
            args.push(cvararg(metadata::project_buffer(ty, e), ty, &mut owned));
        }
    }
    let s = format(fmt, &args);
    owned.into_iter().for_each(interop::objc_release);
    s
}

// String(format:arguments:), String(format:_:...), localizedStringWithFormat(_:_:...)
extern "C" fn body_string_format(f: &mut abi::Frame) {
    let s = format_cvarargs(&stdlib::string_to_rust(f.arg(0), f.arg(1)), f.arg(2));
    let (w0, w1) = stdlib::rust_to_string(&s);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_text_format, body_string_format);

// String(format:locale:arguments:) / String(format:locale:_:...): locale is Optional<Locale> by address
extern "C" fn body_string_format_locale(f: &mut abi::Frame) {
    let s = format_cvarargs(&stdlib::string_to_rust(f.arg(0), f.arg(1)), f.arg(3));
    let (w0, w1) = stdlib::rust_to_string(&s);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_text_format_locale, body_string_format_locale);

// ---------------------------------------------------------------- String.LocalizationValue

// `LocalizationValue` and its `StringInterpolation` share one representation:
// { key: String, arguments: NSArray? }. Interpolated values appear in the key as format
// specifiers ("%@", "%lld"), which is how string tables spell them.
fn t_localization_value() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_struct_type("Foundation", "String.LocalizationValue", &[stdlib::md_string(), metadata::any_object_metadata()]))
}
fn t_localization_interpolation() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| {
        stdlib::make_struct_type("Foundation", "String.LocalizationValue.StringInterpolation", &[stdlib::md_string(), metadata::any_object_metadata()])
    })
}
extern "C" fn ma_localization_value(_req: u64) -> metadata::MetadataResponse {
    metadata::MetadataResponse { value: t_localization_value().1, state: metadata::STATE_COMPLETE }
}
extern "C" fn ma_localization_interpolation(_req: u64) -> metadata::MetadataResponse {
    metadata::MetadataResponse { value: t_localization_interpolation().1, state: metadata::STATE_COMPLETE }
}

/// A `LocalizationValue` at `p`, as (key, arguments).
fn read_value(p: u64) -> (String, u64) {
    (stdlib::string_to_rust(rd64(p), rd64(p + 8)), rd64(p + 16))
}

fn append(p: u64, text: &str, argument: Option<u64>) {
    let (mut key, old) = read_value(p);
    key.push_str(text);
    stdlib::string_release(rd64(p), rd64(p + 8));
    let (w0, w1) = stdlib::rust_to_string(&key);
    wr64(p, w0);
    wr64(p + 8, w1);
    if let Some(a) = argument {
        // value semantics: build a new array
        let new = if old == 0 {
            unsafe { objc::msg_send(objc::class_by_name("NSArray"), "arrayWithObject:", &[a]) }
        } else {
            unsafe { objc::msg_send(old, "arrayByAddingObject:", &[a]) }
        };
        wr64(p + 16, interop::objc_retain(new));
        interop::objc_release(old);
        interop::objc_release(a);
    }
}

// LocalizationValue(stringLiteral:) (String __owned)
extern "C" fn body_value_literal(f: &mut abi::Frame) {
    wr64(f.indirect, f.arg(0));
    wr64(f.indirect + 8, f.arg(1));
    wr64(f.indirect + 16, 0);
}
crate::swift_entry!(obuntu_text_value_literal, body_value_literal);

// LocalizationValue(stringInterpolation:): takes the interpolation over
extern "C" fn body_value_interpolation(f: &mut abi::Frame) {
    metadata::vwt_init_with_take(t_localization_interpolation().1, f.indirect, f.arg(0));
}
crate::swift_entry!(obuntu_text_value_interpolation, body_value_interpolation);

extern "C" fn body_interpolation_init(f: &mut abi::Frame) {
    let (w0, w1) = stdlib::rust_to_string("");
    wr64(f.indirect, w0);
    wr64(f.indirect + 8, w1);
    wr64(f.indirect + 16, 0);
}
crate::swift_entry!(obuntu_text_interp_init, body_interpolation_init);

extern "C" fn body_interpolation_literal(f: &mut abi::Frame) {
    // `%` in literal text is not a directive
    append(f.self_, &stdlib::string_to_rust(f.arg(0), f.arg(1)).replace('%', "%%"), None);
}
crate::swift_entry!(obuntu_text_interp_literal, body_interpolation_literal);

extern "C" fn body_interpolation_string(f: &mut abi::Frame) {
    let s = stdlib::string_to_rust(f.arg(0), f.arg(1));
    append(f.self_, "%@", Some(bridge::str_new(&s, false) as u64));
}
crate::swift_entry!(obuntu_text_interp_string, body_interpolation_string);

// appendInterpolation<T: _FormatSpecifiable>(_ value: T, specifier: String)
extern "C" fn body_interpolation_specifier(f: &mut abi::Frame) {
    let (value, specifier, ty) = (f.arg(0), stdlib::string_to_rust(f.arg(1), f.arg(2)), f.arg(3));
    let mut owned = Vec::new();
    let number = match cvararg(value, ty, &mut owned) {
        Arg::Object(o) => interop::objc_retain(o),
        Arg::Double(d) => bridge::num_f64(d) as u64,
        Arg::Int(i) => {
            let sel = if ty == stdlib::md_uint() || ty == stdlib::md_uint64() { "numberWithUnsignedLongLong:" } else { "numberWithLongLong:" };
            interop::objc_retain(unsafe { objc::msg_send(objc::class_by_name("NSNumber"), sel, &[i]) })
        }
    };
    append(f.self_, &specifier, Some(number));
    owned.into_iter().for_each(interop::objc_release);
}
crate::swift_entry!(obuntu_text_interp_specifier, body_interpolation_specifier);

/// Look `key` up in a string table and substitute the arguments of `value`.
fn localize(key: &str, value: u64, table: Option<String>, bundle: u64) -> String {
    let (default, arguments) = read_value(value);
    let bundle = if bundle != 0 { bundle } else { unsafe { objc::msg_send(objc::class_by_name("NSBundle"), "mainBundle", &[]) } };
    let text = |s: &str| bridge::str_new(s, false) as u64;
    let (k, d) = (text(key), text(&default));
    let t = table.map(|t| text(&t)).unwrap_or(0);
    let found = match bundle {
        // not running from a bundle: no tables to look in
        0 => default,
        _ => overlays::nsstring_to_rust(unsafe { objc::msg_send(bundle, "localizedStringForKey:value:table:", &[k, d, t]) }),
    };
    [k, d, t].into_iter().for_each(interop::objc_release);
    let count = if arguments != 0 { unsafe { objc::msg_send(arguments, "count", &[]) } } else { 0 };
    let args: Vec<Arg> = (0..count).map(|i| Arg::Object(unsafe { objc::msg_send(arguments, "objectAtIndex:", &[i]) })).collect();
    if args.is_empty() && !found.contains("%%") {
        return found;
    }
    format(&found, &args)
}

fn opt_string(w0: u64, w1: u64) -> Option<String> {
    (w1 != 0).then(|| stdlib::string_to_rust(w0, w1))
}

fn finish_localized(f: &mut abi::Frame, s: &str, value: u64, table: (u64, u64), bundle: u64, locale: u64) {
    // initializer arguments are __owned
    metadata::vwt_destroy(t_localization_value().1, value);
    if table.1 != 0 {
        stdlib::string_release(table.0, table.1);
    }
    interop::objc_release(bundle);
    metadata::vwt_destroy(overlays::md_locale(), locale);
    let (w0, w1) = stdlib::rust_to_string(s);
    f.ret2(w0, w1);
}

// String(localized: LocalizationValue, table: String?, bundle: Bundle?, locale: Locale, comment: StaticString?)
extern "C" fn body_localized(f: &mut abi::Frame) {
    let (value, table, bundle, locale) = (f.arg(0), (f.arg(1), f.arg(2)), f.arg(3), f.arg(4));
    let s = localize(&read_value(value).0, value, opt_string(table.0, table.1), bundle);
    finish_localized(f, &s, value, table, bundle, locale);
}
crate::swift_entry!(obuntu_text_localized, body_localized);

// String(localized: StaticString, defaultValue: LocalizationValue, table:bundle:locale:comment:)
extern "C" fn body_localized_default(f: &mut abi::Frame) {
    let key = static_string(f.arg(0), f.arg(1), f.arg(2));
    let (value, table, bundle, locale) = (f.arg(3), (f.arg(4), f.arg(5)), f.arg(6), f.arg(7));
    let s = localize(&key, value, opt_string(table.0, table.1), bundle);
    finish_localized(f, &s, value, table, bundle, locale);
}
crate::swift_entry!(obuntu_text_localized_default, body_localized_default);

/// `StaticString { pointer or scalar, UTF-8 length, flags }` (flag bit 0: holds a single scalar).
fn static_string(start: u64, len: u64, flags: u64) -> String {
    if flags & 1 != 0 {
        return char::from_u32(start as u32).map(String::from).unwrap_or_default();
    }
    String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(start as *const u8, len as usize) }).into_owned()
}

pub fn resolve(name: &str) -> Option<u64> {
    let name = name.strip_prefix("_$sSS10FoundationE")?;
    Some(match name {
        "6format9argumentsS2Sh_Says7CVarArg_pGhtcfC" | "6format_S2Sh_s7CVarArg_pdtcfC" | "25localizedStringWithFormatyS2S_s7CVarArg_pdtFZ" => {
            crate::entry_addr!(obuntu_text_format)
        }
        "6format6locale9argumentsS2Sh_AA6LocaleVSghSays7CVarArg_pGhtcfC" | "6format6locale_S2Sh_AA6LocaleVSghs7CVarArg_pdtcfC" => {
            crate::entry_addr!(obuntu_text_format_locale)
        }
        "17LocalizationValueVMa" => ma_localization_value as *const () as u64,
        "17LocalizationValueVMn" => t_localization_value().0,
        "17LocalizationValueVN" => t_localization_value().1,
        "17LocalizationValueV19StringInterpolationVMa" => ma_localization_interpolation as *const () as u64,
        "17LocalizationValueV19StringInterpolationVMn" => t_localization_interpolation().0,
        "17LocalizationValueV13stringLiteralACSS_tcfC" => crate::entry_addr!(obuntu_text_value_literal),
        "17LocalizationValueV19stringInterpolationA2C06StringE0V_tcfC" => crate::entry_addr!(obuntu_text_value_interpolation),
        "17LocalizationValueV19StringInterpolationV15literalCapacity18interpolationCountAESi_SitcfC" => crate::entry_addr!(obuntu_text_interp_init),
        "17LocalizationValueV19StringInterpolationV13appendLiteralyySSF" => crate::entry_addr!(obuntu_text_interp_literal),
        "17LocalizationValueV19StringInterpolationV06appendE0yySSF" => crate::entry_addr!(obuntu_text_interp_string),
        "17LocalizationValueV19StringInterpolationV06appendE0_9specifieryx_SStAA18_FormatSpecifiableRzlF" => {
            crate::entry_addr!(obuntu_text_interp_specifier)
        }
        "9localized5table6bundle6locale7commentS2SAAE17LocalizationValueV_SSSgSo8NSBundleCSgAA6LocaleVs12StaticStringVSgtcfC" => {
            crate::entry_addr!(obuntu_text_localized)
        }
        "9localized12defaultValue5table6bundle6locale7commentSSs12StaticStringV_SSAAE012LocalizationD0VSSSgSo8NSBundleCSgAA6LocaleVAISgtcfC" => {
            crate::entry_addr!(obuntu_text_localized_default)
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directives() {
        super::super::ensure();
        let a = |v: i64| Arg::Int(v as u64);
        assert_eq!(format("%.2f%% of %5d|%-5d|%05d", &[Arg::Double(12.345), a(42), a(42), a(-42)]), "12.35% of    42|42   |-0042");
        assert_eq!(format("%2$d %1$d %x %lX", &[a(1), a(2), a(0xbeef)]), "2 1 1 2");
        assert_eq!(format("%d %lld %hhu", &[a(-1), a(-1), a(-1)]), "-1 -1 255");
        assert_eq!(format("%*d|%.*f", &[a(4), a(7), a(1), Arg::Double(2.55)]), "   7|2.5");
        let s = bridge::str_new("héllo", false) as u64;
        assert_eq!(format("<%@> %c", &[Arg::Object(s), a(65)]), "<héllo> A");
        assert_eq!(format("100%", &[]), "100%");
        assert_eq!(format("%@ %lld", &[Arg::Object(0), Arg::Object(bridge::num_f64(3.0) as u64)]), "(null) 3");
        interop::objc_release(s);
    }

    #[test]
    fn interpolation_builds_key_and_arguments() {
        super::super::ensure();
        let md = t_localization_interpolation().1;
        let mut v = [0u64; 3];
        let p = v.as_mut_ptr() as u64;
        let call = |func: u64, args: &[u64], self_: u64, out: u64| {
            let mut c = abi::SwiftCall { func, self_, indirect: out, ..Default::default() };
            c.gpr[..args.len()].copy_from_slice(args);
            abi::invoke(&mut c);
            c.ret
        };
        call(crate::entry_addr!(obuntu_text_interp_init), &[], 0, p);
        let (a, b) = stdlib::rust_to_string("Copied ");
        call(crate::entry_addr!(obuntu_text_interp_literal), &[a, b], p, 0);
        let n = 3i64;
        let (s0, s1) = stdlib::rust_to_string("%lld");
        call(crate::entry_addr!(obuntu_text_interp_specifier), &[&n as *const i64 as u64, s0, s1, stdlib::md_int(), 0], p, 0);
        let (a, b) = stdlib::rust_to_string(" of %");
        call(crate::entry_addr!(obuntu_text_interp_literal), &[a, b], p, 0);
        assert_eq!(read_value(p).0, "Copied %lld of %%");
        assert_eq!(localize("Copied %lld of %%", p, None, 0), "Copied 3 of %");
        metadata::vwt_destroy(md, p);
    }
}
