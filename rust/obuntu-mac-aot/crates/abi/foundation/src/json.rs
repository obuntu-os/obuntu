//! Foundation `NSJSONSerialization` and `NSNull`.

use crate::collections::{
    nsarray_to_vec, nsdata_from_bytes, nsdata_to_vec, nsdict_to_pairs, nsmutablearray_from_vec,
    nsmutabledict_from_pairs, nsnumber_bool, nsnumber_double, nsnumber_int, nsnumber_to_val,
    NumberVal,
};
use crate::payload::{add_class_method, alloc_with_payload, define_class, pin_immortal};
use crate::strings::{nsstring_from_str, nsstring_to_string};
use obuntu_abi_objc::runtime::{objc_opt_isKindOfClass, objc_release, ObjcClass};
use std::ffi::{c_char, c_void};
use std::sync::OnceLock;

static NS_NULL_CLS: OnceLock<usize> = OnceLock::new();
static NS_NULL_SINGLETON: OnceLock<usize> = OnceLock::new();
static NS_JSON_CLS: OnceLock<usize> = OnceLock::new();
static NS_PLIST_SER_CLS: OnceLock<usize> = OnceLock::new();

#[derive(Default)]
struct NullData;

#[derive(Default)]
struct JsonSerializationData;

#[derive(Default)]
struct PropertyListSerializationData;

pub fn ns_null_class() -> *const ObjcClass {
    NS_NULL_CLS.get().copied().unwrap_or(0) as *const ObjcClass
}

pub fn nsnull_singleton() -> *mut c_void {
    *NS_NULL_SINGLETON.get_or_init(|| {
        pin_immortal(alloc_with_payload(ns_null_class(), NullData)) as usize
    }) as *mut c_void
}

fn is_nsnull(obj: *const c_void) -> bool {
    let cls = ns_null_class();
    !obj.is_null() && !cls.is_null() && objc_opt_isKindOfClass(obj, cls)
}

extern "C" fn null_singleton(_cls: *const ObjcClass, _sel: *const c_char) -> *mut c_void {
    nsnull_singleton()
}

// --- JSON Validation & Serialization ---

fn is_valid_json_value(obj: *const c_void, depth: usize) -> bool {
    if obj.is_null() || depth > 128 {
        return false;
    }
    if is_nsnull(obj) || nsstring_to_string(obj).is_some() {
        return true;
    }
    if let Some(n) = nsnumber_to_val(obj) {
        return match n {
            NumberVal::Double(d) => d.is_finite(),
            _ => true,
        };
    }
    if let Some(items) = nsarray_to_vec(obj) {
        return items.into_iter().all(|it| is_valid_json_value(it, depth + 1));
    }
    if let Some(pairs) = nsdict_to_pairs(obj) {
        return pairs
            .into_iter()
            .all(|(k, v)| nsstring_to_string(k).is_some() && is_valid_json_value(v, depth + 1));
    }
    false
}

fn is_valid_top_level_json(obj: *const c_void) -> bool {
    if obj.is_null() {
        return false;
    }
    if nsarray_to_vec(obj).is_some() || nsdict_to_pairs(obj).is_some() {
        return is_valid_json_value(obj, 0);
    }
    false
}

fn write_json_escaped_str(out: &mut String, s: &str) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\x08' => out.push_str("\\b"),
            '\x0c' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

fn push_indent(out: &mut String, indent: usize) {
    for _ in 0..indent {
        out.push_str("  ");
    }
}

