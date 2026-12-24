//! Foundation Swift `StringProtocol` (`_$sSy10FoundationE*`), `String` (`_$sSS10FoundationE*`),
//! `String.Encoding`, `String.LocalizationValue`, and `CharacterSet` overlays.

use crate::foundation_overlay::SwiftData;
use crate::metadata::{
    alloc_nominal_descriptor, intern_mangled_type, MetadataResponse, NominalTypeDescriptor,
    KIND_STRUCT,
};
use crate::stdlib::{
    empty_array_storage_ptr, stdlib_types, swift_allocate_uninitialized_array,
    SwiftString,
};
use crate::swiftcc::SwiftFrame;
use obuntu_abi_foundation::collections::nsarray_to_vec;
use obuntu_abi_foundation::init_foundation_classes;
use obuntu_abi_foundation::strings::nsstring_to_string;
use obuntu_abi_objc::runtime::{is_objc_instance, objc_msgSend};
use obuntu_abi_objc::selector::intern_sel;
use std::collections::HashMap;
use std::ffi::c_void;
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
pub(crate) fn read_str_proto(ptr: u64) -> String {
    if !valid_ptr(ptr) {
        return String::new();
    }
    if is_objc_instance(ptr as *const c_void) {
        return nsstring_to_string(ptr as *const c_void).unwrap_or_default();
    }
    let w0 = rd64(ptr);
    let w1 = rd64(ptr + 8);
    // A part of a string begins with its two ends; an end is far below any address, which is
    // what a string has there.
    if w1 != 0 && w1 < 1 << 40 {
        let whole = SwiftString { count_and_flags: rd64(ptr + 16), object: rd64(ptr + 24) }.to_utf8_string();
        return whole.get((w0 >> 16) as usize..(w1 >> 16) as usize).unwrap_or_default().to_owned();
    }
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

/// `addingPercentEncoding(withAllowedCharacters:)`: arg0 = &set.
extern "C" fn body_sp_add_percent(f: &mut SwiftFrame) {
    init_foundation_classes();
    let cs = read_charset_obj(f.arg(0));
    let mut out = String::new();
    for c in read_str_proto(f.self_).chars() {
        // Only ASCII is ever allowed to stay.
        if c.is_ascii() && charset_contains(cs, c) {
            out.push(c);
        } else {
            c.encode_utf8(&mut [0; 4]).bytes().for_each(|b| out.push_str(&format!("%{b:02X}")));
        }
    }
    let sw = SwiftString::from_bytes(out.as_bytes());
    f.ret2(sw.count_and_flags, sw.object);
}
crate::swift_entry!(obuntu_aot_sp_add_percent, body_sp_add_percent);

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

// String(contentsOf:encoding:): arg0 = &url, arg1 = &encoding
extern "C" fn body_str_init_contents_url(f: &mut SwiftFrame) {
    let enc = read_encoding(f.arg(1));
    let text = obuntu_abi_foundation::files::read_url(&crate::url_overlay::at(f.arg(0))).and_then(|bytes| {
        let wrong = || obuntu_abi_objc::dispatch::objc_autorelease(obuntu_abi_foundation::extras::nserror_new("NSCocoaErrorDomain", 261, "The file couldn’t be opened using the text encoding given."));
        decode_string(&bytes, enc).ok_or_else(wrong)
    });
    match text {
        Ok(t) => {
            let sw = SwiftString::from_bytes(t.as_bytes());
            f.ret2(sw.count_and_flags, sw.object);
        }
        Err(e) => f.error = crate::rt::retain(e as u64),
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
    let mut h = crate::hasher::SwiftHasher::new(0);
    h.string(&s);
    f.ret1(h.finish());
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

// write(to:atomically:encoding:): arg0 = &url, arg1 = whether whole, arg2 = &encoding
extern "C" fn body_sp_write_to_url(f: &mut SwiftFrame) {
    let s = read_str_proto(f.self_);
    let wrong = || obuntu_abi_objc::dispatch::objc_autorelease(obuntu_abi_foundation::extras::nserror_new("NSCocoaErrorDomain", 517, "The text has characters the encoding given cannot write."));
    let bytes = encode_string(&s, read_encoding(f.arg(2)), false).ok_or_else(wrong);
    if let Err(e) = bytes.and_then(|b| obuntu_abi_foundation::files::write_url(&crate::url_overlay::at(f.arg(0)), &b, (f.arg(1) & 1) as usize)) {
        f.error = crate::rt::retain(e as u64);
    }
}

extern "C" fn body_sp_enumerate_noop(_f: &mut SwiftFrame) {}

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
extern "C" fn body_sp_enumerate_lines(f: &mut SwiftFrame) {
    let text = read_str_proto(f.self_);
    let func = f.arg(0);
    let ctx = f.arg(1);
    if func < 0x1000 {
        return;
    }
    let mut rest = text.as_str();
    while !rest.is_empty() {
        let mut split_at = rest.len();
        let mut next_at = rest.len();
        let bytes = rest.as_bytes();
        let mut i = 0usize;
        while i < bytes.len() {
            match bytes[i] {
                b'\n' => {
                    split_at = i;
                    next_at = i + 1;
                    break;
                }
                b'\r' => {
                    split_at = i;
                    next_at = if i + 1 < bytes.len() && bytes[i + 1] == b'\n' { i + 2 } else { i + 1 };
                    break;
                }
                0xc2 if i + 1 < bytes.len() && bytes[i + 1] == 0x85 => {
                    split_at = i;
                    next_at = i + 2;
                    break;
                }
                0xe2 if i + 2 < bytes.len() && bytes[i + 1] == 0x80 && (bytes[i + 2] == 0xa8 || bytes[i + 2] == 0xa9) => {
                    split_at = i;
                    next_at = i + 3;
                    break;
                }
                _ => i += 1,
            }
        }
        let line = &rest[..split_at];
        rest = &rest[next_at..];
        let s = SwiftString::from_bytes(line.as_bytes());
        let mut stop: u8 = 0;
        let _ = crate::swiftcc::swift_call(&crate::swiftcc::SwiftCall {
            func,
            self_: ctx,
            ints: [s.count_and_flags, s.object, (&mut stop as *mut u8) as u64, 0, 0, 0],
            ..Default::default()
        });
        if stop != 0 {
            break;
        }
    }
}
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sp_enumerate_lines, body_sp_enumerate_lines);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sp_enum_noop, body_sp_enumerate_noop);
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
/// `String.init(unsafeUninitializedCapacity: Int, initializingUTF8With: (UnsafeMutableBufferPointer<UInt8>) throws -> Int) rethrows`:
/// `arg(0)` = capacity, `arg(1)` = closure fn, `arg(2)` = closure ctx -> returns `SwiftString` (2 words) or sets `f.error`.
extern "C" fn body_str_init_unsafe_uninit_utf8(f: &mut SwiftFrame) {
    let cap = (f.arg(0) as isize).max(0) as usize;
    let func = f.arg(1);
    let ctx = f.arg(2);
    if func < 0x1000 {
        let s = SwiftString::from_bytes(&[]);
        f.ret2(s.count_and_flags, s.object);
        return;
    }
    let mut buf = vec![0u8; cap.max(1)];
    let ptr = if cap == 0 { 0u64 } else { buf.as_mut_ptr() as u64 };
    let r = crate::swiftcc::swift_call(&crate::swiftcc::SwiftCall {
        func,
        self_: ctx,
        ints: [ptr, cap as u64, 0, 0, 0, 0],
        ..Default::default()
    });
    if r.error != 0 {
        f.error = r.error;
        f.ret2(0, 0);
        return;
    }
    let written = (r.ints[0] as isize).clamp(0, cap as isize) as usize;
    let s = SwiftString::from_bytes(&buf[..written]);
    f.ret2(s.count_and_flags, s.object);
}
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_str_init_unsafe_uninit_utf8, body_str_init_unsafe_uninit_utf8);

#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_str_attr_chars, body_str_from_attr_chars);
#[cfg(target_arch = "x86_64")]
#[cfg(target_arch = "x86_64")]
#[cfg(target_arch = "x86_64")]
#[cfg(target_arch = "x86_64")]
#[cfg(target_arch = "x86_64")]
#[cfg(target_arch = "x86_64")]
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

fn read_elem_string(elem_ptr: u64, elem_meta: u64) -> String {
    if !valid_ptr(elem_ptr) {
        return String::new();
    }
    let st = stdlib_types();
    if elem_meta == st.t_string.meta as u64 {
        return SwiftString {
            count_and_flags: rd64(elem_ptr),
            object: rd64(elem_ptr + 8),
        }
        .to_utf8_string();
    }
    if crate::metadata::lookup_known_mangled_type("Ss").is_some_and(|t| t as u64 == elem_meta) {
        let start_b = (rd64(elem_ptr) >> 16) as usize;
        let end_b = (rd64(elem_ptr + 8) >> 16) as usize;
        let whole = SwiftString {
            count_and_flags: rd64(elem_ptr + 16),
            object: rd64(elem_ptr + 24),
        }
        .to_utf8_string();
        let bytes = whole.as_bytes();
        let s = start_b.min(bytes.len());
        let e = end_b.min(bytes.len()).max(s);
        return String::from_utf8_lossy(&bytes[s..e]).into_owned();
    }
    read_str_proto(elem_ptr)
}

fn read_contiguous_strings(base: u64, start: usize, end: usize, elem_meta: u64) -> Vec<String> {
    if !valid_ptr(base) || end <= start {
        return Vec::new();
    }
    let count = (end - start).min(1_000_000);
    let stride = crate::rt::stride_of(elem_meta).max(16) as u64;
    let mut out = Vec::with_capacity(count);
    for i in start..start + count {
        out.push(read_elem_string(base + i as u64 * stride, elem_meta));
    }
    out
}

