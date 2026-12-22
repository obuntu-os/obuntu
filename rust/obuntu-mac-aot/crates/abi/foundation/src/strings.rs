//! Foundation `NSString` and `NSMutableString` Objective-C classes.

use crate::payload::{add_class_method, add_method, alloc_with_payload, define_class, payload_init_if_null, payload_ref};
use obuntu_abi_objc::runtime::{objc_opt_isKindOfClass, objc_release, ObjcClass};
use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr, CString};
use std::hash::{Hash, Hasher};
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, OnceLock};

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NSRange {
    pub location: usize,
    pub length: usize,
}

/// Apple 64-bit `NSNotFound` (`NSIntegerMax`).
pub const NS_NOT_FOUND: usize = isize::MAX as usize;

pub const NS_UTF8_STRING_ENCODING: usize = 4;
pub const NS_UTF16_STRING_ENCODING: usize = 10;
pub const NS_UTF16_BIG_ENDIAN_STRING_ENCODING: usize = 0x9000_0100;
pub const NS_UTF16_LITTLE_ENDIAN_STRING_ENCODING: usize = 0x9400_0100;
pub const NS_UTF32_STRING_ENCODING: usize = 0x8c00_0100;
pub const NS_UTF32_BIG_ENDIAN_STRING_ENCODING: usize = 0x9800_0100;
pub const NS_UTF32_LITTLE_ENDIAN_STRING_ENCODING: usize = 0x9c00_0100;

fn encode_char_bytes(ch: char, enc: usize, out: &mut Vec<u8>) {
    match enc {
        NS_UTF32_STRING_ENCODING | NS_UTF32_LITTLE_ENDIAN_STRING_ENCODING => {
            out.extend_from_slice(&(ch as u32).to_le_bytes());
        }
        NS_UTF32_BIG_ENDIAN_STRING_ENCODING => {
            out.extend_from_slice(&(ch as u32).to_be_bytes());
        }
        NS_UTF16_STRING_ENCODING | NS_UTF16_LITTLE_ENDIAN_STRING_ENCODING => {
            let mut buf = [0u16; 2];
            for u in ch.encode_utf16(&mut buf) {
                out.extend_from_slice(&u.to_le_bytes());
            }
        }
        NS_UTF16_BIG_ENDIAN_STRING_ENCODING => {
            let mut buf = [0u16; 2];
            for u in ch.encode_utf16(&mut buf) {
                out.extend_from_slice(&u.to_be_bytes());
            }
        }
        _ => {
            let mut buf = [0u8; 4];
            out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
        }
    }
}

fn encode_string_bytes(s: &str, enc: usize) -> Vec<u8> {
    match enc {
        NS_UTF32_STRING_ENCODING | NS_UTF32_LITTLE_ENDIAN_STRING_ENCODING => {
            let mut out = Vec::with_capacity(s.chars().count() * 4);
            for ch in s.chars() {
                out.extend_from_slice(&(ch as u32).to_le_bytes());
            }
            out
        }
        NS_UTF32_BIG_ENDIAN_STRING_ENCODING => {
            let mut out = Vec::with_capacity(s.chars().count() * 4);
            for ch in s.chars() {
                out.extend_from_slice(&(ch as u32).to_be_bytes());
            }
            out
        }
        NS_UTF16_STRING_ENCODING | NS_UTF16_LITTLE_ENDIAN_STRING_ENCODING => {
            let mut out = Vec::with_capacity(s.len() * 2);
            for u in s.encode_utf16() {
                out.extend_from_slice(&u.to_le_bytes());
            }
            out
        }
        NS_UTF16_BIG_ENDIAN_STRING_ENCODING => {
            let mut out = Vec::with_capacity(s.len() * 2);
            for u in s.encode_utf16() {
                out.extend_from_slice(&u.to_be_bytes());
            }
            out
        }
        _ => s.as_bytes().to_vec(),
    }
}

fn decode_utf32_le(slice: &[u8]) -> String {
    slice
        .chunks_exact(4)
        .map(|c| char::from_u32(u32::from_le_bytes([c[0], c[1], c[2], c[3]])).unwrap_or('\u{FFFD}'))
        .collect()
}

fn decode_utf32_be(slice: &[u8]) -> String {
    slice
        .chunks_exact(4)
        .map(|c| char::from_u32(u32::from_be_bytes([c[0], c[1], c[2], c[3]])).unwrap_or('\u{FFFD}'))
        .collect()
}

fn decode_utf16_le(slice: &[u8]) -> String {
    let u16s: Vec<u16> = slice.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    String::from_utf16_lossy(&u16s)
}

fn decode_utf16_be(slice: &[u8]) -> String {
    let u16s: Vec<u16> = slice.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
    String::from_utf16_lossy(&u16s)
}

fn decode_string_bytes(slice: &[u8], enc: usize) -> String {
    match enc {
        NS_UTF32_STRING_ENCODING => {
            if slice.starts_with(&[0x00, 0x00, 0xFE, 0xFF]) {
                decode_utf32_be(&slice[4..])
            } else if slice.starts_with(&[0xFF, 0xFE, 0x00, 0x00]) {
                decode_utf32_le(&slice[4..])
            } else {
                decode_utf32_le(slice)
            }
        }
        NS_UTF32_LITTLE_ENDIAN_STRING_ENCODING => decode_utf32_le(slice),
        NS_UTF32_BIG_ENDIAN_STRING_ENCODING => decode_utf32_be(slice),
        NS_UTF16_STRING_ENCODING => {
            if slice.starts_with(&[0xFE, 0xFF]) {
                decode_utf16_be(&slice[2..])
            } else if slice.starts_with(&[0xFF, 0xFE]) {
                decode_utf16_le(&slice[2..])
            } else {
                decode_utf16_le(slice)
            }
        }
        NS_UTF16_LITTLE_ENDIAN_STRING_ENCODING => decode_utf16_le(slice),
        NS_UTF16_BIG_ENDIAN_STRING_ENCODING => decode_utf16_be(slice),
        _ => String::from_utf8_lossy(slice).into_owned(),
    }
}

fn encoded_byte_length(s: &str, enc: usize) -> usize {
    match enc {
        NS_UTF32_STRING_ENCODING
        | NS_UTF32_BIG_ENDIAN_STRING_ENCODING
        | NS_UTF32_LITTLE_ENDIAN_STRING_ENCODING => s.chars().count() * 4,
        NS_UTF16_STRING_ENCODING
        | NS_UTF16_BIG_ENDIAN_STRING_ENCODING
        | NS_UTF16_LITTLE_ENDIAN_STRING_ENCODING => s.encode_utf16().count() * 2,
        _ => s.len(),
    }
}

fn max_encoded_byte_length(s: &str, enc: usize) -> usize {
    let utf16_len = s.encode_utf16().count();
    match enc {
        NS_UTF32_STRING_ENCODING
        | NS_UTF32_BIG_ENDIAN_STRING_ENCODING
        | NS_UTF32_LITTLE_ENDIAN_STRING_ENCODING => utf16_len * 4,
        NS_UTF16_STRING_ENCODING
        | NS_UTF16_BIG_ENDIAN_STRING_ENCODING
        | NS_UTF16_LITTLE_ENDIAN_STRING_ENCODING => utf16_len * 2,
        _ => utf16_len.saturating_mul(3).max(s.len()),
    }
}

#[derive(Default)]
pub struct StringPayload {
    pub text: String,
    pub cstr_cache: Option<CString>,
    pub enc_cache: HashMap<usize, Vec<u8>>,
}

impl StringPayload {
    fn new(s: String) -> Mutex<Self> {
        let cstr_cache = CString::new(s.as_str()).ok();
        Mutex::new(Self { text: s, cstr_cache, enc_cache: HashMap::new() })
    }

    fn as_cstr_ptr(&mut self) -> *const c_char {
        if self.cstr_cache.is_none() {
            let clean = self.text.replace('\0', "");
            self.cstr_cache = Some(CString::new(clean).unwrap_or_else(|_| CString::new("").unwrap()));
        }
        self.cstr_cache.as_ref().unwrap().as_ptr()
    }

