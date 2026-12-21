//! Foundation Swift `StringProtocol` (`_$sSy10FoundationE*`), `String` (`_$sSS10FoundationE*`),
//! `String.Encoding`, `String.LocalizationValue`, and `CharacterSet` overlays.

use crate::foundation_overlay::{swift_url_path, SwiftData, SwiftURL};
use crate::metadata::{
    alloc_nominal_descriptor, intern_mangled_type, MetadataResponse, NominalTypeDescriptor,
    KIND_STRUCT,
};
use crate::stdlib::{
    empty_array_storage_ptr, stdlib_types, swift_allocate_uninitialized_array, swift_string_hash,
    SwiftString,
};
use crate::swiftcc::SwiftFrame;
use obuntu_abi_foundation::collections::nsarray_to_vec;
use obuntu_abi_foundation::init_foundation_classes;
use obuntu_abi_foundation::strings::nsstring_to_string;
use obuntu_abi_objc::runtime::{is_objc_instance, objc_getClass, objc_msgSend};
use obuntu_abi_objc::selector::intern_sel;
use std::collections::HashMap;
use std::ffi::{c_void, CString};
use std::sync::OnceLock;

/// Optional<Data>.none sentinel in Darwin Swift 5 ABI.
const DATA_NIL_W1: u64 = 0xff00_0000_0000_0000;

// NSStringEncoding raw values
const ENC_ASCII: u64 = 1;
const ENC_UTF8: u64 = 4;
const ENC_ISO_LATIN1: u64 = 5;
const ENC_NON_LOSSY_ASCII: u64 = 7;
const ENC_SHIFT_JIS: u64 = 8;
const ENC_UTF16: u64 = 10;
const ENC_UTF16_BE: u64 = 0x9000_0100;
const ENC_UTF16_LE: u64 = 0x9400_0100;
const ENC_UTF32: u64 = 0x8c00_0100;
const ENC_UTF32_BE: u64 = 0x9800_0100;
const ENC_UTF32_LE: u64 = 0x9c00_0100;

#[inline]
fn valid_ptr(addr: u64) -> bool {
    let a = addr as usize;
    a >= 0x1000 && a < 0x0000_8000_0000_0000 && (a & 7) == 0
}

#[inline]
fn rd64(addr: u64) -> u64 {
    if valid_ptr(addr) {
        unsafe { *(addr as *const u64) }
    } else {
        0
    }
}

/// Safely read a `StringProtocol` value from an indirect pointer (`*const SwiftString`)
/// or direct `NSString*`.
fn read_str_proto(ptr: u64) -> String {
    if !valid_ptr(ptr) {
        return String::new();
    }
    if is_objc_instance(ptr as *const c_void) {
        return nsstring_to_string(ptr as *const c_void).unwrap_or_default();
    }
    let w0 = rd64(ptr);
    let w1 = rd64(ptr + 8);
    SwiftString {
        count_and_flags: w0,
        object: w1,
    }
    .to_utf8_string()
}

fn read_encoding(raw_or_ptr: u64) -> u64 {
    if valid_ptr(raw_or_ptr) {
        let v = rd64(raw_or_ptr);
        if v != 0 {
            return v;
        }
    }
    if raw_or_ptr == 0 {
        ENC_UTF8
    } else {
        raw_or_ptr
    }
}

fn read_charset_obj(raw_or_ptr: u64) -> *mut c_void {
    if !valid_ptr(raw_or_ptr) {
        return std::ptr::null_mut();
    }
    let p = raw_or_ptr as *mut c_void;
    if is_objc_instance(p) {
        return p;
    }
    let inner = rd64(raw_or_ptr) as *mut c_void;
    if is_objc_instance(inner) {
        inner
    } else {
        std::ptr::null_mut()
    }
}

fn charset_contains(cs_obj: *mut c_void, ch: char) -> bool {
    if cs_obj.is_null() {
        return ch.is_whitespace();
    }
    let hit = objc_msgSend(
        cs_obj,
        intern_sel("longCharacterIsMember:"),
        ch as u32 as usize,
        0,
        0,
        0,
    ) as usize;
    (hit & 1) != 0
}

pub fn encode_string(s: &str, encoding: u64, allow_lossy: bool) -> Option<Vec<u8>> {
    match encoding {
        ENC_ASCII => {
            if !allow_lossy && !s.is_ascii() {
                return None;
            }
            Some(s.bytes().map(|b| if b < 0x80 { b } else { b'?' }).collect())
        }
        ENC_UTF16 | ENC_UTF16_LE => {
            let mut out = Vec::with_capacity(s.len() * 2);
            for u in s.encode_utf16() {
                out.extend_from_slice(&u.to_le_bytes());
            }
            Some(out)
        }
        ENC_UTF16_BE => {
            let mut out = Vec::with_capacity(s.len() * 2);
            for u in s.encode_utf16() {
                out.extend_from_slice(&u.to_be_bytes());
            }
            Some(out)
        }
        ENC_UTF32 | ENC_UTF32_LE => {
            let mut out = Vec::with_capacity(s.len() * 4);
            for c in s.chars() {
                out.extend_from_slice(&(c as u32).to_le_bytes());
            }
            Some(out)
        }
        ENC_UTF32_BE => {
            let mut out = Vec::with_capacity(s.len() * 4);
            for c in s.chars() {
                out.extend_from_slice(&(c as u32).to_be_bytes());
            }
            Some(out)
        }
        _ => Some(s.as_bytes().to_vec()),
    }
}

pub fn decode_string(bytes: &[u8], encoding: u64) -> Option<String> {
    match encoding {
        ENC_ASCII | ENC_NON_LOSSY_ASCII => {
            if bytes.iter().all(|&b| b < 0x80) {
                Some(String::from_utf8_lossy(bytes).into_owned())
            } else {
                None
            }
        }
        ENC_ISO_LATIN1 => Some(bytes.iter().map(|&b| b as char).collect()),
        ENC_UTF16 | ENC_UTF16_LE => {
            if bytes.len() % 2 != 0 {
                return None;
            }
            let units: Vec<u16> = bytes
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            String::from_utf16(&units).ok()
        }
        ENC_UTF16_BE => {
            if bytes.len() % 2 != 0 {
                return None;
            }
            let units: Vec<u16> = bytes
                .chunks_exact(2)
                .map(|c| u16::from_be_bytes([c[0], c[1]]))
                .collect();
            String::from_utf16(&units).ok()
        }
        _ => String::from_utf8(bytes.to_vec()).ok(),
    }
}

fn replace_occurrences_impl(s: &str, target: &str, repl: &str, opts: u64) -> String {
    if target.is_empty() {
        return s.to_owned();
    }
    let case_insensitive = (opts & 1) != 0;
    if case_insensitive {
        let lo_s = s.to_lowercase();
        let lo_t = target.to_lowercase();
        if lo_s.len() == s.len() && !lo_t.is_empty() {
            let mut out = String::with_capacity(s.len());
            let mut pos = 0;
            while let Some(idx) = lo_s[pos..].find(&lo_t) {
                out.push_str(&s[pos..pos + idx]);
                out.push_str(repl);
                pos += idx + lo_t.len();
            }
            out.push_str(&s[pos..]);
            return out;
        }
    }
    s.replace(target, repl)
}

fn alloc_swift_string_array(parts: &[String]) -> u64 {
    let st = stdlib_types();
    let res = swift_allocate_uninitialized_array(parts.len(), st.t_string.meta);
    if !res.elem_ptr.is_null() {
        let dst = res.elem_ptr as *mut SwiftString;
        for (i, p) in parts.iter().enumerate() {
            unsafe {
                *dst.add(i) = SwiftString::from_bytes(p.as_bytes());
            }
        }
    }
    res.array_storage as u64
}

fn percent_decode(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return None;
            }
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok()?;
            let v = u8::from_str_radix(hex, 16).ok()?;
            out.push(v);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn compare_ordering_to_ns(ord: std::cmp::Ordering) -> u64 {
    match ord {
        std::cmp::Ordering::Less => (-1isize) as u64,
        std::cmp::Ordering::Equal => 0,
        std::cmp::Ordering::Greater => 1,
    }
}

// --- Metadata & Nominal Descriptors ---

#[derive(Clone, Copy)]
pub struct StrOverlayTypeRecord {
    pub meta: *const c_void,
    pub desc: *const NominalTypeDescriptor,
}

unsafe impl Sync for StrOverlayTypeRecord {}
unsafe impl Send for StrOverlayTypeRecord {}

pub struct StrOverlayTypes {
    pub t_encoding: StrOverlayTypeRecord,
    pub t_loc_value: StrOverlayTypeRecord,
    pub t_loc_interp: StrOverlayTypeRecord,
    pub t_charset: StrOverlayTypeRecord,
}

unsafe impl Sync for StrOverlayTypes {}
unsafe impl Send for StrOverlayTypes {}

fn make_type(mangled: &str, name: &'static str, size: usize) -> StrOverlayTypeRecord {
    let desc = alloc_nominal_descriptor(0x0000_0051, name);
    let (meta, _) = intern_mangled_type(mangled, KIND_STRUCT, size, 8, desc as *const c_void);
    StrOverlayTypeRecord { meta, desc }
}

static STR_TYPES: OnceLock<StrOverlayTypes> = OnceLock::new();

pub fn str_overlay_types() -> &'static StrOverlayTypes {
    STR_TYPES.get_or_init(|| StrOverlayTypes {
        t_encoding: make_type("SS10FoundationE8EncodingV", "String.Encoding", 8),
        t_loc_value: make_type("SS10FoundationE17LocalizationValueV", "String.LocalizationValue", 16),
        t_loc_interp: make_type("SS10FoundationE17LocalizationValueV19StringInterpolationV", "String.LocalizationValue.StringInterpolation", 16),
        t_charset: make_type("10Foundation12CharacterSetV", "CharacterSet", 8),
    })
}

pub extern "C" fn ma_encoding(_req: usize) -> MetadataResponse {
    MetadataResponse {
        value: str_overlay_types().t_encoding.meta,
        state: 0,
    }
}

