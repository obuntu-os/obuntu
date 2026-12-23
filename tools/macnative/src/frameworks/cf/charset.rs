//! CFCharacterSet: sorted, merged inclusive code-point ranges.
//!
//! Predefined sets come from Rust's Unicode tables (`char::is_alphabetic` and friends),
//! materialised once into ranges. The bitmap representation is Apple's: 8192 bytes for
//! the BMP, then `plane byte + 8192 bytes` for every supplementary plane that has members.

use super::{alloc_obj, header, is_mutable, register_ext, CFRange, CFTypeRef, ExtOps};
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Mutex, OnceLock};

/// Extension slot (CF type id = TYPE_EXT_LO + slot). Slots 48..=63 belong to the
/// frameworks added in wave 7 (see `services_ext.rs`).
pub(crate) const SLOT_CHARSET: u16 = 63;
const MAX_CP: u32 = 0x10FFFF;

type Ranges = Vec<(u32, u32)>;

#[repr(C)]
struct Obj {
    _hdr: super::Header,
    ranges: Mutex<Ranges>,
}

fn destroy(p: CFTypeRef) {
    unsafe { drop(Box::from_raw(p as *mut Obj)) };
}
fn equal(a: CFTypeRef, b: CFTypeRef) -> bool {
    ranges_of(a) == ranges_of(b)
}
fn hash(p: CFTypeRef) -> u64 {
    let r = ranges_of(p).unwrap_or_default();
    r.iter().fold(r.len() as u64, |h, (a, b)| super::mix(h, ((*a as u64) << 32) | *b as u64))
}
fn describe(p: CFTypeRef) -> String {
    format!("<CFCharacterSet {} ranges>", ranges_of(p).map(|r| r.len()).unwrap_or(0))
}

pub(crate) fn type_id() -> u16 {
    static ID: AtomicU16 = AtomicU16::new(0);
    let cur = ID.load(Ordering::Acquire);
    if cur != 0 {
        return cur;
    }
    let id = register_ext(SLOT_CHARSET, ExtOps { destroy, equal, hash, describe });
    ID.store(id, Ordering::Release);
    id
}

fn make(r: Ranges, mutable: bool, immortal: bool) -> CFTypeRef {
    alloc_obj(Obj { _hdr: header(type_id(), immortal, mutable), ranges: Mutex::new(normalize(r)) }) as CFTypeRef
}

fn body(p: CFTypeRef) -> Option<&'static Obj> {
    (!p.is_null() && super::type_id(p) == type_id() as usize).then(|| unsafe { &*(p as *const Obj) })
}

pub(crate) fn ranges_of(p: CFTypeRef) -> Option<Ranges> {
    body(p).map(|o| o.ranges.lock().unwrap_or_else(|e| e.into_inner()).clone())
}

fn edit(p: CFTypeRef, f: impl FnOnce(&Ranges) -> Ranges) {
    if !is_mutable(p) {
        return;
    }
    if let Some(o) = body(p) {
        let mut g = o.ranges.lock().unwrap_or_else(|e| e.into_inner());
        let next = normalize(f(&g));
        *g = next;
    }
}

/// Sort and merge overlapping or adjacent ranges.
pub(crate) fn normalize(mut r: Ranges) -> Ranges {
    r.retain(|(a, b)| a <= b);
    r.sort_unstable();
    let mut out: Ranges = Vec::with_capacity(r.len());
    for (a, b) in r {
        match out.last_mut() {
            Some(last) if a <= last.1.saturating_add(1) => last.1 = last.1.max(b),
            _ => out.push((a, b)),
        }
    }
    out
}

pub(crate) fn contains(r: &Ranges, c: u32) -> bool {
    match r.binary_search_by(|(a, b)| if c < *a { std::cmp::Ordering::Greater } else if c > *b { std::cmp::Ordering::Less } else { std::cmp::Ordering::Equal }) {
        Ok(_) => true,
        Err(_) => false,
    }
}

pub(crate) fn invert(r: &Ranges) -> Ranges {
    let mut out = Vec::new();
    let mut next = 0u32;
    for &(a, b) in r {
        if a > next {
            out.push((next, a - 1));
        }
        next = b.saturating_add(1);
    }
    if next <= MAX_CP {
        out.push((next, MAX_CP));
    }
    out
}