    fn as_encoded_cstr_ptr(&mut self, enc: usize) -> *const c_char {
        match enc {
            NS_UTF32_STRING_ENCODING
            | NS_UTF32_BIG_ENDIAN_STRING_ENCODING
            | NS_UTF32_LITTLE_ENDIAN_STRING_ENCODING
            | NS_UTF16_STRING_ENCODING
            | NS_UTF16_BIG_ENDIAN_STRING_ENCODING
            | NS_UTF16_LITTLE_ENDIAN_STRING_ENCODING => {
                let text = &self.text;
                let buf = self.enc_cache.entry(enc).or_insert_with(|| {
                    let mut v = encode_string_bytes(text, enc);
                    let nul_bytes = if matches!(
                        enc,
                        NS_UTF32_STRING_ENCODING
                            | NS_UTF32_BIG_ENDIAN_STRING_ENCODING
                            | NS_UTF32_LITTLE_ENDIAN_STRING_ENCODING
                    ) {
                        4
                    } else {
                        2
                    };
                    v.resize(v.len() + nul_bytes, 0);
                    v
                });
                buf.as_ptr() as *const c_char
            }
            _ => self.as_cstr_ptr(),
        }
    }
}

static NS_STRING_CLS: OnceLock<usize> = OnceLock::new();
static NS_MUTABLE_STRING_CLS: OnceLock<usize> = OnceLock::new();

pub fn ns_string_class() -> *const ObjcClass {
    *NS_STRING_CLS.get().expect("init_foundation_classes not called") as *const ObjcClass
}

pub fn ns_mutable_string_class() -> *const ObjcClass {
    *NS_MUTABLE_STRING_CLS.get().expect("init_foundation_classes not called") as *const ObjcClass
}

pub fn nsstring_from_str(s: &str) -> *mut c_void {
    alloc_with_payload(ns_string_class(), StringPayload::new(s.to_owned()))
}

pub fn nsmutablestring_from_str(s: &str) -> *mut c_void {
    alloc_with_payload(ns_mutable_string_class(), StringPayload::new(s.to_owned()))
}

#[inline]
fn macho_cfstring_raw(obj: *const c_void) -> Option<(*const c_char, usize)> {
    let addr = obj as usize;
    if addr < 0x1000 || (addr & 7) != 0 {
        return None;
    }
    let flags = unsafe { *((addr + 8) as *const u64) };
    if (flags & 0xffff_ff00) == 0x700 {
        let data = unsafe { *((addr + 16) as *const *const c_char) };
        let len = unsafe { *((addr + 24) as *const usize) };
        if !data.is_null() && len <= 1_000_000 {
            return Some((data, len));
        }
    }
    None
}

pub fn nsstring_to_string(obj: *const c_void) -> Option<String> {
    if obj.is_null() {
        return None;
    }
    let addr = obj as usize;
    if addr >= 0x1000 && (addr & 7) == 0 && unsafe { *(obj as *const u64) } == 0x4346_4f42_4a30_3031 {
        let cptr = obuntu_abi_darwin::sysctl::cf_string_get_cstr_ptr(obj, 0x0800_0100);
        if !cptr.is_null() {
            return Some(unsafe { CStr::from_ptr(cptr).to_string_lossy().into_owned() });
        }
        return Some(String::new());
    }
    if let Some((ptr, len)) = macho_cfstring_raw(obj) {
        let slice = unsafe { std::slice::from_raw_parts(ptr as *const u8, len) };
        return Some(String::from_utf8_lossy(slice).into_owned());
    }
    let cls = NS_STRING_CLS.get().copied().unwrap_or(0) as *const ObjcClass;
    if cls.is_null() || !objc_opt_isKindOfClass(obj, cls) {
        return None;
    }
    let m = unsafe { payload_ref::<Mutex<StringPayload>>(obj) }?;
    Some(m.lock().unwrap().text.clone())
}

extern "C" fn str_cls_empty(cls: *const ObjcClass, _sel: *const c_char) -> *mut c_void {
    alloc_with_payload(cls, StringPayload::new(String::new()))
}

extern "C" fn str_cls_with_utf8(cls: *const ObjcClass, _sel: *const c_char, cstr: *const c_char) -> *mut c_void {
    let s = if cstr.is_null() {
        String::new()
    } else {
        unsafe { CStr::from_ptr(cstr).to_string_lossy().into_owned() }
    };
    alloc_with_payload(cls, StringPayload::new(s))
}

extern "C" fn str_cls_with_string(cls: *const ObjcClass, _sel: *const c_char, other: *const c_void) -> *mut c_void {
    let s = nsstring_to_string(other).unwrap_or_default();
    alloc_with_payload(cls, StringPayload::new(s))
}

extern "C" fn str_cls_with_capacity(cls: *const ObjcClass, _sel: *const c_char, cap: usize) -> *mut c_void {
    alloc_with_payload(
        cls,
        Mutex::new(StringPayload { text: String::with_capacity(cap), cstr_cache: None, enc_cache: HashMap::new() }),
    )
}

extern "C" fn str_init(obj: *mut c_void, _sel: *const c_char) -> *mut c_void {
    let _ = unsafe { payload_init_if_null::<Mutex<StringPayload>>(obj) };
    obj
}

extern "C" fn str_init_with_utf8(obj: *mut c_void, _sel: *const c_char, cstr: *const c_char) -> *mut c_void {
    let s = if cstr.is_null() {
        String::new()
    } else {
        unsafe { CStr::from_ptr(cstr).to_string_lossy().into_owned() }
    };
    if let Some(m) = unsafe { payload_init_if_null::<Mutex<StringPayload>>(obj) } {
        let mut g = m.lock().unwrap();
        g.text = s;
        g.cstr_cache = None;
        g.enc_cache.clear();
    }
    obj
}

extern "C" fn str_utf8_string(obj: *mut c_void, _sel: *const c_char) -> *const c_char {
    let cf_ptr = obuntu_abi_darwin::sysctl::cf_string_get_cstr_ptr(obj, 0);
    if !cf_ptr.is_null() {
        return cf_ptr;
    }
    if let Some((ptr, _)) = macho_cfstring_raw(obj) {
        return ptr;
    }
    let Some(m) = (unsafe { payload_ref::<Mutex<StringPayload>>(obj) }) else {
        return b"\0".as_ptr() as *const c_char;
    };
    let mut g = m.lock().unwrap();
    g.as_cstr_ptr()
}

extern "C" fn str_cstr_using_enc(obj: *mut c_void, sel: *const c_char, enc: usize) -> *const c_char {
    if matches!(
        enc,
        NS_UTF32_STRING_ENCODING
            | NS_UTF32_BIG_ENDIAN_STRING_ENCODING
            | NS_UTF32_LITTLE_ENDIAN_STRING_ENCODING
            | NS_UTF16_STRING_ENCODING
            | NS_UTF16_BIG_ENDIAN_STRING_ENCODING
            | NS_UTF16_LITTLE_ENDIAN_STRING_ENCODING
    ) {
        if let Some(m) = unsafe { payload_ref::<Mutex<StringPayload>>(obj) } {
            return m.lock().unwrap().as_encoded_cstr_ptr(enc);
        }
    }
    str_utf8_string(obj, sel)
}

extern "C" fn str_cls_with_cstr_enc(cls: *const ObjcClass, sel: *const c_char, cstr: *const c_char, _enc: usize) -> *mut c_void {
    str_cls_with_utf8(cls, sel, cstr)
}