pub extern "C" fn ma_loc_value(_req: usize) -> MetadataResponse {
    MetadataResponse {
        value: str_overlay_types().t_loc_value.meta,
        state: 0,
    }
}

pub extern "C" fn ma_loc_interp(_req: usize) -> MetadataResponse {
    MetadataResponse {
        value: str_overlay_types().t_loc_interp.meta,
        state: 0,
    }
}

pub extern "C" fn ma_charset(_req: usize) -> MetadataResponse {
    MetadataResponse {
        value: str_overlay_types().t_charset.meta,
        state: 0,
    }
}

// --- Darwin x86_64 `swiftcc` Bodies ---

extern "C" fn body_sp_replacing(f: &mut SwiftFrame) {
    let s = read_str_proto(f.self_);
    let target = read_str_proto(f.arg(0));
    let repl = read_str_proto(f.arg(1));
    let opts = f.arg(2);
    let r_lo = f.arg(3);
    let r_hi = f.arg(4);
    let r_is_nil = f.arg(5);
    let out = if (r_is_nil & 1) == 0 && (r_lo & 1) == 1 && (r_hi & 1) == 1 {
        let a = ((r_lo >> 16) as usize).min(s.len());
        let b = ((r_hi >> 16) as usize).min(s.len()).max(a);
        if s.is_char_boundary(a) && s.is_char_boundary(b) {
            let mut res = String::with_capacity(s.len());
            res.push_str(&s[..a]);
            res.push_str(&replace_occurrences_impl(&s[a..b], &target, &repl, opts));
            res.push_str(&s[b..]);
            res
        } else {
            replace_occurrences_impl(&s, &target, &repl, opts)
        }
    } else {
        replace_occurrences_impl(&s, &target, &repl, opts)
    };
    let sw = SwiftString::from_bytes(out.as_bytes());
    f.ret2(sw.count_and_flags, sw.object);
}

extern "C" fn body_sp_trimming(f: &mut SwiftFrame) {
    init_foundation_classes();
    let cs = read_charset_obj(f.arg(0));
    let s = read_str_proto(f.self_);
    let trimmed = s.trim_matches(|c| charset_contains(cs, c));
    let sw = SwiftString::from_bytes(trimmed.as_bytes());
    f.ret2(sw.count_and_flags, sw.object);
}

extern "C" fn body_sp_components_str(f: &mut SwiftFrame) {
    let s = read_str_proto(f.self_);
    let sep = read_str_proto(f.arg(0));
    let parts: Vec<String> = if sep.is_empty() {
        vec![s]
    } else {
        s.split(&sep).map(ToOwned::to_owned).collect()
    };
    f.ret1(alloc_swift_string_array(&parts));
}

extern "C" fn body_sp_components_cs(f: &mut SwiftFrame) {
    init_foundation_classes();
    let cs = read_charset_obj(f.arg(0));
    let s = read_str_proto(f.self_);
    let parts: Vec<String> = s
        .split(|c| charset_contains(cs, c))
        .map(ToOwned::to_owned)
        .collect();
    f.ret1(alloc_swift_string_array(&parts));
}

extern "C" fn body_sp_range_of(f: &mut SwiftFrame) {
    let s = read_str_proto(f.self_);
    let needle = read_str_proto(f.arg(0));
    let opts = f.arg(1);
    let r_lo = f.arg(2);
    let r_hi = f.arg(3);
    let r_is_nil = f.arg(4);
    if needle.is_empty() {
        f.ret = [0, 0, 1, 0];
        return;
    }
    let (start_b, end_b) = if r_is_nil == 0 && (r_lo != 0 || r_hi != 0) {
        let a = ((r_lo >> 16) as usize).min(s.len());
        let b = ((r_hi >> 16) as usize).min(s.len()).max(a);
        (a, b)
    } else {
        (0, s.len())
    };
    let hay = s.get(start_b..end_b).unwrap_or("");
    let ci = (opts & 1) != 0;
    let backwards = (opts & 4) != 0;
    let found = if ci {
        let lh = hay.to_lowercase();
        let ln = needle.to_lowercase();
        let idx = if backwards { lh.rfind(&ln) } else { lh.find(&ln) };
        idx.map(|i| (start_b + i, start_b + i + ln.len()))
    } else {
        let idx = if backwards { hay.rfind(&needle) } else { hay.find(&needle) };
        idx.map(|i| (start_b + i, start_b + i + needle.len()))
    };
    if let Some((a, b)) = found {
        f.ret = [((a as u64) << 16) | 1, ((b as u64) << 16) | 1, 0, 0];
    } else {
        f.ret = [0, 0, 1, 0];
    }
}

extern "C" fn body_sp_range_of_char(f: &mut SwiftFrame) {
    init_foundation_classes();
    let cs = read_charset_obj(f.arg(0));
    let opts = f.arg(1);
    let s = read_str_proto(f.self_);
    let backwards = (opts & 4) != 0;
    let found = if backwards {
        s.char_indices()
            .rev()
            .find(|&(_, c)| charset_contains(cs, c))
            .map(|(i, c)| (i, i + c.len_utf8()))
    } else {
        s.char_indices()
            .find(|&(_, c)| charset_contains(cs, c))
            .map(|(i, c)| (i, i + c.len_utf8()))
    };
    if let Some((a, b)) = found {
        f.ret = [((a as u64) << 16) | 1, ((b as u64) << 16) | 1, 0, 0];
    } else {
        f.ret = [0, 0, 1, 0];
    }
}

extern "C" fn body_sp_paragraph_range(f: &mut SwiftFrame) {
    let s = read_str_proto(f.self_);
    f.ret2(1, ((s.len() as u64) << 16) | 1);
}

extern "C" fn body_sp_data_using(f: &mut SwiftFrame) {
    let enc = read_encoding(f.arg(0));
    let lossy = (f.arg(1) & 1) != 0;
    let s = read_str_proto(f.self_);
    match encode_string(&s, enc, lossy) {
        Some(bytes) => {
            let d = SwiftData::from_bytes(&bytes);
            f.ret2(d.w0, d.w1);
        }
        None => f.ret2(0, DATA_NIL_W1),
    }
}

extern "C" fn body_str_data_using(f: &mut SwiftFrame) {
    let enc = read_encoding(f.arg(0));
    let lossy = (f.arg(1) & 1) != 0;
    let s = if f.self_ != 0 && f.arg(2) == 0 && f.arg(3) == 0 {
        read_str_proto(f.self_)
    } else {
        SwiftString {
            count_and_flags: f.arg(2),
            object: f.arg(3),
        }
        .to_utf8_string()
    };
    match encode_string(&s, enc, lossy) {
        Some(bytes) => {
            let d = SwiftData::from_bytes(&bytes);
            f.ret2(d.w0, d.w1);
        }
        None => f.ret2(0, DATA_NIL_W1),
    }
}

extern "C" fn body_str_init_data_enc(f: &mut SwiftFrame) {
    let data = SwiftData {
        w0: f.arg(0),
        w1: f.arg(1),
    };
    let enc = read_encoding(f.arg(2));
    let bytes = data.to_vec();
    match decode_string(&bytes, enc) {
        Some(s) => {
            let sw = SwiftString::from_bytes(s.as_bytes());
            f.ret2(sw.count_and_flags, sw.object);
        }
        None => f.ret2(0, 0),
    }
}

extern "C" fn body_str_init_contents_url(f: &mut SwiftFrame) {
    let url_raw = f.arg(0);
    let nsurl = if is_objc_instance(url_raw as *const c_void) {
        url_raw as *mut c_void
    } else {
        rd64(url_raw) as *mut c_void
    };
    let path = swift_url_path(SwiftURL { nsurl }).to_utf8_string();
    let enc = read_encoding(f.arg(1));
    match std::fs::read(&path) {
        Ok(bytes) => {
            let text = decode_string(&bytes, enc)
                .unwrap_or_else(|| String::from_utf8_lossy(&bytes).into_owned());
            let sw = SwiftString::from_bytes(text.as_bytes());
            f.ret2(sw.count_and_flags, sw.object);
        }
        Err(_) => {
            let sw = SwiftString::from_bytes(&[]);
            f.ret2(sw.count_and_flags, sw.object);
        }
    }
}

extern "C" fn body_str_init_utf16(f: &mut SwiftFrame) {
    let ptr = f.arg(0) as *const u16;
    let count = f.arg(1) as usize;
    let text = if !ptr.is_null() && count > 0 && count < (16 << 20) {
        let units = unsafe { std::slice::from_raw_parts(ptr, count) };
        String::from_utf16_lossy(units)
    } else {
        String::new()
    };
    let sw = SwiftString::from_bytes(text.as_bytes());
    f.ret2(sw.count_and_flags, sw.object);
}

extern "C" fn body_sp_contains(f: &mut SwiftFrame) {
    let s = read_str_proto(f.self_);
    let needle = read_str_proto(f.arg(0));
    f.ret1((!needle.is_empty() && s.contains(&needle)) as u64);
}

extern "C" fn body_sp_ci_contains(f: &mut SwiftFrame) {
    let s = read_str_proto(f.self_).to_lowercase();
    let needle = read_str_proto(f.arg(0)).to_lowercase();
    f.ret1((!needle.is_empty() && s.contains(&needle)) as u64);
}

extern "C" fn body_sp_compare_opts(f: &mut SwiftFrame) {
    let a = read_str_proto(f.self_);
    let b = read_str_proto(f.arg(0));
    let opts = f.arg(1);
    let ord = if (opts & 1) != 0 {
        a.to_lowercase().cmp(&b.to_lowercase())
    } else {
        a.cmp(&b)
    };
    f.ret1(compare_ordering_to_ns(ord));
}

extern "C" fn body_sp_ci_compare(f: &mut SwiftFrame) {
    let a = read_str_proto(f.self_).to_lowercase();
    let b = read_str_proto(f.arg(0)).to_lowercase();
    f.ret1(compare_ordering_to_ns(a.cmp(&b)));
}

extern "C" fn body_sp_std_compare(f: &mut SwiftFrame) {
    let a = read_str_proto(f.self_);
    let b = read_str_proto(f.arg(0));
    f.ret1(compare_ordering_to_ns(a.cmp(&b)));
}