fn extract_string_collection(self_reg: u64, self_meta: u64, wt: u64, is_bidir: bool) -> Vec<String> {
    if !valid_ptr(self_reg) {
        return Vec::new();
    }
    let st = stdlib_types();
    if valid_ptr(self_meta) {
        let desc = crate::rt::descriptor_of(self_meta);
        if desc == crate::array_ext::array_slice_desc() as u64 {
            let base = rd64(self_reg + 8);
            let start = rd64(self_reg + 16) as usize;
            let end = (rd64(self_reg + 24) >> 1) as usize;
            let elem_meta = crate::rt::generic_arg(self_meta, 0);
            if valid_ptr(base) && end > start {
                return read_contiguous_strings(base, start, end, elem_meta);
            }
            return Vec::new();
        }
        if desc == st.t_array.desc as u64 || desc == crate::array_ext::contiguous_array_desc() as u64 {
            let storage = rd64(self_reg);
            if !valid_ptr(storage) || storage == empty_array_storage_ptr() as u64 {
                return Vec::new();
            }
            if is_objc_instance(storage as *const c_void) {
                return read_strings_from_nsarray(storage as *mut c_void);
            }
            let elem_meta = crate::rt::generic_arg(self_meta, 0);
            let count = rd64(storage + 0x10) as usize;
            let align_mask = crate::rt::align_mask_of(elem_meta);
            let off = ((32 + align_mask) & !align_mask) as u64;
            return read_contiguous_strings(storage + off, 0, count, elem_meta);
        }
        if valid_ptr(wt) {
            let seq_wt = if is_bidir {
                let coll_wt = rd64(wt + 8);
                if valid_ptr(coll_wt) { rd64(coll_wt + 8) } else { 0 }
            } else {
                wt
            };
            if valid_ptr(seq_wt) {
                let elem_meta = if is_bidir {
                    st.t_string.meta as u64
                } else {
                    let base = crate::stdlib_collections::requirement("_$s7ElementSTTl")
                        - 8 * crate::stdlib_collections::slot("_$s7ElementSTTl");
                    crate::metadata::swift_getAssociatedTypeWitness(
                        0,
                        seq_wt as *const c_void,
                        self_meta as *const c_void,
                        base as *const c_void,
                        crate::stdlib_collections::requirement("_$s7ElementSTTl") as *const c_void,
                    )
                    .value as u64
                };
                if valid_ptr(elem_meta) {
                    let vals = crate::array_ext::collect_sequence(self_reg, self_meta, seq_wt, elem_meta);
                    return vals.iter().map(|v| read_elem_string(v.p(), elem_meta)).collect();
                }
            }
        }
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

/// `BidirectionalCollection<Element == String>.joined(separator:)`:
/// `r13` = `&self`, `arg(0..2)` = `separator: String`, `arg(2)` = `Self` metadata, `arg(3)` = `Self: BidirectionalCollection` wt.
extern "C" fn body_bidir_joined(f: &mut SwiftFrame) {
    let sep = SwiftString {
        count_and_flags: f.arg(0),
        object: f.arg(1),
    }
    .to_utf8_string();
    let parts = extract_string_collection(f.self_, f.arg(2), f.arg(3), true);
    let joined = parts.join(&sep);
    let sw = SwiftString::from_bytes(joined.as_bytes());
    f.ret2(sw.count_and_flags, sw.object);
}

/// `Sequence<Element: StringProtocol>.joined(separator:)`:
/// `r13` = `&self`, `arg(0..2)` = `separator: String`, `arg(2)` = `Self` metadata, `arg(3)` = `Self: Sequence` wt.
extern "C" fn body_seq_joined(f: &mut SwiftFrame) {
    let sep = SwiftString {
        count_and_flags: f.arg(0),
        object: f.arg(1),
    }
    .to_utf8_string();
    let parts = extract_string_collection(f.self_, f.arg(2), f.arg(3), false);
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
crate::swift_entry!(obuntu_aot_coll_joined, body_bidir_joined);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_seq_joined, body_seq_joined);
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

fn char_first(f: &SwiftFrame) -> Option<char> {
    let s = SwiftString { count_and_flags: f.arg(0), object: f.arg(1) }.to_utf8_string();
    s.chars().next()
}

extern "C" fn body_char_is_whitespace(f: &mut SwiftFrame) {
    f.ret1(u64::from(char_first(f).is_some_and(char::is_whitespace)));
}
extern "C" fn body_char_is_letter(f: &mut SwiftFrame) {
    f.ret1(u64::from(char_first(f).is_some_and(char::is_alphabetic)));
}
extern "C" fn body_char_is_number(f: &mut SwiftFrame) {
    f.ret1(u64::from(char_first(f).is_some_and(char::is_numeric)));
}
extern "C" fn body_char_is_ascii(f: &mut SwiftFrame) {
    let s = SwiftString { count_and_flags: f.arg(0), object: f.arg(1) }.to_utf8_string();
    let ok = s == "\r\n" || (s.len() == 1 && s.as_bytes()[0] < 0x80);
    f.ret1(u64::from(ok));
}
extern "C" fn body_char_is_newline(f: &mut SwiftFrame) {
    let ok = char_first(f).is_some_and(|c| matches!(c, '\n' | '\r' | '\u{000B}' | '\u{000C}' | '\u{0085}' | '\u{2028}' | '\u{2029}'));
    f.ret1(u64::from(ok));
}
extern "C" fn body_char_is_lowercase(f: &mut SwiftFrame) {
    f.ret1(u64::from(char_first(f).is_some_and(char::is_lowercase)));
}
extern "C" fn body_char_is_uppercase(f: &mut SwiftFrame) {
    f.ret1(u64::from(char_first(f).is_some_and(char::is_uppercase)));
}
extern "C" fn body_char_is_punctuation(f: &mut SwiftFrame) {
    f.ret1(u64::from(char_first(f).is_some_and(|c| c.is_ascii_punctuation())));
}
extern "C" fn body_char_is_hex_digit(f: &mut SwiftFrame) {
    f.ret1(u64::from(char_first(f).is_some_and(|c| c.is_ascii_hexdigit())));
}
/// `Character.asciiValue -> UInt8?`: packed in `r0` (`u8` for `.some`, `0x100` for `.none`).
extern "C" fn body_char_ascii_value(f: &mut SwiftFrame) {
    let s = SwiftString { count_and_flags: f.arg(0), object: f.arg(1) }.to_utf8_string();
    if s == "\r\n" {
        f.ret1(0x0a);
    } else if s.len() == 1 && s.as_bytes()[0] < 0x80 {
        f.ret1(s.as_bytes()[0] as u64);
    } else {
        f.ret1(0x100);
    }
}

/// Helper: convert a Swift `String.Index` (`(byte_off << 16) | (transcoded << 14) | ...`)
/// to its UTF-16 code-unit offset inside UTF-8 string `s`.
fn utf16_offset_of_index(s: &str, idx: u64) -> usize {
    let byte_off = floor_char_boundary(s, (idx >> 16) as usize);
    let transcoded = ((idx >> 14) & 3) as usize;
    s[..byte_off].encode_utf16().count() + transcoded
}

/// Helper: convert a UTF-16 code-unit offset inside UTF-8 string `s` to a Swift `String.Index`.
fn index_of_utf16_offset(s: &str, target: usize) -> u64 {
    let mut u16_pos = 0usize;
    for (byte_off, ch) in s.char_indices() {
        let len16 = ch.len_utf16();
        if target == u16_pos {
            return ((byte_off as u64) << 16) | 1;
        }
        if target < u16_pos + len16 {
            let sub = (target - u16_pos) as u64;
            return ((byte_off as u64) << 16) | (sub << 14) | 1;
        }
        u16_pos += len16;
    }
    ((s.len() as u64) << 16) | 1
}

/// `mutating func String.UTF16View.Iterator.next() -> UInt16?` (`_$sSS9UTF16ViewV8IteratorV4nexts6UInt16VSgyF`):
/// `f.self_` layout: `{ +0x00 count_and_flags, +0x08 object, +0x10 pos, +0x18 end, +0x20 trailing_u16, +0x22 trailing_is_none }`.
/// Returns packed `Optional<UInt16>` in `r0`: `u16` for `.some`, `0x1_0000` for `.none`.
extern "C" fn body_str_utf16_iter_next(f: &mut SwiftFrame) {
    if !valid_ptr(f.self_) {
        f.ret1(0x1_0000);
        return;
    }
    let base = f.self_ as *mut u8;
    let is_none = unsafe { *base.add(0x22) };
    if is_none == 0 {
        let trailing = unsafe { *(base.add(0x20) as *const u16) };
        unsafe {
            *(base.add(0x20) as *mut u16) = 0;
            *base.add(0x22) = 1;
        }
        f.ret1(trailing as u64);
        return;
    }
    let ptr = f.self_ as *mut u64;
    let count_and_flags = unsafe { *ptr };
    let object = unsafe { *ptr.add(1) };
    let pos = unsafe { *ptr.add(2) } as isize;
    let end = unsafe { *ptr.add(3) } as isize;
    if pos < 0 || pos >= end {
        f.ret1(0x1_0000);
        return;
    }
    let s = SwiftString { count_and_flags, object }.to_utf8_string();
    let end_clamped = (end as usize).min(s.len());
    let start = floor_char_boundary(&s, pos as usize);
    let Some(ch) = s[start..end_clamped].chars().next() else {
        unsafe { *ptr.add(2) = end as u64 };
        f.ret1(0x1_0000);
        return;
    };
    unsafe { *ptr.add(2) = (start + ch.len_utf8()) as u64 };
    let mut buf = [0u16; 2];
    let units = ch.encode_utf16(&mut buf);
    if units.len() == 2 {
        unsafe {
            *(base.add(0x20) as *mut u16) = units[1];
            *base.add(0x22) = 0;
        }
    }
    f.ret1(units[0] as u64);
}

extern "C" fn body_str_utf16_count(f: &mut SwiftFrame) {
    let s = SwiftString { count_and_flags: f.arg(0), object: f.arg(1) }.to_utf8_string();
    f.ret1(s.encode_utf16().count() as u64);
}

extern "C" fn body_str_utf16_distance(f: &mut SwiftFrame) {
    let s = SwiftString { count_and_flags: f.arg(2), object: f.arg(3) }.to_utf8_string();
    let a = utf16_offset_of_index(&s, f.arg(0)) as isize;
    let b = utf16_offset_of_index(&s, f.arg(1)) as isize;
    f.ret1((b - a) as u64);
}

extern "C" fn body_str_utf16_index_offset(f: &mut SwiftFrame) {
    let s = SwiftString { count_and_flags: f.arg(2), object: f.arg(3) }.to_utf8_string();
    let total = s.encode_utf16().count() as isize;
    let cur = utf16_offset_of_index(&s, f.arg(0)) as isize;
    let target = (cur + f.arg(1) as isize).clamp(0, total) as usize;
    f.ret1(index_of_utf16_offset(&s, target));
}

extern "C" fn body_substr_utf8_subscript(f: &mut SwiftFrame) {
    let s = SwiftString { count_and_flags: f.arg(3), object: f.arg(4) }.to_utf8_string();
    let off = (f.arg(0) >> 16) as usize;
    f.ret1(s.as_bytes().get(off).copied().unwrap_or(0) as u64);
}

extern "C" fn body_substr_utf8_distance(f: &mut SwiftFrame) {
    let a = (f.arg(0) >> 16) as isize;
    let b = (f.arg(1) >> 16) as isize;
    f.ret1((b - a) as u64);
}

/// `mutating func String.Iterator.next() -> Character?` (`_$sSS8IteratorV4nextSJSgyF`):
/// `f.self_` points to `{ count_and_flags: u64, object: u64, position: i64, end: i64 }`.
/// Returns `Character?` in `(r0, r1)` (`(0, 0)` for `.none`).
extern "C" fn body_str_iterator_next(f: &mut SwiftFrame) {
    if !valid_ptr(f.self_) {
        f.ret2(0, 0);
        return;
    }
    let ptr = f.self_ as *mut u64;
    let count_and_flags = unsafe { *ptr };
    let object = unsafe { *ptr.add(1) };
    let pos = unsafe { *ptr.add(2) } as isize;
    let end = unsafe { *ptr.add(3) } as isize;
    if pos < 0 || pos >= end {
        f.ret2(0, 0);
        return;
    }
    let s = SwiftString { count_and_flags, object }.to_utf8_string();
    let end_clamped = (end as usize).min(s.len());
    let start = floor_char_boundary(&s, pos as usize);
    if start >= end_clamped {
        unsafe { *ptr.add(2) = end as u64 };
        f.ret2(0, 0);
        return;
    }
    let mut next = s[start..end_clamped]
        .chars()
        .next()
        .map(|c| start + c.len_utf8())
        .unwrap_or(end_clamped);
    if s.as_bytes().get(start) == Some(&b'\r')
        && s.as_bytes().get(next) == Some(&b'\n')
        && next < end_clamped
    {
        next += 1;
    }
    unsafe { *ptr.add(2) = next as u64 };
    let ch = SwiftString::from_bytes(s[start..next].as_bytes());
    f.ret2(ch.count_and_flags, ch.object);
}

/// `String.subscript(i: String.Index) -> Character` (`_$sSSySJSS5IndexVcig`):
/// `arg(0)` = index, `arg(1)` = `self._countAndFlags`, `arg(2)` = `self._object`.
extern "C" fn body_str_subscript_index(f: &mut SwiftFrame) {
    let s = SwiftString { count_and_flags: f.arg(1), object: f.arg(2) }.to_utf8_string();
    let start_off = floor_char_boundary(&s, (f.arg(0) >> 16) as usize);
    let end_off = s[start_off..]
        .chars()
        .next()
        .map(|c| start_off + c.len_utf8())
        .unwrap_or(start_off);
    let ch = SwiftString::from_bytes(s[start_off..end_off].as_bytes());
    f.ret2(ch.count_and_flags, ch.object);
}

/// `Substring.subscript(i: String.Index) -> Character` (`_$sSsySJSS5IndexVcig`):
/// `arg(0)` = index, `arg(1)` = lower, `arg(2)` = upper, `arg(3)` = `countAndFlags`, `arg(4)` = `object`.
extern "C" fn body_substr_subscript_index(f: &mut SwiftFrame) {
    let s = SwiftString { count_and_flags: f.arg(3), object: f.arg(4) }.to_utf8_string();
    let start_off = floor_char_boundary(&s, (f.arg(0) >> 16) as usize);
    let end_off = s[start_off..]
        .chars()
        .next()
        .map(|c| start_off + c.len_utf8())
        .unwrap_or(start_off);
    let ch = SwiftString::from_bytes(s[start_off..end_off].as_bytes());
    f.ret2(ch.count_and_flags, ch.object);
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

/// Extract `(full_string, base_sw, base_lo, base_hi)` from a `String` or `Substring` pointer
/// given its Swift type metadata `ty`.
fn read_string_or_substring(ptr: u64, ty: u64) -> (String, SwiftString, usize, usize) {
    let is_sub = ty != 0 && crate::rt::size_of(ty) == 32;
    if is_sub {
        let w0 = rd64(ptr);
        let w1 = rd64(ptr + 8);
        let base = SwiftString { count_and_flags: rd64(ptr + 16), object: rd64(ptr + 24) };
        let full = base.to_utf8_string();
        let lo = floor_char_boundary(&full, (w0 >> 16) as usize);
        let hi = floor_char_boundary(&full, (w1 >> 16) as usize).max(lo);
        (full, base, lo, hi)
    } else {
        let base = SwiftString { count_and_flags: rd64(ptr), object: rd64(ptr + 8) };
        let full = base.to_utf8_string();
        let len = full.len();
        (full, base, 0, len)
    }
}

fn write_string_or_substring(out_ptr: u64, ty: u64, text: &str) {
    let sw = SwiftString::from_bytes(text.as_bytes());
    let is_sub = ty != 0 && crate::rt::size_of(ty) == 32;
    if is_sub {
        let p = out_ptr as *mut u64;
        unsafe {
            *p = 1;
            *p.add(1) = ((text.len() as u64) << 16) | 1;
            *p.add(2) = sw.count_and_flags;
            *p.add(3) = sw.object;
        }
    } else {
        let p = out_ptr as *mut u64;
        unsafe {
            *p = sw.count_and_flags;
            *p.add(1) = sw.object;
        }
    }
}

fn replace_string_limited(src: &str, needle: &str, replacement: &str, max_replacements: isize) -> String {
    if max_replacements <= 0 {
        return src.to_owned();
    }
    let limit = max_replacements as usize;
    if limit == usize::MAX || limit == isize::MAX as usize {
        src.replace(needle, replacement)
    } else {
        src.replacen(needle, replacement, limit)
    }
}

extern "C" fn body_strproc_replacing(f: &mut SwiftFrame) {
    let self_ty = f.arg(3);
    let (full, _, lo, hi) = read_string_or_substring(f.self_, self_ty);
    let (nfull, _, nlo, nhi) = read_string_or_substring(f.arg(0), f.arg(4));
    let (rfull, _, rlo, rhi) = read_string_or_substring(f.arg(1), f.arg(5));
    let out = replace_string_limited(&full[lo..hi], &nfull[nlo..nhi], &rfull[rlo..rhi], f.arg(2) as isize);
    write_string_or_substring(f.indirect, self_ty, &out);
}

/// `mutating RangeReplaceableCollection.replace(_:with:maxReplacements:)`
extern "C" fn body_sp_replace(f: &mut SwiftFrame) {
    let self_ty = f.arg(3);
    let (full, old_base, lo, hi) = read_string_or_substring(f.self_, self_ty);
    let (nfull, _, nlo, nhi) = read_string_or_substring(f.arg(0), f.arg(4));
    let (rfull, _, rlo, rhi) = read_string_or_substring(f.arg(1), f.arg(5));
    let out = replace_string_limited(&full[lo..hi], &nfull[nlo..nhi], &rfull[rlo..rhi], f.arg(2) as isize);
    write_string_or_substring(f.self_, self_ty, &out);
    crate::heap::swift_bridgeObjectRelease(old_base.object as *mut c_void);
}

/// `mutating RangeReplaceableCollection.trimPrefix(_:)`
extern "C" fn body_sp_trim_prefix(f: &mut SwiftFrame) {
    let self_ty = f.arg(1);
    let (full, old_base, lo, hi) = read_string_or_substring(f.self_, self_ty);
    let (pfull, _, plo, phi) = read_string_or_substring(f.arg(0), f.arg(2));
    if let Some(rest) = full[lo..hi].strip_prefix(&pfull[plo..phi]) {
        let rest_owned = rest.to_owned();
        write_string_or_substring(f.self_, self_ty, &rest_owned);
        crate::heap::swift_bridgeObjectRelease(old_base.object as *mut c_void);
    }
}

/// `Collection.trimmingPrefix(_:) -> SubSequence` (`Substring`)
extern "C" fn body_sp_trimming_prefix(f: &mut SwiftFrame) {
    let self_ty = f.arg(1);
    let (full, base, lo, hi) = read_string_or_substring(f.self_, self_ty);
    let (pfull, _, plo, phi) = read_string_or_substring(f.arg(0), f.arg(2));
    let prefix = &pfull[plo..phi];
    let new_lo = if full[lo..hi].starts_with(prefix) { lo + prefix.len() } else { lo };
    crate::heap::swift_bridgeObjectRetain(base.object as *mut c_void);
    let p = f.indirect as *mut u64;
    unsafe {
        *p = ((new_lo as u64) << 16) | 1;
        *p.add(1) = ((hi as u64) << 16) | 1;
        *p.add(2) = base.count_and_flags;
        *p.add(3) = base.object;
    }
}

/// `Collection.split(separator:maxSplits:omittingEmptySubsequences:) -> [SubSequence]`
extern "C" fn body_sp_split_seq(f: &mut SwiftFrame) {
    let (sep_ptr, max_splits, omit_empty, self_ty, sep_ty) = (
        f.arg(0), f.arg(1) as isize, (f.arg(2) & 1) != 0, f.arg(3), f.arg(4),
    );
    let (full, base, lo, hi) = read_string_or_substring(f.self_, self_ty);
    let (sfull, _, slo, shi) = read_string_or_substring(sep_ptr, sep_ty);
    let slice = &full[lo..hi];
    let sep = &sfull[slo..shi];

    let mut ranges: Vec<(usize, usize)> = Vec::new();
    let max_s = if max_splits < 0 { usize::MAX } else { max_splits as usize };
    if sep.is_empty() {
        if !slice.is_empty() || !omit_empty {
            ranges.push((lo, hi));
        }
    } else {
        let mut cursor = 0usize;
        let mut splits = 0usize;
        while splits < max_s {
            let Some(rel) = slice[cursor..].find(sep) else { break };
            let end = cursor + rel;
            if !omit_empty || end > cursor {
                ranges.push((lo + cursor, lo + end));
                splits += 1;
            }
            cursor = end + sep.len();
        }
        if !omit_empty || cursor < slice.len() {
            ranges.push((lo + cursor, hi));
        }
    }

    if ranges.is_empty() {
        f.ret1(empty_array_storage_ptr() as u64);
        return;
    }
    let sub_ty = crate::rt::known_type("Ss");
    let alloc = swift_allocate_uninitialized_array(ranges.len(), sub_ty as *const c_void);
    let out = alloc.elem_ptr as *mut u64;
    for (i, (a, b)) in ranges.into_iter().enumerate() {
        crate::heap::swift_bridgeObjectRetain(base.object as *mut c_void);
        unsafe {
            let dst = out.add(i * 4);
            *dst = ((a as u64) << 16) | 1;
            *dst.add(1) = ((b as u64) << 16) | 1;
            *dst.add(2) = base.count_and_flags;
            *dst.add(3) = base.object;
        }
    }
    f.ret1(alloc.array_storage as u64);
}

/// `BidirectionalCollection.firstRange(of:) -> Range<Index>?`
extern "C" fn body_sp_first_range(f: &mut SwiftFrame) {
    let (needle_ptr, self_ty, needle_ty) = (f.arg(0), f.arg(1), f.arg(2));
    let (full, _, lo, hi) = read_string_or_substring(f.self_, self_ty);
    let (nfull, _, nlo, nhi) = read_string_or_substring(needle_ptr, needle_ty);
    let needle = &nfull[nlo..nhi];
    let range_ty = crate::ranges::range_of(crate::rt::known_type("SS5IndexV"));
    if let Some(pos) = full[lo..hi].find(needle) {
        let p = f.indirect as *mut u64;
        unsafe {
            *p = (((lo + pos) as u64) << 16) | 1;
            *p.add(1) = (((lo + pos + needle.len()) as u64) << 16) | 1;
        }
        crate::rt::store_nil(range_ty, f.indirect, false);
    } else {
        crate::rt::store_nil(range_ty, f.indirect, true);
    }
}

/// `String._tryFromUTF8(_:)` (`_$sSS12_tryFromUTF8ySSSgSRys5UInt8VGFZ`):
/// `arg(0)` = ptr, `arg(1)` = count -> `Optional<String>` (none = `(0, 0)`).
extern "C" fn body_str_try_from_utf8(f: &mut SwiftFrame) {
    let (ptr, count) = (f.arg(0) as *const u8, f.arg(1) as isize);
    if count <= 0 {
        let sw = SwiftString::from_bytes(b"");
        f.ret2(sw.count_and_flags, sw.object);
        return;
    }
    if ptr.is_null() {
        f.ret2(0, 0);
        return;
    }
    let bytes = unsafe { std::slice::from_raw_parts(ptr, count as usize) };
    if std::str::from_utf8(bytes).is_ok() {
        let sw = SwiftString::from_bytes(bytes);
        f.ret2(sw.count_and_flags, sw.object);
    } else {
        f.ret2(0, 0);
    }
}

/// `String._uncheckedFromUTF8(_:)` (`_$sSS18_uncheckedFromUTF8ySSSRys5UInt8VGFZ`):
extern "C" fn body_str_unchecked_from_utf8(f: &mut SwiftFrame) {
    let (ptr, count) = (f.arg(0) as *const u8, f.arg(1) as isize);
    let bytes = if !ptr.is_null() && count > 0 {
        unsafe { std::slice::from_raw_parts(ptr, count as usize) }
    } else {
        b""
    };
    let sw = SwiftString::from_bytes(bytes);
    f.ret2(sw.count_and_flags, sw.object);
}

/// `String(validatingUTF8:)` / `String(utf8String:)`: `arg(0)` = `*const c_char` -> `String?`.
extern "C" fn body_str_validating_utf8_cstr(f: &mut SwiftFrame) {
    let ptr = f.arg(0) as *const std::ffi::c_char;
    if ptr.is_null() {
        f.ret2(0, 0);
        return;
    }
    let bytes = unsafe { std::ffi::CStr::from_ptr(ptr) }.to_bytes();
    if std::str::from_utf8(bytes).is_ok() {
        let sw = SwiftString::from_bytes(bytes);
        f.ret2(sw.count_and_flags, sw.object);
    } else {
        f.ret2(0, 0);
    }
}

/// `String(_ nsString: NSString)` (`_$sSS10FoundationEySSSo8NSStringCcfC`):
extern "C" fn body_str_init_nsstring(f: &mut SwiftFrame) {
    let text = nsstring_to_string(f.arg(0) as *const c_void).unwrap_or_default();
    let sw = SwiftString::from_bytes(text.as_bytes());
    f.ret2(sw.count_and_flags, sw.object);
}

/// `String(contentsOfFile:)` (`_$sSS10FoundationE14contentsOfFileS2Sh_tKcfC`):
extern "C" fn body_str_contents_of_file(f: &mut SwiftFrame) {
    let path = SwiftString { count_and_flags: f.arg(0), object: f.arg(1) }.to_utf8_string();
    match std::fs::read_to_string(&path) {
        Ok(s) => {
            let sw = SwiftString::from_bytes(s.as_bytes());
            f.ret2(sw.count_and_flags, sw.object);
        }
        Err(e) => {
            f.error = obuntu_abi_foundation::extras::nserror_new("NSCocoaErrorDomain", 260, &e.to_string()) as u64;
            f.ret2(0, 0);
        }
    }
}

/// `String(contentsOf: URL)` (`_$sSS10FoundationE10contentsOfSSAA3URLVh_tKcfC`):
extern "C" fn body_str_contents_of_url(f: &mut SwiftFrame) {
    let url_obj = rd64(f.arg(0)) as *mut c_void;
    let path = if !url_obj.is_null() {
        let ns_path = objc_msgSend(url_obj, intern_sel("path"), 0, 0, 0, 0);
        nsstring_to_string(ns_path).unwrap_or_default()
    } else {
        String::new()
    };
    match std::fs::read_to_string(&path) {
        Ok(s) => {
            let sw = SwiftString::from_bytes(s.as_bytes());
            f.ret2(sw.count_and_flags, sw.object);
        }
        Err(e) => {
            f.error = obuntu_abi_foundation::extras::nserror_new("NSCocoaErrorDomain", 260, &e.to_string()) as u64;
            f.ret2(0, 0);
        }
    }
}

extern "C" fn body_str_reserve_capacity(_: &mut SwiftFrame) {}

extern "C" fn body_str_remove_all(f: &mut SwiftFrame) {
    if !valid_ptr(f.self_) { return; }
    let dst = unsafe { &mut *(f.self_ as *mut SwiftString) };
    let old = dst.object;
    *dst = SwiftString::from_bytes(b"");
    crate::heap::swift_bridgeObjectRelease(old as *mut c_void);
}

/// `String.append(_ c: Character)` / `String.append(contentsOf: String)`:
extern "C" fn body_str_append_str(f: &mut SwiftFrame) {
    if !valid_ptr(f.self_) { return; }
    let extra = SwiftString { count_and_flags: f.arg(0), object: f.arg(1) }.to_utf8_string();
    let dst = unsafe { &mut *(f.self_ as *mut SwiftString) };
    let mut combined = dst.to_utf8_string();
    combined.push_str(&extra);
    let old = dst.object;
    *dst = SwiftString::from_bytes(combined.as_bytes());
    crate::heap::swift_bridgeObjectRelease(old as *mut c_void);
}

/// `String.removeSubrange(_ bounds: Range<String.Index>)`:
extern "C" fn body_str_remove_subrange(f: &mut SwiftFrame) {
    if !valid_ptr(f.self_) { return; }
    let dst = unsafe { &mut *(f.self_ as *mut SwiftString) };
    let mut s = dst.to_utf8_string();
    let lo = floor_char_boundary(&s, (f.arg(0) >> 16) as usize);
    let hi = floor_char_boundary(&s, (f.arg(1) >> 16) as usize).max(lo);
    s.replace_range(lo..hi, "");
    let old = dst.object;
    *dst = SwiftString::from_bytes(s.as_bytes());
    crate::heap::swift_bridgeObjectRelease(old as *mut c_void);
}

/// `String.remove(at i: String.Index) -> Character`:
extern "C" fn body_str_remove_at(f: &mut SwiftFrame) {
    if !valid_ptr(f.self_) { f.ret2(0, 0); return; }
    let dst = unsafe { &mut *(f.self_ as *mut SwiftString) };
    let mut s = dst.to_utf8_string();
    let lo = floor_char_boundary(&s, (f.arg(0) >> 16) as usize);
    let hi = s[lo..].chars().next().map(|c| lo + c.len_utf8()).unwrap_or(lo);
    let removed = s[lo..hi].to_owned();
    s.replace_range(lo..hi, "");
    let old = dst.object;
    *dst = SwiftString::from_bytes(s.as_bytes());
    crate::heap::swift_bridgeObjectRelease(old as *mut c_void);
    let ch = SwiftString::from_bytes(removed.as_bytes());
    f.ret2(ch.count_and_flags, ch.object);
}

/// `String(repeating:count:)` (`String` or `Character`):
extern "C" fn body_str_repeating(f: &mut SwiftFrame) {
    let unit = SwiftString { count_and_flags: f.arg(0), object: f.arg(1) }.to_utf8_string();
    let n = (f.arg(2) as isize).max(0) as usize;
    let out = unit.repeat(n);
    let sw = SwiftString::from_bytes(out.as_bytes());
    f.ret2(sw.count_and_flags, sw.object);
}

/// `String.debugDescription` / `Substring.debugDescription`:
fn format_debug_str(s: &str) -> SwiftString {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\0' => out.push_str("\\0"),
            _ => out.push(c),
        }
    }
    out.push('"');
    SwiftString::from_bytes(out.as_bytes())
}

extern "C" fn body_str_debug_desc(f: &mut SwiftFrame) {
    let s = SwiftString { count_and_flags: f.arg(0), object: f.arg(1) }.to_utf8_string();
    let sw = format_debug_str(&s);
    f.ret2(sw.count_and_flags, sw.object);
}

extern "C" fn body_substr_debug_desc(f: &mut SwiftFrame) {
    let s = read_substring_self(f);
    let sw = format_debug_str(&s);
    f.ret2(sw.count_and_flags, sw.object);
}

/// `String<T: BinaryInteger>(_ value: T, radix: Int, uppercase: Bool)`:
/// `arg(0)` = `&value`, `arg(1)` = radix, `arg(2)` = uppercase, `arg(3)` = `T` metadata.
extern "C" fn body_str_init_radix(f: &mut SwiftFrame) {
    let val = crate::concurrency::integer_value(f.arg(0), f.arg(3)).unwrap_or(0);
    let radix = (f.arg(1) as isize).clamp(2, 36) as u128;
    let upper = (f.arg(2) & 1) != 0;
    let neg = val < 0;
    let mut mag = val.unsigned_abs();
    let digits = if upper { b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ" } else { b"0123456789abcdefghijklmnopqrstuvwxyz" };
    let mut buf = Vec::new();
    if mag == 0 {
        buf.push(b'0');
    } else {
        while mag > 0 {
            buf.push(digits[(mag % radix) as usize]);
            mag /= radix;
        }
        if neg {
            buf.push(b'-');
        }
        buf.reverse();
    }
    let sw = SwiftString::from_bytes(&buf);
    f.ret2(sw.count_and_flags, sw.object);
}

/// `Substring` index operations (`arg(0)` = index, `arg(1..=4)` or `arg(2..=5)` = Substring `[lo, hi, c, o]`):
extern "C" fn body_substr_index_after(f: &mut SwiftFrame) {
    let s = SwiftString { count_and_flags: f.arg(3), object: f.arg(4) }.to_utf8_string();
    let off = floor_char_boundary(&s, (f.arg(0) >> 16) as usize);
    let next = s[off..].chars().next().map(|c| off + c.len_utf8()).unwrap_or(off);
    f.ret1(((next as u64) << 16) | 1);
}

extern "C" fn body_substr_index_before(f: &mut SwiftFrame) {
    let s = SwiftString { count_and_flags: f.arg(3), object: f.arg(4) }.to_utf8_string();
    let off = floor_char_boundary(&s, (f.arg(0) >> 16) as usize);
    let prev = s[..off].char_indices().next_back().map(|(i, _)| i).unwrap_or(0);
    f.ret1(((prev as u64) << 16) | 1);
}

extern "C" fn body_substr_index_offset(f: &mut SwiftFrame) {
    let s = SwiftString { count_and_flags: f.arg(4), object: f.arg(5) }.to_utf8_string();
    let start_off = floor_char_boundary(&s, (f.arg(0) >> 16) as usize);
    let n = f.arg(1) as isize;
    let byte_off = if n >= 0 {
        let mut off = start_off;
        for c in s[start_off..].chars().take(n as usize) {
            off += c.len_utf8();
        }
        off
    } else {
        let mut off = start_off;
        for c in s[..start_off].chars().rev().take((-n) as usize) {
            off = off.saturating_sub(c.len_utf8());
        }
        off
    };
    f.ret1(((byte_off as u64) << 16) | 1);
}

extern "C" fn body_substr_index_offset_limited(f: &mut SwiftFrame) {
    // arg(0)=i, arg(1)=n, arg(2)=limit, arg(3)=sub.lo, arg(4)=sub.hi, arg(5)=sub.c, arg(6)=sub.o
    let s = SwiftString { count_and_flags: f.arg(5), object: f.arg(6) }.to_utf8_string();
    let start_off = floor_char_boundary(&s, (f.arg(0) >> 16) as usize);
    let n = f.arg(1) as isize;
    let limit_off = floor_char_boundary(&s, (f.arg(2) >> 16) as usize);
    let result = if n >= 0 {
        if start_off > limit_off { None } else {
            let mut off = start_off;
            let mut rem = n as usize;
            for c in s[start_off..limit_off].chars() {
                if rem == 0 { break; }
                off += c.len_utf8();
                rem -= 1;
            }
            if rem == 0 { Some(off) } else { None }
        }
    } else if start_off < limit_off {
        None
    } else {
        let mut off = start_off;
        let mut rem = (-n) as usize;
        for c in s[limit_off..start_off].chars().rev() {
            if rem == 0 { break; }
            off -= c.len_utf8();
            rem -= 1;
        }
        if rem == 0 { Some(off) } else { None }
    };
    match result {
        Some(b) => f.ret2(((b as u64) << 16) | 1, 0),
        None => f.ret2(0, 1),
    }
}

extern "C" fn body_substr_distance(f: &mut SwiftFrame) {
    let s = SwiftString { count_and_flags: f.arg(4), object: f.arg(5) }.to_utf8_string();
    let a = floor_char_boundary(&s, (f.arg(0) >> 16) as usize);
    let b = floor_char_boundary(&s, (f.arg(1) >> 16) as usize);
    let dist: isize = if b >= a {
        s[a..b].chars().count() as isize
    } else {
        -(s[b..a].chars().count() as isize)
    };
    f.ret1(dist as u64);
}

/// `Substring.init(_ s: String)` (`_$sSsySsSScfC`):
extern "C" fn body_substr_init_str(f: &mut SwiftFrame) {
    let sw = SwiftString { count_and_flags: f.arg(0), object: f.arg(1) };
    let len = sw.to_utf8_string().len();
    crate::heap::swift_bridgeObjectRetain(sw.object as *mut c_void);
    f.ret4(1, ((len as u64) << 16) | 1, sw.count_and_flags, sw.object);
}

/// `Substring.subscript(r: Range<String.Index>) -> Substring` (`_$sSsySsSnySS5IndexVGcig`):
extern "C" fn body_substr_subscript_range(f: &mut SwiftFrame) {
    let (lo, hi, c, o) = (f.arg(0), f.arg(1), f.arg(4), f.arg(5));
    crate::heap::swift_bridgeObjectRetain(o as *mut c_void);
    f.ret4(lo, hi, c, o);
}

/// `String.Index.samePosition(in target: String)` (`arg(0..=1)` = target, `arg(2)` = self index):
extern "C" fn body_str_index_same_pos(f: &mut SwiftFrame) {
    let s = SwiftString { count_and_flags: f.arg(0), object: f.arg(1) }.to_utf8_string();
    let idx = f.arg(2);
    let off = (idx >> 16) as usize;
    let transcoded = (idx >> 14) & 3;
    if transcoded == 0 && off <= s.len() && s.is_char_boundary(off) {
        f.ret2(((off as u64) << 16) | 1, 0);
    } else {
        f.ret2(0, 1);
    }
}

/// `String.Index.init?(_ sourcePosition: Index, within target: String)`:
extern "C" fn body_str_index_init_within(f: &mut SwiftFrame) {
    let idx = f.arg(0);
    let s = SwiftString { count_and_flags: f.arg(1), object: f.arg(2) }.to_utf8_string();
    let off = (idx >> 16) as usize;
    let transcoded = (idx >> 14) & 3;
    if transcoded == 0 && off <= s.len() && s.is_char_boundary(off) {
        f.ret2(((off as u64) << 16) | 1, 0);
    } else {
        f.ret2(0, 1);
    }
}

/// `String.Index.samePosition(in utf16: String.UTF16View)`:
extern "C" fn body_str_index_same_pos_utf16(f: &mut SwiftFrame) {
    let s = SwiftString { count_and_flags: f.arg(0), object: f.arg(1) }.to_utf8_string();
    let idx = f.arg(2);
    let off = (idx >> 16) as usize;
    if off <= s.len() && s.is_char_boundary(off) {
        f.ret2(idx, 0);
    } else {
        f.ret2(0, 1);
    }
}

/// `String.UTF16View._nativeGetOffset(for i: String.Index) -> Int`:
extern "C" fn body_str_utf16_native_offset(f: &mut SwiftFrame) {
    let idx = f.arg(0);
    let s = SwiftString { count_and_flags: f.arg(1), object: f.arg(2) }.to_utf8_string();
    let off = utf16_offset_of_index(&s, idx);
    f.ret1(off as u64);
}

/// `String.UTF16View.index(_ i: Index, offsetBy n: Int, limitedBy limit: Index) -> Index?`:
extern "C" fn body_str_utf16_index_offset_limited(f: &mut SwiftFrame) {
    let (i, n, limit) = (f.arg(0), f.arg(1) as isize, f.arg(2));
    let s = SwiftString { count_and_flags: f.arg(3), object: f.arg(4) }.to_utf8_string();
    let start = utf16_offset_of_index(&s, i) as isize;
    let lim = utf16_offset_of_index(&s, limit) as isize;
    let target = start + n;
    let in_bounds = if n >= 0 { start <= lim && target <= lim } else { start >= lim && target >= lim };
    if in_bounds && target >= 0 {
        f.ret2(index_of_utf16_offset(&s, target as usize), 0);
    } else {
        f.ret2(0, 1);
    }
}

/// `_StringGuts._isContiguousASCII`:
extern "C" fn body_string_guts_is_ascii(f: &mut SwiftFrame) {
    let s = SwiftString { count_and_flags: f.arg(0), object: f.arg(1) }.to_utf8_string();
    f.ret1(u64::from(s.is_ascii()));
}

#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_str_try_from_utf8, body_str_try_from_utf8);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_str_unchecked_from_utf8, body_str_unchecked_from_utf8);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_str_validating_utf8_cstr, body_str_validating_utf8_cstr);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_str_init_nsstring, body_str_init_nsstring);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_str_contents_of_file, body_str_contents_of_file);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_str_contents_of_url, body_str_contents_of_url);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_str_reserve_capacity, body_str_reserve_capacity);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_str_remove_all, body_str_remove_all);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_str_append_str, body_str_append_str);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_str_remove_subrange, body_str_remove_subrange);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_str_remove_at, body_str_remove_at);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_str_repeating, body_str_repeating);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_str_debug_desc, body_str_debug_desc);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_substr_debug_desc, body_substr_debug_desc);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_str_init_radix, body_str_init_radix);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_substr_idx_after, body_substr_index_after);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_substr_idx_before, body_substr_index_before);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_substr_idx_off, body_substr_index_offset);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_substr_idx_off_lim, body_substr_index_offset_limited);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_substr_dist, body_substr_distance);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_substr_init_str, body_substr_init_str);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_substr_sub_range, body_substr_subscript_range);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_str_idx_same_pos, body_str_index_same_pos);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_str_idx_init_within, body_str_index_init_within);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_str_idx_same_pos_utf16, body_str_index_same_pos_utf16);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_str_utf16_native_offset, body_str_utf16_native_offset);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_str_utf16_idx_off_lim, body_str_utf16_index_offset_limited);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_string_guts_is_ascii, body_string_guts_is_ascii);

#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_strproc_replacing, body_strproc_replacing);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sp_replace, body_sp_replace);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sp_trim_prefix, body_sp_trim_prefix);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sp_trimming_prefix, body_sp_trimming_prefix);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sp_split_seq, body_sp_split_seq);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_sp_first_range, body_sp_first_range);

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
crate::swift_entry!(obuntu_aot_char_is_whitespace, body_char_is_whitespace);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_char_is_letter, body_char_is_letter);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_char_is_number, body_char_is_number);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_char_is_ascii, body_char_is_ascii);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_char_is_newline, body_char_is_newline);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_char_is_lowercase, body_char_is_lowercase);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_char_is_uppercase, body_char_is_uppercase);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_char_is_punctuation, body_char_is_punctuation);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_char_is_hex_digit, body_char_is_hex_digit);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_char_ascii_value, body_char_ascii_value);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_str_utf16_iter_next, body_str_utf16_iter_next);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_str_utf16_count, body_str_utf16_count);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_str_utf16_distance, body_str_utf16_distance);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_str_utf16_index_offset, body_str_utf16_index_offset);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_substr_utf8_sub, body_substr_utf8_subscript);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_substr_utf8_dist, body_substr_utf8_distance);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_str_iter_next, body_str_iterator_next);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_str_sub_index, body_str_subscript_index);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_substr_sub_index, body_substr_subscript_index);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_str_sub_range, body_str_subscript_range);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_str_init_substr, body_str_init_substring);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_str_append_contents, body_str_append_contents_of);