fn intersect(a: &Ranges, b: &Ranges) -> Ranges {
    let (mut i, mut j) = (0, 0);
    let mut out = Vec::new();
    while i < a.len() && j < b.len() {
        let lo = a[i].0.max(b[j].0);
        let hi = a[i].1.min(b[j].1);
        if lo <= hi {
            out.push((lo, hi));
        }
        if a[i].1 < b[j].1 {
            i += 1;
        } else {
            j += 1;
        }
    }
    out
}

fn subtract(a: &Ranges, b: &Ranges) -> Ranges {
    intersect(a, &invert(b))
}

fn from_pred(f: impl Fn(u32) -> bool) -> Ranges {
    let mut out = Vec::new();
    let mut start: Option<u32> = None;
    for c in 0..=MAX_CP + 1 {
        let hit = c <= MAX_CP && f(c);
        match (hit, start) {
            (true, None) => start = Some(c),
            (false, Some(s)) => {
                out.push((s, c - 1));
                start = None;
            }
            _ => {}
        }
    }
    out
}

fn ch(c: u32) -> Option<char> {
    char::from_u32(c)
}

fn is_newline(c: u32) -> bool {
    matches!(c, 0x0A..=0x0D | 0x85 | 0x2028 | 0x2029)
}
fn is_nonbase(c: u32) -> bool {
    matches!(c, 0x0300..=0x036F | 0x0483..=0x0489 | 0x0591..=0x05C7 | 0x0610..=0x061A | 0x064B..=0x065F | 0x0670
        | 0x06D6..=0x06ED | 0x0900..=0x0903 | 0x093A..=0x094F | 0x0951..=0x0957 | 0x0962 | 0x0963
        | 0x0E31 | 0x0E34..=0x0E3A | 0x0E47..=0x0E4E | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x20D0..=0x20FF
        | 0x302A..=0x302F | 0x3099 | 0x309A | 0xFE00..=0xFE0F | 0xFE20..=0xFE2F | 0xE0100..=0xE01EF)
}
fn is_punct(c: u32) -> bool {
    match ch(c) {
        Some(x) if x.is_ascii() => x.is_ascii_punctuation() && !matches!(x, '$' | '+' | '<' | '=' | '>' | '^' | '`' | '|' | '~'),
        Some(_) => matches!(c, 0x00A1 | 0x00A7 | 0x00AB | 0x00B6 | 0x00B7 | 0x00BB | 0x00BF | 0x037E | 0x0387
            | 0x055A..=0x055F | 0x0589 | 0x05BE | 0x05C0 | 0x05C3 | 0x05F3 | 0x05F4 | 0x060C | 0x060D | 0x061B
            | 0x061F | 0x066A..=0x066D | 0x06D4 | 0x0964 | 0x0965 | 0x0E4F | 0x0E5A | 0x0E5B | 0x2010..=0x2027
            | 0x2030..=0x2043 | 0x2045..=0x2051 | 0x2053..=0x205E | 0x3001..=0x3003 | 0x3008..=0x3011
            | 0x3014..=0x301F | 0xFE10..=0xFE19 | 0xFE30..=0xFE52 | 0xFE54..=0xFE61 | 0xFF01..=0xFF03
            | 0xFF05..=0xFF0A | 0xFF0C..=0xFF0F | 0xFF1A | 0xFF1B | 0xFF1F | 0xFF20 | 0xFF3B..=0xFF3D | 0xFF3F
            | 0xFF5B | 0xFF5D | 0xFF5F..=0xFF65),
        None => false,
    }
}
fn is_symbol(c: u32) -> bool {
    match ch(c) {
        Some(x) if x.is_ascii() => matches!(x, '$' | '+' | '<' | '=' | '>' | '^' | '`' | '|' | '~'),
        Some(_) => matches!(c, 0x00A2..=0x00A6 | 0x00A8 | 0x00A9 | 0x00AC | 0x00AE..=0x00B1 | 0x00B4 | 0x00B8
            | 0x00D7 | 0x00F7 | 0x02C2..=0x02C5 | 0x02D2..=0x02DF | 0x20A0..=0x20C0 | 0x2100..=0x214F
            | 0x2190..=0x23FF | 0x2400..=0x244A | 0x25A0..=0x27BF | 0x2900..=0x2BFF | 0x3004 | 0x3012 | 0x3013
            | 0x3020 | 0xFB29 | 0xFE62 | 0xFE64..=0xFE66 | 0xFE69 | 0xFF04 | 0xFF0B | 0xFF1C..=0xFF1E | 0xFF3E
            | 0xFF40 | 0xFF5C | 0xFF5E | 0xFFE0..=0xFFEE | 0x1F000..=0x1FAFF),
        None => false,
    }
}
fn is_titlecase(c: u32) -> bool {
    matches!(c, 0x01C5 | 0x01C8 | 0x01CB | 0x01F2 | 0x1F88..=0x1F8F | 0x1F98..=0x1F9F | 0x1FA8..=0x1FAF | 0x1FBC | 0x1FCC | 0x1FFC)
}
fn is_decomposable(c: u32) -> bool {
    // Precomposed Latin/Greek/Cyrillic letters and Hangul syllables.
    matches!(c, 0x00C0..=0x00C5 | 0x00C7..=0x00CF | 0x00D1..=0x00D6 | 0x00D9..=0x00DD | 0x00E0..=0x00E5
        | 0x00E7..=0x00EF | 0x00F1..=0x00F6 | 0x00F9..=0x00FD | 0x00FF..=0x010F | 0x0112..=0x0125
        | 0x0128..=0x0130 | 0x0134..=0x0137 | 0x0139..=0x013E | 0x0143..=0x0148 | 0x014C..=0x0151
        | 0x0154..=0x0165 | 0x0168..=0x017E | 0x01A0 | 0x01A1 | 0x01AF | 0x01B0 | 0x01CD..=0x01DC
        | 0x1E00..=0x1EFF | 0x1F00..=0x1FFC | 0xAC00..=0xD7A3)
}