pub(crate) fn format_nsstring(fmt: *const c_void, args: &[usize]) -> String {
    let f = nsstring_to_string(fmt).unwrap_or_default();
    let mut out = String::new();
    let mut chars = f.chars().peekable();
    let mut idx = 0usize;
    while let Some(ch) = chars.next() {
        if ch != '%' {
            out.push(ch);
            continue;
        }
        if chars.peek() == Some(&'%') {
            chars.next();
            out.push('%');
            continue;
        }
        // Parse optional flags, width, precision, and length modifiers (e.g. %02d, %ld, %zu)
        let mut zero_pad = false;
        while let Some(&c) = chars.peek() {
            if matches!(c, '-' | '+' | ' ' | '#' | '0') {
                if c == '0' { zero_pad = true; }
                chars.next();
            } else {
                break;
            }
        }
        let mut width: usize = 0;
        while let Some(&c) = chars.peek() {
            if c.is_ascii_digit() {
                width = width.saturating_mul(10).saturating_add((c as u8 - b'0') as usize);
                chars.next();
            } else {
                break;
            }
        }
        if chars.peek() == Some(&'.') {
            chars.next();
            while let Some(&c) = chars.peek() {
                if c.is_ascii_digit() { chars.next(); } else { break; }
            }
        }
        let mut is_long = false;
        while let Some(&c) = chars.peek() {
            if matches!(c, 'l' | 'h' | 'z' | 'j' | 't') {
                if matches!(c, 'l' | 'z' | 'j' | 't') { is_long = true; }
                chars.next();
            } else {
                break;
            }
        }
        let Some(spec) = chars.next() else {
            out.push('%');
            break;
        };
        let push_padded = |dst: &mut String, s: &str| {
            if width > s.len() {
                let pad_ch = if zero_pad { '0' } else { ' ' };
                for _ in 0..(width - s.len()) {
                    dst.push(pad_ch);
                }
            }
            dst.push_str(s);
        };
        match spec {
            '@' => {
                let a = args.get(idx).copied().unwrap_or(0) as *const c_void;
                idx += 1;
                if a.is_null() {
                    out.push_str("(null)");
                } else if let Some(s) = nsstring_to_string(a) {
                    out.push_str(&s);
                } else if let Some(p) = crate::url_date::nsurl_to_path(a) {
                    out.push_str(&p);
                } else if obuntu_abi_objc::runtime::is_objc_instance(a) {
                    let desc = obuntu_abi_objc::runtime::objc_msgSend(
                        a as *mut c_void,
                        obuntu_abi_objc::selector::intern_sel("description"),
                        0,
                        0,
                        0,
                        0,
                    );
                    if let Some(s) = nsstring_to_string(desc) {
                        out.push_str(&s);
                        if desc != a as *mut c_void {
                            objc_release(desc);
                        }
                    } else {
                        out.push_str(&format!("<{:p}>", a));
                    }
                } else {
                    out.push_str(&format!("<{:p}>", a));
                }
            }
            's' => {
                let p = args.get(idx).copied().unwrap_or(0) as *const c_char;
                idx += 1;
                if (p as usize) >= 0x1000 {
                    out.push_str(&unsafe { CStr::from_ptr(p).to_string_lossy() });
                } else {
                    out.push_str("(null)");
                }
            }
            'd' | 'i' => {
                let raw = args.get(idx).copied().unwrap_or(0);
                idx += 1;
                let s = if is_long { (raw as isize).to_string() } else { (raw as i32).to_string() };
                push_padded(&mut out, &s);
            }
            'u' => {
                let raw = args.get(idx).copied().unwrap_or(0);
                idx += 1;
                let s = if is_long { raw.to_string() } else { (raw as u32).to_string() };
                push_padded(&mut out, &s);
            }
            'x' => {
                let raw = args.get(idx).copied().unwrap_or(0);
                idx += 1;
                let s = if is_long { format!("{raw:x}") } else { format!("{:x}", raw as u32) };
                push_padded(&mut out, &s);
            }
            'X' => {
                let raw = args.get(idx).copied().unwrap_or(0);
                idx += 1;
                let s = if is_long { format!("{raw:X}") } else { format!("{:X}", raw as u32) };
                push_padded(&mut out, &s);
            }
            'p' => {
                let raw = args.get(idx).copied().unwrap_or(0);
                idx += 1;
                out.push_str(&format!("0x{raw:x}"));
            }
            'c' => {
                let raw = args.get(idx).copied().unwrap_or(0) as u32;
                idx += 1;
                if let Some(c) = char::from_u32(raw) {
                    out.push(c);
                }
            }
            _ => {
                out.push('%');
                out.push(spec);
            }
        }
    }
    out
}

/// Builds a string for `+stringWithFormat:` (receiver is the class, so
/// `[NSMutableString stringWithFormat:]` is mutable) or `-initWithFormat:` (receiver is
/// the freshly allocated instance, which takes the contents).
fn string_for_receiver(recv: *const ObjcClass, payload: std::sync::Mutex<StringPayload>) -> *mut c_void {
    if obuntu_abi_objc::runtime::is_known_objc_class(recv as usize) {
        alloc_with_payload(recv, payload)
    } else if crate::payload::set_payload(recv as *mut c_void, payload) {
        recv as *mut c_void
    } else {
        std::ptr::null_mut()
    }
}

extern "C" fn str_cls_with_format(cls: *const ObjcClass, _sel: *const c_char, fmt: *const c_void, a0: usize, a1: usize, a2: usize) -> *mut c_void {
    string_for_receiver(cls, StringPayload::new(format_nsstring(fmt, &[a0, a1, a2])))
}

fn count_format_specs(fmt: &str) -> usize {
    let mut count = 0usize;
    let mut chars = fmt.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '%' {
            continue;
        }
        if chars.peek() == Some(&'%') {
            chars.next();
            continue;
        }
        while let Some(&p) = chars.peek() {
            if matches!(p, '-' | '+' | ' ' | '#' | '0'..='9' | '.' | '*' | 'l' | 'h' | 'z' | 't' | 'j') {
                if p == '*' {
                    count += 1;
                }
                chars.next();
            } else {
                break;
            }
        }
        if chars.next().is_some() {
            count += 1;
        }
    }
    count
}

#[cfg(target_arch = "x86_64")]
#[repr(C)]
struct SysVVaList {
    gp_offset: u32,
    fp_offset: u32,
    overflow_arg_area: *const usize,
    reg_save_area: *const u8,
}

fn extract_va_list_args(fmt_str: &str, va: *const c_void) -> Vec<usize> {
    let need = count_format_specs(fmt_str).min(8);
    if need == 0 || (va as usize) < 0x1000 || (va as usize) >= 0x0000_8000_0000_0000 {
        return Vec::new();
    }
    #[cfg(target_arch = "x86_64")]
    {
        let mut out = Vec::with_capacity(need);
        let vl = unsafe { &*(va as *const SysVVaList) };
        let mut gp_off = vl.gp_offset;
        let mut overflow = vl.overflow_arg_area;
        for _ in 0..need {
            if gp_off <= 40 && (vl.reg_save_area as usize) >= 0x1000 {
                let val = unsafe { *(vl.reg_save_area.add(gp_off as usize) as *const usize) };
                out.push(val);
                gp_off += 8;
            } else if (overflow as usize) >= 0x1000 {
                let val = unsafe { *overflow };
                out.push(val);
                overflow = unsafe { overflow.add(1) };
            } else {
                break;
            }
        }
        out
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        let _ = va;
        Vec::new()
    }
}

extern "C" fn str_init_with_format_args(
    _obj: *mut c_void,
    _sel: *const c_char,
    fmt: *const c_void,
    va: *const c_void,
) -> *mut c_void {
    let Some(fmt_str) = nsstring_to_string(fmt) else {
        return nsstring_from_str("");
    };
    let args = extract_va_list_args(&fmt_str, va);
    nsstring_from_str(&format_nsstring(fmt, &args))
}

extern "C" fn str_data_using_encoding_lossy(
    obj: *const c_void,
    _sel: *const c_char,
    enc: usize,
    _lossy: bool,
) -> *mut c_void {
    let Some(s) = nsstring_to_string(obj) else {
        return std::ptr::null_mut();
    };
    let bytes = encode_string_bytes(&s, enc);
    crate::collections::nsdata_from_bytes(&bytes)
}

extern "C" fn str_data_using_encoding(obj: *const c_void, sel: *const c_char, enc: usize) -> *mut c_void {
    str_data_using_encoding_lossy(obj, sel, enc, false)
}