extern "C" fn str_localized_name_of_encoding(f: &mut SwiftFrame) {
    let raw = f.arg(0);
    let name = match raw {
        1 => "Western (ASCII)",
        2 => "Western (NextStep)",
        3 => "Japanese (EUC)",
        4 => "Unicode (UTF-8)",
        5 => "Western (ISO Latin 1)",
        6 => "Symbol (Mac OS)",
        7 => "Non-lossy ASCII",
        8 => "Japanese (Shift JIS)",
        9 => "Central European (ISO Latin 2)",
        10 => "Unicode (UTF-16)",
        11 => "Cyrillic (Windows)",
        12 => "Western (Windows Latin 1)",
        13 => "Greek (Windows)",
        14 => "Turkish (Windows)",
        15 => "Central European (Windows Latin 2)",
        21 => "Japanese (ISO 2022-JP)",
        30 => "Western (Mac OS Roman)",
        0x8c00_0100 => "Unicode (UTF-32)",
        0x9000_0100 => "Unicode (UTF-16BE)",
        0x9400_0100 => "Unicode (UTF-16LE)",
        0x9800_0100 => "Unicode (UTF-32BE)",
        0x9c00_0100 => "Unicode (UTF-32LE)",
        _ => "Unicode (UTF-8)",
    };
    let s = SwiftString::from_bytes(name.as_bytes());
    f.ret2(s.count_and_flags, s.object);
}
crate::swift_entry!(obuntu_aot_str_localized_name_of_encoding, str_localized_name_of_encoding);