extern "C" fn body_sp_capitalized(f: &mut SwiftFrame) {
    let s = read_str_proto(f.self_);
    let mut out = String::with_capacity(s.len());
    let mut cap = true;
    for ch in s.chars() {
        if ch.is_alphanumeric() {
            if cap {
                for uc in ch.to_uppercase() {
                    out.push(uc);
                }
                cap = false;
            } else {
                for lc in ch.to_lowercase() {
                    out.push(lc);
                }
            }
        } else {
            out.push(ch);
            cap = true;
        }
    }
    let sw = SwiftString::from_bytes(out.as_bytes());
    f.ret2(sw.count_and_flags, sw.object);
}

extern "C" fn body_sp_uppercased(f: &mut SwiftFrame) {
    let out = read_str_proto(f.self_).to_uppercase();
    let sw = SwiftString::from_bytes(out.as_bytes());
    f.ret2(sw.count_and_flags, sw.object);
}

extern "C" fn body_sp_lowercased(f: &mut SwiftFrame) {
    let out = read_str_proto(f.self_).to_lowercase();
    let sw = SwiftString::from_bytes(out.as_bytes());
    f.ret2(sw.count_and_flags, sw.object);
}

extern "C" fn body_sp_folding(f: &mut SwiftFrame) {
    let s = read_str_proto(f.self_);
    let opts = f.arg(0);
    let out = if (opts & 1) != 0 { s.to_lowercase() } else { s };
    let sw = SwiftString::from_bytes(out.as_bytes());
    f.ret2(sw.count_and_flags, sw.object);
}

extern "C" fn body_sp_identity(f: &mut SwiftFrame) {
    let s = read_str_proto(f.self_);
    let sw = SwiftString::from_bytes(s.as_bytes());
    f.ret2(sw.count_and_flags, sw.object);
}

extern "C" fn body_sp_removing_percent(f: &mut SwiftFrame) {
    let s = read_str_proto(f.self_);
    match percent_decode(&s) {
        Some(dec) => {
            let sw = SwiftString::from_bytes(dec.as_bytes());
            f.ret2(sw.count_and_flags, sw.object);
        }
        None => f.ret2(0, 0),
    }
}

extern "C" fn body_sp_hash(f: &mut SwiftFrame) {
    let s = read_str_proto(f.self_);
    let sw = SwiftString::from_bytes(s.as_bytes());
    f.ret1(swift_string_hash(sw) as u64);
}

extern "C" fn body_sp_c_string(f: &mut SwiftFrame) {
    let s = read_str_proto(f.self_);
    let mut bytes = s.into_bytes();
    bytes.push(0);
    let st = stdlib_types();
    let res = swift_allocate_uninitialized_array(bytes.len(), st.t_int8.meta);
    if !res.elem_ptr.is_null() {
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), res.elem_ptr as *mut u8, bytes.len());
        }
    }
    f.ret1(res.array_storage as u64);
}

extern "C" fn body_sp_write_to_url(f: &mut SwiftFrame) {
    let s = read_str_proto(f.self_);
    let url_raw = f.arg(0);
    let nsurl = if is_objc_instance(url_raw as *const c_void) {
        url_raw as *mut c_void
    } else {
        rd64(url_raw) as *mut c_void
    };
    let path = swift_url_path(SwiftURL { nsurl }).to_utf8_string();
    let enc = read_encoding(f.arg(2));
    if !path.is_empty() {
        if let Some(bytes) = encode_string(&s, enc, true) {
            let _ = std::fs::write(&path, bytes);
        }
    }
}

extern "C" fn body_sp_enumerate_noop(_f: &mut SwiftFrame) {}

extern "C" fn body_str_format(f: &mut SwiftFrame) {
    let fmt = SwiftString {
        count_and_flags: f.arg(0),
        object: f.arg(1),
    }
    .to_utf8_string();
    let sw = SwiftString::from_bytes(fmt.as_bytes());
    f.ret2(sw.count_and_flags, sw.object);
}

extern "C" fn body_str_force_bridge(f: &mut SwiftFrame) {
    init_foundation_classes();
    let ns = f.arg(0) as *const c_void;
    let dst = f.arg(1);
    let s = nsstring_to_string(ns).unwrap_or_default();
    let sw = SwiftString::from_bytes(s.as_bytes());
    if valid_ptr(dst) {
        unsafe {
            *(dst as *mut SwiftString) = sw;
        }
    }
    f.ret1(1);
}

extern "C" fn body_enc_const<const V: u64>(f: &mut SwiftFrame) {
    f.write_indirect_u64(V);
}

extern "C" fn body_enc_eq(f: &mut SwiftFrame) {
    let a = read_encoding(f.arg(0));
    let b = read_encoding(f.arg(1));
    f.ret1((a == b) as u64);
}

extern "C" fn body_enc_init_raw(f: &mut SwiftFrame) {
    f.write_indirect_u64(f.arg(0));
}

extern "C" fn body_enc_get_raw(f: &mut SwiftFrame) {
    let raw = if valid_ptr(f.self_) {
        rd64(f.self_)
    } else {
        read_encoding(f.arg(0))
    };
    f.ret1(raw);
}

/// Extract a byte sequence from a generic `S: Sequence where S.Element == UInt8` indirect parameter
/// (`Foundation.Data`, `Array<UInt8>`, `ContiguousArray<UInt8>`, or `UnsafeBufferPointer<UInt8>`).
fn read_byte_sequence(bytes_ptr: u64, seq_meta: u64) -> Option<Vec<u8>> {
    if !valid_ptr(bytes_ptr) {
        return None;
    }
    let ft = crate::foundation_overlay::foundation_types();
    if seq_meta == ft.t_data.meta as u64 {
        let d = SwiftData {
            w0: rd64(bytes_ptr),
            w1: rd64(bytes_ptr + 8),
        };
        return Some(d.to_vec());
    }
    // Check if the indirect value looks like a 16-byte `Foundation.Data` (e.g. from Data._Representation)
    let w0 = rd64(bytes_ptr);
    let w1 = rd64(bytes_ptr + 8);
    let dtag = w1 >> 62;
    if dtag == 3 && w0 == 0 {
        return Some(Vec::new());
    }
    if dtag == 1 || dtag == 2 {
        let storage_ptr = w1 & 0x3fff_ffff_ffff_ffff;
        if valid_ptr(storage_ptr)
            && rd64(storage_ptr) == crate::data_overlay::data_storage_class_meta() as u64
        {
            return Some(SwiftData { w0, w1 }.to_vec());
        }
    }
    // Check 1-word Swift `Array<UInt8>` / `ContiguousArray<UInt8>` storage pointer (`+0x10` = count, `+0x20` = bytes)
    if valid_ptr(w0) {
        let count = rd64(w0 + 0x10) as usize;
        if count <= 64 * 1024 * 1024 {
            let cap = rd64(w0 + 0x18) >> 1;
            if count == 0 || cap >= count as u64 {
                let ptr = (w0 + 0x20) as *const u8;
                return Some(unsafe { std::slice::from_raw_parts(ptr, count).to_vec() });
            }
        }
    }
    // Fallback: UnsafeBufferPointer<UInt8> (base_ptr, count)
    if (w0 as usize) >= 0x1000 && (w0 as usize) < 0x0000_8000_0000_0000 && w1 <= 64 * 1024 * 1024 {
        return Some(unsafe { std::slice::from_raw_parts(w0 as *const u8, w1 as usize).to_vec() });
    }
    // Inline Data (len <= 14) when seq_meta wasn't matched directly
    let inline_len = ((w1 >> 56) & 0x0f) as usize;
    if dtag == 0 && inline_len <= 14 {
        return Some(SwiftData { w0, w1 }.to_vec());
    }
    None
}

extern "C" fn body_str_init_bytes_encoding(f: &mut SwiftFrame) {
    // String.init?<S: Sequence>(bytes: S, encoding: String.Encoding) where S.Element == UInt8
    // arg(0) = &bytes (*const S), arg(1) = &encoding (*const Encoding), arg(2) = S meta, arg(3) = S: Sequence WT
    let enc = read_encoding(f.arg(1));
    let Some(bytes) = read_byte_sequence(f.arg(0), f.arg(2)) else {
        f.ret2(0, 0);
        return;
    };
    match decode_string(&bytes, enc) {
        Some(s) => {
            let sw = SwiftString::from_bytes(s.as_bytes());
            f.ret2(sw.count_and_flags, sw.object);
        }
        None => f.ret2(0, 0),
    }
}

extern "C" fn body_loc_value_literal(f: &mut SwiftFrame) {
    let sw = SwiftString {
        count_and_flags: f.arg(0),
        object: f.arg(1),
    };
    if valid_ptr(f.indirect) {
        unsafe {
            *(f.indirect as *mut SwiftString) = sw;
        }
    }
    f.ret2(sw.count_and_flags, sw.object);
}

extern "C" fn body_loc_interp_init(f: &mut SwiftFrame) {
    let sw = SwiftString::from_bytes(&[]);
    if valid_ptr(f.indirect) {
        unsafe {
            *(f.indirect as *mut SwiftString) = sw;
        }
    }
    f.ret2(sw.count_and_flags, sw.object);
}

extern "C" fn body_loc_interp_append_str(f: &mut SwiftFrame) {
    if !valid_ptr(f.self_) {
        return;
    }
    let mut cur = unsafe { *(f.self_ as *const SwiftString) }.to_utf8_string();
    let add = SwiftString {
        count_and_flags: f.arg(0),
        object: f.arg(1),
    }
    .to_utf8_string();
    cur.push_str(&add);
    unsafe {
        *(f.self_ as *mut SwiftString) = SwiftString::from_bytes(cur.as_bytes());
    }
}

extern "C" fn body_loc_interp_append_noop(_f: &mut SwiftFrame) {}

extern "C" fn body_str_init_localized_val(f: &mut SwiftFrame) {
    let s = read_str_proto(f.arg(0));
    let sw = SwiftString::from_bytes(s.as_bytes());
    f.ret2(sw.count_and_flags, sw.object);
}