#[allow(clippy::too_many_arguments)]
extern "C" fn str_get_bytes(
    obj: *const c_void,
    _sel: *const c_char,
    buf: *mut u8,
    max_len: usize,
    used_len: *mut usize,
    enc: usize,
    _opts: usize,
    range_loc: usize,
    range_len: usize,
    rem_range: *mut NSRange,
) -> bool {
    let Some(s) = nsstring_to_string(obj) else {
        if !used_len.is_null() { unsafe { *used_len = 0; } }
        return false;
    };
    let total_utf16 = s.encode_utf16().count();
    let start = range_loc.min(total_utf16);
    let end = start.saturating_add(range_len).min(total_utf16);
    let mut out = Vec::new();
    let mut cur_utf16 = 0usize;
    let mut consumed_utf16 = 0usize;
    let mut char_buf = Vec::with_capacity(4);
    for ch in s.chars() {
        let w = ch.len_utf16();
        let ch_end = cur_utf16 + w;
        if ch_end <= start {
            cur_utf16 = ch_end;
            continue;
        }
        if cur_utf16 >= end {
            break;
        }
        char_buf.clear();
        encode_char_bytes(ch, enc, &mut char_buf);
        if out.len() + char_buf.len() > max_len {
            break;
        }
        out.extend_from_slice(&char_buf);
        consumed_utf16 += w.min(end - cur_utf16);
        cur_utf16 = ch_end;
    }
    if !buf.is_null() && !out.is_empty() {
        unsafe { std::ptr::copy_nonoverlapping(out.as_ptr(), buf, out.len()); }
    }
    if !used_len.is_null() {
        unsafe { *used_len = out.len(); }
    }
    if !rem_range.is_null() {
        let rem_loc = start + consumed_utf16;
        let rem_len = end.saturating_sub(rem_loc);
        unsafe { *rem_range = NSRange { location: rem_loc, length: rem_len }; }
    }
    consumed_utf16 > 0 || start == end
}

extern "C" fn str_appending_format(
    obj: *const c_void,
    _sel: *const c_char,
    fmt: *const c_void,
    a0: usize,
    a1: usize,
    a2: usize,
) -> *mut c_void {
    let mut base = nsstring_to_string(obj).unwrap_or_default();
    base.push_str(&format_nsstring(fmt, &[a0, a1, a2]));
    nsstring_from_str(&base)
}

extern "C" fn str_length(obj: *const c_void, _sel: *const c_char) -> usize {
    if let Some((_, len)) = macho_cfstring_raw(obj) {
        return len;
    }
    if let Some(m) = unsafe { payload_ref::<Mutex<StringPayload>>(obj) } {
        return m.lock().unwrap().text.encode_utf16().count();
    }
    obuntu_abi_darwin::sysctl::cf_string_get_length(obj).max(0) as usize
}

extern "C" fn str_length_bytes(obj: *const c_void, _sel: *const c_char, enc: usize) -> usize {
    if let Some(m) = unsafe { payload_ref::<Mutex<StringPayload>>(obj) } {
        return encoded_byte_length(&m.lock().unwrap().text, enc);
    }
    nsstring_to_string(obj).map(|s| encoded_byte_length(&s, enc)).unwrap_or(0)
}

extern "C" fn str_max_length_bytes(obj: *const c_void, _sel: *const c_char, enc: usize) -> usize {
    if let Some(m) = unsafe { payload_ref::<Mutex<StringPayload>>(obj) } {
        return max_encoded_byte_length(&m.lock().unwrap().text, enc);
    }
    nsstring_to_string(obj).map(|s| max_encoded_byte_length(&s, enc)).unwrap_or(0)
}

extern "C" fn str_is_equal_to_string(obj: *const c_void, _sel: *const c_char, other: *const c_void) -> bool {
    if obj == other {
        return !obj.is_null();
    }
    match (nsstring_to_string(obj), nsstring_to_string(other)) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    }
}

extern "C" fn str_hash(obj: *const c_void, _sel: *const c_char) -> usize {
    let s = nsstring_to_string(obj).unwrap_or_default();
    let mut h = DefaultHasher::new();
    s.hash(&mut h);
    h.finish() as usize
}

extern "C" fn str_copy(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    nsstring_from_str(&nsstring_to_string(obj).unwrap_or_default())
}

extern "C" fn str_mutable_copy(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    nsmutablestring_from_str(&nsstring_to_string(obj).unwrap_or_default())
}

extern "C" fn str_appending_string(obj: *const c_void, _sel: *const c_char, other: *const c_void) -> *mut c_void {
    let mut base = nsstring_to_string(obj).unwrap_or_default();
    if let Some(add) = nsstring_to_string(other) {
        base.push_str(&add);
    }
    nsstring_from_str(&base)
}

extern "C" fn str_appending_path_component(obj: *const c_void, _sel: *const c_char, comp: *const c_void) -> *mut c_void {
    let base = nsstring_to_string(obj).unwrap_or_default();
    let part = nsstring_to_string(comp).unwrap_or_default();
    let joined = if base.is_empty() {
        part
    } else if part.is_empty() {
        base
    } else {
        let b = base.trim_end_matches('/');
        let p = part.trim_start_matches('/');
        if b.is_empty() { format!("/{p}") } else { format!("{b}/{p}") }
    };
    nsstring_from_str(&joined)
}

extern "C" fn str_last_path_component(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    let s = nsstring_to_string(obj).unwrap_or_default();
    let last = Path::new(&s).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
    nsstring_from_str(&last)
}

extern "C" fn str_deleting_last_path_component(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    let s = nsstring_to_string(obj).unwrap_or_default();
    let parent = Path::new(&s).parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    nsstring_from_str(&parent)
}

extern "C" fn str_path_extension(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    let s = nsstring_to_string(obj).unwrap_or_default();
    let ext = Path::new(&s).extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default();
    nsstring_from_str(&ext)
}

extern "C" fn str_appending_path_extension(obj: *const c_void, _sel: *const c_char, ext_obj: *const c_void) -> *mut c_void {
    let base = nsstring_to_string(obj).unwrap_or_default();
    let ext = nsstring_to_string(ext_obj).unwrap_or_default();
    if ext.is_empty() {
        return nsstring_from_str(&base);
    }
    let trimmed = base.trim_end_matches('/');
    if trimmed.is_empty() {
        return nsstring_from_str(&base);
    }
    nsstring_from_str(&format!("{trimmed}.{ext}"))
}

extern "C" fn str_deleting_path_extension(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    let s = nsstring_to_string(obj).unwrap_or_default();
    let p = Path::new(&s);
    let out = match (p.parent(), p.file_stem()) {
        (Some(dir), Some(stem)) if !dir.as_os_str().is_empty() => dir.join(stem).to_string_lossy().into_owned(),
        (_, Some(stem)) => stem.to_string_lossy().into_owned(),
        _ => s,
    };
    nsstring_from_str(&out)
}

extern "C" fn str_has_prefix(obj: *const c_void, _sel: *const c_char, pref: *const c_void) -> bool {
    match (nsstring_to_string(obj), nsstring_to_string(pref)) {
        (Some(a), Some(b)) => !b.is_empty() && a.starts_with(&b),
        _ => false,
    }
}

extern "C" fn str_has_suffix(obj: *const c_void, _sel: *const c_char, suf: *const c_void) -> bool {
    match (nsstring_to_string(obj), nsstring_to_string(suf)) {
        (Some(a), Some(b)) => !b.is_empty() && a.ends_with(&b),
        _ => false,
    }
}

extern "C" fn str_contains(obj: *const c_void, _sel: *const c_char, sub: *const c_void) -> bool {
    match (nsstring_to_string(obj), nsstring_to_string(sub)) {
        (Some(a), Some(b)) => a.contains(&b),
        _ => false,
    }
}

extern "C" fn str_lowercase(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    nsstring_from_str(&nsstring_to_string(obj).unwrap_or_default().to_lowercase())
}

extern "C" fn str_uppercase(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    nsstring_from_str(&nsstring_to_string(obj).unwrap_or_default().to_uppercase())
}