/// `CFCharacterSetPredefinedSet` values 1..=15.
pub(crate) fn predefined_ranges(kind: i64) -> Ranges {
    let f: fn(u32) -> bool = match kind {
        1 => |c| ch(c).map(|x| x.is_control()).unwrap_or(false) || matches!(c, 0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x2064 | 0xFEFF),
        2 => |c| c == 0x20 || c == 0x09 || ch(c).map(|x| x.is_whitespace() && !is_newline(c)).unwrap_or(false),
        3 => |c| ch(c).map(|x| x.is_whitespace()).unwrap_or(false),
        4 => |c| ch(c).map(|x| x.is_numeric() && x.to_digit(10).is_some() || (x.is_numeric() && is_decimal_block(c))).unwrap_or(false),
        5 => |c| ch(c).map(|x| x.is_alphabetic()).unwrap_or(false) || is_nonbase(c),
        6 => |c| ch(c).map(|x| x.is_lowercase()).unwrap_or(false),
        7 => |c| ch(c).map(|x| x.is_uppercase()).unwrap_or(false) || is_titlecase(c),
        8 => is_nonbase,
        9 => is_decomposable,
        10 => |c| ch(c).map(|x| x.is_alphanumeric()).unwrap_or(false) || is_nonbase(c),
        11 => is_punct,
        12 => is_titlecase,
        13 => is_symbol,
        14 => is_newline,
        15 => |c| (0xD800..=0xDFFF).contains(&c) || (0xFDD0..=0xFDEF).contains(&c) || c & 0xFFFE == 0xFFFE,
        _ => |_| false,
    };
    from_pred(f)
}

/// Unicode decimal digit blocks (Nd), beyond ASCII.
fn is_decimal_block(c: u32) -> bool {
    const STARTS: [u32; 24] = [
        0x0660, 0x06F0, 0x07C0, 0x0966, 0x09E6, 0x0A66, 0x0AE6, 0x0B66, 0x0BE6, 0x0C66, 0x0CE6, 0x0D66, 0x0E50, 0x0ED0, 0x0F20, 0x1040,
        0x17E0, 0x1810, 0x1946, 0x19D0, 0xFF10, 0x104A0, 0x1D7CE, 0x1E950,
    ];
    STARTS.iter().any(|&s| c >= s && c < s + 10) || (0x1D7CE..=0x1D7FF).contains(&c)
}

fn predefined(kind: i64) -> CFTypeRef {
    static CACHE: OnceLock<Mutex<Vec<(i64, usize)>>> = OnceLock::new();
    let m = CACHE.get_or_init(|| Mutex::new(Vec::new()));
    let mut g = m.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, p)) = g.iter().find(|(k, _)| *k == kind) {
        return *p as CFTypeRef;
    }
    let p = make(predefined_ranges(kind), false, true);
    g.push((kind, p as usize));
    p
}

