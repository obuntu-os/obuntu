//! CFUUID. New ids are version-4, variant 1, from `/dev/urandom`.

use super::{alloc_obj, hash_bytes, header, CFTypeRef, TYPE_UUID};
use std::fs::File;
use std::io::Read;

#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Bytes {
    pub b: [u8; 16],
}

#[repr(C)]
struct Obj {
    _hdr: super::Header,
    bytes: [u8; 16],
}

fn make(bytes: [u8; 16]) -> CFTypeRef {
    alloc_obj(Obj { _hdr: header(TYPE_UUID, false, false), bytes }) as CFTypeRef
}
fn bytes_of(p: CFTypeRef) -> Option<[u8; 16]> {
    if super::type_id(p) != TYPE_UUID as usize {
        return None;
    }
    Some(unsafe { (*(p as *const Obj)).bytes })
}
pub(super) fn equal(a: CFTypeRef, b: CFTypeRef) -> bool {
    bytes_of(a) == bytes_of(b) && bytes_of(a).is_some()
}
pub(super) fn hash(p: CFTypeRef) -> u64 {
    bytes_of(p).map(|b| hash_bytes(&b)).unwrap_or(0)
}
pub(super) fn describe(p: CFTypeRef) -> String {
    format_uuid(&bytes_of(p).unwrap_or([0; 16]))
}
pub(super) fn destroy(p: CFTypeRef) {
    unsafe { drop(Box::from_raw(p as *mut Obj)) }
}

fn format_uuid(b: &[u8; 16]) -> String {
    format!(
        "{:02X}{:02X}{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}",
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7], b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
    )
}

fn random_bytes() -> [u8; 16] {
    let mut b = [0u8; 16];
    if let Ok(mut f) = File::open("/dev/urandom") {
        let _ = f.read_exact(&mut b);
    }
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    b
}

fn hex_val(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    }
}

fn parse_uuid(s: &str) -> Option<[u8; 16]> {
    let hex: Vec<u8> = s.bytes().filter(|&c| c != b'-').collect();
    if hex.len() != 32 {
        return None;
    }
    let mut out = [0u8; 16];
    for i in 0..16 {
        out[i] = (hex_val(hex[i * 2])? << 4) | hex_val(hex[i * 2 + 1])?;
    }
    Some(out)
}

pub(super) fn lookup(n: &str) -> Option<u64> {
    match n {
        "CFUUIDGetTypeID" => Some(cf_uuid_get_type_id as u64),
        "CFUUIDCreate" => Some(cf_uuid_create as u64),
        "CFUUIDCreateWithBytes" => Some(cf_uuid_create_with_bytes as u64),
        "CFUUIDCreateFromString" => Some(cf_uuid_create_from_string as u64),
        "CFUUIDCreateString" => Some(cf_uuid_create_string as u64),
        "CFUUIDGetUUIDBytes" => Some(cf_uuid_get_bytes as u64),
        "CFUUIDGetConstantUUIDWithBytes" => Some(cf_uuid_get_constant as u64),
        "CFUUIDCreateFromUUIDBytes" => Some(cf_uuid_create_from_uuid_bytes as u64),
        _ => None,
    }
}

/// `CFUUIDGetConstantUUIDWithBytes`: one immortal object per distinct value, so the
/// same bytes always give the same pointer (plug-in factories compare by pointer).
pub(super) unsafe extern "C" fn cf_uuid_get_constant(
    _a: CFTypeRef, b0: u8, b1: u8, b2: u8, b3: u8, b4: u8, b5: u8, b6: u8, b7: u8, b8: u8, b9: u8, b10: u8, b11: u8, b12: u8, b13: u8,
    b14: u8, b15: u8,
) -> CFTypeRef {
    use std::sync::Mutex;
    static CONSTS: Mutex<Vec<([u8; 16], usize)>> = Mutex::new(Vec::new());
    let bytes = [b0, b1, b2, b3, b4, b5, b6, b7, b8, b9, b10, b11, b12, b13, b14, b15];
    let mut g = CONSTS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, p)) = g.iter().find(|(b, _)| *b == bytes) {
        return *p as CFTypeRef;
    }
    let p = alloc_obj(Obj { _hdr: header(TYPE_UUID, true, false), bytes }) as CFTypeRef;
    g.push((bytes, p as usize));
    p
}
/// `CFUUIDCreateFromUUIDBytes(alloc, CFUUIDBytes)`: the 16-byte struct is passed in two registers.
pub(super) unsafe extern "C" fn cf_uuid_create_from_uuid_bytes(_a: CFTypeRef, bytes: Bytes) -> CFTypeRef {
    make(bytes.b)
}
pub(super) unsafe extern "C" fn cf_uuid_get_type_id() -> usize {
    TYPE_UUID as usize
}
pub(super) unsafe extern "C" fn cf_uuid_create(_a: CFTypeRef) -> CFTypeRef {
    make(random_bytes())
}
pub(super) unsafe extern "C" fn cf_uuid_create_with_bytes(
    _a: CFTypeRef, b0: u8, b1: u8, b2: u8, b3: u8, b4: u8, b5: u8, b6: u8, b7: u8, b8: u8, b9: u8, b10: u8, b11: u8, b12: u8, b13: u8,
    b14: u8, b15: u8,
) -> CFTypeRef {
    make([b0, b1, b2, b3, b4, b5, b6, b7, b8, b9, b10, b11, b12, b13, b14, b15])
}
pub(super) unsafe extern "C" fn cf_uuid_create_from_string(_a: CFTypeRef, s: CFTypeRef) -> CFTypeRef {
    let Some(text) = super::string::to_string(s) else { return std::ptr::null() };
    match parse_uuid(text.trim()) {
        Some(b) => make(b),
        None => std::ptr::null(),
    }
}
pub(super) unsafe extern "C" fn cf_uuid_create_string(_a: CFTypeRef, u: CFTypeRef) -> CFTypeRef {
    let Some(b) = bytes_of(u) else { return std::ptr::null() };
    super::string::from_str(&format_uuid(&b))
}
pub(super) unsafe extern "C" fn cf_uuid_get_bytes(u: CFTypeRef) -> Bytes {
    Bytes { b: bytes_of(u).unwrap_or([0; 16]) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_string_and_version() {
        let u = unsafe { cf_uuid_create(std::ptr::null()) };
        let bytes = unsafe { cf_uuid_get_bytes(u) };
        assert_eq!(bytes.b[6] >> 4, 4);
        assert_eq!(bytes.b[8] & 0xc0, 0x80);
        let s = unsafe { cf_uuid_create_string(std::ptr::null(), u) };
        let u2 = unsafe { cf_uuid_create_from_string(std::ptr::null(), s) };
        assert!(super::super::equal(u, u2));
        let text = super::super::string::to_string(s).unwrap();
        assert_eq!(text.len(), 36);
        super::super::release(u);
        super::super::release(u2);
        super::super::release(s);
    }
}
