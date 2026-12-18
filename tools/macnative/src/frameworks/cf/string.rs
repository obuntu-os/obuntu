//! CFString, including compiler-emitted constant strings.
//!
//! A constant string is `{ isa, flags, ptr, len }` with flags `0x7c8` (8-bit, length in
//! characters) or `0x7d0` (UTF-16LE code units). `isa` is the address of
//! `___CFConstantStringClassReference`. Heap strings store UTF-16 code units.

use super::{alloc_obj, hash_bytes, header, is_mutable, CFRange, CFTypeRef, NOT_FOUND, TYPE_STRING};
use std::cmp::Ordering;
use std::ffi::{CStr, VaList};
use std::sync::atomic::AtomicU64;
use std::sync::Mutex;

pub const ENC_MACROMAN: u32 = 0;
pub const ENC_UTF16: u32 = 0x0100;
pub const ENC_LATIN1: u32 = 0x0201;
pub const ENC_WINLATIN1: u32 = 0x0500;
pub const ENC_ASCII: u32 = 0x0600;
pub const ENC_UTF8: u32 = 0x08000100;
pub const ENC_UTF16BE: u32 = 0x10000100;
pub const ENC_UTF16LE: u32 = 0x14000100;

const CASE_INSENSITIVE: u64 = 1;
const BACKWARDS: u64 = 4;
const ANCHORED: u64 = 8;
const NUMERICALLY: u64 = 64;

/// MacRoman 0x80..=0xFF → Unicode. Bytes below 0x80 are ASCII.
const MAC_ROMAN: [u16; 128] = [
    0x00C4, 0x00C5, 0x00C7, 0x00C9, 0x00D1, 0x00D6, 0x00DC, 0x00E1, 0x00E0, 0x00E2, 0x00E4, 0x00E3, 0x00E5, 0x00E7, 0x00E9, 0x00E8,
    0x00EA, 0x00EB, 0x00ED, 0x00EC, 0x00EE, 0x00EF, 0x00F1, 0x00F3, 0x00F2, 0x00F4, 0x00F6, 0x00F5, 0x00FA, 0x00F9, 0x00FB, 0x00FC,
    0x2020, 0x00B0, 0x00A2, 0x00A3, 0x00A7, 0x2022, 0x00B6, 0x00DF, 0x00AE, 0x00A9, 0x2122, 0x00B4, 0x00A8, 0x2260, 0x00C6, 0x00D8,
    0x221E, 0x00B1, 0x2264, 0x2265, 0x00A5, 0x00B5, 0x2202, 0x2211, 0x220F, 0x03C0, 0x222B, 0x00AA, 0x00BA, 0x03A9, 0x00E6, 0x00F8,
    0x00BF, 0x00A1, 0x00AC, 0x221A, 0x0192, 0x2248, 0x2206, 0x00AB, 0x00BB, 0x2026, 0x00A0, 0x00C0, 0x00C3, 0x00D5, 0x0152, 0x0153,
    0x2013, 0x2014, 0x201C, 0x201D, 0x2018, 0x2019, 0x00F7, 0x25CA, 0x00FF, 0x0178, 0x2044, 0x20AC, 0x2039, 0x203A, 0xFB01, 0xFB02,
    0x2021, 0x00B7, 0x201A, 0x201E, 0x2030, 0x00C2, 0x00CA, 0x00C1, 0x00CB, 0x00C8, 0x00CD, 0x00CE, 0x00CF, 0x00CC, 0x00D3, 0x00D4,
    0xF8FF, 0x00D2, 0x00DA, 0x00DB, 0x00D9, 0x0131, 0x02C6, 0x02DC, 0x00AF, 0x02D8, 0x02D9, 0x02DA, 0x00B8, 0x02DD, 0x02DB, 0x02C7,
];

fn mac_roman(b: u8) -> u16 {
    if b < 0x80 { b as u16 } else { MAC_ROMAN[(b - 0x80) as usize] }
}

fn mac_roman_from(u: u16) -> Option<u8> {
    if u < 0x80 {
        return Some(u as u8);
    }
    MAC_ROMAN.iter().position(|&c| c == u).map(|i| (i as u8) + 0x80)
}

fn cp1252(b: u8) -> u16 {
    match b {
        0x80 => 0x20AC, 0x82 => 0x201A, 0x83 => 0x0192, 0x84 => 0x201E, 0x85 => 0x2026,
        0x86 => 0x2020, 0x87 => 0x2021, 0x88 => 0x02C6, 0x89 => 0x2030, 0x8A => 0x0160,
        0x8B => 0x2039, 0x8C => 0x0152, 0x8E => 0x017D, 0x91 => 0x2018, 0x92 => 0x2019,
        0x93 => 0x201C, 0x94 => 0x201D, 0x95 => 0x2022, 0x96 => 0x2013, 0x97 => 0x2014,
        0x98 => 0x02DC, 0x99 => 0x2122, 0x9A => 0x0161, 0x9B => 0x203A, 0x9C => 0x0153,
        0x9E => 0x017E, 0x9F => 0x0178, b => b as u16,
    }
}

fn cp1252_from(u: u16) -> Option<u8> {
    if u < 0x80 || (0xA0..=0xFF).contains(&u) {
        return Some(u as u8);
    }
    let b = match u {
        0x20AC => 0x80, 0x201A => 0x82, 0x0192 => 0x83, 0x201E => 0x84, 0x2026 => 0x85,
        0x2020 => 0x86, 0x2021 => 0x87, 0x02C6 => 0x88, 0x2030 => 0x89, 0x0160 => 0x8A,
        0x2039 => 0x8B, 0x0152 => 0x8C, 0x017D => 0x8E, 0x2018 => 0x91, 0x2019 => 0x92,
        0x201C => 0x93, 0x201D => 0x94, 0x2022 => 0x95, 0x2013 => 0x96, 0x2014 => 0x97,
        0x02DC => 0x98, 0x2122 => 0x99, 0x0161 => 0x9A, 0x203A => 0x9B, 0x0153 => 0x9C,
        0x017E => 0x9E, 0x0178 => 0x9F, _ => return None,
    };
    Some(b)
}

#[repr(C)]
struct Obj {
    _hdr: super::Header,
    units: Mutex<Vec<u16>>,
    utf8: Mutex<Vec<u8>>,
}

static CLASS: [AtomicU64; 16] = [const { AtomicU64::new(0) }; 16];

pub(super) fn class_addr() -> u64 {
    CLASS.as_ptr() as u64
}

fn ns_const_string_class() -> u64 {
    static CACHED: AtomicU64 = AtomicU64::new(0);
    let cur = CACHED.load(std::sync::atomic::Ordering::Relaxed);
    if cur != 0 {
        return cur;
    }
    let c = crate::frameworks::objc::class_by_name("NSConstantString");
    if c != 0 {
        CACHED.store(c, std::sync::atomic::Ordering::Relaxed);
    }
    c
}

pub(super) fn is_const_string(p: CFTypeRef) -> bool {
    let a = p as usize;
    if a < 0x1000_0000 || a >= 0x0000_8000_0000_0000 || (a & 1) != 0 {
        if a != 0 && a < 0x1000_0000 && std::env::var_os("OBUNTU_MAC_CF_TRACE").is_some() {
            eprintln!("cf::string::is_const_string bad ptr {a:#x}:\n{}", std::backtrace::Backtrace::force_capture());
        }
        return false;
    }
    unsafe {
        // Compiler-emitted __builtin_CFString layout:
        //   +0: isa   = ___CFConstantStringClassReference (NSConstantString or CF placeholder)
        //   +8: flags = 32-bit flags (0x7c8 ASCII/UTF-8, 0x7d0 UTF-16LE, optional bits <= 0x1ffff)
        // Checking upper bits first rejects heap pointers at +8 in pure ObjC objects in 1 instruction
        // without touching any lock, preventing 1-in-64 non-retain UAFs in CFArray/NSArray.
        let w = std::ptr::read_unaligned((p as *const u8).add(8) as *const u64);
        if (w & !0x1_ffffu64) != 0 {
            return false;
        }
        let enc = (w as u32) & 0x7f8;
        if enc != 0x7c8 && enc != 0x7d0 {
            return false;
        }
        let isa = std::ptr::read_unaligned(p as *const u64);
        if isa == 0 || isa == class_addr() {
            return true;
        }
        let ns_const = ns_const_string_class();
        ns_const != 0 && isa == ns_const
    }
}