extern "C" fn body_str_init_localized_key(f: &mut SwiftFrame) {
    // key StaticString = (ptr, len, flags) in args 0..3
    let ptr = f.arg(0) as *const u8;
    let len = f.arg(1) as usize;
    let text = if !ptr.is_null() && len > 0 && len < 65536 {
        String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(ptr, len) }).into_owned()
    } else {
        String::new()
    };
    let sw = SwiftString::from_bytes(text.as_bytes());
    f.ret2(sw.count_and_flags, sw.object);
}

extern "C" fn body_str_from_attr_chars(f: &mut SwiftFrame) {
    let s = read_str_proto(f.arg(0));
    let sw = SwiftString::from_bytes(s.as_bytes());
    f.ret2(sw.count_and_flags, sw.object);
}

fn charset_class_sel(sel: &str) -> u64 {
    init_foundation_classes();
    let cname = CString::new("NSCharacterSet").unwrap();
    let cls = objc_getClass(cname.as_ptr()) as *mut c_void;
    objc_msgSend(cls, intern_sel(sel), 0, 0, 0, 0) as u64
}

extern "C" fn body_cs_whitespaces(f: &mut SwiftFrame) {
    f.write_indirect_u64(charset_class_sel("whitespaceCharacterSet"));
}

extern "C" fn body_cs_ws_nl(f: &mut SwiftFrame) {
    f.write_indirect_u64(charset_class_sel("whitespaceAndNewlineCharacterSet"));
}

extern "C" fn body_cs_alnum(f: &mut SwiftFrame) {
    f.write_indirect_u64(charset_class_sel("alphanumericCharacterSet"));
}

extern "C" fn body_cs_digits(f: &mut SwiftFrame) {
    f.write_indirect_u64(charset_class_sel("decimalDigitCharacterSet"));
}

extern "C" fn body_cs_url_query(f: &mut SwiftFrame) {
    f.write_indirect_u64(charset_class_sel("URLQueryAllowedCharacterSet"));
}

extern "C" fn body_cs_url_path(f: &mut SwiftFrame) {
    f.write_indirect_u64(charset_class_sel("URLPathAllowedCharacterSet"));
}

extern "C" fn body_cs_with_chars(f: &mut SwiftFrame) {
    init_foundation_classes();
    let s = SwiftString {
        count_and_flags: f.arg(0),
        object: f.arg(1),
    }
    .to_utf8_string();
    let ns_s = obuntu_abi_foundation::strings::nsstring_from_str(&s);
    let cname = CString::new("NSCharacterSet").unwrap();
    let cls = objc_getClass(cname.as_ptr()) as *mut c_void;
    let cs = objc_msgSend(
        cls,
        intern_sel("characterSetWithCharactersInString:"),
        ns_s as usize,
        0,
        0,
        0,
    ) as u64;
    f.write_indirect_u64(cs);
}

/// `static String._fromUTF8Repairing(_: UnsafeBufferPointer<UInt8>) -> (result: String,
/// repairsMade: Bool)`: decodes UTF-8, replacing each maximal ill-formed subsequence with
/// U+FFFD (the same substitution policy the Swift stdlib and Rust both use).
extern "C" fn body_string_from_utf8_repairing(f: &mut SwiftFrame) {
    let (ptr, len) = (f.arg(0) as *const u8, f.arg(1) as usize);
    let bytes: &[u8] = if ptr.is_null() || len == 0 { &[] } else { unsafe { std::slice::from_raw_parts(ptr, len) } };
    let (s, repaired) = match String::from_utf8_lossy(bytes) {
        std::borrow::Cow::Borrowed(b) => (SwiftString::from_bytes(b.as_bytes()), false),
        std::borrow::Cow::Owned(o) => (SwiftString::from_bytes(o.as_bytes()), true),
    };
    f.ret[0] = s.count_and_flags;
    f.ret[1] = s.object;
    f.ret[2] = repaired as u64;
}

// --- x86_64 `swiftcc` Assembly Entries ---

#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_string_from_utf8_repairing, body_string_from_utf8_repairing);

#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sp_replacing, body_sp_replacing);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sp_trimming, body_sp_trimming);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sp_comp_str, body_sp_components_str);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sp_comp_cs, body_sp_components_cs);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sp_range_of, body_sp_range_of);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sp_range_char, body_sp_range_of_char);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sp_para_range, body_sp_paragraph_range);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sp_data_using, body_sp_data_using);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_str_data_using, body_str_data_using);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_str_init_data, body_str_init_data_enc);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_str_init_url, body_str_init_contents_url);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_str_init_utf16, body_str_init_utf16);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sp_contains, body_sp_contains);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sp_ci_contains, body_sp_ci_contains);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sp_compare_opts, body_sp_compare_opts);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sp_ci_compare, body_sp_ci_compare);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sp_std_compare, body_sp_std_compare);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sp_capitalized, body_sp_capitalized);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sp_uppercased, body_sp_uppercased);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sp_lowercased, body_sp_lowercased);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sp_folding, body_sp_folding);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sp_identity, body_sp_identity);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sp_rm_percent, body_sp_removing_percent);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sp_hash, body_sp_hash);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sp_cstring, body_sp_c_string);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sp_write_url, body_sp_write_to_url);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sp_enum_noop, body_sp_enumerate_noop);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_str_format, body_str_format);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_str_force_bridge, body_str_force_bridge);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_enc_ascii, body_enc_const::<ENC_ASCII>);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_enc_utf8, body_enc_const::<ENC_UTF8>);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_enc_latin1, body_enc_const::<ENC_ISO_LATIN1>);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_enc_non_lossy_ascii, body_enc_const::<ENC_NON_LOSSY_ASCII>);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_enc_sjis, body_enc_const::<ENC_SHIFT_JIS>);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_enc_utf16, body_enc_const::<ENC_UTF16>);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_enc_utf16be, body_enc_const::<ENC_UTF16_BE>);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_enc_utf16le, body_enc_const::<ENC_UTF16_LE>);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_enc_utf32, body_enc_const::<ENC_UTF32>);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_enc_utf32be, body_enc_const::<ENC_UTF32_BE>);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_enc_utf32le, body_enc_const::<ENC_UTF32_LE>);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_enc_eq, body_enc_eq);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_enc_init_raw, body_enc_init_raw);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_enc_get_raw, body_enc_get_raw);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_str_init_bytes_enc, body_str_init_bytes_encoding);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_loc_val_lit, body_loc_value_literal);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_loc_interp_init, body_loc_interp_init);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_loc_interp_add, body_loc_interp_append_str);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_loc_interp_noop, body_loc_interp_append_noop);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_str_loc_val, body_str_init_localized_val);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_str_loc_key, body_str_init_localized_key);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_str_attr_chars, body_str_from_attr_chars);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_cs_ws, body_cs_whitespaces);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_cs_ws_nl, body_cs_ws_nl);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_cs_alnum, body_cs_alnum);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_cs_digits, body_cs_digits);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_cs_url_q, body_cs_url_query);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_cs_url_p, body_cs_url_path);
// --- Stdlib Collection<String>.joined(separator:) & String/Substring/Character case transforms ---

#[inline]
fn is_valid_string_array_storage(addr: usize) -> bool {
    if !valid_ptr(addr as u64) {
        return false;
    }
    if addr == empty_array_storage_ptr() as usize {
        return true;
    }
    let isa = unsafe { *(addr as *const usize) };
    if isa != 0 && (isa < 0x1000 || isa >= 0x0000_8000_0000_0000) {
        return false;
    }
    let count = unsafe { *((addr + 0x10) as *const usize) };
    let cap_flags = unsafe { *((addr + 0x18) as *const usize) };
    count <= 1_000_000 && (count == 0 || cap_flags >= count)
}

fn read_strings_from_storage(storage_addr: usize) -> Vec<String> {
    if storage_addr == empty_array_storage_ptr() as usize {
        return Vec::new();
    }
    let count = unsafe { *((storage_addr + 0x10) as *const usize) };
    if count == 0 || count > 1_000_000 {
        return Vec::new();
    }
    let elems = (storage_addr + 0x20) as *const SwiftString;
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let sw = unsafe { *elems.add(i) };
        out.push(sw.to_utf8_string());
    }
    out
}

fn read_strings_from_nsarray(arr: *mut c_void) -> Vec<String> {
    nsarray_to_vec(arr)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|p| nsstring_to_string(p as *const c_void))
        .collect()
}

fn extract_string_collection(self_reg: u64) -> Vec<String> {
    if !valid_ptr(self_reg) {
        return Vec::new();
    }
    let self_addr = self_reg as usize;
    // Standard Swift `Array<String>` passed indirectly via `r13`: `*(r13)` is `*const _ContiguousArrayStorage`
    // (or bridged `NSArray*`, or `_swiftEmptyArrayStorage`).
    let w0 = unsafe { *(self_addr as *const usize) };
    if w0 == empty_array_storage_ptr() as usize {
        return Vec::new();
    }
    if valid_ptr(w0 as u64) {
        if is_objc_instance(w0 as *const c_void) {
            return read_strings_from_nsarray(w0 as *mut c_void);
        }
        if is_valid_string_array_storage(w0) {
            return read_strings_from_storage(w0);
        }
    }
    // Fallback: direct `NSArray*` or direct `SwiftArrayStorage*` passed in `r13`.
    if is_objc_instance(self_addr as *const c_void) {
        return read_strings_from_nsarray(self_addr as *mut c_void);
    }
    if is_valid_string_array_storage(self_addr) {
        return read_strings_from_storage(self_addr);
    }
    Vec::new()
}

/// `BidirectionalCollection<Element == String>.joined(separator:)` and
/// `Sequence<Element: StringProtocol>.joined(separator:)`:
/// `r13` = `&self`, `rdi, rsi` = `separator: String`, `rdx` = `Self` metadata, `rcx` = witness table.
extern "C" fn body_collection_joined(f: &mut SwiftFrame) {
    let sep = SwiftString {
        count_and_flags: f.arg(0),
        object: f.arg(1),
    }
    .to_utf8_string();
    let parts = extract_string_collection(f.self_);
    let joined = parts.join(&sep);
    let sw = SwiftString::from_bytes(joined.as_bytes());
    f.ret2(sw.count_and_flags, sw.object);
}