extern "C" fn str_capitalized(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    let s = nsstring_to_string(obj).unwrap_or_default();
    let mut out = String::with_capacity(s.len());
    let mut at_word_start = true;
    for ch in s.chars() {
        if ch.is_alphanumeric() {
            if at_word_start {
                for up in ch.to_uppercase() {
                    out.push(up);
                }
                at_word_start = false;
            } else {
                for lo in ch.to_lowercase() {
                    out.push(lo);
                }
            }
        } else {
            out.push(ch);
            at_word_start = true;
        }
    }
    nsstring_from_str(&out)
}

extern "C" fn str_int_value(obj: *const c_void, _sel: *const c_char) -> isize {
    nsstring_to_string(obj).and_then(|s| s.trim().parse::<isize>().ok()).unwrap_or(0)
}

extern "C" fn str_double_value(obj: *const c_void, _sel: *const c_char) -> f64 {
    nsstring_to_string(obj).and_then(|s| s.trim().parse::<f64>().ok()).unwrap_or(0.0)
}

extern "C" fn str_bool_value(obj: *const c_void, _sel: *const c_char) -> bool {
    let s = nsstring_to_string(obj).unwrap_or_default();
    let trimmed = s.trim();
    matches!(trimmed.chars().next(), Some('Y' | 'y' | 'T' | 't' | '1'..='9'))
}

extern "C" fn str_init_with_bytes(
    _obj: *mut c_void,
    _sel: *const c_char,
    bytes: *const u8,
    len: usize,
    encoding: usize,
) -> *mut c_void {
    if bytes.is_null() || len == 0 {
        return nsstring_from_str("");
    }
    let slice = unsafe { std::slice::from_raw_parts(bytes, len) };
    nsstring_from_str(&decode_string_bytes(slice, encoding))
}

extern "C" fn str_init_with_bytes_nocopy(
    obj: *mut c_void,
    sel: *const c_char,
    bytes: *const u8,
    len: usize,
    encoding: usize,
    _free_when_done: bool,
) -> *mut c_void {
    str_init_with_bytes(obj, sel, bytes, len, encoding)
}

extern "C" fn str_init_with_cstr_enc(_obj: *mut c_void, _sel: *const c_char, cstr: *const c_char, _enc: usize) -> *mut c_void {
    if cstr.is_null() { return nsstring_from_str(""); }
    nsstring_from_str(&unsafe { CStr::from_ptr(cstr).to_string_lossy() })
}

extern "C" fn str_init_with_string(_obj: *mut c_void, _sel: *const c_char, other: *const c_void) -> *mut c_void {
    nsstring_from_str(&nsstring_to_string(other).unwrap_or_default())
}

extern "C" fn str_init_with_data(_obj: *mut c_void, sel: *const c_char, data: *const c_void, enc: usize) -> *mut c_void {
    if data.is_null() { return nsstring_from_str(""); }
    let bytes = obuntu_abi_objc::runtime::objc_msgSend(data as *mut c_void, obuntu_abi_objc::selector::intern_sel("bytes"), 0, 0, 0, 0) as *const u8;
    let len = obuntu_abi_objc::runtime::objc_msgSend(data as *mut c_void, obuntu_abi_objc::selector::intern_sel("length"), 0, 0, 0, 0) as usize;
    str_init_with_bytes(_obj, sel, bytes, len, enc)
}

extern "C" fn str_cls_with_chars(cls: *const ObjcClass, _sel: *const c_char, chars: *const u16, len: usize) -> *mut c_void {
    if chars.is_null() || len == 0 { return alloc_with_payload(cls, StringPayload::new(String::new())); }
    let u16s = unsafe { std::slice::from_raw_parts(chars, len) };
    alloc_with_payload(cls, StringPayload::new(String::from_utf16_lossy(u16s)))
}

extern "C" fn str_init_with_chars(_obj: *mut c_void, _sel: *const c_char, chars: *const u16, len: usize) -> *mut c_void {
    let units = if chars.is_null() { &[][..] } else { unsafe { std::slice::from_raw_parts(chars, len) } };
    nsstring_from_str(&String::from_utf16_lossy(units))
}

extern "C" fn str_init_with_chars_nocopy(obj: *mut c_void, sel: *const c_char, chars: *mut u16, len: usize, free_when_done: bool) -> *mut c_void {
    let s = str_init_with_chars(obj, sel, chars, len);
    if free_when_done {
        obuntu_abi_darwin::mach_sys::darwin_free(chars as *mut c_void);
    }
    s
}

extern "C" fn str_get_characters_range(obj: *const c_void, _sel: *const c_char, out: *mut u16, start: usize, len: usize) {
    if out.is_null() {
        return;
    }
    for (i, u) in nsstring_to_string(obj).unwrap_or_default().encode_utf16().skip(start).take(len).enumerate() {
        unsafe { *out.add(i) = u };
    }
}

extern "C" fn str_get_characters(obj: *const c_void, sel: *const c_char, out: *mut u16) {
    str_get_characters_range(obj, sel, out, 0, usize::MAX);
}

/// Unicode normalization forms, in the order GLib numbers them.
#[derive(Clone, Copy)]
pub enum Normalization {
    Decomposed = 0,
    Composed = 1,
    CompatibilityDecomposed = 2,
    CompatibilityComposed = 3,
}

/// `text` in a normalization form, by GLib's Unicode tables; unchanged when they are missing.
pub fn normalize(text: &str, form: Normalization) -> String {
    type NormalizeFn = extern "C" fn(*const c_char, isize, i32) -> *mut c_char;
    type FreeFn = extern "C" fn(*mut c_char);
    unsafe extern "C" {
        fn dlopen(name: *const c_char, flags: i32) -> *mut c_void;
        fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
    }
    static GLIB: std::sync::OnceLock<Option<(NormalizeFn, FreeFn)>> = std::sync::OnceLock::new();
    let glib = GLIB.get_or_init(|| unsafe {
        const RTLD_NOW: i32 = 2;
        let h = dlopen(c"libglib-2.0.so.0".as_ptr(), RTLD_NOW);
        if h.is_null() {
            return None;
        }
        let (n, f) = (dlsym(h, c"g_utf8_normalize".as_ptr()), dlsym(h, c"g_free".as_ptr()));
        (!n.is_null() && !f.is_null()).then(|| (std::mem::transmute::<*mut c_void, NormalizeFn>(n), std::mem::transmute::<*mut c_void, FreeFn>(f)))
    });
    let Some((normalize, free)) = glib.filter(|_| !text.is_ascii()) else { return text.to_owned() };
    let out = normalize(text.as_ptr() as *const c_char, text.len() as isize, form as i32);
    if out.is_null() {
        return text.to_owned();
    }
    let s = unsafe { CStr::from_ptr(out) }.to_string_lossy().into_owned();
    free(out);
    s
}

extern "C" fn str_normalized<const FORM: u8>(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    let form = match FORM {
        0 => Normalization::Decomposed,
        1 => Normalization::Composed,
        2 => Normalization::CompatibilityDecomposed,
        _ => Normalization::CompatibilityComposed,
    };
    let s = nsstring_from_str(&normalize(&nsstring_to_string(obj).unwrap_or_default(), form));
    obuntu_abi_objc::dispatch::objc_autorelease(s)
}

extern "C" fn str_replacing_occurrences(
    obj: *const c_void,
    _sel: *const c_char,
    target: *const c_void,
    repl: *const c_void,
) -> *mut c_void {
    let base = nsstring_to_string(obj).unwrap_or_default();
    let t = nsstring_to_string(target).unwrap_or_default();
    let r = nsstring_to_string(repl).unwrap_or_default();
    if t.is_empty() { return nsstring_from_str(&base); }
    nsstring_from_str(&base.replace(&t, &r))
}

extern "C" fn str_components_sep(obj: *const c_void, _sel: *const c_char, sep: *const c_void) -> *mut c_void {
    let base = nsstring_to_string(obj).unwrap_or_default();
    let s = nsstring_to_string(sep).unwrap_or_default();
    let parts: Vec<*mut c_void> = if s.is_empty() {
        vec![nsstring_from_str(&base)]
    } else {
        base.split(&s).map(nsstring_from_str).collect()
    };
    crate::collections::nsarray_from_vec(parts)
}