struct ConstView {
    utf16: bool,
    ptr: *const u8,
    len: usize,
}

fn const_view(p: CFTypeRef) -> Option<ConstView> {
    if !is_const_string(p) {
        return None;
    }
    unsafe {
        let flags = std::ptr::read_unaligned((p as *const u8).add(8) as *const u64);
        let ptr = std::ptr::read_unaligned((p as *const u8).add(16) as *const u64) as *const u8;
        let len = std::ptr::read_unaligned((p as *const u8).add(24) as *const i64);
        if len < 0 || len > 8 * 1024 * 1024 {
            return Some(ConstView { utf16: false, ptr: std::ptr::null(), len: 0 });
        }
        Some(ConstView { utf16: (flags as u32 & 0x7f8) == 0x7d0, ptr, len: len as usize })
    }
}

fn heap(p: CFTypeRef) -> Option<&'static Obj> {
    if p.is_null() || is_const_string(p) || super::type_id(p) != TYPE_STRING as usize {
        return None;
    }
    Some(unsafe { &*(p as *const Obj) })
}

fn const_units(v: &ConstView) -> Vec<u16> {
    if v.ptr.is_null() || v.len == 0 {
        return Vec::new();
    }
    unsafe {
        if v.utf16 {
            std::slice::from_raw_parts(v.ptr as *const u16, v.len).to_vec()
        } else {
            std::slice::from_raw_parts(v.ptr, v.len).iter().map(|&b| mac_roman(b)).collect()
        }
    }
}

pub(crate) fn units_of(p: CFTypeRef) -> Option<Vec<u16>> {
    if let Some(v) = const_view(p) {
        return Some(const_units(&v));
    }
    let o = heap(p)?;
    Some(o.units.lock().unwrap_or_else(|e| e.into_inner()).clone())
}

fn from_units(units: Vec<u16>, mutable: bool, immortal: bool) -> CFTypeRef {
    alloc_obj(Obj {
        _hdr: header(TYPE_STRING, immortal, mutable),
        units: Mutex::new(units),
        utf8: Mutex::new(Vec::new()),
    }) as CFTypeRef
}

/// +1 CFString from a Rust string.
pub fn from_str(s: &str) -> CFTypeRef {
    from_units(s.encode_utf16().collect(), false, false)
}

pub(crate) fn immortal(s: &str) -> CFTypeRef {
    from_units(s.encode_utf16().collect(), false, true)
}

pub(crate) fn from_units_pub(units: Vec<u16>) -> CFTypeRef {
    from_units(units, false, false)
}

pub(super) fn owned_copy(p: CFTypeRef) -> CFTypeRef {
    match units_of(p) {
        Some(u) => from_units(u, false, false),
        None => std::ptr::null(),
    }
}

/// Characters of a CFString, including constant strings. Null is `None`.
pub fn to_string(p: CFTypeRef) -> Option<String> {
    units_of(p).map(|u| String::from_utf16_lossy(&u))
}

pub fn cf_type_id() -> usize {
    TYPE_STRING as usize
}

pub(super) fn equal(a: CFTypeRef, b: CFTypeRef) -> bool {
    match (units_of(a), units_of(b)) {
        (Some(x), Some(y)) => x == y,
        _ => false,
    }
}

pub(super) fn hash(p: CFTypeRef) -> u64 {
    let u = units_of(p).unwrap_or_default();
    let bytes = unsafe { std::slice::from_raw_parts(u.as_ptr() as *const u8, u.len() * 2) };
    hash_bytes(bytes)
}