fn string_ranges(s: CFTypeRef) -> Ranges {
    let units = super::string::units_of(s).unwrap_or_default();
    char::decode_utf16(units.iter().copied()).map(|r| r.map(|c| c as u32).unwrap_or(0xFFFD)).map(|c| (c, c)).collect()
}

fn cf_range_cps(r: CFRange) -> Ranges {
    if r.location < 0 || r.length <= 0 || r.location > MAX_CP as i64 {
        return Vec::new();
    }
    let end = (r.location + r.length - 1).min(MAX_CP as i64);
    vec![(r.location as u32, end as u32)]
}

/// Apple bitmap representation of `r`.
pub(crate) fn bitmap(r: &Ranges) -> Vec<u8> {
    let mut planes: Vec<Vec<u8>> = vec![Vec::new(); 17];
    for &(a, b) in r {
        for c in a..=b {
            let plane = (c >> 16) as usize;
            let bm = &mut planes[plane];
            if bm.is_empty() {
                bm.resize(8192, 0);
            }
            let lo = (c & 0xFFFF) as usize;
            bm[lo >> 3] |= 1 << (lo & 7);
        }
    }
    let mut out = if planes[0].is_empty() { vec![0u8; 8192] } else { std::mem::take(&mut planes[0]) };
    for (i, bm) in planes.into_iter().enumerate().skip(1) {
        if !bm.is_empty() {
            out.push(i as u8);
            out.extend_from_slice(&bm);
        }
    }
    out
}

fn from_bitmap(d: &[u8]) -> Ranges {
    let mut cps: Ranges = Vec::new();
    let mut push_plane = |plane: u32, bm: &[u8]| {
        for (i, byte) in bm.iter().enumerate().take(8192) {
            if *byte == 0 {
                continue;
            }
            for bit in 0..8 {
                if byte & (1 << bit) != 0 {
                    let c = (plane << 16) | ((i as u32) << 3) | bit;
                    cps.push((c, c));
                }
            }
        }
    };
    push_plane(0, &d[..d.len().min(8192)]);
    let mut p = 8192;
    while p < d.len() {
        let plane = d[p] as u32;
        let end = (p + 1 + 8192).min(d.len());
        if plane >= 1 && plane <= 16 {
            push_plane(plane, &d[p + 1..end]);
        }
        p = end;
    }
    cps
}

pub(super) fn lookup(n: &str) -> Option<u64> {
    Some(match n {
        "CFCharacterSetGetTypeID" => cs_type_id as u64,
        "CFCharacterSetGetPredefined" => cs_get_predefined as u64,
        "CFCharacterSetCreateWithCharactersInRange" => cs_create_range as u64,
        "CFCharacterSetCreateWithCharactersInString" => cs_create_string as u64,
        "CFCharacterSetCreateWithBitmapRepresentation" => cs_create_bitmap as u64,
        "CFCharacterSetCreateInvertedSet" => cs_create_inverted as u64,
        "CFCharacterSetCreateCopy" => cs_create_copy as u64,
        "CFCharacterSetCreateMutable" => cs_create_mutable as u64,
        "CFCharacterSetCreateMutableCopy" => cs_create_mutable_copy as u64,
        "CFCharacterSetIsCharacterMember" => cs_is_member as u64,
        "CFCharacterSetIsLongCharacterMember" => cs_is_long_member as u64,
        "CFCharacterSetIsSupersetOfSet" => cs_is_superset as u64,
        "CFCharacterSetHasMemberInPlane" => cs_has_member_in_plane as u64,
        "CFCharacterSetCreateBitmapRepresentation" => cs_create_bitmap_rep as u64,
        "CFCharacterSetAddCharactersInRange" => cs_add_range as u64,
        "CFCharacterSetRemoveCharactersInRange" => cs_remove_range as u64,
        "CFCharacterSetAddCharactersInString" => cs_add_string as u64,
        "CFCharacterSetRemoveCharactersInString" => cs_remove_string as u64,
        "CFCharacterSetUnion" => cs_union as u64,
        "CFCharacterSetIntersect" => cs_intersect as u64,
        "CFCharacterSetInvert" => cs_invert as u64,
        "CFStringFindCharacterFromSet" => cf_string_find_char_from_set as u64,
        _ => return None,
    })
}