/// Default argument 0 generator for `joined(separator: String = "")`.
extern "C" fn body_joined_default_sep(f: &mut SwiftFrame) {
    let sw = SwiftString::from_bytes(&[]);
    f.ret2(sw.count_and_flags, sw.object);
}

#[inline]
fn read_value_string_self(f: &SwiftFrame) -> String {
    let (w0, w1) = (f.arg(0), f.arg(1));
    if w0 == 0 && w1 == 0 && valid_ptr(f.self_) {
        return unsafe { *(f.self_ as *const SwiftString) }.to_utf8_string();
    }
    SwiftString {
        count_and_flags: w0,
        object: w1,
    }
    .to_utf8_string()
}

extern "C" fn body_val_string_lowercased(f: &mut SwiftFrame) {
    let out = read_value_string_self(f).to_lowercase();
    let sw = SwiftString::from_bytes(out.as_bytes());
    f.ret2(sw.count_and_flags, sw.object);
}

extern "C" fn body_val_string_uppercased(f: &mut SwiftFrame) {
    let out = read_value_string_self(f).to_uppercase();
    let sw = SwiftString::from_bytes(out.as_bytes());
    f.ret2(sw.count_and_flags, sw.object);
}

#[inline]
fn looks_like_swift_string_word1(w1: u64) -> bool {
    let top = w1 >> 60;
    top >= 0x8 || (valid_ptr(w1) && is_objc_instance(w1 as *const c_void))
}

/// Read a Swift 5 `Substring` (`Slice<String>` = 4 words: `(_startIndex, _endIndex, _base)`
/// or `(_base, _startIndex, _endIndex)`) passed either directly in `(rdi..rcx)` or indirectly in `r13`.
fn read_substring_self(f: &SwiftFrame) -> String {
    let (w0, w1, w2, w3) = if f.arg(0) == 0 && f.arg(1) == 0 && f.arg(2) == 0 && f.arg(3) == 0 && valid_ptr(f.self_) {
        let p = f.self_ as *const u64;
        unsafe { (*p, *p.add(1), *p.add(2), *p.add(3)) }
    } else {
        (f.arg(0), f.arg(1), f.arg(2), f.arg(3))
    };
    let (base_sw, start_raw, end_raw) = if looks_like_swift_string_word1(w3) {
        (SwiftString { count_and_flags: w2, object: w3 }, w0, w1)
    } else if looks_like_swift_string_word1(w1) {
        (SwiftString { count_and_flags: w0, object: w1 }, w2, w3)
    } else {
        return SwiftString { count_and_flags: w0, object: w1 }.to_utf8_string();
    };
    let full = base_sw.to_utf8_string();
    if start_raw == 0 && end_raw == 0 {
        return full;
    }
    let lo = ((start_raw >> 16) as usize).min(full.len());
    let hi = ((end_raw >> 16) as usize).clamp(lo, full.len());
    if full.is_char_boundary(lo) && full.is_char_boundary(hi) {
        full[lo..hi].to_owned()
    } else {
        full
    }
}

extern "C" fn body_substring_lowercased(f: &mut SwiftFrame) {
    let out = read_substring_self(f).to_lowercase();
    let sw = SwiftString::from_bytes(out.as_bytes());
    f.ret2(sw.count_and_flags, sw.object);
}

extern "C" fn body_substring_uppercased(f: &mut SwiftFrame) {
    let out = read_substring_self(f).to_uppercase();
    let sw = SwiftString::from_bytes(out.as_bytes());
    f.ret2(sw.count_and_flags, sw.object);
}

#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_coll_joined, body_collection_joined);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_joined_default_sep, body_joined_default_sep);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_val_str_lower, body_val_string_lowercased);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_val_str_upper, body_val_string_uppercased);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_substr_lower, body_substring_lowercased);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_substr_upper, body_substring_uppercased);

#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_cs_chars, body_cs_with_chars);