pub(super) fn describe(p: CFTypeRef) -> String {
    let s = to_string(p).unwrap_or_default();
    let mut o = String::from("\"");
    for c in s.chars() {
        match c {
            '\\' => o.push_str("\\\\"),
            '"' => o.push_str("\\\""),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{{{:x}}}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

pub(super) fn destroy(p: CFTypeRef) {
    if is_const_string(p) {
        return;
    }
    unsafe { drop(Box::from_raw(p as *mut Obj)) }
}

fn decode_utf16(bytes: &[u8], enc: u32, external: bool) -> Option<Vec<u16>> {
    if bytes.len() % 2 != 0 {
        return None;
    }
    let mut be = enc == ENC_UTF16BE;
    if enc == ENC_UTF16 {
        be = cfg!(target_endian = "big");
    }
    let mut units = Vec::with_capacity(bytes.len() / 2);
    let mut i = 0;
    while i + 1 < bytes.len() {
        let u = if be { u16::from_be_bytes([bytes[i], bytes[i + 1]]) } else { u16::from_le_bytes([bytes[i], bytes[i + 1]]) };
        if i == 0 && external && (u == 0xFEFF || u == 0xFFFE) {
            if u == 0xFFFE {
                be = !be;
            }
            i += 2;
            continue;
        }
        units.push(u);
        i += 2;
    }
    Some(units)
}

fn decode_bytes(bytes: &[u8], enc: u32, external: bool) -> Option<Vec<u16>> {
    match enc {
        ENC_UTF8 => std::str::from_utf8(bytes).ok().map(|s| s.encode_utf16().collect()),
        ENC_ASCII => {
            if bytes.iter().any(|&b| b >= 0x80) {
                None
            } else {
                Some(bytes.iter().map(|&b| b as u16).collect())
            }
        }
        ENC_LATIN1 => Some(bytes.iter().map(|&b| b as u16).collect()),
        ENC_MACROMAN => Some(bytes.iter().map(|&b| mac_roman(b)).collect()),
        ENC_WINLATIN1 => Some(bytes.iter().map(|&b| cp1252(b)).collect()),
        ENC_UTF16 | ENC_UTF16BE | ENC_UTF16LE => decode_utf16(bytes, enc, external),
        _ => None,
    }
}

fn encode_units(units: &[u16], enc: u32) -> Option<Vec<u8>> {
    match enc {
        ENC_UTF8 => Some(String::from_utf16_lossy(units).into_bytes()),
        ENC_ASCII => {
            if units.iter().any(|&u| u > 0x7f) {
                None
            } else {
                Some(units.iter().map(|&u| u as u8).collect())
            }
        }
        ENC_LATIN1 => {
            if units.iter().any(|&u| u > 0xff) {
                None
            } else {
                Some(units.iter().map(|&u| u as u8).collect())
            }
        }
        ENC_MACROMAN => units.iter().copied().map(mac_roman_from).collect(),
        ENC_WINLATIN1 => units.iter().copied().map(cp1252_from).collect(),
        ENC_UTF16 | ENC_UTF16LE => {
            let mut v = Vec::with_capacity(units.len() * 2);
            for u in units {
                v.extend_from_slice(&u.to_le_bytes());
            }
            Some(v)
        }
        ENC_UTF16BE => {
            let mut v = Vec::with_capacity(units.len() * 2);
            for u in units {
                v.extend_from_slice(&u.to_be_bytes());
            }
            Some(v)
        }
        _ => None,
    }
}

fn slice_units(u: &[u16], range: CFRange) -> Option<&[u16]> {
    if range.location < 0 || range.length < 0 {
        return None;
    }
    let s = range.location as usize;
    let n = range.length as usize;
    if s > u.len() || n > u.len() - s {
        return None;
    }
    Some(&u[s..s + n])
}

fn mutate(p: CFTypeRef, f: impl FnOnce(&mut Vec<u16>)) {
    if !is_mutable(p) {
        return;
    }
    let Some(o) = heap(p) else { return };
    {
        let mut u = o.units.lock().unwrap_or_else(|e| e.into_inner());
        f(&mut u);
    }
    o.utf8.lock().unwrap_or_else(|e| e.into_inner()).clear();
}

fn ord(o: Ordering) -> i64 {
    match o {
        Ordering::Less => -1,
        Ordering::Equal => 0,
        Ordering::Greater => 1,
    }
}

fn fold_char(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

fn cmp_text(a: &str, b: &str, flags: u64) -> i64 {
    if flags & NUMERICALLY != 0 {
        return cmp_numeric_full(a, b, flags & CASE_INSENSITIVE != 0);
    }
    if flags & CASE_INSENSITIVE != 0 {
        let ac: Vec<char> = a.chars().map(fold_char).collect();
        let bc: Vec<char> = b.chars().map(fold_char).collect();
        return ord(ac.cmp(&bc));
    }
    ord(a.cmp(b))
}

fn cmp_numeric_full(a: &str, b: &str, ci: bool) -> i64 {
    let ac: Vec<char> = a.chars().collect();
    let bc: Vec<char> = b.chars().collect();
    let (mut i, mut j) = (0usize, 0usize);
    while i < ac.len() && j < bc.len() {
        if ac[i].is_ascii_digit() && bc[j].is_ascii_digit() {
            let take = |cs: &[char], mut k: usize| {
                let start = k;
                while k < cs.len() && cs[k].is_ascii_digit() {
                    k += 1;
                }
                let raw: String = cs[start..k].iter().collect();
                let sig = raw.trim_start_matches('0');
                let sig = if sig.is_empty() { "0" } else { sig };
                (k, sig.to_string())
            };
            let (i2, as_) = take(&ac, i);
            let (j2, bs) = take(&bc, j);
            if as_.len() != bs.len() {
                return if as_.len() < bs.len() { -1 } else { 1 };
            }
            if as_ != bs {
                return if as_ < bs { -1 } else { 1 };
            }
            i = i2;
            j = j2;
        } else {
            let (ca, cb) = if ci { (fold_char(ac[i]), fold_char(bc[j])) } else { (ac[i], bc[j]) };
            if ca != cb {
                return if ca < cb { -1 } else { 1 };
            }
            i += 1;
            j += 1;
        }
    }
    if i == ac.len() && j == bc.len() {
        0
    } else if i == ac.len() {
        -1
    } else {
        1
    }
}

fn chars_eq(a: char, b: char, ci: bool) -> bool {
    if a == b {
        return true;
    }
    ci && a.to_lowercase().eq(b.to_lowercase())
}

fn find_text(hay: &str, needle: &str, flags: u64) -> CFRange {
    if needle.is_empty() {
        return CFRange { location: 0, length: 0 };
    }
    let hc: Vec<char> = hay.chars().collect();
    let nc: Vec<char> = needle.chars().collect();
    if nc.len() > hc.len() {
        return CFRange { location: NOT_FOUND, length: 0 };
    }
    let ci = flags & CASE_INSENSITIVE != 0;
    let anchored = flags & ANCHORED != 0;
    let at = |i: usize| nc.iter().enumerate().all(|(k, ch)| chars_eq(hc[i + k], *ch, ci));
    let found = if flags & BACKWARDS != 0 {
        let mut i = hc.len() - nc.len();
        let mut hit = None;
        loop {
            if at(i) {
                hit = Some(i);
                break;
            }
            if anchored || i == 0 {
                break;
            }
            i -= 1;
        }
        hit
    } else if anchored {
        if at(0) { Some(0) } else { None }
    } else {
        (0..=hc.len() - nc.len()).find(|&i| at(i))
    };
    match found {
        Some(i) => CFRange {
            location: hc[..i].iter().map(|c| c.len_utf16() as i64).sum(),
            length: nc.iter().map(|c| c.len_utf16() as i64).sum(),
        },
        None => CFRange { location: NOT_FOUND, length: 0 },
    }
}

enum LenMod {
    None,
    Long,
    Size,
}

unsafe fn render(fmt: &str, ap: &mut VaList) -> String {
    let chars: Vec<char> = fmt.chars().collect();
    let mut i = 0;
    let mut out = String::new();
    while i < chars.len() {
        if chars[i] != '%' {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        i += 1;
        if i >= chars.len() {
            out.push('%');
            break;
        }
        if chars[i] == '%' {
            out.push('%');
            i += 1;
            continue;
        }
        let mut left = false;
        let mut zero = false;
        let mut plus = false;
        let mut space = false;
        while i < chars.len() {
            match chars[i] {
                '-' => left = true,
                '0' => zero = true,
                '+' => plus = true,
                ' ' => space = true,
                '#' => {}
                _ => break,
            }
            i += 1;
        }
        let mut width: Option<usize> = None;
        if i < chars.len() && chars[i] == '*' {
            let w = ap.next_arg::<i32>();
            if w < 0 {
                left = true;
                width = Some((-w) as usize);
            } else {
                width = Some(w as usize);
            }
            i += 1;
        } else {
            let start = i;
            while i < chars.len() && chars[i].is_ascii_digit() {
                i += 1;
            }
            if i > start {
                width = Some(chars[start..i].iter().collect::<String>().parse().unwrap_or(0));
            }
        }
        let mut prec: Option<usize> = None;
        if i < chars.len() && chars[i] == '.' {
            i += 1;
            if i < chars.len() && chars[i] == '*' {
                let p = ap.next_arg::<i32>();
                if p >= 0 {
                    prec = Some(p as usize);
                }
                i += 1;
            } else {
                let start = i;
                while i < chars.len() && chars[i].is_ascii_digit() {
                    i += 1;
                }
                let n = if i > start { chars[start..i].iter().collect::<String>().parse().unwrap_or(0) } else { 0 };
                prec = Some(n);
            }
        }
        let mut len = LenMod::None;
        if i < chars.len() && chars[i] == 'h' {
            i += 1;
            if i < chars.len() && chars[i] == 'h' {
                i += 1;
            }
        } else if i < chars.len() && chars[i] == 'l' {
            i += 1;
            len = LenMod::Long;
            if i < chars.len() && chars[i] == 'l' {
                i += 1;
            }
        } else if i < chars.len() && matches!(chars[i], 'z' | 't' | 'q') {
            len = if chars[i] == 'z' { LenMod::Size } else { LenMod::Long };
            i += 1;
        } else if i < chars.len() && chars[i] == 'L' {
            i += 1;
        }
        if i >= chars.len() {
            break;
        }
        let conv = chars[i];
        i += 1;
        let piece = convert(conv, len, prec, plus, space, ap);
        out.push_str(&pad(&piece, width, left, zero));
    }
    out
}

unsafe fn convert(conv: char, len: LenMod, prec: Option<usize>, plus: bool, space: bool, ap: &mut VaList) -> String {
    let signed = |ap: &mut VaList| match len {
        LenMod::Long | LenMod::Size => ap.next_arg::<i64>(),
        LenMod::None => ap.next_arg::<i32>() as i64,
    };
    let unsigned = |ap: &mut VaList| match len {
        LenMod::Long | LenMod::Size => ap.next_arg::<u64>(),
        LenMod::None => ap.next_arg::<u32>() as u64,
    };
    match conv {
        'd' | 'i' => {
            let v = signed(ap);
            let body = if v >= 0 && plus {
                format!("+{v}")
            } else if v >= 0 && space {
                format!(" {v}")
            } else {
                v.to_string()
            };
            apply_int_prec(&body, prec)
        }
        'u' => apply_int_prec(&unsigned(ap).to_string(), prec),
        'x' => apply_int_prec(&format!("{:x}", unsigned(ap)), prec),
        'X' => apply_int_prec(&format!("{:X}", unsigned(ap)), prec),
        'o' => apply_int_prec(&format!("{:o}", unsigned(ap)), prec),
        'f' | 'F' => {
            let v = ap.next_arg::<f64>();
            let p = prec.unwrap_or(6);
            let s = format!("{v:.p$}");
            if conv == 'F' { s.to_ascii_uppercase() } else { s }
        }
        'g' | 'G' => {
            let v = ap.next_arg::<f64>();
            let s = format!("{v}");
            if conv == 'G' { s.to_ascii_uppercase() } else { s }
        }
        // CF prints `%c` through the C library and appends the resulting C string, so a NUL
        // character adds nothing (MS AppCenter's `IN (%c%@%c)` passes '\0' for numbers).
        'c' => {
            let c = ap.next_arg::<i32>() as u8;
            if c == 0 { String::new() } else { (c as char).to_string() }
        }
        'C' => {
            let u = ap.next_arg::<u32>() as u16;
            String::from_utf16_lossy(&[u])
        }
        's' => {
            let p = ap.next_arg::<*const i8>();
            if p.is_null() {
                "(null)".into()
            } else {
                let s = CStr::from_ptr(p).to_string_lossy().into_owned();
                match prec {
                    Some(n) => s.chars().take(n).collect(),
                    None => s,
                }
            }
        }
        '@' => {
            let p = ap.next_arg::<CFTypeRef>();
            let s = super::format_object(p);
            match prec {
                Some(n) => s.chars().take(n).collect(),
                None => s,
            }
        }
        'p' => {
            let p = ap.next_arg::<*const u8>();
            format!("{p:p}")
        }
        other => other.to_string(),
    }
}

fn apply_int_prec(body: &str, prec: Option<usize>) -> String {
    let Some(p) = prec else { return body.to_string() };
    let (sign, digits) = if let Some(rest) = body.strip_prefix('+').or_else(|| body.strip_prefix('-')).or_else(|| body.strip_prefix(' ')) {
        (&body[..1], rest)
    } else {
        ("", body)
    };
    if digits.len() >= p {
        return body.to_string();
    }
    format!("{sign}{:0>width$}", digits, width = p)
}

fn pad(s: &str, width: Option<usize>, left: bool, zero: bool) -> String {
    let w = width.unwrap_or(0);
    let n = s.chars().count();
    if n >= w {
        return s.to_string();
    }
    let fill_n = w - n;
    let fill: String = std::iter::repeat(if zero && !left { '0' } else { ' ' }).take(fill_n).collect();
    if left {
        format!("{s}{fill}")
    } else if zero && s.starts_with('-') {
        format!("-{}{}", fill, &s[1..])
    } else {
        format!("{fill}{s}")
    }
}

/// Render a `CFString` format (`%@`, `%d`, …) with a C vararg list.
pub fn format_va(fmt: CFTypeRef, ap: &mut VaList) -> Option<String> {
    unsafe { format_to_string(fmt, ap) }
}

unsafe fn format_to_string(fmt: CFTypeRef, ap: &mut VaList) -> Option<String> {
    let text = to_string(fmt)?;
    Some(render(&text, ap))
}

fn cstr_bytes(p: *const i8) -> Option<&'static [u8]> {
    if p.is_null() {
        return None;
    }
    Some(unsafe { CStr::from_ptr(p).to_bytes() })
}

pub(super) fn lookup(n: &str) -> Option<u64> {
    match n {
        // Mach-O import is `___CFConstantStringClassReference` (three underscores).
        // `resolve` strips one leading underscore, so the lookup key has two.
        // Also accept the four-underscore form some toolchains emit.
        "__CFConstantStringClassReference" | "___CFConstantStringClassReference" => Some(class_addr()),
        "CFStringGetTypeID" => Some(cf_string_get_type_id as u64),
        "CFStringCreateWithFileSystemRepresentation" => Some(cf_string_create_with_fs_rep as u64),
        "CFStringGetFileSystemRepresentation" => Some(cf_string_get_fs_rep as u64),
        "CFStringFileSystemEncoding" => Some(cf_string_fs_encoding as u64),
        "CFStringCreateWithCString" => Some(cf_string_create_with_cstring as u64),
        "CFStringCreateWithCStringNoCopy" => Some(cf_string_create_with_cstring_no_copy as u64),
        "CFStringCreateWithBytes" => Some(cf_string_create_with_bytes as u64),
        "CFStringCreateWithBytesNoCopy" => Some(cf_string_create_with_bytes_no_copy as u64),
        "CFStringCreateWithCharacters" => Some(cf_string_create_with_characters as u64),
        "CFStringCreateWithCharactersNoCopy" => Some(cf_string_create_with_characters_no_copy as u64),
        "CFStringCreateWithSubstring" => Some(cf_string_create_with_substring as u64),
        "CFStringCreateCopy" => Some(cf_string_create_copy as u64),
        "CFStringCreateMutable" => Some(cf_string_create_mutable as u64),
        "CFStringCreateMutableCopy" => Some(cf_string_create_mutable_copy as u64),
        "CFStringCreateWithFormat" => Some(cf_string_create_with_format as u64),
        "CFStringCreateWithFormatAndArguments" => Some(cf_string_create_with_format_and_arguments as u64),
        "CFStringGetLength" => Some(cf_string_get_length as u64),
        "CFStringGetCharacterAtIndex" => Some(cf_string_get_character_at_index as u64),
        "CFStringGetCharacters" => Some(cf_string_get_characters as u64),
        "CFStringGetCharactersPtr" => Some(cf_string_get_characters_ptr as u64),
        "CFStringLowercase" => Some(cf_string_lowercase as u64),
        "CFStringUppercase" => Some(cf_string_uppercase as u64),
        "CFStringGetCString" => Some(cf_string_get_cstring as u64),
        "CFStringGetCStringPtr" => Some(cf_string_get_cstring_ptr as u64),
        "CFStringGetBytes" => Some(cf_string_get_bytes as u64),
        "CFStringGetMaximumSizeForEncoding" => Some(cf_string_get_maximum_size_for_encoding as u64),
        "CFStringCompare" => Some(cf_string_compare as u64),
        "CFStringCompareWithOptions" => Some(cf_string_compare_with_options as u64),
        "CFStringFind" => Some(cf_string_find as u64),
        "CFStringFindWithOptions" => Some(cf_string_find_with_options as u64),
        "CFStringHasPrefix" => Some(cf_string_has_prefix as u64),
        "CFStringHasSuffix" => Some(cf_string_has_suffix as u64),
        "CFStringAppend" => Some(cf_string_append as u64),
        "CFStringAppendCString" => Some(cf_string_append_cstring as u64),
        "CFStringAppendFormat" => Some(cf_string_append_format as u64),
        "CFStringInsert" => Some(cf_string_insert as u64),
        "CFStringDelete" => Some(cf_string_delete as u64),
        "CFStringReplace" => Some(cf_string_replace as u64),
        "CFStringSetString" => Some(cf_string_set_string as u64),
        "CFStringGetMaximumSizeOfFileSystemRepresentation" => Some(cf_string_max_fs_size as u64),
        "CFStringCreateArrayWithFindResults" => Some(cf_string_create_array_with_find_results as u64),
        "CFStringGetRangeOfCharacterClusterAtIndex" => Some(cf_string_cluster_range as u64),
        "CFStringGetRangeOfComposedCharactersAtIndex" => Some(cf_string_composed_range as u64),
        "CFStringIsHyphenationAvailableForLocale" => Some(cf_string_hyphenation_available as u64),
        "CFStringGetHyphenationLocationBeforeIndex" => Some(cf_string_hyphenation_before as u64),
        "CFStringCreateExternalRepresentation" => Some(cf_string_create_external_rep as u64),
        "CFStringConvertEncodingToNSStringEncoding" => Some(cf_string_enc_to_ns as u64),
        "CFStringConvertNSStringEncodingToEncoding" => Some(cf_string_ns_to_enc as u64),
        "CFStringConvertIANACharSetNameToEncoding" => Some(cf_string_iana_to_enc as u64),
        "CFStringConvertEncodingToIANACharSetName" => Some(cf_string_enc_to_iana as u64),
        _ => None,
    }
}

pub(super) unsafe extern "C" fn cf_string_get_type_id() -> usize {
    TYPE_STRING as usize
}

pub(super) unsafe extern "C" fn cf_string_iana_to_enc(iana: CFTypeRef) -> u32 {
    let Some(raw) = super::string::to_string(iana) else { return 0xFFFF_FFFF };
    match raw.trim().to_ascii_lowercase().as_str() {
        "utf-8" | "utf8" => 0x0800_0100,
        "utf-16" | "utf16" => 0x0000_0100,
        "utf-16be" | "utf16be" => 0x1000_0100,
        "utf-16le" | "utf16le" => 0x1400_0100,
        "utf-32" | "utf32" => 0x0c00_0100,
        "utf-32be" => 0x1800_0100,
        "utf-32le" => 0x1c00_0100,
        "us-ascii" | "ascii" => 0x0000_0600,
        "iso-8859-1" | "latin1" | "latin-1" => 0x0000_0201,
        "windows-1252" | "cp1252" => 0x0000_0500,
        "macintosh" | "macroman" => 0x0000_0000,
        "shift_jis" | "sjis" => 0x0000_0a01,
        "euc-jp" => 0x0000_0920,
        "gbk" | "gb18030" => 0x0000_0632,
        "big5" => 0x0000_0a03,
        _ => 0xFFFF_FFFF, // kCFStringEncodingInvalidId
    }
}

pub(super) unsafe extern "C" fn cf_string_enc_to_iana(enc: u32) -> CFTypeRef {
    let name = match enc {
        0x0800_0100 => "utf-8",
        0x0000_0100 => "utf-16",
        0x1000_0100 => "utf-16be",
        0x1400_0100 => "utf-16le",
        0x0c00_0100 => "utf-32",
        0x1800_0100 => "utf-32be",
        0x1c00_0100 => "utf-32le",
        0x0000_0600 => "us-ascii",
        0x0000_0201 => "iso-8859-1",
        0x0000_0500 => "windows-1252",
        0x0000_0000 => "macintosh",
        0x0000_0a01 => "shift_jis",
        0x0000_0920 => "euc-jp",
        0x0000_0632 => "gb18030",
        0x0000_0a03 => "big5",
        _ => return std::ptr::null(),
    };
    super::string::immortal(name)
}

pub(super) unsafe extern "C" fn cf_string_create_external_rep(
    _a: CFTypeRef,
    s: CFTypeRef,
    enc: u32,
    loss: u8,
) -> CFTypeRef {
    if s.is_null() {
        return std::ptr::null();
    }
    let len = cf_string_get_length(s);
    let range = CFRange { location: 0, length: len };
    let mut used: i64 = 0;
    let conv = cf_string_get_bytes(s, range, enc, loss, 1, std::ptr::null_mut(), 0, &mut used);
    if conv < len && loss == 0 {
        return std::ptr::null();
    }
    let mut buf = vec![0u8; used.max(0) as usize];
    let mut actual: i64 = 0;
    if !buf.is_empty() {
        cf_string_get_bytes(s, range, enc, loss, 1, buf.as_mut_ptr(), buf.len() as i64, &mut actual);
        buf.truncate(actual.max(0) as usize);
    }
    super::data::create_bytes(&buf)
}

pub(super) unsafe extern "C" fn cf_string_enc_to_ns(enc: u32) -> usize {
    match enc {
        ENC_ASCII => 1,         // NSASCIIStringEncoding
        ENC_UTF8 => 4,          // NSUTF8StringEncoding
        ENC_LATIN1 => 5,        // NSISOLatin1StringEncoding
        0x0202 => 9,            // NSISOLatin2StringEncoding
        ENC_UTF16 => 10,        // NSUnicodeStringEncoding
        ENC_WINLATIN1 => 12,    // NSWindowsCP1252StringEncoding
        ENC_MACROMAN => 30,     // NSMacOSRomanStringEncoding
        ENC_UTF16BE => 0x9000_0100,
        ENC_UTF16LE => 0x9400_0100,
        0x0c00_0100 => 0x8c00_0100, // UTF-32
        0x1800_0100 => 0x9800_0100, // UTF-32BE
        0x1c00_0100 => 0x9c00_0100, // UTF-32LE
        other => (other as usize) | 0x8000_0000,
    }
}

pub(super) unsafe extern "C" fn cf_string_ns_to_enc(ns_enc: usize) -> u32 {
    match ns_enc {
        1 => ENC_ASCII,
        4 => ENC_UTF8,
        5 => ENC_LATIN1,
        9 => 0x0202,
        10 => ENC_UTF16,
        12 => ENC_WINLATIN1,
        30 => ENC_MACROMAN,
        0x9000_0100 => ENC_UTF16BE,
        0x9400_0100 => ENC_UTF16LE,
        0x8c00_0100 => 0x0c00_0100,
        0x9800_0100 => 0x1800_0100,
        0x9c00_0100 => 0x1c00_0100,
        other if (other & 0x8000_0000) != 0 => (other & 0x7fff_ffff) as u32,
        _ => 0xffff_ffff, // kCFStringEncodingInvalidId
    }
}

/// Bytes a caller must allow for `CFStringGetFileSystemRepresentation`: UTF-8 after
/// canonical decomposition (one UTF-16 unit expands to at most 3 code points of
/// 3 bytes), plus the terminating NUL.
pub(super) unsafe extern "C" fn cf_string_max_fs_size(s: CFTypeRef) -> i64 {
    let n = units_of(s).map(|u| u.len()).unwrap_or(0) as i64;
    n * 9 + 1
}

/// `CFStringCreateArrayWithFindResults`: an array of `CFRange *` (freed with the
/// array), or NULL when the string does not occur.
pub(super) unsafe extern "C" fn cf_string_create_array_with_find_results(_a: CFTypeRef, s: CFTypeRef, find: CFTypeRef, range: CFRange, flags: u64) -> CFTypeRef {
    let Some(u) = units_of(s) else { return std::ptr::null() };
    let Some(n) = units_of(find) else { return std::ptr::null() };
    let hits = find_all(&u, &n, range, flags);
    if hits.is_empty() {
        return std::ptr::null();
    }
    let vals: Vec<CFTypeRef> = hits
        .into_iter()
        .map(|r| {
            let p = super::libc_malloc(std::mem::size_of::<CFRange>()) as *mut CFRange;
            if !p.is_null() {
                unsafe { p.write(r) };
            }
            p as CFTypeRef
        })
        .collect();
    super::array::owning_raw_array(vals)
}

/// Every non-overlapping occurrence of `needle` inside `range`, in string order.
fn find_all(u: &[u16], needle: &[u16], range: CFRange, flags: u64) -> Vec<CFRange> {
    let mut out = Vec::new();
    if needle.is_empty() || slice_units(u, range).is_none() {
        return out;
    }
    let end = range.location + range.length;
    let needle = String::from_utf16_lossy(needle);
    if flags & ANCHORED != 0 {
        let part = &u[range.location as usize..end as usize];
        let hit = find_text(&String::from_utf16_lossy(part), &needle, flags);
        if hit.location >= 0 {
            out.push(CFRange { location: range.location + hit.location, length: hit.length });
        }
        return out;
    }
    let mut at = range.location;
    let fwd = flags & !BACKWARDS;
    while at < end {
        let part = &u[at as usize..end as usize];
        let hit = find_text(&String::from_utf16_lossy(part), &needle, fwd);
        if hit.location < 0 {
            break;
        }
        out.push(CFRange { location: at + hit.location, length: hit.length });
        at += hit.location + hit.length.max(1);
    }
    if flags & BACKWARDS != 0 {
        out.reverse();
    }
    out
}

fn is_high(u: u16) -> bool {
    (0xD800..0xDC00).contains(&u)
}
fn is_low(u: u16) -> bool {
    (0xDC00..0xE000).contains(&u)
}
/// Code point starting at unit `i` and its length in units.
fn cp_at(u: &[u16], i: usize) -> (u32, usize) {
    let a = u[i];
    if is_high(a) && i + 1 < u.len() && is_low(u[i + 1]) {
        (0x10000 + (((a as u32) - 0xD800) << 10) + ((u[i + 1] as u32) - 0xDC00), 2)
    } else {
        (a as u32, 1)
    }
}
/// Start of the code point that contains unit `i`.
fn cp_start(u: &[u16], i: usize) -> usize {
    if i > 0 && is_low(u[i]) && is_high(u[i - 1]) {
        i - 1
    } else {
        i
    }
}
/// Characters that attach to the previous one inside a user-perceived character.
fn extends(c: u32) -> bool {
    matches!(c,
        0x0300..=0x036F | 0x0483..=0x0489 | 0x0591..=0x05BD | 0x0610..=0x061A | 0x064B..=0x065F
        | 0x0670 | 0x06D6..=0x06DC | 0x0900..=0x0903 | 0x093A..=0x094F | 0x0E31 | 0x0E34..=0x0E3A
        | 0x0E47..=0x0E4E | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x200C | 0x200D | 0x20D0..=0x20FF
        | 0x302A..=0x302F | 0x3099 | 0x309A | 0xFE00..=0xFE0F | 0xFE20..=0xFE2F | 0x1F3FB..=0x1F3FF
        | 0xE0020..=0xE007F | 0xE0100..=0xE01EF)
}
fn regional(c: u32) -> bool {
    (0x1F1E6..=0x1F1FF).contains(&c)
}
/// Hangul jamo classes: L=1, V=2, T=3, LV=4, LVT=5.
fn hangul(c: u32) -> u8 {
    match c {
        0x1100..=0x115F | 0xA960..=0xA97C => 1,
        0x1160..=0x11A7 | 0xD7B0..=0xD7C6 => 2,
        0x11A8..=0x11FF | 0xD7CB..=0xD7FB => 3,
        0xAC00..=0xD7A3 => if (c - 0xAC00) % 28 == 0 { 4 } else { 5 },
        _ => 0,
    }
}
fn joins(prev: u32, next: u32, prev_zwj: bool) -> bool {
    if extends(next) {
        return true;
    }
    if prev_zwj && next >= 0x2600 {
        return true; // emoji ZWJ sequence
    }
    if prev == 0x0D && next == 0x0A {
        return true;
    }
    match (hangul(prev), hangul(next)) {
        (1, 1 | 2 | 4 | 5) | (2 | 4, 2 | 3) | (3 | 5, 3) => true,
        _ => false,
    }
}

/// Range of the user-perceived character (grapheme cluster) that contains `idx`.
pub(super) fn cluster_range(u: &[u16], idx: usize) -> CFRange {
    if idx >= u.len() {
        return CFRange { location: idx as i64, length: 0 };
    }
    // Boundaries from the start: clusters are short, so walking the whole
    // prefix keeps regional-indicator pairing exact.
    let target = cp_start(u, idx);
    let mut start = 0usize;
    let mut i = 0usize;
    let mut prev: Option<u32> = None;
    let mut prev_zwj = false;
    let mut ri_run = 0usize;
    while i < u.len() {
        let (c, w) = cp_at(u, i);
        let attach = match prev {
            None => false,
            Some(p) => (regional(p) && regional(c) && ri_run % 2 == 1) || joins(p, c, prev_zwj),
        };
        if !attach {
            if i > target {
                break;
            }
            start = i;
        }
        ri_run = if regional(c) { ri_run + 1 } else { 0 };
        prev_zwj = c == 0x200D;
        prev = Some(c);
        i += w;
    }
    CFRange { location: start as i64, length: (i - start) as i64 }
}

pub(super) unsafe extern "C" fn cf_string_cluster_range(s: CFTypeRef, idx: i64, _kind: u32) -> CFRange {
    let Some(u) = units_of(s) else { return CFRange { location: NOT_FOUND, length: 0 } };
    if idx < 0 {
        return CFRange { location: NOT_FOUND, length: 0 };
    }
    cluster_range(&u, idx as usize)
}
pub(super) unsafe extern "C" fn cf_string_composed_range(s: CFTypeRef, idx: i64) -> CFRange {
    unsafe { cf_string_cluster_range(s, idx, 2) }
}
/// No hyphenation dictionaries ship with the macOS layer: report none, so text
/// layout wraps at word boundaries.
pub(super) unsafe extern "C" fn cf_string_hyphenation_available(_locale: CFTypeRef) -> u8 {
    0
}
pub(super) unsafe extern "C" fn cf_string_hyphenation_before(_s: CFTypeRef, _idx: i64, _limit: CFRange, _opts: u64, _locale: CFTypeRef, _ch: *mut u32) -> i64 {
    NOT_FOUND
}

fn finish_nocopy(ptr: *mut std::ffi::c_void, dealloc: CFTypeRef, made: CFTypeRef) -> CFTypeRef {
    super::prim::release_buffer(dealloc, ptr);
    made
}

pub(super) unsafe extern "C" fn cf_string_create_with_fs_rep(a: CFTypeRef, c: *const i8) -> CFTypeRef {
    cf_string_create_with_cstring(a, c, ENC_UTF8)
}
pub(super) unsafe extern "C" fn cf_string_get_fs_rep(s: CFTypeRef, buf: *mut i8, max: i64) -> u8 {
    cf_string_get_cstring(s, buf, max, ENC_UTF8)
}
pub(super) unsafe extern "C" fn cf_string_fs_encoding() -> u32 {
    ENC_UTF8
}
pub(super) unsafe extern "C" fn cf_string_create_with_cstring(_a: CFTypeRef, c: *const i8, enc: u32) -> CFTypeRef {
    let Some(bytes) = cstr_bytes(c) else { return std::ptr::null() };
    match decode_bytes(bytes, enc, false) {
        Some(u) => from_units(u, false, false),
        None => std::ptr::null(),
    }
}
pub(super) unsafe extern "C" fn cf_string_create_with_cstring_no_copy(a: CFTypeRef, c: *const i8, enc: u32, dealloc: CFTypeRef) -> CFTypeRef {
    let made = cf_string_create_with_cstring(a, c, enc);
    if c.is_null() {
        return made;
    }
    finish_nocopy(c as *mut std::ffi::c_void, dealloc, made)
}
pub(super) unsafe extern "C" fn cf_string_create_with_bytes(_a: CFTypeRef, bytes: *const u8, len: i64, enc: u32, external: u8) -> CFTypeRef {
    if len < 0 || (len > 0 && bytes.is_null()) {
        return std::ptr::null();
    }
    let s = if len == 0 { &[] } else { std::slice::from_raw_parts(bytes, len as usize) };
    match decode_bytes(s, enc, external != 0) {
        Some(u) => from_units(u, false, false),
        None => std::ptr::null(),
    }
}
pub(super) unsafe extern "C" fn cf_string_create_with_bytes_no_copy(a: CFTypeRef, bytes: *const u8, len: i64, enc: u32, external: u8, dealloc: CFTypeRef) -> CFTypeRef {
    let made = cf_string_create_with_bytes(a, bytes, len, enc, external);
    if bytes.is_null() {
        return made;
    }
    finish_nocopy(bytes as *mut std::ffi::c_void, dealloc, made)
}
pub(super) unsafe extern "C" fn cf_string_create_with_characters(_a: CFTypeRef, chars: *const u16, n: i64) -> CFTypeRef {
    if n < 0 || (n > 0 && chars.is_null()) {
        return std::ptr::null();
    }
    let u = if n == 0 { Vec::new() } else { std::slice::from_raw_parts(chars, n as usize).to_vec() };
    from_units(u, false, false)
}
pub(super) unsafe extern "C" fn cf_string_create_with_characters_no_copy(a: CFTypeRef, chars: *const u16, n: i64, dealloc: CFTypeRef) -> CFTypeRef {
    let made = cf_string_create_with_characters(a, chars, n);
    if chars.is_null() {
        return made;
    }
    finish_nocopy(chars as *mut std::ffi::c_void, dealloc, made)
}
pub(super) unsafe extern "C" fn cf_string_create_with_substring(_a: CFTypeRef, s: CFTypeRef, range: CFRange) -> CFTypeRef {
    let Some(u) = units_of(s) else { return std::ptr::null() };
    match slice_units(&u, range) {
        Some(part) => from_units(part.to_vec(), false, false),
        None => std::ptr::null(),
    }
}
pub(super) unsafe extern "C" fn cf_string_create_copy(_a: CFTypeRef, s: CFTypeRef) -> CFTypeRef {
    match units_of(s) {
        Some(u) => from_units(u, false, false),
        None => std::ptr::null(),
    }
}
pub(super) unsafe extern "C" fn cf_string_create_mutable(_a: CFTypeRef, _max: i64) -> CFTypeRef {
    from_units(Vec::new(), true, false)
}
pub(super) unsafe extern "C" fn cf_string_create_mutable_copy(_a: CFTypeRef, _max: i64, s: CFTypeRef) -> CFTypeRef {
    match units_of(s) {
        Some(u) => from_units(u, true, false),
        None => std::ptr::null(),
    }
}
pub(super) unsafe extern "C" fn cf_string_create_with_format(_a: CFTypeRef, _opts: CFTypeRef, fmt: CFTypeRef, mut ap: ...) -> CFTypeRef {
    match format_to_string(fmt, &mut ap) {
        Some(s) => from_str(&s),
        None => std::ptr::null(),
    }
}
pub(super) unsafe extern "C" fn cf_string_create_with_format_and_arguments(_a: CFTypeRef, _opts: CFTypeRef, fmt: CFTypeRef, mut ap: VaList) -> CFTypeRef {
    match format_to_string(fmt, &mut ap) {
        Some(s) => from_str(&s),
        None => std::ptr::null(),
    }
}
pub(super) unsafe extern "C" fn cf_string_get_length(s: CFTypeRef) -> i64 {
    units_of(s).map(|u| u.len() as i64).unwrap_or(0)
}
pub(super) unsafe extern "C" fn cf_string_get_character_at_index(s: CFTypeRef, idx: i64) -> u16 {
    let Some(u) = units_of(s) else { return 0 };
    if idx < 0 || idx as usize >= u.len() {
        0
    } else {
        u[idx as usize]
    }
}
pub(super) unsafe extern "C" fn cf_string_get_characters_ptr(s: CFTypeRef) -> *const u16 {
    if let Some(v) = const_view(s) {
        return if v.utf16 && !v.ptr.is_null() { v.ptr as *const u16 } else { std::ptr::null() };
    }
    if is_mutable(s) {
        return std::ptr::null();
    }
    let Some(o) = heap(s) else { return std::ptr::null() };
    let units = o.units.lock().unwrap_or_else(|e| e.into_inner());
    if units.is_empty() {
        std::ptr::null()
    } else {
        units.as_ptr()
    }
}
pub(super) unsafe extern "C" fn cf_string_lowercase(s: CFTypeRef, _locale: CFTypeRef) {
    let Some(text) = to_string(s) else { return };
    let lower: Vec<u16> = text.to_lowercase().encode_utf16().collect();
    mutate(s, |u| *u = lower);
}
pub(super) unsafe extern "C" fn cf_string_uppercase(s: CFTypeRef, _locale: CFTypeRef) {
    let Some(text) = to_string(s) else { return };
    let upper: Vec<u16> = text.to_uppercase().encode_utf16().collect();
    mutate(s, |u| *u = upper);
}
pub(super) unsafe extern "C" fn cf_string_get_characters(s: CFTypeRef, range: CFRange, buf: *mut u16) {
    if buf.is_null() {
        return;
    }
    let Some(u) = units_of(s) else { return };
    let Some(part) = slice_units(&u, range) else { return };
    std::ptr::copy_nonoverlapping(part.as_ptr(), buf, part.len());
}
pub(super) unsafe extern "C" fn cf_string_get_cstring(s: CFTypeRef, buf: *mut i8, cap: i64, enc: u32) -> u8 {
    if buf.is_null() || cap <= 0 {
        return 0;
    }
    let Some(u) = units_of(s) else { return 0 };
    let Some(bytes) = encode_units(&u, enc) else { return 0 };
    if bytes.len() + 1 > cap as usize {
        return 0;
    }
    std::ptr::copy_nonoverlapping(bytes.as_ptr(), buf as *mut u8, bytes.len());
    *buf.add(bytes.len()) = 0;
    1
}
pub(super) unsafe extern "C" fn cf_string_get_cstring_ptr(s: CFTypeRef, enc: u32) -> *const i8 {
    if let Some(v) = const_view(s) {
        if v.utf16 || v.ptr.is_null() {
            return std::ptr::null();
        }
        let bytes = std::slice::from_raw_parts(v.ptr, v.len);
        let ascii = bytes.iter().all(|&b| b < 0x80);
        if enc == ENC_MACROMAN || (ascii && matches!(enc, ENC_UTF8 | ENC_ASCII | ENC_LATIN1)) {
            return v.ptr as *const i8;
        }
        return std::ptr::null();
    }
    if is_mutable(s) || !matches!(enc, ENC_UTF8 | ENC_ASCII) {
        return std::ptr::null();
    }
    let Some(o) = heap(s) else { return std::ptr::null() };
    let units = o.units.lock().unwrap_or_else(|e| e.into_inner()).clone();
    if enc == ENC_ASCII && units.iter().any(|&u| u > 0x7f) {
        return std::ptr::null();
    }
    let bytes = encode_units(&units, ENC_UTF8).unwrap_or_default();
    let mut cache = o.utf8.lock().unwrap_or_else(|e| e.into_inner());
    if cache.is_empty() {
        cache.extend_from_slice(&bytes);
        cache.push(0);
    }
    cache.as_ptr() as *const i8
}
pub(super) unsafe extern "C" fn cf_string_get_bytes(s: CFTypeRef, range: CFRange, enc: u32, _loss: u8, _external: u8, buf: *mut u8, max_len: i64, used: *mut i64) -> i64 {
    let Some(u) = units_of(s) else { return 0 };
    let Some(part) = slice_units(&u, range) else { return 0 };
    let Some(bytes) = encode_units(part, enc) else { return 0 };
    let n = if buf.is_null() { bytes.len() } else { bytes.len().min(max_len.max(0) as usize) };
    if !buf.is_null() && n > 0 {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), buf, n);
    }
    if !used.is_null() {
        *used = n as i64;
    }
    // Count characters that fit. For UTF-8 this is approximate when truncated; full conversions report the range length.
    if buf.is_null() || n == bytes.len() {
        part.len() as i64
    } else {
        part.len() as i64
    }
}
pub(super) unsafe extern "C" fn cf_string_get_maximum_size_for_encoding(len: i64, enc: u32) -> i64 {
    if len < 0 {
        return 0;
    }
    let per = match enc {
        ENC_UTF16 | ENC_UTF16BE | ENC_UTF16LE => 2,
        ENC_UTF8 => 4,
        _ => 1,
    };
    len.saturating_mul(per).saturating_add(1)
}
pub(super) unsafe extern "C" fn cf_string_compare(a: CFTypeRef, b: CFTypeRef, flags: u64) -> i64 {
    let (Some(x), Some(y)) = (to_string(a), to_string(b)) else { return 0 };
    cmp_text(&x, &y, flags)
}
pub(super) unsafe extern "C" fn cf_string_compare_with_options(a: CFTypeRef, b: CFTypeRef, range: CFRange, flags: u64) -> i64 {
    let Some(u) = units_of(a) else { return 0 };
    let Some(part) = slice_units(&u, range) else { return 0 };
    let left = String::from_utf16_lossy(part);
    let Some(right) = to_string(b) else { return 0 };
    cmp_text(&left, &right, flags)
}
pub(super) unsafe extern "C" fn cf_string_find(s: CFTypeRef, needle: CFTypeRef, flags: u64) -> CFRange {
    let (Some(h), Some(n)) = (to_string(s), to_string(needle)) else {
        return CFRange { location: NOT_FOUND, length: 0 };
    };
    find_text(&h, &n, flags)
}
pub(super) unsafe extern "C" fn cf_string_find_with_options(s: CFTypeRef, needle: CFTypeRef, range: CFRange, flags: u64, out: *mut CFRange) -> u8 {
    let Some(u) = units_of(s) else { return 0 };
    let Some(part) = slice_units(&u, range) else { return 0 };
    let hay = String::from_utf16_lossy(part);
    let Some(n) = to_string(needle) else { return 0 };
    let mut hit = find_text(&hay, &n, flags);
    if hit.location >= 0 {
        hit.location += range.location;
    }
    if !out.is_null() {
        unsafe { *out = hit };
    }
    u8::from(hit.location >= 0)
}
pub(super) unsafe extern "C" fn cf_string_has_prefix(s: CFTypeRef, prefix: CFTypeRef) -> u8 {
    match (units_of(s), units_of(prefix)) {
        (Some(a), Some(b)) => u8::from(a.starts_with(&b)),
        _ => 0,
    }
}
pub(super) unsafe extern "C" fn cf_string_has_suffix(s: CFTypeRef, suffix: CFTypeRef) -> u8 {
    match (units_of(s), units_of(suffix)) {
        (Some(a), Some(b)) => u8::from(a.ends_with(&b)),
        _ => 0,
    }
}
pub(super) unsafe extern "C" fn cf_string_append(s: CFTypeRef, extra: CFTypeRef) {
    let Some(add) = units_of(extra) else { return };
    mutate(s, |u| u.extend_from_slice(&add));
}
pub(super) unsafe extern "C" fn cf_string_append_cstring(s: CFTypeRef, c: *const i8, enc: u32) {
    let Some(bytes) = cstr_bytes(c) else { return };
    let Some(add) = decode_bytes(bytes, enc, false) else { return };
    mutate(s, |u| u.extend_from_slice(&add));
}
pub(super) unsafe extern "C" fn cf_string_append_format(s: CFTypeRef, _opts: CFTypeRef, fmt: CFTypeRef, mut ap: ...) {
    if let Some(text) = format_to_string(fmt, &mut ap) {
        let add: Vec<u16> = text.encode_utf16().collect();
        mutate(s, |u| u.extend_from_slice(&add));
    }
}
pub(super) unsafe extern "C" fn cf_string_insert(s: CFTypeRef, idx: i64, extra: CFTypeRef) {
    if idx < 0 {
        return;
    }
    let Some(add) = units_of(extra) else { return };
    mutate(s, |u| {
        let i = (idx as usize).min(u.len());
        u.splice(i..i, add.iter().copied());
    });
}
pub(super) unsafe extern "C" fn cf_string_delete(s: CFTypeRef, range: CFRange) {
    mutate(s, |u| {
        if let Some(part) = slice_units(u, range) {
            let start = part.as_ptr() as usize - u.as_ptr() as usize;
            // pointer subtraction above is in bytes; use indexes instead
            let _ = start;
        }
        if range.location < 0 || range.length < 0 {
            return;
        }
        let start = range.location as usize;
        let n = range.length as usize;
        if start <= u.len() && n <= u.len() - start {
            u.drain(start..start + n);
        }
    });
}
pub(super) unsafe extern "C" fn cf_string_replace(s: CFTypeRef, range: CFRange, repl: CFTypeRef) {
    let Some(add) = units_of(repl) else { return };
    mutate(s, |u| {
        if range.location < 0 || range.length < 0 {
            return;
        }
        let start = range.location as usize;
        let n = range.length as usize;
        if start <= u.len() && n <= u.len() - start {
            u.splice(start..start + n, add.iter().copied());
        }
    });
}
pub(super) unsafe extern "C" fn cf_string_set_string(s: CFTypeRef, other: CFTypeRef) {
    let Some(add) = units_of(other) else { return };
    mutate(s, |u| {
        u.clear();
        u.extend_from_slice(&add);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf8_cstring_compare_find_mutable() {
        let s = from_str("Hello");
        assert_eq!(to_string(s).as_deref(), Some("Hello"));
        assert_eq!(cf_type_id(), TYPE_STRING as usize);
        assert_eq!(unsafe { cf_string_get_length(s) }, 5);
        let mut buf = [0i8; 8];
        assert_eq!(unsafe { cf_string_get_cstring(s, buf.as_mut_ptr(), 8, ENC_UTF8) }, 1);
        assert_eq!(unsafe { CStr::from_ptr(buf.as_ptr()).to_str().unwrap() }, "Hello");
        let mut chars = [0u16; 5];
        unsafe { cf_string_get_characters(s, CFRange { location: 0, length: 5 }, chars.as_mut_ptr()) };
        assert_eq!(chars, ['H' as u16, 'e' as u16, 'l' as u16, 'l' as u16, 'o' as u16]);
        let other = from_str("hello");
        assert_eq!(unsafe { cf_string_compare(s, other, CASE_INSENSITIVE) }, 0);
        assert_eq!(unsafe { cf_string_compare(s, other, 0) }, -1); // 'H' < 'h'
        let needle = from_str("ell");
        let hit = unsafe { cf_string_find(s, needle, 0) };
        assert_eq!(hit, CFRange { location: 1, length: 3 });
        assert_eq!(unsafe { cf_string_has_prefix(s, from_str("He")) }, 1);
        assert_eq!(unsafe { cf_string_has_suffix(s, from_str("lo")) }, 1);
        let m = unsafe { cf_string_create_mutable(std::ptr::null(), 0) };
        unsafe { cf_string_set_string(m, s) };
        unsafe { cf_string_append(m, from_str("!")) };
        assert_eq!(to_string(m).as_deref(), Some("Hello!"));
        let n10 = from_str("file10");
        let n2 = from_str("file2");
        assert_eq!(unsafe { cf_string_compare(n2, n10, NUMERICALLY) }, -1);
        super::super::release(s);
        super::super::release(m);
    }

    #[test]
    fn constant_string_layout_and_format() {
        let bytes = b"Cafe\0";
        let obj = [class_addr(), 0x7c8u64, bytes.as_ptr() as u64, 4u64];
        let p = obj.as_ptr() as CFTypeRef;
        assert!(is_const_string(p));
        assert_eq!(unsafe { cf_string_get_length(p) }, 4);
        assert_eq!(to_string(p).as_deref(), Some("Cafe"));
        assert_eq!(super::super::type_id(p), TYPE_STRING as usize);
        super::super::retain(p);
        super::super::release(p);
        assert_eq!(unsafe { cf_string_get_length(p) }, 4);
        assert!(super::super::equal(p, from_str("Cafe")));
        let utf16 = [b'H', 0, b'i', 0];
        let wide = [class_addr(), 0x7d0u64, utf16.as_ptr() as u64, 2u64];
        let w = wide.as_ptr() as CFTypeRef;
        assert_eq!(to_string(w).as_deref(), Some("Hi"));
        let name = from_str("Spotify");
        let fmt = from_str("%@-%d-%%");
        let made = unsafe { cf_string_create_with_format(std::ptr::null(), std::ptr::null(), fmt, name, 7i32) };
        assert_eq!(to_string(made).as_deref(), Some("Spotify-7-%"));
        let ptr = unsafe { cf_string_get_cstring_ptr(p, ENC_UTF8) };
        assert!(!ptr.is_null());
        assert_eq!(unsafe { CStr::from_ptr(ptr).to_str().unwrap() }, "Cafe");
        assert!(super::super::resolve("___CFConstantStringClassReference").is_some());
        assert!(super::super::resolve("____CFConstantStringClassReference").is_some());
        let m = unsafe { cf_string_create_mutable_copy(std::ptr::null(), 0, from_str("Ab")) };
        unsafe { cf_string_lowercase(m, std::ptr::null()) };
        assert_eq!(to_string(m).as_deref(), Some("ab"));
        unsafe { cf_string_uppercase(m, std::ptr::null()) };
        assert_eq!(to_string(m).as_deref(), Some("AB"));
    }

    #[test]
    fn macroman_high_byte() {
        let b = [0x80u8];
        let u = decode_bytes(&b, ENC_MACROMAN, false).unwrap();
        assert_eq!(u, vec![0x00C4]);
        assert_eq!(String::from_utf16_lossy(&u), "Ä");
    }

    #[test]
    fn objc_ivar_ending_in_7c8_7d0_is_not_const_string() {
        // Pure ObjC object whose first ivar (+8) is a heap pointer ending in 0x7c8 / 0x7d0
        // (or even raw integer 0x7c8 / 0x7d0) must never be misclassified as a CFConstantString.
        let fake_cls = 0x1_2345_6780u64;
        let heap_ivar_7c8 = [fake_cls, 0x0000_5afc_8a92_07c8u64, 0, 0];
        let heap_ivar_7d0 = [fake_cls, 0x0000_5afc_8a92_07d0u64, 0, 0];
        let int_ivar_7c8 = [fake_cls, 0x7c8u64, 0, 0];
        assert!(!is_const_string(heap_ivar_7c8.as_ptr() as CFTypeRef));
        assert!(!is_const_string(heap_ivar_7d0.as_ptr() as CFTypeRef));
        assert!(!is_const_string(int_ivar_7c8.as_ptr() as CFTypeRef));
    }
}