unsafe extern "C" fn cs_type_id() -> usize {
    type_id() as usize
}
unsafe extern "C" fn cs_get_predefined(kind: i64) -> CFTypeRef {
    predefined(kind)
}
unsafe extern "C" fn cs_create_range(_a: CFTypeRef, r: CFRange) -> CFTypeRef {
    make(cf_range_cps(r), false, false)
}
unsafe extern "C" fn cs_create_string(_a: CFTypeRef, s: CFTypeRef) -> CFTypeRef {
    make(string_ranges(s), false, false)
}
unsafe extern "C" fn cs_create_bitmap(_a: CFTypeRef, data: CFTypeRef) -> CFTypeRef {
    let d = super::bridge::data_bytes(data).unwrap_or_default();
    make(from_bitmap(&d), false, false)
}
unsafe extern "C" fn cs_create_inverted(_a: CFTypeRef, s: CFTypeRef) -> CFTypeRef {
    make(invert(&ranges_of(s).unwrap_or_default()), false, false)
}
unsafe extern "C" fn cs_create_copy(_a: CFTypeRef, s: CFTypeRef) -> CFTypeRef {
    match ranges_of(s) {
        Some(r) => make(r, false, false),
        None => std::ptr::null(),
    }
}
unsafe extern "C" fn cs_create_mutable(_a: CFTypeRef) -> CFTypeRef {
    make(Vec::new(), true, false)
}
unsafe extern "C" fn cs_create_mutable_copy(_a: CFTypeRef, s: CFTypeRef) -> CFTypeRef {
    make(ranges_of(s).unwrap_or_default(), true, false)
}
unsafe extern "C" fn cs_is_member(s: CFTypeRef, c: u16) -> u8 {
    u8::from(ranges_of(s).map(|r| contains(&r, c as u32)).unwrap_or(false))
}
unsafe extern "C" fn cs_is_long_member(s: CFTypeRef, c: u32) -> u8 {
    u8::from(ranges_of(s).map(|r| contains(&r, c)).unwrap_or(false))
}
unsafe extern "C" fn cs_is_superset(s: CFTypeRef, other: CFTypeRef) -> u8 {
    let (Some(a), Some(b)) = (ranges_of(s), ranges_of(other)) else { return 0 };
    u8::from(subtract(&b, &a).is_empty())
}
unsafe extern "C" fn cs_has_member_in_plane(s: CFTypeRef, plane: i64) -> u8 {
    let Some(r) = ranges_of(s) else { return 0 };
    if !(0..=16).contains(&plane) {
        return 0;
    }
    let (lo, hi) = ((plane as u32) << 16, ((plane as u32) << 16) | 0xFFFF);
    u8::from(!intersect(&r, &vec![(lo, hi)]).is_empty())
}
unsafe extern "C" fn cs_create_bitmap_rep(_a: CFTypeRef, s: CFTypeRef) -> CFTypeRef {
    let Some(r) = ranges_of(s) else { return std::ptr::null() };
    super::bridge::data_new(&bitmap(&r), false)
}
unsafe extern "C" fn cs_add_range(s: CFTypeRef, r: CFRange) {
    let add = cf_range_cps(r);
    edit(s, |cur| cur.iter().copied().chain(add).collect());
}
unsafe extern "C" fn cs_remove_range(s: CFTypeRef, r: CFRange) {
    let rem = cf_range_cps(r);
    edit(s, |cur| subtract(cur, &rem));
}
unsafe extern "C" fn cs_add_string(s: CFTypeRef, t: CFTypeRef) {
    let add = string_ranges(t);
    edit(s, |cur| cur.iter().copied().chain(add).collect());
}
unsafe extern "C" fn cs_remove_string(s: CFTypeRef, t: CFTypeRef) {
    let rem = normalize(string_ranges(t));
    edit(s, |cur| subtract(cur, &rem));
}
unsafe extern "C" fn cs_union(s: CFTypeRef, other: CFTypeRef) {
    let add = ranges_of(other).unwrap_or_default();
    edit(s, |cur| cur.iter().copied().chain(add).collect());
}
unsafe extern "C" fn cs_intersect(s: CFTypeRef, other: CFTypeRef) {
    let b = ranges_of(other).unwrap_or_default();
    edit(s, |cur| intersect(cur, &b));
}
unsafe extern "C" fn cs_invert(s: CFTypeRef) {
    edit(s, invert);
}