extern "C" fn str_substring_from(obj: *const c_void, _sel: *const c_char, idx: usize) -> *mut c_void {
    let base = nsstring_to_string(obj).unwrap_or_default();
    let u16s: Vec<u16> = base.encode_utf16().collect();
    let start = idx.min(u16s.len());
    nsstring_from_str(&String::from_utf16_lossy(&u16s[start..]))
}

extern "C" fn str_substring_to(obj: *const c_void, _sel: *const c_char, idx: usize) -> *mut c_void {
    let base = nsstring_to_string(obj).unwrap_or_default();
    let u16s: Vec<u16> = base.encode_utf16().collect();
    let end = idx.min(u16s.len());
    nsstring_from_str(&String::from_utf16_lossy(&u16s[..end]))
}

extern "C" fn str_substring_with_range(obj: *const c_void, _sel: *const c_char, location: usize, length: usize) -> *mut c_void {
    let base = nsstring_to_string(obj).unwrap_or_default();
    let u16s: Vec<u16> = base.encode_utf16().collect();
    let start = location.min(u16s.len());
    let end = start.saturating_add(length).min(u16s.len());
    nsstring_from_str(&String::from_utf16_lossy(&u16s[start..end]))
}

extern "C" fn str_char_at_index(obj: *const c_void, _sel: *const c_char, idx: usize) -> u16 {
    let base = nsstring_to_string(obj).unwrap_or_default();
    base.encode_utf16().nth(idx).unwrap_or(0)
}

extern "C" fn str_components_sep_charset(obj: *const c_void, _sel: *const c_char, charset: *const c_void) -> *mut c_void {
    let base = nsstring_to_string(obj).unwrap_or_default();
    let parts: Vec<*mut c_void> = base
        .split(|ch| crate::extras::charset_contains(charset, ch))
        .map(nsstring_from_str)
        .collect();
    let arr = crate::collections::nsarray_from_vec(parts.clone());
    for p in parts {
        objc_release(p);
    }
    arr
}

extern "C" fn str_trimming_charset(obj: *const c_void, _sel: *const c_char, charset: *const c_void) -> *mut c_void {
    let base = nsstring_to_string(obj).unwrap_or_default();
    let trimmed = base.trim_matches(|ch| crate::extras::charset_contains(charset, ch));
    nsstring_from_str(trimmed)
}

pub extern "C" fn str_range_of_string_opts(
    obj: *const c_void,
    _sel: *const c_char,
    target: *const c_void,
    opts: usize,
) -> NSRange {
    let (Some(hay), Some(needle)) = (nsstring_to_string(obj), nsstring_to_string(target)) else {
        return NSRange { location: NS_NOT_FOUND, length: 0 };
    };
    if needle.is_empty() {
        return NSRange { location: NS_NOT_FOUND, length: 0 };
    }
    let case_insensitive = (opts & 1) != 0;
    let backwards = (opts & 4) != 0;
    let anchored = (opts & 8) != 0;

    let (search_hay, search_needle) = if case_insensitive {
        (hay.to_lowercase(), needle.to_lowercase())
    } else {
        (hay, needle)
    };

    let found_byte = if anchored {
        if backwards {
            if search_hay.ends_with(&search_needle) {
                Some(search_hay.len() - search_needle.len())
            } else {
                None
            }
        } else if search_hay.starts_with(&search_needle) {
            Some(0)
        } else {
            None
        }
    } else if backwards {
        search_hay.rfind(&search_needle)
    } else {
        search_hay.find(&search_needle)
    };

    match found_byte {
        Some(byte_idx) => {
            let loc = search_hay[..byte_idx].encode_utf16().count();
            let len = search_needle.encode_utf16().count();
            NSRange { location: loc, length: len }
        }
        None => NSRange { location: NS_NOT_FOUND, length: 0 },
    }
}

extern "C" fn str_range_of_string(obj: *const c_void, sel: *const c_char, target: *const c_void) -> NSRange {
    str_range_of_string_opts(obj, sel, target, 0)
}

pub extern "C" fn str_range_of_char_from_set_opts(
    obj: *const c_void,
    _sel: *const c_char,
    charset: *const c_void,
    opts: usize,
) -> NSRange {
    let Some(hay) = nsstring_to_string(obj) else {
        return NSRange { location: NS_NOT_FOUND, length: 0 };
    };
    let backwards = (opts & 4) != 0;
    if backwards {
        let mut utf16_end = hay.encode_utf16().count();
        for ch in hay.chars().rev() {
            let w = ch.len_utf16();
            utf16_end -= w;
            if crate::extras::charset_contains(charset, ch) {
                return NSRange { location: utf16_end, length: w };
            }
        }
    } else {
        let mut utf16_pos = 0usize;
        for ch in hay.chars() {
            let w = ch.len_utf16();
            if crate::extras::charset_contains(charset, ch) {
                return NSRange { location: utf16_pos, length: w };
            }
            utf16_pos += w;
        }
    }
    NSRange { location: NS_NOT_FOUND, length: 0 }
}

extern "C" fn str_range_of_char_from_set(
    obj: *const c_void,
    sel: *const c_char,
    charset: *const c_void,
) -> NSRange {
    str_range_of_char_from_set_opts(obj, sel, charset, 0)
}

fn expand_tilde_str(s: &str) -> String {
    if s == "~" {
        std::env::var("HOME").unwrap_or_else(|_| "/tmp".to_owned())
    } else if let Some(rest) = s.strip_prefix("~/") {
        let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".to_owned());
        format!("{home}/{rest}")
    } else {
        s.to_owned()
    }
}

fn standardize_path_str(s: &str) -> String {
    let expanded = expand_tilde_str(s);
    if expanded.is_empty() {
        return String::new();
    }
    let mut out = PathBuf::new();
    for comp in Path::new(&expanded).components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() && !out.is_absolute() {
                    out.push("..");
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    let res = out.to_string_lossy().into_owned();
    if res.is_empty() && expanded.starts_with('/') { "/".into() } else { res }
}

extern "C" fn str_expanding_tilde(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    let s = nsstring_to_string(obj).unwrap_or_default();
    nsstring_from_str(&expand_tilde_str(&s))
}

extern "C" fn str_standardizing_path(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    let s = nsstring_to_string(obj).unwrap_or_default();
    nsstring_from_str(&standardize_path_str(&s))
}

extern "C" fn str_resolving_symlinks(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    let s = nsstring_to_string(obj).unwrap_or_default();
    let expanded = expand_tilde_str(&s);
    let resolved = std::fs::canonicalize(&expanded)
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| standardize_path_str(&expanded));
    nsstring_from_str(&resolved)
}

extern "C" fn mstr_append_format(
    obj: *mut c_void,
    _sel: *const c_char,
    fmt: *const c_void,
    a0: usize,
    a1: usize,
    a2: usize,
) {
    let add = format_nsstring(fmt, &[a0, a1, a2]);
    if let Some(m) = unsafe { payload_ref::<Mutex<StringPayload>>(obj) } {
        let mut g = m.lock().unwrap();
        g.text.push_str(&add);
        g.cstr_cache = None;
        g.enc_cache.clear();
    }
}

extern "C" fn mstr_append_string(obj: *mut c_void, _sel: *const c_char, other: *const c_void) {
    let Some(add) = nsstring_to_string(other) else { return };
    if let Some(m) = unsafe { payload_ref::<Mutex<StringPayload>>(obj) } {
        let mut g = m.lock().unwrap();
        g.text.push_str(&add);
        g.cstr_cache = None;
        g.enc_cache.clear();
    }
}

extern "C" fn mstr_set_string(obj: *mut c_void, _sel: *const c_char, other: *const c_void) {
    let s = nsstring_to_string(other).unwrap_or_default();
    if let Some(m) = unsafe { payload_ref::<Mutex<StringPayload>>(obj) } {
        let mut g = m.lock().unwrap();
        g.text = s;
        g.cstr_cache = None;
        g.enc_cache.clear();
    }
}

fn nsstring_only_to_rust(obj: *const c_void) -> Option<String> {
    if (obj as usize) < 0x1000 { return None; }
    unsafe { payload_ref::<Mutex<StringPayload>>(obj) }.map(|m| m.lock().unwrap().text.clone())
}