fn write_json_value(obj: *const c_void, pretty: bool, depth: usize, out: &mut String) -> bool {
    if obj.is_null() || depth > 128 {
        return false;
    }
    if is_nsnull(obj) {
        out.push_str("null");
        return true;
    }
    if let Some(s) = nsstring_to_string(obj) {
        write_json_escaped_str(out, &s);
        return true;
    }
    if let Some(n) = nsnumber_to_val(obj) {
        match n {
            NumberVal::Int(v) => out.push_str(&v.to_string()),
            NumberVal::UInt(v) => out.push_str(&v.to_string()),
            NumberVal::Double(d) => {
                if !d.is_finite() {
                    return false;
                }
                out.push_str(&d.to_string());
            }
            NumberVal::Bool(b) => out.push_str(if b { "true" } else { "false" }),
        }
        return true;
    }
    if let Some(items) = nsarray_to_vec(obj) {
        out.push('[');
        if !items.is_empty() {
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                if pretty {
                    out.push('\n');
                    push_indent(out, depth + 1);
                }
                if !write_json_value(*item, pretty, depth + 1, out) {
                    return false;
                }
            }
            if pretty {
                out.push('\n');
                push_indent(out, depth);
            }
        }
        out.push(']');
        return true;
    }
    if let Some(pairs) = nsdict_to_pairs(obj) {
        out.push('{');
        if !pairs.is_empty() {
            for (i, (k, v)) in pairs.iter().enumerate() {
                let Some(key_str) = nsstring_to_string(*k) else { return false };
                if i > 0 {
                    out.push(',');
                }
                if pretty {
                    out.push('\n');
                    push_indent(out, depth + 1);
                }
                write_json_escaped_str(out, &key_str);
                out.push_str(if pretty { " : " } else { ":" });
                if !write_json_value(*v, pretty, depth + 1, out) {
                    return false;
                }
            }
            if pretty {
                out.push('\n');
                push_indent(out, depth);
            }
        }
        out.push('}');
        return true;
    }
    false
}

pub(crate) fn serialize_objc_to_json_bytes(obj: *const c_void, pretty: bool) -> Option<Vec<u8>> {
    if !is_valid_top_level_json(obj) {
        return None;
    }
    let mut out = String::new();
    if write_json_value(obj, pretty, 0, &mut out) {
        Some(out.into_bytes())
    } else {
        None
    }
}

// --- JSON Parser (RFC 8259) ---