/// `CFStringFindCharacterFromSet(string, set, range, options, result)`.
unsafe extern "C" fn cf_string_find_char_from_set(s: CFTypeRef, set: CFTypeRef, range: CFRange, opts: u64, out: *mut CFRange) -> u8 {
    let (Some(u), Some(r)) = (super::string::units_of(s), ranges_of(set)) else { return 0 };
    if range.location < 0 || range.length < 0 || (range.location + range.length) as usize > u.len() {
        return 0;
    }
    let (start, end) = (range.location as usize, (range.location + range.length) as usize);
    let at = |i: usize| -> Option<CFRange> {
        let c = u[i] as u32;
        let (cp, w) = if (0xD800..0xDC00).contains(&c) && i + 1 < end && (0xDC00..0xE000).contains(&(u[i + 1] as u32)) {
            (0x10000 + ((c - 0xD800) << 10) + (u[i + 1] as u32 - 0xDC00), 2)
        } else {
            (c, 1)
        };
        contains(&r, cp).then_some(CFRange { location: i as i64, length: w })
    };
    let backwards = opts & 4 != 0;
    let anchored = opts & 8 != 0;
    let hit = if backwards {
        let mut found = None;
        for i in (start..end).rev() {
            if (0xDC00..0xE000).contains(&(u[i] as u32)) && i > start && (0xD800..0xDC00).contains(&(u[i - 1] as u32)) {
                continue;
            }
            if let Some(h) = at(i) {
                found = Some(h);
                break;
            }
            if anchored {
                break;
            }
        }
        found
    } else {
        let mut found = None;
        let mut i = start;
        while i < end {
            if let Some(h) = at(i) {
                found = Some(h);
                break;
            }
            if anchored {
                break;
            }
            i += 1;
        }
        found
    };
    if let (Some(h), false) = (hit, out.is_null()) {
        unsafe { *out = h };
    }
    u8::from(hit.is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_and_bitmap() {
        assert_eq!(normalize(vec![(5, 9), (1, 3), (4, 4)]), vec![(1, 9)]);
        let inv = invert(&vec![(0, 9), (20, MAX_CP)]);
        assert_eq!(inv, vec![(10, 19)]);
        assert_eq!(intersect(&vec![(0, 10)], &vec![(5, 20)]), vec![(5, 10)]);
        let r = normalize(vec![(0x41, 0x5A), (0x1F600, 0x1F600)]);
        let bm = bitmap(&r);
        assert_eq!(bm.len(), 8192 + 1 + 8192);
        assert_eq!(bm[8192], 1);
        assert_eq!(normalize(from_bitmap(&bm)), r);
    }

    #[test]
    fn cf_api() {
        unsafe {
            let ws = cs_get_predefined(3);
            assert_eq!(cs_is_member(ws, b' ' as u16), 1);
            assert_eq!(cs_is_member(ws, b'\n' as u16), 1);
            assert_eq!(cs_is_member(ws, b'a' as u16), 0);
            let digits = cs_get_predefined(4);
            assert_eq!(cs_is_long_member(digits, '7' as u32), 1);
            assert_eq!(cs_is_long_member(digits, 0x0663), 1);
            let m = cs_create_mutable(std::ptr::null());
            cs_add_range(m, CFRange { location: 'a' as i64, length: 3 });
            cs_add_string(m, super::super::string::from_str("xyz\u{1F600}"));
            assert_eq!(cs_is_long_member(m, 'b' as u32), 1);
            assert_eq!(cs_is_long_member(m, 'd' as u32), 0);
            assert_eq!(cs_is_long_member(m, 0x1F600), 1);
            assert_eq!(cs_has_member_in_plane(m, 1), 1);
            let letters = cs_get_predefined(5);
            assert_eq!(cs_is_superset(letters, m), 0); // emoji is not a letter
            cs_remove_string(m, super::super::string::from_str("\u{1F600}"));
            assert_eq!(cs_is_superset(letters, m), 1);
            cs_union(m, digits);
            assert_eq!(cs_is_long_member(m, '5' as u32), 1);
            cs_invert(m);
            assert_eq!(cs_is_long_member(m, '5' as u32), 0);
            assert_eq!(cs_is_long_member(m, '!' as u32), 1);
            let s = super::super::string::from_str("ab, cd");
            let mut out = CFRange { location: -1, length: 0 };
            assert_eq!(cf_string_find_char_from_set(s, cs_get_predefined(11), CFRange { location: 0, length: 6 }, 0, &mut out), 1);
            assert_eq!(out, CFRange { location: 2, length: 1 });
            assert_eq!(cf_string_find_char_from_set(s, ws, CFRange { location: 0, length: 6 }, 4, &mut out), 1);
            assert_eq!(out.location, 3);
            super::super::release(m);
        }
    }
}