pub fn register_string_classes() {
    obuntu_abi_darwin::cf_extra::register_nsstring_str_hook(nsstring_only_to_rust);
    let ns_str = define_class::<Mutex<StringPayload>>("NSString", std::ptr::null());
    add_class_method(ns_str, "string", str_cls_empty as *const c_void);
    add_class_method(ns_str, "stringWithUTF8String:", str_cls_with_utf8 as *const c_void);
    add_class_method(ns_str, "stringWithCString:", str_cls_with_utf8 as *const c_void);
    add_class_method(ns_str, "stringWithCString:encoding:", str_cls_with_cstr_enc as *const c_void);
    add_class_method(ns_str, "stringWithString:", str_cls_with_string as *const c_void);
    add_class_method(ns_str, "stringWithCharacters:length:", str_cls_with_chars as *const c_void);
    add_class_method(ns_str, "stringWithFormat:", str_cls_with_format as *const c_void);
    add_method(ns_str, "init", str_init as *const c_void);
    add_method(ns_str, "initWithUTF8String:", str_init_with_utf8 as *const c_void);
    add_method(ns_str, "initWithBytes:length:encoding:", str_init_with_bytes as *const c_void);
    add_method(ns_str, "initWithBytesNoCopy:length:encoding:freeWhenDone:", str_init_with_bytes_nocopy as *const c_void);
    add_method(ns_str, "initWithCString:encoding:", str_init_with_cstr_enc as *const c_void);
    add_method(ns_str, "initWithString:", str_init_with_string as *const c_void);
    add_method(ns_str, "initWithData:encoding:", str_init_with_data as *const c_void);
    add_method(ns_str, "initWithFormat:", str_cls_with_format as *const c_void);
    add_method(ns_str, "initWithFormat:arguments:", str_init_with_format_args as *const c_void);
    add_method(ns_str, "UTF8String", str_utf8_string as *const c_void);
    add_method(ns_str, "fileSystemRepresentation", str_utf8_string as *const c_void);
    add_method(ns_str, "cStringUsingEncoding:", str_cstr_using_enc as *const c_void);
    add_method(ns_str, "dataUsingEncoding:", str_data_using_encoding as *const c_void);
    add_method(ns_str, "dataUsingEncoding:allowLossyConversion:", str_data_using_encoding_lossy as *const c_void);
    add_method(ns_str, "getBytes:maxLength:usedLength:encoding:options:range:remainingRange:", str_get_bytes as *const c_void);
    add_method(ns_str, "stringByExpandingTildeInPath", str_expanding_tilde as *const c_void);
    add_method(ns_str, "stringByStandardizingPath", str_standardizing_path as *const c_void);
    add_method(ns_str, "stringByResolvingSymlinksInPath", str_resolving_symlinks as *const c_void);
    add_method(ns_str, "length", str_length as *const c_void);
    add_method(ns_str, "initWithCharacters:length:", str_init_with_chars as *const c_void);
    add_method(ns_str, "initWithCharactersNoCopy:length:freeWhenDone:", str_init_with_chars_nocopy as *const c_void);
    add_method(ns_str, "getCharacters:", str_get_characters as *const c_void);
    add_method(ns_str, "getCharacters:range:", str_get_characters_range as *const c_void);
    add_method(ns_str, "decomposedStringWithCanonicalMapping", str_normalized::<0> as *const c_void);
    add_method(ns_str, "precomposedStringWithCanonicalMapping", str_normalized::<1> as *const c_void);
    add_method(ns_str, "decomposedStringWithCompatibilityMapping", str_normalized::<2> as *const c_void);
    add_method(ns_str, "precomposedStringWithCompatibilityMapping", str_normalized::<3> as *const c_void);
    add_method(ns_str, "characterAtIndex:", str_char_at_index as *const c_void);
    add_method(ns_str, "lengthOfBytesUsingEncoding:", str_length_bytes as *const c_void);
    add_method(ns_str, "maximumLengthOfBytesUsingEncoding:", str_max_length_bytes as *const c_void);
    add_method(ns_str, "isEqualToString:", str_is_equal_to_string as *const c_void);
    add_method(ns_str, "isEqual:", str_is_equal_to_string as *const c_void);
    add_method(ns_str, "hash", str_hash as *const c_void);
    add_method(ns_str, "description", str_copy as *const c_void);
    add_method(ns_str, "copy", str_copy as *const c_void);
    add_method(ns_str, "mutableCopy", str_mutable_copy as *const c_void);
    add_method(ns_str, "stringByAppendingString:", str_appending_string as *const c_void);
    add_method(ns_str, "stringByAppendingFormat:", str_appending_format as *const c_void);
    add_method(ns_str, "stringByReplacingOccurrencesOfString:withString:", str_replacing_occurrences as *const c_void);
    add_method(ns_str, "stringByReplacingOccurrencesOfString:withString:options:range:", str_replacing_occurrences as *const c_void);
    add_method(ns_str, "componentsSeparatedByString:", str_components_sep as *const c_void);
    add_method(ns_str, "componentsSeparatedByCharactersInSet:", str_components_sep_charset as *const c_void);
    add_method(ns_str, "stringByTrimmingCharactersInSet:", str_trimming_charset as *const c_void);
    add_method(ns_str, "rangeOfString:", str_range_of_string as *const c_void);
    add_method(ns_str, "rangeOfString:options:", str_range_of_string_opts as *const c_void);
    add_method(ns_str, "rangeOfString:options:range:", str_range_of_string_opts as *const c_void);
    add_method(ns_str, "rangeOfCharacterFromSet:", str_range_of_char_from_set as *const c_void);
    add_method(ns_str, "rangeOfCharacterFromSet:options:", str_range_of_char_from_set_opts as *const c_void);
    add_method(ns_str, "rangeOfCharacterFromSet:options:range:", str_range_of_char_from_set_opts as *const c_void);
    add_method(ns_str, "substringFromIndex:", str_substring_from as *const c_void);
    add_method(ns_str, "substringToIndex:", str_substring_to as *const c_void);
    add_method(ns_str, "substringWithRange:", str_substring_with_range as *const c_void);
    add_method(ns_str, "stringByAppendingPathComponent:", str_appending_path_component as *const c_void);
    add_method(ns_str, "stringByAppendingPathExtension:", str_appending_path_extension as *const c_void);
    add_method(ns_str, "lastPathComponent", str_last_path_component as *const c_void);
    add_method(ns_str, "stringByDeletingLastPathComponent", str_deleting_last_path_component as *const c_void);
    add_method(ns_str, "pathExtension", str_path_extension as *const c_void);
    add_method(ns_str, "stringByDeletingPathExtension", str_deleting_path_extension as *const c_void);
    add_method(ns_str, "hasPrefix:", str_has_prefix as *const c_void);
    add_method(ns_str, "hasSuffix:", str_has_suffix as *const c_void);
    add_method(ns_str, "containsString:", str_contains as *const c_void);
    add_method(ns_str, "lowercaseString", str_lowercase as *const c_void);
    add_method(ns_str, "uppercaseString", str_uppercase as *const c_void);
    add_method(ns_str, "capitalizedString", str_capitalized as *const c_void);
    add_method(ns_str, "intValue", str_int_value as *const c_void);
    add_method(ns_str, "integerValue", str_int_value as *const c_void);
    add_method(ns_str, "doubleValue", str_double_value as *const c_void);
    add_method(ns_str, "boolValue", str_bool_value as *const c_void);
    let _ = NS_STRING_CLS.set(ns_str as usize);

    let ns_mstr = define_class::<Mutex<StringPayload>>("NSMutableString", ns_str);
    add_class_method(ns_mstr, "stringWithCapacity:", str_cls_with_capacity as *const c_void);
    add_method(ns_mstr, "initWithCapacity:", str_init as *const c_void);
    add_method(ns_mstr, "appendString:", mstr_append_string as *const c_void);
    add_method(ns_mstr, "appendFormat:", mstr_append_format as *const c_void);
    add_method(ns_mstr, "setString:", mstr_set_string as *const c_void);
    let _ = NS_MUTABLE_STRING_CLS.set(ns_mstr as usize);
}