#[inline]
fn floor_char_boundary(s: &str, mut idx: usize) -> usize {
    idx = idx.min(s.len());
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

extern "C" fn body_str_index_offset_limited(f: &mut SwiftFrame) {
    // String.index(_ i: Index, offsetBy distance: Int, limitedBy limit: Index) -> Index?
    // Non-mutating value method on 2-word `String`: `self` is ALWAYS in `(arg(3), arg(4))`, never `r13`.
    let s = SwiftString { count_and_flags: f.arg(3), object: f.arg(4) }.to_utf8_string();
    let start_off = ((f.arg(0) >> 16) as usize).min(s.len());
    let dist = f.arg(1) as isize;
    let limit_off = ((f.arg(2) >> 16) as usize).min(s.len());
    let chars: Vec<usize> = s.char_indices().map(|(b, _)| b).chain(std::iter::once(s.len())).collect();
    let cur_ci = chars.iter().position(|&b| b >= start_off).unwrap_or(chars.len() - 1) as isize;
    let lim_ci = chars.iter().position(|&b| b >= limit_off).unwrap_or(chars.len() - 1) as isize;
    let target_ci = cur_ci + dist;
    let out_of_bounds = target_ci < 0
        || (target_ci as usize) >= chars.len()
        || (dist > 0 && cur_ci <= lim_ci && target_ci > lim_ci)
        || (dist < 0 && cur_ci >= lim_ci && target_ci < lim_ci);
    if out_of_bounds {
        f.ret2(0, 1); // Optional<String.Index>.none
    } else {
        let byte_off = chars[target_ci as usize] as u64;
        f.ret2((byte_off << 16) | 1, 0); // .some(Index)
    }
}

extern "C" fn body_str_index_offset(f: &mut SwiftFrame) {
    // String.index(_ i: Index, offsetBy distance: Int) -> Index
    // `self` is passed by value in `(arg(2), arg(3))`.
    let s = SwiftString { count_and_flags: f.arg(2), object: f.arg(3) }.to_utf8_string();
    let start_off = ((f.arg(0) >> 16) as usize).min(s.len());
    let dist = f.arg(1) as isize;
    let chars: Vec<usize> = s.char_indices().map(|(b, _)| b).chain(std::iter::once(s.len())).collect();
    let cur_ci = chars.iter().position(|&b| b >= start_off).unwrap_or(chars.len() - 1) as isize;
    let target_ci = (cur_ci + dist).clamp(0, (chars.len() - 1) as isize) as usize;
    let byte_off = chars[target_ci] as u64;
    f.ret1((byte_off << 16) | 1);
}

extern "C" fn body_str_index_after(f: &mut SwiftFrame) {
    // String.index(after i: Index) -> Index: `self` is in `(arg(1), arg(2))`.
    let s = SwiftString { count_and_flags: f.arg(1), object: f.arg(2) }.to_utf8_string();
    let start_off = floor_char_boundary(&s, (f.arg(0) >> 16) as usize);
    let next_off = s[start_off..]
        .chars()
        .next()
        .map(|c| start_off + c.len_utf8())
        .unwrap_or(s.len());
    f.ret1(((next_off as u64) << 16) | 1);
}

extern "C" fn body_str_index_before(f: &mut SwiftFrame) {
    // String.index(before i: Index) -> Index: `self` is in `(arg(1), arg(2))`.
    let s = SwiftString { count_and_flags: f.arg(1), object: f.arg(2) }.to_utf8_string();
    let start_off = floor_char_boundary(&s, (f.arg(0) >> 16) as usize);
    let prev_off = s[..start_off]
        .char_indices()
        .next_back()
        .map(|(b, _)| b)
        .unwrap_or(0);
    f.ret1(((prev_off as u64) << 16) | 1);
}

extern "C" fn body_str_distance(f: &mut SwiftFrame) {
    // String.distance(from start: Index, to end: Index) -> Int: `self` is in `(arg(2), arg(3))`.
    let s = SwiftString { count_and_flags: f.arg(2), object: f.arg(3) }.to_utf8_string();
    let a = floor_char_boundary(&s, (f.arg(0) >> 16) as usize);
    let b = floor_char_boundary(&s, (f.arg(1) >> 16) as usize);
    let d: isize = if a <= b {
        s[a..b].chars().count() as isize
    } else {
        -(s[b..a].chars().count() as isize)
    };
    f.ret1(d as u64);
}

/// `String.subscript(r: Range<String.Index>) -> Substring` (`_$sSSySsSnySS5IndexVGcig`):
/// Inputs: `arg(0)=lower`, `arg(1)=upper`, `arg(2)=self._countAndFlags`, `arg(3)=self._object`.
/// Returns 4 registers: `(rax=lower, rdx=upper, rcx=countAndFlags, r8=object)` with `object` retained.
extern "C" fn body_str_subscript_range(f: &mut SwiftFrame) {
    let lower = f.arg(0);
    let upper = f.arg(1);
    let count_and_flags = f.arg(2);
    let obj = f.arg(3);
    crate::heap::swift_bridgeObjectRetain(obj as *mut c_void);
    f.ret4(lower, upper, count_and_flags, obj);
}

/// `String.init(_ substring: Substring)` (`_$sSSySSSs_tcfC`):
/// Inputs: `(arg(0)=lower, arg(1)=upper, arg(2)=countAndFlags, arg(3)=object)`.
extern "C" fn body_str_init_substring(f: &mut SwiftFrame) {
    let sub = read_substring_self(f);
    let sw = SwiftString::from_bytes(sub.as_bytes());
    f.ret2(sw.count_and_flags, sw.object);
}

/// `String.append<S: Sequence>(contentsOf newElements: S) where S.Element == Character`
/// (`_$sSS6append10contentsOfyx_tSTRzSJ7ElementRtzlF`):
/// `arg(0)` points to `S` (typically 4-word `Substring` or 2-word `String`), `arg(1)` = `S.Type`,
/// `f.self_` (`r13`) = `&mut SwiftString`.
extern "C" fn body_str_append_contents_of(f: &mut SwiftFrame) {
    if !valid_ptr(f.self_) || !valid_ptr(f.arg(0)) {
        return;
    }
    let src_ptr = f.arg(0) as *const u64;
    let meta = f.arg(1) as usize;
    let st = stdlib_types();
    let extra = if meta == st.t_string.meta as usize {
        unsafe { *(src_ptr as *const SwiftString) }.to_utf8_string()
    } else {
        // 4-word Substring `(lower, upper, count_and_flags, object)` or `(count_and_flags, object, lower, upper)`
        let (w0, w1, w2, w3) = unsafe { (*src_ptr, *src_ptr.add(1), *src_ptr.add(2), *src_ptr.add(3)) };
        let (base_sw, start_raw, end_raw) = if looks_like_swift_string_word1(w3) {
            (SwiftString { count_and_flags: w2, object: w3 }, w0, w1)
        } else if looks_like_swift_string_word1(w1) {
            (SwiftString { count_and_flags: w0, object: w1 }, w2, w3)
        } else {
            (SwiftString { count_and_flags: w0, object: w1 }, 0, 0)
        };
        let full = base_sw.to_utf8_string();
        if start_raw == 0 && end_raw == 0 {
            full
        } else {
            let lo = floor_char_boundary(&full, (start_raw >> 16) as usize);
            let hi = floor_char_boundary(&full, (end_raw >> 16) as usize).max(lo);
            full[lo..hi].to_owned()
        }
    };
    let dst = unsafe { &mut *(f.self_ as *mut SwiftString) };
    let mut combined = dst.to_utf8_string();
    combined.push_str(&extra);
    let old_obj = dst.object;
    *dst = SwiftString::from_bytes(combined.as_bytes());
    crate::heap::swift_bridgeObjectRelease(old_obj as *mut c_void);
}

#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_str_idx_off_lim, body_str_index_offset_limited);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_str_idx_off, body_str_index_offset);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_str_idx_after, body_str_index_after);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_str_idx_before, body_str_index_before);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_str_distance, body_str_distance);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_str_sub_range, body_str_subscript_range);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_str_init_substr, body_str_init_substring);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_str_append_contents, body_str_append_contents_of);

pub fn register_string_overlay_symbols(syms: &mut HashMap<&'static str, usize>) {
    let st = str_overlay_types();

    // Type metadata & descriptors
    syms.insert("_$sSS10FoundationE8EncodingVMa", ma_encoding as *const () as usize);
    syms.insert("_$sSS10FoundationE8EncodingVMn", st.t_encoding.desc as usize);
    syms.insert("_$sSS10FoundationE8EncodingVN", st.t_encoding.meta as usize);
    syms.insert("_$sSS10FoundationE17LocalizationValueVMa", ma_loc_value as *const () as usize);
    syms.insert("_$sSS10FoundationE17LocalizationValueVMn", st.t_loc_value.desc as usize);
    syms.insert("_$sSS10FoundationE17LocalizationValueVN", st.t_loc_value.meta as usize);
    syms.insert("_$sSS10FoundationE17LocalizationValueV19StringInterpolationVMa", ma_loc_interp as *const () as usize);
    syms.insert("_$sSS10FoundationE17LocalizationValueV19StringInterpolationVMn", st.t_loc_interp.desc as usize);
    syms.insert("_$sSS10FoundationE17LocalizationValueV19StringInterpolationVN", st.t_loc_interp.meta as usize);
    syms.insert("_$s10Foundation12CharacterSetVMa", ma_charset as *const () as usize);
    syms.insert("_$s10Foundation12CharacterSetVMn", st.t_charset.desc as usize);
    syms.insert("_$s10Foundation12CharacterSetVN", st.t_charset.meta as usize);

    // Conformance descriptors
    static ENC_CONFS: OnceLock<(usize, usize)> = OnceLock::new();
    let &(c_eq, c_hash) = ENC_CONFS.get_or_init(|| {
        (
            Box::into_raw(Box::new([1usize, st.t_encoding.desc as usize, 0, 0])) as usize,
            Box::into_raw(Box::new([2usize, st.t_encoding.desc as usize, 0, 0])) as usize,
        )
    });
    syms.insert("_$sSS10FoundationE8EncodingVSQAAMc", c_eq);
    syms.insert("_$sSS10FoundationE8EncodingVSHAAMc", c_hash);

    #[cfg(target_arch = "x86_64")]
    let funcs: &[(&'static str, usize)] = &[
        // StringProtocol Foundation extensions (`_$sSy10FoundationE*`)
        ("_$sSy10FoundationE20replacingOccurrences2of4with7options5rangeSSqd___qd_0_So22NSStringCompareOptionsVSnySS5IndexVGSgtSyRd__SyRd_0_r0_lF", crate::swift_entry_addr!(obuntu_aot_sp_replacing)),
        ("_$sSS18_fromUTF8RepairingySS6result_Sb11repairsMadetSRys5UInt8VGFZ", crate::swift_entry_addr!(obuntu_aot_string_from_utf8_repairing)),
        ("_$sSy10FoundationE18trimmingCharacters2inSSAA12CharacterSetV_tF", crate::swift_entry_addr!(obuntu_aot_sp_trimming)),
        ("_$sSy10FoundationE10components11separatedBySaySSGqd___tSyRd__lF", crate::swift_entry_addr!(obuntu_aot_sp_comp_str)),
        ("_$sSy10FoundationE10components11separatedBySaySSGAA12CharacterSetV_tF", crate::swift_entry_addr!(obuntu_aot_sp_comp_cs)),
        ("_$sSy10FoundationE5range2of7optionsAB6localeSnySS5IndexVGSgqd___So22NSStringCompareOptionsVAiA6LocaleVSgtSyRd__lF", crate::swift_entry_addr!(obuntu_aot_sp_range_of)),
        ("_$sSy10FoundationE16rangeOfCharacter4from7options0B0SnySS5IndexVGSgAA0D3SetV_So22NSStringCompareOptionsVAItF", crate::swift_entry_addr!(obuntu_aot_sp_range_char)),
        ("_$sSy10FoundationE14paragraphRange3forSnySS5IndexVGqd___tSXRd__AE5BoundRtd__lF", crate::swift_entry_addr!(obuntu_aot_sp_para_range)),
        ("_$sSy10FoundationE4data5using20allowLossyConversionAA4DataVSgSSAAE8EncodingV_SbtF", crate::swift_entry_addr!(obuntu_aot_sp_data_using)),
        ("_$sSy10FoundationE8containsySbqd__SyRd__lF", crate::swift_entry_addr!(obuntu_aot_sp_contains)),
        ("_$sSy10FoundationE32localizedCaseInsensitiveContainsySbqd__SyRd__lF", crate::swift_entry_addr!(obuntu_aot_sp_ci_contains)),
        ("_$sSy10FoundationE7compare_7options5range6localeSo18NSComparisonResultVqd___So22NSStringCompareOptionsVSnySS5IndexVGSgAA6LocaleVSgtSyRd__lF", crate::swift_entry_addr!(obuntu_aot_sp_compare_opts)),
        ("_$sSy10FoundationE22caseInsensitiveCompareySo18NSComparisonResultVqd__SyRd__lF", crate::swift_entry_addr!(obuntu_aot_sp_ci_compare)),
        ("_$sSy10FoundationE31localizedCaseInsensitiveCompareySo18NSComparisonResultVqd__SyRd__lF", crate::swift_entry_addr!(obuntu_aot_sp_ci_compare)),
        ("_$sSy10FoundationE24localizedStandardCompareySo18NSComparisonResultVqd__SyRd__lF", crate::swift_entry_addr!(obuntu_aot_sp_std_compare)),
        ("_$sSy10FoundationE11capitalizedSSvg", crate::swift_entry_addr!(obuntu_aot_sp_capitalized)),
        ("_$sSy10FoundationE10uppercased4withSSAA6LocaleVSg_tF", crate::swift_entry_addr!(obuntu_aot_sp_uppercased)),
        ("_$sSy10FoundationE10uppercasedSSyF", crate::swift_entry_addr!(obuntu_aot_sp_uppercased)),
        ("_$sSy10FoundationE10lowercased4withSSAA6LocaleVSg_tF", crate::swift_entry_addr!(obuntu_aot_sp_lowercased)),
        ("_$sSy10FoundationE10lowercasedSSyF", crate::swift_entry_addr!(obuntu_aot_sp_lowercased)),
        ("_$sSy10FoundationE7folding7options6localeSSSo22NSStringCompareOptionsV_AA6LocaleVSgtF", crate::swift_entry_addr!(obuntu_aot_sp_folding)),
        ("_$sSy10FoundationE37precomposedStringWithCanonicalMappingSSvg", crate::swift_entry_addr!(obuntu_aot_sp_identity)),
        ("_$sSy10FoundationE23removingPercentEncodingSSSgvg", crate::swift_entry_addr!(obuntu_aot_sp_rm_percent)),
        ("_$sSy10FoundationE17applyingTransform_7reverseSSSgSo08NSStringC0a_SbtF", crate::swift_entry_addr!(obuntu_aot_sp_identity)),
        ("_$sSy10FoundationE4hashSivg", crate::swift_entry_addr!(obuntu_aot_sp_hash)),
        ("_$sSy10FoundationE7cString5usingSays4Int8VGSgSSAAE8EncodingV_tF", crate::swift_entry_addr!(obuntu_aot_sp_cstring)),
        ("_$sSy10FoundationE5write2to10atomically8encodingyAA3URLV_SbSSAAE8EncodingVtKF", crate::swift_entry_addr!(obuntu_aot_sp_write_url)),
        ("_$sSy10FoundationE19enumerateSubstrings2in7options_yqd___So26NSStringEnumerationOptionsVySSSg_SnySS5IndexVGAJSbztctSXRd__AI5BoundRtd__lF", crate::swift_entry_addr!(obuntu_aot_sp_enum_noop)),
        // String Foundation extensions (`_$sSS10FoundationE*`)
        ("_$sSS10FoundationE4data5using20allowLossyConversionAA4DataVSgSSAAE8EncodingV_SbtF", crate::swift_entry_addr!(obuntu_aot_str_data_using)),
        ("_$sSS10FoundationE4data8encodingSSSgAA4DataVh_SSAAE8EncodingVtcfC", crate::swift_entry_addr!(obuntu_aot_str_init_data)),
        ("_$sSS10FoundationE10contentsOf8encodingSSAA3URLVh_SSAAE8EncodingVtKcfC", crate::swift_entry_addr!(obuntu_aot_str_init_url)),
        ("_$sSS10FoundationE14utf16CodeUnits5countSSSPys6UInt16VG_SitcfC", crate::swift_entry_addr!(obuntu_aot_str_init_utf16)),
        ("_$sSS10FoundationE5bytes8encodingSSSgxh_SSAAE8EncodingVtcSTRzs5UInt8V7ElementRtzlufC", crate::swift_entry_addr!(obuntu_aot_str_init_data)),
        ("_$sSS10FoundationE6format_S2Sh_s7CVarArg_pdtcfC", crate::swift_entry_addr!(obuntu_aot_str_format)),
        ("_$sSS10FoundationE25localizedStringWithFormatyS2S_s7CVarArg_pdtFZ", crate::swift_entry_addr!(obuntu_aot_str_format)),
        ("_$sSS10FoundationE26_forceBridgeFromObjectiveC_6resultySo8NSStringC_SSSgztFZ", crate::swift_entry_addr!(obuntu_aot_str_force_bridge)),
        ("_$sSS10FoundationE34_conditionallyBridgeFromObjectiveC_6resultSbSo8NSStringC_SSSgztFZ", crate::swift_entry_addr!(obuntu_aot_str_force_bridge)),
        ("_$sSS10FoundationE11_charactersSSAA16AttributedStringV13CharacterViewV_tcfC", crate::swift_entry_addr!(obuntu_aot_str_attr_chars)),
        ("_$sSS10FoundationEySSs5SliceVyAA16AttributedStringV13CharacterViewVGcfC", crate::swift_entry_addr!(obuntu_aot_str_attr_chars)),
        ("_$sSS11utf8CStrings15ContiguousArrayVys4Int8VGvg", crate::swift_entry_addr!(obuntu_aot_sp_cstring)),
        // String.Encoding presets & Equatable & String(bytes:encoding:)
        ("_$sSS10FoundationE5bytes8encodingSSSgxh_SSAAE8EncodingVtcSTRzs5UInt8V7ElementRtzlufC", crate::swift_entry_addr!(obuntu_aot_str_init_bytes_enc)),
        ("_$sSS10FoundationE8EncodingV5asciiACvgZ", crate::swift_entry_addr!(obuntu_aot_enc_ascii)),
        ("_$sSS10FoundationE8EncodingV4utf8ACvgZ", crate::swift_entry_addr!(obuntu_aot_enc_utf8)),
        ("_$sSS10FoundationE8EncodingV9isoLatin1ACvgZ", crate::swift_entry_addr!(obuntu_aot_enc_latin1)),
        ("_$sSS10FoundationE8EncodingV13nonLossyASCIIACvgZ", crate::swift_entry_addr!(obuntu_aot_enc_non_lossy_ascii)),
        ("_$sSS10FoundationE8EncodingV8shiftJISACvgZ", crate::swift_entry_addr!(obuntu_aot_enc_sjis)),
        ("_$sSS10FoundationE8EncodingV5utf16ACvgZ", crate::swift_entry_addr!(obuntu_aot_enc_utf16)),
        ("_$sSS10FoundationE8EncodingV7unicodeACvgZ", crate::swift_entry_addr!(obuntu_aot_enc_utf16)),
        ("_$sSS10FoundationE8EncodingV14utf16BigEndianACvgZ", crate::swift_entry_addr!(obuntu_aot_enc_utf16be)),
        ("_$sSS10FoundationE8EncodingV17utf16LittleEndianACvgZ", crate::swift_entry_addr!(obuntu_aot_enc_utf16le)),
        ("_$sSS10FoundationE8EncodingV5utf32ACvgZ", crate::swift_entry_addr!(obuntu_aot_enc_utf32)),
        ("_$sSS10FoundationE8EncodingV14utf32BigEndianACvgZ", crate::swift_entry_addr!(obuntu_aot_enc_utf32be)),
        ("_$sSS10FoundationE8EncodingV17utf32LittleEndianACvgZ", crate::swift_entry_addr!(obuntu_aot_enc_utf32le)),
        ("_$sSS10FoundationE8EncodingV2eeoiySbAC_ACtFZ", crate::swift_entry_addr!(obuntu_aot_enc_eq)),
        ("_$sSS10FoundationE8EncodingV8rawValueACSu_tcfC", crate::swift_entry_addr!(obuntu_aot_enc_init_raw)),
        ("_$sSS10FoundationE8EncodingV8rawValueSuvg", crate::swift_entry_addr!(obuntu_aot_enc_get_raw)),
        // String.LocalizationValue & String(localized:)
        ("_$sSS10FoundationE17LocalizationValueV13stringLiteralACSS_tcfC", crate::swift_entry_addr!(obuntu_aot_loc_val_lit)),
        ("_$sSS10FoundationE17LocalizationValueV19stringInterpolationA2C06StringE0V_tcfC", crate::swift_entry_addr!(obuntu_aot_loc_val_lit)),
        ("_$sSS10FoundationE17LocalizationValueV19StringInterpolationV15literalCapacity18interpolationCountAESi_SitcfC", crate::swift_entry_addr!(obuntu_aot_loc_interp_init)),
        ("_$sSS10FoundationE17LocalizationValueV19StringInterpolationV13appendLiteralyySSF", crate::swift_entry_addr!(obuntu_aot_loc_interp_add)),
        ("_$sSS10FoundationE17LocalizationValueV19StringInterpolationV06appendE0yySSF", crate::swift_entry_addr!(obuntu_aot_loc_interp_add)),
        ("_$sSS10FoundationE17LocalizationValueV19StringInterpolationV06appendE0_9specifieryx_SStAA18_FormatSpecifiableRzlF", crate::swift_entry_addr!(obuntu_aot_loc_interp_noop)),
        ("_$sSS10FoundationE9localized5table6bundle6locale7commentS2SAAE17LocalizationValueV_SSSgSo8NSBundleCSgAA6LocaleVs12StaticStringVSgtcfC", crate::swift_entry_addr!(obuntu_aot_str_loc_val)),
        ("_$sSS10FoundationE9localized12defaultValue5table6bundle6locale7commentSSs12StaticStringV_SSAAE012LocalizationD0VSSSgSo8NSBundleCSgAA6LocaleVAISgtcfC", crate::swift_entry_addr!(obuntu_aot_str_loc_key)),
        // CharacterSet presets
        ("_$s10Foundation12CharacterSetV11whitespacesACvgZ", crate::swift_entry_addr!(obuntu_aot_cs_ws)),
        ("_$s10Foundation12CharacterSetV22whitespacesAndNewlinesACvgZ", crate::swift_entry_addr!(obuntu_aot_cs_ws_nl)),
        ("_$s10Foundation12CharacterSetV13alphanumericsACvgZ", crate::swift_entry_addr!(obuntu_aot_cs_alnum)),
        ("_$s10Foundation12CharacterSetV13decimalDigitsACvgZ", crate::swift_entry_addr!(obuntu_aot_cs_digits)),
        ("_$s10Foundation12CharacterSetV15urlQueryAllowedACvgZ", crate::swift_entry_addr!(obuntu_aot_cs_url_q)),
        ("_$s10Foundation12CharacterSetV14urlPathAllowedACvgZ", crate::swift_entry_addr!(obuntu_aot_cs_url_p)),
        ("_$s10Foundation12CharacterSetV12charactersInACSSh_tcfC", crate::swift_entry_addr!(obuntu_aot_cs_chars)),
        ("_$s10Foundation12CharacterSetV12charactersInACSS_tcfC", crate::swift_entry_addr!(obuntu_aot_cs_chars)),
        // Stdlib Collection<String>.joined(separator:) & String/Substring/Character case transforms
        ("_$sSKsSS7ElementRtzrlE6joined9separatorS2S_tF", crate::swift_entry_addr!(obuntu_aot_coll_joined)),
        ("_$sSKsSS7ElementRtzrlE6joined9separatorS2S_tFfA_", crate::swift_entry_addr!(obuntu_aot_joined_default_sep)),
        ("_$sSTsSy7ElementRpzrlE6joined9separatorS2S_tF", crate::swift_entry_addr!(obuntu_aot_coll_joined)),
        ("_$sSTsSy7ElementRpzrlE6joined9separatorS2S_tFfA_", crate::swift_entry_addr!(obuntu_aot_joined_default_sep)),
        ("_$sSS10lowercasedSSyF", crate::swift_entry_addr!(obuntu_aot_val_str_lower)),
        ("_$sSS10uppercasedSSyF", crate::swift_entry_addr!(obuntu_aot_val_str_upper)),
        ("_$sSJ10lowercasedSSyF", crate::swift_entry_addr!(obuntu_aot_val_str_lower)),
        ("_$sSJ10uppercasedSSyF", crate::swift_entry_addr!(obuntu_aot_val_str_upper)),
        ("_$sSs10lowercasedSSyF", crate::swift_entry_addr!(obuntu_aot_substr_lower)),
        ("_$sSs10uppercasedSSyF", crate::swift_entry_addr!(obuntu_aot_substr_upper)),
        ("_$sSS5index_8offsetBy07limitedC0SS5IndexVSgAE_SiAEtF", crate::swift_entry_addr!(obuntu_aot_str_idx_off_lim)),
        ("_$sSS5index_8offsetBySS5IndexVAE_SitF", crate::swift_entry_addr!(obuntu_aot_str_idx_off)),
        ("_$sSS5index5afterSS5IndexVAD_tF", crate::swift_entry_addr!(obuntu_aot_str_idx_after)),
        ("_$sSS5index6beforeSS5IndexVAD_tF", crate::swift_entry_addr!(obuntu_aot_str_idx_before)),
        ("_$sSS8distance4from2toSiSS5IndexV_AEtF", crate::swift_entry_addr!(obuntu_aot_str_distance)),
        ("_$sSSySsSnySS5IndexVGcig", crate::swift_entry_addr!(obuntu_aot_str_sub_range)),
        ("_$sSSySSSs_tcfC", crate::swift_entry_addr!(obuntu_aot_str_init_substr)),
        ("_$sSS6append10contentsOfyx_tSTRzSJ7ElementRtzlF", crate::swift_entry_addr!(obuntu_aot_str_append_contents)),
    ];

    #[cfg(not(target_arch = "x86_64"))]
    let funcs: &[(&'static str, usize)] = &[];

    for &(k, v) in funcs {
        syms.insert(k, v);
    }
}

#[cfg(all(test, target_arch = "x86_64"))]
mod tests {
    use super::*;
    use crate::swiftcc::call_swift_thunk;
    use obuntu_abi_foundation::collections::nsarray_from_vec;
    use obuntu_abi_foundation::strings::nsstring_from_str;

    #[test]
    fn collection_joined_case_transforms_and_components_work() {
        let mut syms = HashMap::new();
        register_string_overlay_symbols(&mut syms);

        for required in [
            "_$sSKsSS7ElementRtzrlE6joined9separatorS2S_tF",
            "_$sSTsSy7ElementRpzrlE6joined9separatorS2S_tF",
            "_$sSS10lowercasedSSyF",
            "_$sSS10uppercasedSSyF",
            "_$sSs10lowercasedSSyF",
            "_$sSs10uppercasedSSyF",
            "_$sSJ10lowercasedSSyF",
            "_$sSJ10uppercasedSSyF",
            "_$sSy10FoundationE10components11separatedBySaySSGAA12CharacterSetV_tF",
            "_$sSy10FoundationE10components11separatedBySaySSGqd___tSyRd__lF",
            "_$sSy10FoundationE10uppercased4withSSAA6LocaleVSg_tF",
            "_$sSy10FoundationE10lowercased4withSSAA6LocaleVSg_tF",
        ] {
            assert!(syms.contains_key(required), "missing string/collection symbol: {required}");
            assert_ne!(syms[required], 0);
        }

        // 1. BidirectionalCollection.joined(separator:) on Swift Array<String>
        let arr_storage = alloc_swift_string_array(&[
            "com".to_owned(),
            "bohemiancoding".to_owned(),
            "sketch3".to_owned(),
        ]);
        let dot = SwiftString::from_bytes(b".");
        let (j0, j1, _) = call_swift_thunk(
            syms["_$sSKsSS7ElementRtzrlE6joined9separatorS2S_tF"] as u64,
            &arr_storage as *const u64 as u64,
            0,
            dot.count_and_flags,
            dot.object,
            0,
            0,
        );
        let joined = SwiftString { count_and_flags: j0, object: j1 }.to_utf8_string();
        assert_eq!(joined, "com.bohemiancoding.sketch3");

        // 2. Sequence.joined(separator:) on emptyArrayStorage and bridged NSArray
        let empty_arr = empty_array_storage_ptr() as u64;
        let (e0, e1, _) = call_swift_thunk(
            syms["_$sSTsSy7ElementRpzrlE6joined9separatorS2S_tF"] as u64,
            &empty_arr as *const u64 as u64,
            0,
            dot.count_and_flags,
            dot.object,
            0,
            0,
        );
        assert_eq!(SwiftString { count_and_flags: e0, object: e1 }.to_utf8_string(), "");

        init_foundation_classes();
        let ns_arr = nsarray_from_vec(vec![nsstring_from_str("alpha"), nsstring_from_str("beta")]) as u64;
        let dash = SwiftString::from_bytes(b"-");
        let (n0, n1, _) = call_swift_thunk(
            syms["_$sSTsSy7ElementRpzrlE6joined9separatorS2S_tF"] as u64,
            &ns_arr as *const u64 as u64,
            0,
            dash.count_and_flags,
            dash.object,
            0,
            0,
        );
        assert_eq!(SwiftString { count_and_flags: n0, object: n1 }.to_utf8_string(), "alpha-beta");

        // 3. components(separatedBy:) round-trip into joined(separator:)
        let src = SwiftString::from_bytes(b"one,two,three");
        let comma = SwiftString::from_bytes(b",");
        let (split_arr, _, _) = call_swift_thunk(
            syms["_$sSy10FoundationE10components11separatedBySaySSGqd___tSyRd__lF"] as u64,
            &src as *const SwiftString as u64,
            0,
            &comma as *const SwiftString as u64,
            0,
            0,
            0,
        );
        let slash = SwiftString::from_bytes(b"/");
        let (r0, r1, _) = call_swift_thunk(
            syms["_$sSKsSS7ElementRtzrlE6joined9separatorS2S_tF"] as u64,
            &split_arr as *const u64 as u64,
            0,
            slash.count_and_flags,
            slash.object,
            0,
            0,
        );
        assert_eq!(SwiftString { count_and_flags: r0, object: r1 }.to_utf8_string(), "one/two/three");

        // 4. String / Character / Substring lowercased() & uppercased()
        let mixed = SwiftString::from_bytes(b"SkEtCh");
        let (l0, l1, _) = call_swift_thunk(
            syms["_$sSS10lowercasedSSyF"] as u64,
            0,
            0,
            mixed.count_and_flags,
            mixed.object,
            0,
            0,
        );
        let (u0, u1, _) = call_swift_thunk(
            syms["_$sSS10uppercasedSSyF"] as u64,
            0,
            0,
            mixed.count_and_flags,
            mixed.object,
            0,
            0,
        );
        assert_eq!(SwiftString { count_and_flags: l0, object: l1 }.to_utf8_string(), "sketch");
        assert_eq!(SwiftString { count_and_flags: u0, object: u1 }.to_utf8_string(), "SKETCH");

        let ch = SwiftString::from_bytes(b"a");
        let (cu0, cu1, _) = call_swift_thunk(
            syms["_$sSJ10uppercasedSSyF"] as u64,
            0,
            0,
            ch.count_and_flags,
            ch.object,
            0,
            0,
        );
        assert_eq!(SwiftString { count_and_flags: cu0, object: cu1 }.to_utf8_string(), "A");

        // Substring ("HelloWorld"[0..5] -> "hello" / "HELLO")
        let full = SwiftString::from_bytes(b"HelloWorld");
        let start_idx: u64 = (0u64 << 16) | 1;
        let end_idx: u64 = (5u64 << 16) | 1;
        let (sl0, sl1, _) = call_swift_thunk(
            syms["_$sSs10lowercasedSSyF"] as u64,
            0,
            0,
            start_idx,
            end_idx,
            full.count_and_flags,
            full.object,
        );
        let (su0, su1, _) = call_swift_thunk(
            syms["_$sSs10uppercasedSSyF"] as u64,
            0,
            0,
            start_idx,
            end_idx,
            full.count_and_flags,
            full.object,
        );
        assert_eq!(SwiftString { count_and_flags: sl0, object: sl1 }.to_utf8_string(), "hello");
        assert_eq!(SwiftString { count_and_flags: su0, object: su1 }.to_utf8_string(), "HELLO");

        // 5. String.index / distance with garbage r13 (must read self from arg regs, never r13!)
        //    and String.subscript(Range<String.Index>) -> Substring 4-register return + String(Substring)
        let garbage_r13 = 0xdead_beef_cafeu64;
        let sample = SwiftString::from_bytes(b"SketchFeatureFlags");
        let idx0 = (0u64 << 16) | 1;
        let idx_end = ((18u64) << 16) | 1;

        let (lim_idx, lim_none, _, _) = crate::swiftcc::call_swift_thunk_ret4(
            syms["_$sSS5index_8offsetBy07limitedC0SS5IndexVSgAE_SiAEtF"] as u64,
            garbage_r13,
            0,
            idx0,
            6,
            idx_end,
            sample.count_and_flags,
            sample.object,
        );
        assert_eq!(lim_none, 0);
        assert_eq!(lim_idx >> 16, 6);

        let (off_idx, _, _, _) = crate::swiftcc::call_swift_thunk_ret4(
            syms["_$sSS5index_8offsetBySS5IndexVAE_SitF"] as u64,
            garbage_r13,
            0,
            idx0,
            13,
            sample.count_and_flags,
            sample.object,
            0,
        );
        assert_eq!(off_idx >> 16, 13);

        let (after_idx, _, _, _) = crate::swiftcc::call_swift_thunk_ret4(
            syms["_$sSS5index5afterSS5IndexVAD_tF"] as u64,
            garbage_r13,
            0,
            idx0,
            sample.count_and_flags,
            sample.object,
            0,
            0,
        );
        assert_eq!(after_idx >> 16, 1);

        let (before_idx, _, _, _) = crate::swiftcc::call_swift_thunk_ret4(
            syms["_$sSS5index6beforeSS5IndexVAD_tF"] as u64,
            garbage_r13,
            0,
            lim_idx,
            sample.count_and_flags,
            sample.object,
            0,
            0,
        );
        assert_eq!(before_idx >> 16, 5);

        let (dist, _, _, _) = crate::swiftcc::call_swift_thunk_ret4(
            syms["_$sSS8distance4from2toSiSS5IndexV_AEtF"] as u64,
            garbage_r13,
            0,
            lim_idx,
            off_idx,
            sample.count_and_flags,
            sample.object,
            0,
        );
        assert_eq!(dist, 7);

        // String.subscript(Range<String.Index>) -> 4-register return (lower, upper, count_and_flags, obj)
        let (sub_lo, sub_hi, sub_cnt, sub_obj) = crate::swiftcc::call_swift_thunk_ret4(
            syms["_$sSSySsSnySS5IndexVGcig"] as u64,
            garbage_r13,
            0,
            lim_idx,
            off_idx,
            sample.count_and_flags,
            sample.object,
            0,
        );
        assert_eq!(sub_lo, lim_idx);
        assert_eq!(sub_hi, off_idx);
        assert_eq!(sub_cnt, sample.count_and_flags);
        assert_eq!(sub_obj, sample.object);

        // String.init(_ substring: Substring) -> "Feature"
        let (s0, s1, _) = call_swift_thunk(
            syms["_$sSSySSSs_tcfC"] as u64,
            garbage_r13,
            0,
            sub_lo,
            sub_hi,
            sub_cnt,
            sub_obj,
        );
        assert_eq!(SwiftString { count_and_flags: s0, object: s1 }.to_utf8_string(), "Feature");
    }
}