struct JsonParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> JsonParser<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() {
            match self.bytes[self.pos] {
                b' ' | b'\t' | b'\r' | b'\n' => self.pos += 1,
                _ => break,
            }
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn parse_value(&mut self, depth: usize) -> Result<*mut c_void, &'static str> {
        if depth > 128 {
            return Err("JSON nesting depth exceeded");
        }
        self.skip_ws();
        match self.peek().ok_or("Unexpected end of JSON")? {
            b'{' => self.parse_object(depth),
            b'[' => self.parse_array(depth),
            b'"' => self.parse_string().map(|s| nsstring_from_str(&s)),
            b't' => self.consume_literal(b"true").map(|_| nsnumber_bool(true)),
            b'f' => self.consume_literal(b"false").map(|_| nsnumber_bool(false)),
            b'n' => self.consume_literal(b"null").map(|_| nsnull_singleton()),
            b'-' | b'0'..=b'9' => self.parse_number(),
            _ => Err("Unexpected token in JSON"),
        }
    }

    fn consume_literal(&mut self, lit: &[u8]) -> Result<(), &'static str> {
        if self.bytes[self.pos..].starts_with(lit) {
            self.pos += lit.len();
            Ok(())
        } else {
            Err("Invalid JSON literal")
        }
    }

    fn parse_hex4(&mut self) -> Result<u16, &'static str> {
        if self.pos + 4 > self.bytes.len() {
            return Err("Truncated \\u escape");
        }
        let s = std::str::from_utf8(&self.bytes[self.pos..self.pos + 4]).map_err(|_| "Invalid hex")?;
        let val = u16::from_str_radix(s, 16).map_err(|_| "Invalid hex digit")?;
        self.pos += 4;
        Ok(val)
    }

    fn parse_string(&mut self) -> Result<String, &'static str> {
        if self.peek() != Some(b'"') {
            return Err("Expected '\"'");
        }
        self.pos += 1;
        let mut out = String::new();
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            self.pos += 1;
            match b {
                b'"' => return Ok(out),
                b'\\' => {
                    if self.pos >= self.bytes.len() {
                        return Err("Unterminated escape");
                    }
                    let esc = self.bytes[self.pos];
                    self.pos += 1;
                    match esc {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\x08'),
                        b'f' => out.push('\x0c'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let hi = self.parse_hex4()?;
                            if (0xD800..=0xDBFF).contains(&hi)
                                && self.bytes[self.pos..].starts_with(b"\\u")
                            {
                                self.pos += 2;
                                let lo = self.parse_hex4()?;
                                if (0xDC00..=0xDFFF).contains(&lo) {
                                    let cp = 0x10000
                                        + (((hi as u32 - 0xD800) << 10) | (lo as u32 - 0xDC00));
                                    out.push(char::from_u32(cp).unwrap_or('\u{FFFD}'));
                                } else {
                                    out.push('\u{FFFD}');
                                }
                            } else {
                                out.push(char::from_u32(hi as u32).unwrap_or('\u{FFFD}'));
                            }
                        }
                        _ => return Err("Invalid escape sequence"),
                    }
                }
                0x00..=0x1F => return Err("Unescaped control character in JSON string"),
                _ => {
                    // Decode UTF-8 sequence starting at self.pos - 1
                    let start = self.pos - 1;
                    let s = std::str::from_utf8(&self.bytes[start..])
                        .or_else(|e| std::str::from_utf8(&self.bytes[start..start + e.valid_up_to()]))
                        .map_err(|_| "Invalid UTF-8 in JSON string")?;
                    let ch = s.chars().next().ok_or("Invalid UTF-8")?;
                    out.push(ch);
                    self.pos = start + ch.len_utf8();
                }
            }
        }
        Err("Unterminated JSON string")
    }

    fn parse_number(&mut self) -> Result<*mut c_void, &'static str> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        let mut is_float = false;
        let digits_start = self.pos;
        while let Some(b'0'..=b'9') = self.peek() {
            self.pos += 1;
        }
        if self.pos == digits_start {
            return Err("Invalid JSON number");
        }
        if self.peek() == Some(b'.') {
            is_float = true;
            self.pos += 1;
            let frac_start = self.pos;
            while let Some(b'0'..=b'9') = self.peek() {
                self.pos += 1;
            }
            if self.pos == frac_start {
                return Err("Invalid JSON fractional number");
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            is_float = true;
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            let exp_start = self.pos;
            while let Some(b'0'..=b'9') = self.peek() {
                self.pos += 1;
            }
            if self.pos == exp_start {
                return Err("Invalid JSON exponent");
            }
        }
        let slice = std::str::from_utf8(&self.bytes[start..self.pos]).map_err(|_| "Invalid number")?;
        if !is_float {
            if let Ok(i) = slice.parse::<i64>() {
                return Ok(nsnumber_int(i));
            }
        }
        let f = slice.parse::<f64>().map_err(|_| "Invalid float")?;
        if !f.is_finite() {
            return Err("Non-finite float");
        }
        Ok(nsnumber_double(f))
    }

    fn parse_array(&mut self, depth: usize) -> Result<*mut c_void, &'static str> {
        self.pos += 1; // '['
        let mut items: Vec<*mut c_void> = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(nsmutablearray_from_vec(items));
        }
        loop {
            match self.parse_value(depth + 1) {
                Ok(v) => items.push(v),
                Err(e) => {
                    for p in items { objc_release(p); }
                    return Err(e);
                }
            }
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    let arr = nsmutablearray_from_vec(items.clone());
                    for p in items { objc_release(p); }
                    return Ok(arr);
                }
                _ => {
                    for p in items { objc_release(p); }
                    return Err("Expected ',' or ']' in JSON array");
                }
            }
        }
    }

    fn parse_object(&mut self, depth: usize) -> Result<*mut c_void, &'static str> {
        self.pos += 1; // '{'
        let mut pairs: Vec<(*mut c_void, *mut c_void)> = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(nsmutabledict_from_pairs(pairs));
        }
        loop {
            self.skip_ws();
            let key_str = match self.parse_string() {
                Ok(s) => s,
                Err(e) => {
                    for (k, v) in pairs { objc_release(k); objc_release(v); }
                    return Err(e);
                }
            };
            self.skip_ws();
            if self.peek() != Some(b':') {
                for (k, v) in pairs { objc_release(k); objc_release(v); }
                return Err("Expected ':' in JSON object");
            }
            self.pos += 1;
            let val = match self.parse_value(depth + 1) {
                Ok(v) => v,
                Err(e) => {
                    for (k, v) in pairs { objc_release(k); objc_release(v); }
                    return Err(e);
                }
            };
            pairs.push((nsstring_from_str(&key_str), val));
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    let dict = nsmutabledict_from_pairs(pairs.clone());
                    for (k, v) in pairs { objc_release(k); objc_release(v); }
                    return Ok(dict);
                }
                _ => {
                    for (k, v) in pairs { objc_release(k); objc_release(v); }
                    return Err("Expected ',' or '}' in JSON object");
                }
            }
        }
    }
}

extern "C" fn json_is_valid(_cls: *const ObjcClass, _sel: *const c_char, obj: *const c_void) -> bool {
    is_valid_top_level_json(obj)
}