#[cfg(test)]
mod tests {
    use super::*;
    use obuntu_abi_objc::runtime::{class_createInstance, class_getMethodImplementation, objc_msgSend, object_getClass};
    use obuntu_abi_objc::selector::intern_sel;

    #[test]
    fn utf32_and_utf16_encodings_roundtrip_teams_uri_with_emoji() {
        crate::init_foundation_classes();
        let sample = "https://teams.microsoft.com/v2/\u{1F680}";
        let s = nsstring_from_str(sample);
        let char_count = sample.chars().count(); // 32 scalar values (🚀 is 1 char, 2 UTF-16 code units!)
        let utf16_count = sample.encode_utf16().count(); // 33 code units
        assert_eq!(char_count, 32);
        assert_eq!(utf16_count, 33);

        for (enc, expected_bytes) in [
            (NS_UTF32_LITTLE_ENDIAN_STRING_ENCODING, char_count * 4),
            (NS_UTF32_BIG_ENDIAN_STRING_ENCODING, char_count * 4),
            (NS_UTF32_STRING_ENCODING, char_count * 4),
            (NS_UTF16_LITTLE_ENDIAN_STRING_ENCODING, utf16_count * 2),
            (NS_UTF16_BIG_ENDIAN_STRING_ENCODING, utf16_count * 2),
            (NS_UTF16_STRING_ENCODING, utf16_count * 2),
        ] {
            // lengthOfBytesUsingEncoding: & maximumLengthOfBytesUsingEncoding:
            let byte_len = objc_msgSend(s, intern_sel("lengthOfBytesUsingEncoding:"), enc, 0, 0, 0) as usize;
            let max_len = objc_msgSend(s, intern_sel("maximumLengthOfBytesUsingEncoding:"), enc, 0, 0, 0) as usize;
            assert_eq!(byte_len, expected_bytes, "lengthOfBytesUsingEncoding for {enc:#x}");
            assert!(max_len >= byte_len, "maximumLengthOfBytesUsingEncoding for {enc:#x}");

            // dataUsingEncoding: -> initWithBytes:length:encoding: roundtrip
            let data = objc_msgSend(s, intern_sel("dataUsingEncoding:"), enc, 0, 0, 0);
            let bytes = crate::collections::nsdata_to_vec(data).unwrap();
            assert_eq!(bytes.len(), expected_bytes);

            let alloc = class_createInstance(ns_string_class(), 0);
            let rt = objc_msgSend(
                alloc,
                intern_sel("initWithBytes:length:encoding:"),
                bytes.as_ptr() as usize,
                bytes.len(),
                enc,
                0,
            );
            assert_eq!(nsstring_to_string(rt).as_deref(), Some(sample), "roundtrip for {enc:#x}");

            // initWithBytesNoCopy:length:encoding:freeWhenDone:
            let alloc2 = class_createInstance(ns_string_class(), 0);
            let rt2 = objc_msgSend(
                alloc2,
                intern_sel("initWithBytesNoCopy:length:encoding:freeWhenDone:"),
                bytes.as_ptr() as usize,
                bytes.len(),
                enc,
                0,
            );
            assert_eq!(nsstring_to_string(rt2).as_deref(), Some(sample));

            // cStringUsingEncoding: returns valid NUL-terminated encoded buffer
            let cptr = objc_msgSend(s, intern_sel("cStringUsingEncoding:"), enc, 0, 0, 0) as *const u8;
            assert!(!cptr.is_null());
            let cslice = unsafe { std::slice::from_raw_parts(cptr, expected_bytes) };
            assert_eq!(cslice, bytes.as_slice());

            objc_release(data);
            objc_release(alloc);
            objc_release(rt);
            objc_release(alloc2);
            objc_release(rt2);
        }

        // Verify BOM detection for NSUTF32StringEncoding (BE BOM) and NSUTF16StringEncoding (BE BOM)
        let mut utf32_be_bom = vec![0x00, 0x00, 0xFE, 0xFF];
        utf32_be_bom.extend_from_slice(&encode_string_bytes(sample, NS_UTF32_BIG_ENDIAN_STRING_ENCODING));
        assert_eq!(decode_string_bytes(&utf32_be_bom, NS_UTF32_STRING_ENCODING), sample);

        let mut utf16_be_bom = vec![0xFE, 0xFF];
        utf16_be_bom.extend_from_slice(&encode_string_bytes(sample, NS_UTF16_BIG_ENDIAN_STRING_ENCODING));
        assert_eq!(decode_string_bytes(&utf16_be_bom, NS_UTF16_STRING_ENCODING), sample);

        // Verify getBytes:maxLength:usedLength:encoding:options:range:remainingRange: (including partial buffer & non-split 🚀)
        let get_bytes_sel = intern_sel("getBytes:maxLength:usedLength:encoding:options:range:remainingRange:");
        let imp = class_getMethodImplementation(object_getClass(s), get_bytes_sel);
        assert!(!imp.is_null());
        let get_bytes_fn: extern "C" fn(
            *const c_void,
            *const c_char,
            *mut u8,
            usize,
            *mut usize,
            usize,
            usize,
            usize,
            usize,
            *mut NSRange,
        ) -> bool = unsafe { std::mem::transmute(imp) };

        let mut buf = [0u8; 256];
        let mut used = 0usize;
        let mut rem = NSRange { location: 0, length: 0 };
        let ok = get_bytes_fn(
            s,
            get_bytes_sel,
            buf.as_mut_ptr(),
            buf.len(),
            &mut used,
            NS_UTF32_LITTLE_ENDIAN_STRING_ENCODING,
            0,
            0,
            utf16_count,
            &mut rem,
        );
        assert!(ok);
        assert_eq!(used, char_count * 4);
        assert_eq!(rem, NSRange { location: utf16_count, length: 0 });
        assert_eq!(decode_string_bytes(&buf[..used], NS_UTF32_LITTLE_ENDIAN_STRING_ENCODING), sample);

        // Bounded maxLength = 20 bytes -> 5 UTF-32LE chars ("https"), remaining range starts at UTF-16 index 5
        let mut small = [0u8; 20];
        let mut used_small = 0usize;
        let mut rem_small = NSRange { location: 0, length: 0 };
        assert!(get_bytes_fn(
            s,
            get_bytes_sel,
            small.as_mut_ptr(),
            small.len(),
            &mut used_small,
            NS_UTF32_LITTLE_ENDIAN_STRING_ENCODING,
            0,
            0,
            utf16_count,
            &mut rem_small,
        ));
        assert_eq!(used_small, 20);
        assert_eq!(decode_string_bytes(&small, NS_UTF32_LITTLE_ENDIAN_STRING_ENCODING), "https");
        assert_eq!(rem_small, NSRange { location: 5, length: utf16_count - 5 });

        objc_release(s);
    }
}

#[cfg(test)]
mod character_tests {
    use super::*;
    use obuntu_abi_objc::{runtime::objc_msgSend, selector::intern_sel};

    #[test]
    fn strings_go_to_and_from_characters_and_normal_forms() {
        crate::init_foundation_classes();
        let units: Vec<u16> = "e\u{301}\u{1F600}".encode_utf16().collect();
        let s = objc_msgSend(nsstring_from_str(""), intern_sel("initWithCharacters:length:"), units.as_ptr() as usize, units.len(), 0, 0);
        let mut back = [0u16; 4];
        objc_msgSend(s, intern_sel("getCharacters:"), back.as_mut_ptr() as usize, 0, 0, 0);
        assert_eq!(back[..], units[..]);
        let mut last = [0u16; 2];
        objc_msgSend(s, intern_sel("getCharacters:range:"), last.as_mut_ptr() as usize, 2, 2, 0);
        assert_eq!(last[..], units[2..]);
        let form = |sel: &str| nsstring_to_string(objc_msgSend(s, intern_sel(sel), 0, 0, 0, 0)).unwrap();
        assert_eq!(form("precomposedStringWithCanonicalMapping"), "\u{e9}\u{1F600}");
        assert_eq!(form("decomposedStringWithCanonicalMapping"), "e\u{301}\u{1F600}");
    }
}