extern "C" fn str_available_encodings(f: &mut SwiftFrame) {
    const ENCODINGS: &[u64] = &[
        4,           // UTF-8
        1,           // ASCII
        10,          // UTF-16
        30,          // MacOSRoman
        5,           // ISOLatin1
        12,          // WindowsCP1252
        8,           // ShiftJIS
        3,           // JapaneseEUC
        21,          // ISO2022JP
        2,           // NEXTSTEP
        9,           // ISOLatin2
        11,          // WindowsCP1251
        13,          // WindowsCP1253
        14,          // WindowsCP1254
        15,          // WindowsCP1250
        0x9000_0100, // UTF-16BE
        0x9400_0100, // UTF-16LE
        0x8c00_0100, // UTF-32
        0x9800_0100, // UTF-32BE
        0x9c00_0100, // UTF-32LE
    ];
    let st = str_overlay_types();
    let res = crate::stdlib::swift_allocate_uninitialized_array(ENCODINGS.len(), st.t_encoding.meta);
    if !res.elem_ptr.is_null() {
        unsafe {
            std::ptr::copy_nonoverlapping(
                ENCODINGS.as_ptr(),
                res.elem_ptr as *mut u64,
                ENCODINGS.len(),
            );
        }
    }
    f.ret1(res.array_storage as u64);
}
crate::swift_entry!(obuntu_aot_str_available_encodings, str_available_encodings);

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


    #[cfg(target_arch = "x86_64")]
    let funcs: &[(&'static str, usize)] = &[
        // StringProtocol Foundation extensions (`_$sSy10FoundationE*`)
        ("_$sSy10FoundationE20replacingOccurrences2of4with7options5rangeSSqd___qd_0_So22NSStringCompareOptionsVSnySS5IndexVGSgtSyRd__SyRd_0_r0_lF", crate::swift_entry_addr!(obuntu_aot_sp_replacing)),
        ("_$sSS18_fromUTF8RepairingySS6result_Sb11repairsMadetSRys5UInt8VGFZ", crate::swift_entry_addr!(obuntu_aot_string_from_utf8_repairing)),
        ("_$sSS27unsafeUninitializedCapacity20initializingUTF8WithSSSi_SiSrys5UInt8VGKXEtKcfC", crate::swift_entry_addr!(obuntu_aot_str_init_unsafe_uninit_utf8)),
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
        ("_$sSy10FoundationE21addingPercentEncoding21withAllowedCharactersSSSgAA12CharacterSetV_tF", crate::swift_entry_addr!(obuntu_aot_sp_add_percent)),
        ("_$sSy10FoundationE23removingPercentEncodingSSSgvg", crate::swift_entry_addr!(obuntu_aot_sp_rm_percent)),
        ("_$sSy10FoundationE17applyingTransform_7reverseSSSgSo08NSStringC0a_SbtF", crate::swift_entry_addr!(obuntu_aot_sp_identity)),
        ("_$sSy10FoundationE4hashSivg", crate::swift_entry_addr!(obuntu_aot_sp_hash)),
        ("_$sSy10FoundationE7cString5usingSays4Int8VGSgSSAAE8EncodingV_tF", crate::swift_entry_addr!(obuntu_aot_sp_cstring)),
        ("_$sSy10FoundationE5write2to10atomically8encodingyAA3URLV_SbSSAAE8EncodingVtKF", crate::swift_entry_addr!(obuntu_aot_sp_write_url)),
        ("_$sSy10FoundationE14enumerateLines8invokingyySS_Sbztc_tF", crate::swift_entry_addr!(obuntu_aot_sp_enumerate_lines)),
        ("_$sSy10FoundationE19enumerateSubstrings2in7options_yqd___So26NSStringEnumerationOptionsVySSSg_SnySS5IndexVGAJSbztctSXRd__AI5BoundRtd__lF", crate::swift_entry_addr!(obuntu_aot_sp_enum_noop)),
        // String Foundation extensions (`_$sSS10FoundationE*`)
        ("_$sSS10FoundationE4data5using20allowLossyConversionAA4DataVSgSSAAE8EncodingV_SbtF", crate::swift_entry_addr!(obuntu_aot_str_data_using)),
        ("_$sSS10FoundationE4data8encodingSSSgAA4DataVh_SSAAE8EncodingVtcfC", crate::swift_entry_addr!(obuntu_aot_str_init_data)),
        ("_$sSS10FoundationE10contentsOf8encodingSSAA3URLVh_SSAAE8EncodingVtKcfC", crate::swift_entry_addr!(obuntu_aot_str_init_url)),
        ("_$sSS10FoundationE24availableStringEncodingsSaySSAAE8EncodingVGvgZ", crate::swift_entry_addr!(obuntu_aot_str_available_encodings)),
        ("_$sSS10FoundationE13localizedName2ofS2SAAE8EncodingV_tFZ", crate::swift_entry_addr!(obuntu_aot_str_localized_name_of_encoding)),
        ("_$sSS10FoundationE14utf16CodeUnits5countSSSPys6UInt16VG_SitcfC", crate::swift_entry_addr!(obuntu_aot_str_init_utf16)),
        ("_$sSS10FoundationE5bytes8encodingSSSgxh_SSAAE8EncodingVtcSTRzs5UInt8V7ElementRtzlufC", crate::swift_entry_addr!(obuntu_aot_str_init_data)),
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
        // Stdlib Collection<String>.joined(separator:) & String/Substring/Character case transforms
        ("_$sSKsSS7ElementRtzrlE6joined9separatorS2S_tF", crate::swift_entry_addr!(obuntu_aot_coll_joined)),
        ("_$sSKsSS7ElementRtzrlE6joined9separatorS2S_tFfA_", crate::swift_entry_addr!(obuntu_aot_joined_default_sep)),
        ("_$sSTsSy7ElementRpzrlE6joined9separatorS2S_tF", crate::swift_entry_addr!(obuntu_aot_seq_joined)),
        ("_$sSTsSy7ElementRpzrlE6joined9separatorS2S_tFfA_", crate::swift_entry_addr!(obuntu_aot_joined_default_sep)),
        ("_$sSS10lowercasedSSyF", crate::swift_entry_addr!(obuntu_aot_val_str_lower)),
        ("_$sSS10uppercasedSSyF", crate::swift_entry_addr!(obuntu_aot_val_str_upper)),
        ("_$sSJ10lowercasedSSyF", crate::swift_entry_addr!(obuntu_aot_val_str_lower)),
        ("_$sSJ10uppercasedSSyF", crate::swift_entry_addr!(obuntu_aot_val_str_upper)),
        ("_$sSJ12isWhitespaceSbvg", crate::swift_entry_addr!(obuntu_aot_char_is_whitespace)),
        ("_$sSJ8isLetterSbvg", crate::swift_entry_addr!(obuntu_aot_char_is_letter)),
        ("_$sSJ8isNumberSbvg", crate::swift_entry_addr!(obuntu_aot_char_is_number)),
        ("_$sSJ7isASCIISbvg", crate::swift_entry_addr!(obuntu_aot_char_is_ascii)),
        ("_$sSJ9isNewlineSbvg", crate::swift_entry_addr!(obuntu_aot_char_is_newline)),
        ("_$sSJ11isLowercaseSbvg", crate::swift_entry_addr!(obuntu_aot_char_is_lowercase)),
        ("_$sSJ11isUppercaseSbvg", crate::swift_entry_addr!(obuntu_aot_char_is_uppercase)),
        ("_$sSJ13isPunctuationSbvg", crate::swift_entry_addr!(obuntu_aot_char_is_punctuation)),
        ("_$sSJ10isHexDigitSbvg", crate::swift_entry_addr!(obuntu_aot_char_is_hex_digit)),
        ("_$sSJ10asciiValues5UInt8VSgvg", crate::swift_entry_addr!(obuntu_aot_char_ascii_value)),
        ("_$sSs10lowercasedSSyF", crate::swift_entry_addr!(obuntu_aot_substr_lower)),
        ("_$sSs10uppercasedSSyF", crate::swift_entry_addr!(obuntu_aot_substr_upper)),
        ("_$sSS5index_8offsetBy07limitedC0SS5IndexVSgAE_SiAEtF", crate::swift_entry_addr!(obuntu_aot_str_idx_off_lim)),
        ("_$sSS5index_8offsetBySS5IndexVAE_SitF", crate::swift_entry_addr!(obuntu_aot_str_idx_off)),
        ("_$sSS5index5afterSS5IndexVAD_tF", crate::swift_entry_addr!(obuntu_aot_str_idx_after)),
        ("_$sSS5index6beforeSS5IndexVAD_tF", crate::swift_entry_addr!(obuntu_aot_str_idx_before)),
        ("_$sSS8distance4from2toSiSS5IndexV_AEtF", crate::swift_entry_addr!(obuntu_aot_str_distance)),
        ("_$sSS9UTF16ViewV8IteratorV4nexts6UInt16VSgyF", crate::swift_entry_addr!(obuntu_aot_str_utf16_iter_next)),
        ("_$sSS9UTF16ViewV5countSivg", crate::swift_entry_addr!(obuntu_aot_str_utf16_count)),
        ("_$sSS9UTF16ViewV8distance4from2toSiSS5IndexV_AGtF", crate::swift_entry_addr!(obuntu_aot_str_utf16_distance)),
        ("_$sSS9UTF16ViewV5index_8offsetBySS5IndexVAF_SitF", crate::swift_entry_addr!(obuntu_aot_str_utf16_index_offset)),
        ("_$sSs8UTF8ViewVys5UInt8VSS5IndexVcig", crate::swift_entry_addr!(obuntu_aot_substr_utf8_sub)),
        ("_$sSs8UTF8ViewV8distance4from2toSiSS5IndexV_AGtF", crate::swift_entry_addr!(obuntu_aot_substr_utf8_dist)),
        ("_$sSS8IteratorV4nextSJSgyF", crate::swift_entry_addr!(obuntu_aot_str_iter_next)),
        ("_$sSSySJSS5IndexVcig", crate::swift_entry_addr!(obuntu_aot_str_sub_index)),
        ("_$sSsySJSS5IndexVcig", crate::swift_entry_addr!(obuntu_aot_substr_sub_index)),
        ("_$sSSySsSnySS5IndexVGcig", crate::swift_entry_addr!(obuntu_aot_str_sub_range)),
        ("_$sSSySSSs_tcfC", crate::swift_entry_addr!(obuntu_aot_str_init_substr)),
        ("_$sSS14_fromSubstringySSSshFZ", crate::swift_entry_addr!(obuntu_aot_str_init_substr)),
        ("_$sSS5index_8offsetBySS5IndexVAD_SitF", crate::swift_entry_addr!(obuntu_aot_str_idx_off)),
        ("_$sSS12_tryFromUTF8ySSSgSRys5UInt8VGFZ", crate::swift_entry_addr!(obuntu_aot_str_try_from_utf8)),
        ("_$sSS18_uncheckedFromUTF8ySSSRys5UInt8VGFZ", crate::swift_entry_addr!(obuntu_aot_str_unchecked_from_utf8)),
        ("_$sSS14validatingUTF8SSSgSPys4Int8VG_tcfC", crate::swift_entry_addr!(obuntu_aot_str_validating_utf8_cstr)),
        ("_$sSS10FoundationE10utf8StringSSSgSPys4Int8VG_tcfC", crate::swift_entry_addr!(obuntu_aot_str_validating_utf8_cstr)),
        ("_$sSS10FoundationEySSSo8NSStringCcfC", crate::swift_entry_addr!(obuntu_aot_str_init_nsstring)),
        ("_$sSS10FoundationE14contentsOfFileS2Sh_tKcfC", crate::swift_entry_addr!(obuntu_aot_str_contents_of_file)),
        ("_$sSS10FoundationE10contentsOfSSAA3URLVh_tKcfC", crate::swift_entry_addr!(obuntu_aot_str_contents_of_url)),
        ("_$sSS15reserveCapacityyySiF", crate::swift_entry_addr!(obuntu_aot_str_reserve_capacity)),
        ("_$sSS9removeAll15keepingCapacityySb_tF", crate::swift_entry_addr!(obuntu_aot_str_remove_all)),
        ("_$sSS6appendyySJF", crate::swift_entry_addr!(obuntu_aot_str_append_str)),
        ("_$sSS6append10contentsOfySS_tF", crate::swift_entry_addr!(obuntu_aot_str_append_str)),
        ("_$sSS14removeSubrangeyySnySS5IndexVGF", crate::swift_entry_addr!(obuntu_aot_str_remove_subrange)),
        ("_$sSS6remove2atSJSS5IndexV_tF", crate::swift_entry_addr!(obuntu_aot_str_remove_at)),
        ("_$sSS9repeating5countS2S_SitcfC", crate::swift_entry_addr!(obuntu_aot_str_repeating)),
        ("_$sSS9repeating5countSSSJ_SitcfC", crate::swift_entry_addr!(obuntu_aot_str_repeating)),
        ("_$sSS16debugDescriptionSSvg", crate::swift_entry_addr!(obuntu_aot_str_debug_desc)),
        ("_$sSs16debugDescriptionSSvg", crate::swift_entry_addr!(obuntu_aot_substr_debug_desc)),
        ("_$sSS_5radix9uppercaseSSx_SiSbtcSzRzlufC", crate::swift_entry_addr!(obuntu_aot_str_init_radix)),
        ("_$sSs5index5afterSS5IndexVAD_tF", crate::swift_entry_addr!(obuntu_aot_substr_idx_after)),
        ("_$sSs5index6beforeSS5IndexVAD_tF", crate::swift_entry_addr!(obuntu_aot_substr_idx_before)),
        ("_$sSs5index_8offsetBySS5IndexVAD_SitF", crate::swift_entry_addr!(obuntu_aot_substr_idx_off)),
        ("_$sSs5index_8offsetBy07limitedC0SS5IndexVSgAE_SiAEtF", crate::swift_entry_addr!(obuntu_aot_substr_idx_off_lim)),
        ("_$sSs8distance4from2toSiSS5IndexV_AEtF", crate::swift_entry_addr!(obuntu_aot_substr_dist)),
        ("_$sSsySsSScfC", crate::swift_entry_addr!(obuntu_aot_substr_init_str)),
        ("_$sSsySsSnySS5IndexVGcig", crate::swift_entry_addr!(obuntu_aot_substr_sub_range)),
        ("_$sSS5IndexV12samePosition2inABSgSS_tF", crate::swift_entry_addr!(obuntu_aot_str_idx_same_pos)),
        ("_$sSS5IndexV_6withinABSgAB_SStcfC", crate::swift_entry_addr!(obuntu_aot_str_idx_init_within)),
        ("_$sSS5IndexV12samePosition2inABSgSS9UTF16ViewV_tF", crate::swift_entry_addr!(obuntu_aot_str_idx_same_pos_utf16)),
        ("_$sSS9UTF16ViewV16_nativeGetOffset3forSiSS5IndexV_tF", crate::swift_entry_addr!(obuntu_aot_str_utf16_native_offset)),
        ("_$sSS9UTF16ViewV5index_8offsetBy07limitedE0SS5IndexVSgAG_SiAGtF", crate::swift_entry_addr!(obuntu_aot_str_utf16_idx_off_lim)),
        ("_$ss11_StringGutsV18_isContiguousASCIISbvg", crate::swift_entry_addr!(obuntu_aot_string_guts_is_ascii)),
        ("_$sSS6append10contentsOfyx_tSTRzSJ7ElementRtzlF", crate::swift_entry_addr!(obuntu_aot_str_append_contents)),
        ("_$sSm17_StringProcessingSQ7ElementRpzrlE9replacing_4with15maxReplacementsxqd___qd_0_SitSlRd__SlRd_0_ABQyd__ACRSABQyd_0_AGRSr0_lF", crate::swift_entry_addr!(obuntu_aot_strproc_replacing)),
        ("_$sSm17_StringProcessingSQ7ElementRpzrlE7replace_4with15maxReplacementsyqd___qd_0_SitSlRd__SlRd_0_ABQyd__ACRSABQyd_0_AGRSr0_lF", crate::swift_entry_addr!(obuntu_aot_sp_replace)),
        ("_$sSm17_StringProcessingSQ7ElementRpzrlE10trimPrefixyyqd__STRd__ABQyd__ACRSlF", crate::swift_entry_addr!(obuntu_aot_sp_trim_prefix)),
        ("_$sSl17_StringProcessingSQ7ElementRpzrlE14trimmingPrefixy11SubSequenceQzqd__STRd__ABQyd__ACRSlF", crate::swift_entry_addr!(obuntu_aot_sp_trimming_prefix)),
        ("_$sSl17_StringProcessingSQ7ElementRpzrlE5split9separator9maxSplits25omittingEmptySubsequencesSay11SubSequenceQzGqd___SiSbtSlRd__ABQyd__ACRSlF", crate::swift_entry_addr!(obuntu_aot_sp_split_seq)),
        ("_$sSK17_StringProcessingSL7ElementRpzrlE10firstRange2ofSny5IndexQzGSgqd___tSlRd__ABQyd__ACRSlF", crate::swift_entry_addr!(obuntu_aot_sp_first_range)),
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

        // String.subscript(String.Index) -> Character
        let (c0, c1, _) = call_swift_thunk(
            syms["_$sSSySJSS5IndexVcig"] as u64,
            garbage_r13,
            0,
            lim_idx,
            sample.count_and_flags,
            sample.object,
            0,
        );
        assert_eq!(SwiftString { count_and_flags: c0, object: c1 }.to_utf8_string(), "F");

        // String.Iterator.next() -> Character?
        let it_str = SwiftString::from_bytes("a\r\nπ".as_bytes());
        let mut iter = [it_str.count_and_flags, it_str.object, 0u64, "a\r\nπ".len() as u64];
        let mut chars = Vec::new();
        loop {
            let (w0, w1, _) = call_swift_thunk(
                syms["_$sSS8IteratorV4nextSJSgyF"] as u64,
                iter.as_mut_ptr() as u64,
                0,
                0,
                0,
                0,
                0,
            );
            if w0 == 0 && w1 == 0 {
                break;
            }
            chars.push(SwiftString { count_and_flags: w0, object: w1 }.to_utf8_string());
        }
        assert_eq!(chars, vec!["a", "\r\n", "π"]);

        // String.UTF16View.Iterator.next() -> UInt16? (handles BMP + surrogate pairs)
        let u16_sample = "A😀";
        let u16_str = SwiftString::from_bytes(u16_sample.as_bytes());
        #[repr(C)]
        struct U16Iter {
            w0: u64,
            w1: u64,
            pos: u64,
            end: u64,
            trailing: u16,
            is_none: u8,
            pad: [u8; 5],
        }
        let mut u16_it = U16Iter {
            w0: u16_str.count_and_flags,
            w1: u16_str.object,
            pos: 0,
            end: u16_sample.len() as u64,
            trailing: 0,
            is_none: 1,
            pad: [0; 5],
        };
        let mut units = Vec::new();
        loop {
            let (raw, _, _) = call_swift_thunk(
                syms["_$sSS9UTF16ViewV8IteratorV4nexts6UInt16VSgyF"] as u64,
                &mut u16_it as *mut U16Iter as u64,
                0,
                0,
                0,
                0,
                0,
            );
            if (raw & 0x1_0000) != 0 {
                break;
            }
            units.push(raw as u16);
        }
        assert_eq!(units, u16_sample.encode_utf16().collect::<Vec<u16>>());
        let (cnt, _, _) = call_swift_thunk(
            syms["_$sSS9UTF16ViewV5countSivg"] as u64,
            garbage_r13,
            0,
            u16_str.count_and_flags,
            u16_str.object,
            0,
            0,
        );
        assert_eq!(cnt, 3);

        // Character predicates & asciiValue
        let call_c = |sym: &str, s: &str| {
            let sw = SwiftString::from_bytes(s.as_bytes());
            call_swift_thunk(syms[sym] as u64, garbage_r13, 0, sw.count_and_flags, sw.object, 0, 0).0
        };
        assert_eq!(call_c("_$sSJ12isWhitespaceSbvg", " "), 1);
        assert_eq!(call_c("_$sSJ12isWhitespaceSbvg", "a"), 0);
        assert_eq!(call_c("_$sSJ8isLetterSbvg", "é"), 1);
        assert_eq!(call_c("_$sSJ8isNumberSbvg", "7"), 1);
        assert_eq!(call_c("_$sSJ10asciiValues5UInt8VSgvg", "A"), b'A' as u64);
        assert_eq!(call_c("_$sSJ10asciiValues5UInt8VSgvg", "\r\n"), 0x0a);
        assert_eq!(call_c("_$sSJ10asciiValues5UInt8VSgvg", "π"), 0x100);
    }

    #[test]
    fn string_processing_replacing_trim_split_and_first_range_work() {
        use crate::combine::tests::{symbols, BOTH};
        symbols();
        let str_ty = crate::rt::known_type("SS");
        let rng_ty = crate::ranges::range_of(crate::rt::known_type("SS5IndexV"));
        for arch in BOTH {
            let mut src = SwiftString::from_bytes(b"a::b::c::d");
            let mut needle = SwiftString::from_bytes(b"::");
            let mut repl = SwiftString::from_bytes(b"-");
            let mut out = SwiftString { count_and_flags: 0, object: 0 };
            arch.call(
                "_$sSm17_StringProcessingSQ7ElementRpzrlE9replacing_4with15maxReplacementsxqd___qd_0_SitSlRd__SlRd_0_ABQyd__ACRSABQyd_0_AGRSr0_lF",
                &src as *const SwiftString as u64,
                &mut out as *mut SwiftString as u64,
                &[&needle as *const SwiftString as u64, &repl as *const SwiftString as u64, 2, str_ty, str_ty, str_ty],
            );
            assert_eq!(out.to_utf8_string(), "a-b-c::d");

            // In-place replace all
            let mut mut_src = SwiftString::from_bytes(b"hello world world");
            let mut w = SwiftString::from_bytes(b"world");
            let mut o = SwiftString::from_bytes(b"obuntu");
            arch.call(
                "_$sSm17_StringProcessingSQ7ElementRpzrlE7replace_4with15maxReplacementsyqd___qd_0_SitSlRd__SlRd_0_ABQyd__ACRSABQyd_0_AGRSr0_lF",
                &mut mut_src as *mut SwiftString as u64,
                0,
                &[&w as *const SwiftString as u64, &o as *const SwiftString as u64, isize::MAX as u64, str_ty, str_ty, str_ty],
            );
            assert_eq!(mut_src.to_utf8_string(), "hello obuntu obuntu");

            // trimmingPrefix -> Substring
            let mut pref = SwiftString::from_bytes(b"a::");
            let mut trimmed = [0u64; 4];
            arch.call(
                "_$sSl17_StringProcessingSQ7ElementRpzrlE14trimmingPrefixy11SubSequenceQzqd__STRd__ABQyd__ACRSlF",
                &src as *const SwiftString as u64,
                trimmed.as_mut_ptr() as u64,
                &[&pref as *const SwiftString as u64, str_ty, str_ty],
            );
            assert_eq!(read_str_proto(trimmed.as_ptr() as u64), "b::c::d");

            // firstRange(of:)
            let mut rng = [0u64; 3];
            arch.call(
                "_$sSK17_StringProcessingSL7ElementRpzrlE10firstRange2ofSny5IndexQzGSgqd___tSlRd__ABQyd__ACRSlF",
                &src as *const SwiftString as u64,
                rng.as_mut_ptr() as u64,
                &[&needle as *const SwiftString as u64, str_ty, str_ty],
            );
            assert!(!crate::rt::is_nil(rng_ty, rng.as_ptr() as u64));
            assert_eq!(rng[0] >> 16, 1);
            assert_eq!(rng[1] >> 16, 3);

            // split(separator:maxSplits:omittingEmptySubsequences:)
            let arr = arch.call(
                "_$sSl17_StringProcessingSQ7ElementRpzrlE5split9separator9maxSplits25omittingEmptySubsequencesSay11SubSequenceQzGqd___SiSbtSlRd__ABQyd__ACRSlF",
                &src as *const SwiftString as u64,
                0,
                &[&needle as *const SwiftString as u64, isize::MAX as u64, 1, str_ty, str_ty],
            ).ints[0];
            assert_eq!(rd64(arr + 16), 4);
            assert_eq!(read_str_proto(arr + 32), "a");
            assert_eq!(read_str_proto(arr + 32 + 32 * 3), "d");

            let _ = (&mut src, &mut needle, &mut repl, &mut w, &mut o, &mut pref);

            // _fromSubstring, radix, repeating, debugDescription, removeSubrange
            let raw = SwiftString::from_bytes(b"abcdef");
            let sub = [((1u64 << 16) | 1), ((4u64 << 16) | 1), raw.count_and_flags, raw.object];
            let fs = arch.call("_$sSS14_fromSubstringySSSshFZ", 0, 0, &sub).ints;
            assert_eq!(SwiftString { count_and_flags: fs[0], object: fs[1] }.to_utf8_string(), "bcd");

            let mut num = 255i64;
            let hex = arch.call("_$sSS_5radix9uppercaseSSx_SiSbtcSzRzlufC", 0, 0, &[&mut num as *mut i64 as u64, 16, 1, crate::rt::known_type("Si"), 0]).ints;
            assert_eq!(SwiftString { count_and_flags: hex[0], object: hex[1] }.to_utf8_string(), "FF");

            let unit = SwiftString::from_bytes(b"ha");
            let rep = arch.call("_$sSS9repeating5countS2S_SitcfC", 0, 0, &[unit.count_and_flags, unit.object, 3]).ints;
            assert_eq!(SwiftString { count_and_flags: rep[0], object: rep[1] }.to_utf8_string(), "hahaha");

            let mut edit = SwiftString::from_bytes(b"abcdef");
            arch.call("_$sSS14removeSubrangeyySnySS5IndexVGF", &mut edit as *mut SwiftString as u64, 0, &[((1u64 << 16) | 1), ((4u64 << 16) | 1)]);
            assert_eq!(edit.to_utf8_string(), "aef");

            // ArraySlice<Substring>.joined(separator:) must read 32-byte Substring elements in [start..end)
            let sub_ty = crate::rt::known_type("Ss");
            let args = [sub_ty as *const c_void, std::ptr::null()];
            let slice_sub_ty = crate::metadata::swift_getGenericMetadata(0, args.as_ptr(), crate::array_ext::array_slice_desc()).value as u64;
            let sep = SwiftString::from_bytes(b"-");
            let slice_val: [u64; 4] = [arr, arr + 32, 1, (3u64 << 1) | 1];
            let joined = arch.call(
                "_$sSTsSy7ElementRpzrlE6joined9separatorS2S_tF",
                slice_val.as_ptr() as u64,
                0,
                &[sep.count_and_flags, sep.object, slice_sub_ty, 0, 0],
            ).ints;
            assert_eq!(SwiftString { count_and_flags: joined[0], object: joined[1] }.to_utf8_string(), "b-c");
        }
    }
}