extern "C" fn json_data_with_obj(
    _cls: *const ObjcClass,
    _sel: *const c_char,
    obj: *const c_void,
    opts: usize,
    err_out: *mut *mut c_void,
) -> *mut c_void {
    if !err_out.is_null() {
        unsafe { *err_out = std::ptr::null_mut(); }
    }
    let pretty = (opts & 1) != 0;
    let allow_fragments = (opts & (1 << 2)) != 0;
    let bytes = if allow_fragments && !is_valid_top_level_json(obj) {
        let mut out = String::new();
        if write_json_value(obj, pretty, 0, &mut out) {
            Some(out.into_bytes())
        } else {
            None
        }
    } else {
        serialize_objc_to_json_bytes(obj, pretty)
    };
    match bytes {
        Some(b) => nsdata_from_bytes(&b),
        None => {
            if !err_out.is_null() {
                unsafe {
                    *err_out = crate::extras::nserror_new("NSCocoaErrorDomain", 3840, "Invalid JSON object");
                }
            }
            std::ptr::null_mut()
        }
    }
}

extern "C" fn json_obj_with_data(
    _cls: *const ObjcClass,
    _sel: *const c_char,
    data: *const c_void,
    _opts: usize,
    err_out: *mut *mut c_void,
) -> *mut c_void {
    if !err_out.is_null() {
        unsafe { *err_out = std::ptr::null_mut(); }
    }
    let Some(bytes) = nsdata_to_vec(data) else {
        if !err_out.is_null() {
            unsafe {
                *err_out = crate::extras::nserror_new("NSCocoaErrorDomain", 3840, "No JSON data");
            }
        }
        return std::ptr::null_mut();
    };
    let mut parser = JsonParser::new(&bytes);
    match parser.parse_value(0) {
        Ok(val) => {
            parser.skip_ws();
            if parser.pos != parser.bytes.len() {
                objc_release(val);
                if !err_out.is_null() {
                    unsafe {
                        *err_out = crate::extras::nserror_new(
                            "NSCocoaErrorDomain",
                            3840,
                            "Trailing characters after JSON value",
                        );
                    }
                }
                return std::ptr::null_mut();
            }
            val
        }
        Err(msg) => {
            if !err_out.is_null() {
                unsafe {
                    *err_out = crate::extras::nserror_new("NSCocoaErrorDomain", 3840, msg);
                }
            }
            std::ptr::null_mut()
        }
    }
}

extern "C" fn plist_from_data(
    _cls: *const ObjcClass,
    _sel: *const c_char,
    data: *const c_void,
    _opts: usize,
    fmt_out: *mut usize,
    err_out: *mut *mut c_void,
) -> *mut c_void {
    if !err_out.is_null() {
        unsafe { *err_out = std::ptr::null_mut(); }
    }
    let Some(bytes) = nsdata_to_vec(data) else {
        if !err_out.is_null() {
            unsafe { *err_out = crate::extras::nserror_new("NSCocoaErrorDomain", 3840, "No plist data"); }
        }
        return std::ptr::null_mut();
    };
    if !fmt_out.is_null() {
        unsafe { *fmt_out = if bytes.starts_with(b"bplist00") { 200 } else { 100 }; }
    }
    match obuntu_macho::plist::parse_plist(&bytes) {
        Ok(val) => crate::collections::plist_value_to_objc(&val),
        Err(e) => {
            if !err_out.is_null() {
                unsafe {
                    *err_out = crate::extras::nserror_new("NSCocoaErrorDomain", 3840, &format!("{e}"));
                }
            }
            std::ptr::null_mut()
        }
    }
}

pub fn register_json_classes() {
    let null_cls = define_class::<NullData>("NSNull", std::ptr::null());
    add_class_method(null_cls, "null", null_singleton as *const c_void);
    let _ = NS_NULL_CLS.set(null_cls as usize);

    let json = define_class::<JsonSerializationData>("NSJSONSerialization", std::ptr::null());
    add_class_method(json, "isValidJSONObject:", json_is_valid as *const c_void);
    add_class_method(json, "dataWithJSONObject:options:error:", json_data_with_obj as *const c_void);
    add_class_method(json, "JSONObjectWithData:options:error:", json_obj_with_data as *const c_void);
    let _ = NS_JSON_CLS.set(json as usize);

    let plist_ser = define_class::<PropertyListSerializationData>("NSPropertyListSerialization", std::ptr::null());
    add_class_method(plist_ser, "propertyListWithData:options:format:error:", plist_from_data as *const c_void);
    let _ = NS_PLIST_SER_CLS.set(plist_ser as usize);
}
