//! Foundation Swift overlays (`libswiftFoundation`): value types, metadata descriptors,
//! and Objective-C bridges for `URL`, `Data`, `Date`, `UUID`, `DateComponents`, `Calendar`,
//! `TimeZone`, `Locale`, `IndexPath`, `Notification`, `JSONDecoder`, `JSONEncoder`,
//! `PropertyListDecoder`, and `Decimal`.

use crate::heap::{swift_allocObject, SwiftHeapObject};
use crate::metadata::{
    alloc_nominal_descriptor, intern_mangled_type, MetadataResponse, NominalTypeDescriptor,
    KIND_CLASS, KIND_STRUCT,
};
use crate::stdlib::{swift_stdlib_random, SwiftString};
use crate::swiftcc::SwiftFrame;
use obuntu_abi_foundation::init_foundation_classes;
use obuntu_abi_foundation::strings::{nsstring_from_str, nsstring_to_string};
use obuntu_abi_foundation::url_date::{
    nsdate_from_unix_secs, nsdate_to_unix_secs, nsurl_from_string,
    nsurl_to_path, url_data,
};
use obuntu_abi_foundation::values::nsnumber_double;
use obuntu_abi_objc::runtime::{
    is_objc_instance, objc_getClass, objc_msgSend, objc_retain,
};
use obuntu_abi_objc::selector::intern_sel;
use std::collections::HashMap;
use std::ffi::{c_void, CString};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

/// Seconds between Unix epoch (1970-01-01) and Apple reference date (2001-01-01).
pub const APPLE_REF_EPOCH_OFFSET: f64 = 978_307_200.0;

// --- Foundation.URL (8-byte wrapper around NSURL*) ---

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct SwiftURL {
    pub nsurl: *mut c_void,
}

impl SwiftURL {
    pub fn is_null(self) -> bool {
        self.nsurl.is_null()
    }

    pub fn absolute_string(self) -> String {
        url_data(self.nsurl).map(|u| u.absolute()).unwrap_or_default()
    }
}

// For the runtime's own use; what Swift code calls is in `url_overlay`.

pub fn swift_url_init_string(s: SwiftString) -> SwiftURL {
    let t = s.to_utf8_string();
    SwiftURL { nsurl: if t.is_empty() { std::ptr::null_mut() } else { nsurl_from_string(&t) } }
}

pub fn swift_url_path(url: SwiftURL) -> SwiftString {
    SwiftString::from_bytes(nsurl_to_path(url.nsurl).unwrap_or_default().as_bytes())
}

/// The value for an `NSURL`, which it keeps.
pub fn swift_url_bridge_from_objc(nsurl: *mut c_void) -> SwiftURL {
    SwiftURL { nsurl: objc_retain(nsurl) }
}

// --- Foundation.Date (8-byte f64 timeIntervalSinceReferenceDate) ---

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, PartialOrd)]
pub struct SwiftDate {
    pub ref_secs: f64,
}

fn now_unix_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(APPLE_REF_EPOCH_OFFSET)
}

pub extern "C" fn swift_date_init_now() -> SwiftDate {
    SwiftDate {
        ref_secs: now_unix_secs() - APPLE_REF_EPOCH_OFFSET,
    }
}

pub extern "C" fn swift_date_distant_past() -> SwiftDate {
    SwiftDate { ref_secs: -63_114_076_800.0 }
}

pub extern "C" fn swift_date_distant_future() -> SwiftDate {
    SwiftDate { ref_secs: 63_113_904_000.0 }
}

pub extern "C" fn swift_date_init_since_1970(secs: f64) -> SwiftDate {
    SwiftDate {
        ref_secs: secs - APPLE_REF_EPOCH_OFFSET,
    }
}

pub extern "C" fn swift_date_init_since_ref(secs: f64) -> SwiftDate {
    SwiftDate { ref_secs: secs }
}

pub extern "C" fn swift_date_init_since_now(secs: f64) -> SwiftDate {
    SwiftDate {
        ref_secs: (now_unix_secs() - APPLE_REF_EPOCH_OFFSET) + secs,
    }
}

pub extern "C" fn swift_date_time_interval_since(lhs: SwiftDate, rhs: SwiftDate) -> f64 {
    lhs.ref_secs - rhs.ref_secs
}

pub extern "C" fn swift_date_get_1970(d: SwiftDate) -> f64 {
    d.ref_secs + APPLE_REF_EPOCH_OFFSET
}

pub extern "C" fn swift_date_get_ref(d: SwiftDate) -> f64 {
    d.ref_secs
}

pub extern "C" fn swift_date_get_since_now(d: SwiftDate) -> f64 {
    d.ref_secs - (now_unix_secs() - APPLE_REF_EPOCH_OFFSET)
}

pub extern "C" fn swift_date_add(lhs: SwiftDate, rhs: f64) -> SwiftDate {
    SwiftDate { ref_secs: lhs.ref_secs + rhs }
}

pub extern "C" fn swift_date_compare(lhs: SwiftDate, rhs: SwiftDate) -> isize {
    if lhs.ref_secs < rhs.ref_secs {
        -1
    } else if lhs.ref_secs > rhs.ref_secs {
        1
    } else {
        0
    }
}

pub extern "C" fn swift_date_static_ref_now() -> f64 {
    now_unix_secs() - APPLE_REF_EPOCH_OFFSET
}

pub extern "C" fn swift_date_eq(lhs: SwiftDate, rhs: SwiftDate) -> bool {
    lhs.ref_secs == rhs.ref_secs
}

pub extern "C" fn swift_date_lt(lhs: SwiftDate, rhs: SwiftDate) -> bool {
    lhs.ref_secs < rhs.ref_secs
}

pub extern "C" fn swift_date_gt(lhs: SwiftDate, rhs: SwiftDate) -> bool {
    lhs.ref_secs > rhs.ref_secs
}

pub extern "C" fn swift_date_bridge_to_objc(d: SwiftDate) -> *mut c_void {
    init_foundation_classes();
    nsdate_from_unix_secs(d.ref_secs + APPLE_REF_EPOCH_OFFSET)
}

pub extern "C" fn swift_date_bridge_from_objc(nsdate: *const c_void) -> SwiftDate {
    init_foundation_classes();
    let unix = nsdate_to_unix_secs(nsdate).unwrap_or(APPLE_REF_EPOCH_OFFSET);
    SwiftDate {
        ref_secs: unix - APPLE_REF_EPOCH_OFFSET,
    }
}

#[inline]
fn rd_date(ptr: u64) -> SwiftDate {
    if ptr >= 0x1000 && ptr < 0x0000_8000_0000_0000 && (ptr & 7) == 0 {
        SwiftDate {
            ref_secs: f64::from_bits(crate::rt::rd64(ptr)),
        }
    } else {
        SwiftDate { ref_secs: 0.0 }
    }
}

#[inline]
fn ret_date(f: &mut crate::swiftcc::SwiftFrame, d: SwiftDate) {
    f.write_indirect_u64(d.ref_secs.to_bits());
    f.ret_f64(&[d.ref_secs]);
}

extern "C" fn body_date_init_now(f: &mut crate::swiftcc::SwiftFrame) {
    ret_date(f, swift_date_init_now());
}
extern "C" fn body_date_distant_past(f: &mut crate::swiftcc::SwiftFrame) {
    ret_date(f, swift_date_distant_past());
}
extern "C" fn body_date_distant_future(f: &mut crate::swiftcc::SwiftFrame) {
    ret_date(f, swift_date_distant_future());
}
extern "C" fn body_date_init_since_1970(f: &mut crate::swiftcc::SwiftFrame) {
    ret_date(f, swift_date_init_since_1970(f.f64_arg(0)));
}
extern "C" fn body_date_init_since_ref(f: &mut crate::swiftcc::SwiftFrame) {
    ret_date(f, swift_date_init_since_ref(f.f64_arg(0)));
}
extern "C" fn body_date_init_since_now(f: &mut crate::swiftcc::SwiftFrame) {
    ret_date(f, swift_date_init_since_now(f.f64_arg(0)));
}
extern "C" fn body_date_adding_time_interval(f: &mut crate::swiftcc::SwiftFrame) {
    let base = rd_date(f.self_);
    ret_date(f, swift_date_add(base, f.f64_arg(0)));
}
extern "C" fn body_date_add_time_interval_mut(f: &mut crate::swiftcc::SwiftFrame) {
    if f.self_ >= 0x1000 && f.self_ < 0x0000_8000_0000_0000 && (f.self_ & 7) == 0 {
        let next = swift_date_add(rd_date(f.self_), f.f64_arg(0));
        crate::rt::wr64(f.self_, next.ref_secs.to_bits());
    }
}
extern "C" fn body_date_time_interval_since(f: &mut crate::swiftcc::SwiftFrame) {
    f.ret_f64(&[swift_date_time_interval_since(rd_date(f.self_), rd_date(f.arg(0)))]);
}
extern "C" fn body_date_get_1970(f: &mut crate::swiftcc::SwiftFrame) {
    f.ret_f64(&[swift_date_get_1970(rd_date(f.self_))]);
}
extern "C" fn body_date_get_ref(f: &mut crate::swiftcc::SwiftFrame) {
    f.ret_f64(&[swift_date_get_ref(rd_date(f.self_))]);
}
extern "C" fn body_date_get_since_now(f: &mut crate::swiftcc::SwiftFrame) {
    f.ret_f64(&[swift_date_get_since_now(rd_date(f.self_))]);
}
extern "C" fn body_date_add_op(f: &mut crate::swiftcc::SwiftFrame) {
    ret_date(f, swift_date_add(rd_date(f.arg(0)), f.f64_arg(0)));
}
extern "C" fn body_date_sub_op(f: &mut crate::swiftcc::SwiftFrame) {
    ret_date(f, swift_date_add(rd_date(f.arg(0)), -f.f64_arg(0)));
}
extern "C" fn body_date_compare(f: &mut crate::swiftcc::SwiftFrame) {
    f.ret1(swift_date_compare(rd_date(f.self_), rd_date(f.arg(0))) as u64);
}
extern "C" fn body_date_static_ref_now(f: &mut crate::swiftcc::SwiftFrame) {
    f.ret_f64(&[swift_date_static_ref_now()]);
}
extern "C" fn body_date_eq(f: &mut crate::swiftcc::SwiftFrame) {
    f.ret1(swift_date_eq(rd_date(f.arg(0)), rd_date(f.arg(1))) as u64);
}
extern "C" fn body_date_lt(f: &mut crate::swiftcc::SwiftFrame) {
    f.ret1(swift_date_lt(rd_date(f.arg(0)), rd_date(f.arg(1))) as u64);
}
extern "C" fn body_date_gt(f: &mut crate::swiftcc::SwiftFrame) {
    f.ret1(swift_date_gt(rd_date(f.arg(0)), rd_date(f.arg(1))) as u64);
}
extern "C" fn body_date_le(f: &mut crate::swiftcc::SwiftFrame) {
    let (a, b) = (rd_date(f.arg(0)), rd_date(f.arg(1)));
    f.ret1((a.ref_secs <= b.ref_secs) as u64);
}
extern "C" fn body_date_ge(f: &mut crate::swiftcc::SwiftFrame) {
    let (a, b) = (rd_date(f.arg(0)), rd_date(f.arg(1)));
    f.ret1((a.ref_secs >= b.ref_secs) as u64);
}
extern "C" fn body_date_bridge_to_objc(f: &mut crate::swiftcc::SwiftFrame) {
    f.ret1(swift_date_bridge_to_objc(rd_date(f.self_)) as u64);
}
extern "C" fn body_date_bridge_from_objc(f: &mut crate::swiftcc::SwiftFrame) {
    ret_date(f, swift_date_bridge_from_objc(f.arg(0) as *const c_void));
}

crate::swift_entry!(obuntu_aot_date_init_now, body_date_init_now);
crate::swift_entry!(obuntu_aot_date_distant_past, body_date_distant_past);
crate::swift_entry!(obuntu_aot_date_distant_future, body_date_distant_future);
crate::swift_entry!(obuntu_aot_date_init_since_1970, body_date_init_since_1970);
crate::swift_entry!(obuntu_aot_date_init_since_ref, body_date_init_since_ref);
crate::swift_entry!(obuntu_aot_date_init_since_now, body_date_init_since_now);
crate::swift_entry!(obuntu_aot_date_adding_ti, body_date_adding_time_interval);
crate::swift_entry!(obuntu_aot_date_add_ti_mut, body_date_add_time_interval_mut);
crate::swift_entry!(obuntu_aot_date_ti_since, body_date_time_interval_since);
crate::swift_entry!(obuntu_aot_date_get_1970, body_date_get_1970);
crate::swift_entry!(obuntu_aot_date_get_ref, body_date_get_ref);
crate::swift_entry!(obuntu_aot_date_get_since_now, body_date_get_since_now);
crate::swift_entry!(obuntu_aot_date_add_op, body_date_add_op);
crate::swift_entry!(obuntu_aot_date_sub_op, body_date_sub_op);
crate::swift_entry!(obuntu_aot_date_compare, body_date_compare);
crate::swift_entry!(obuntu_aot_date_static_ref_now, body_date_static_ref_now);
crate::swift_entry!(obuntu_aot_date_eq, body_date_eq);
crate::swift_entry!(obuntu_aot_date_lt, body_date_lt);
crate::swift_entry!(obuntu_aot_date_gt, body_date_gt);
crate::swift_entry!(obuntu_aot_date_le, body_date_le);
crate::swift_entry!(obuntu_aot_date_ge, body_date_ge);
crate::swift_entry!(obuntu_aot_date_bridge_to_objc, body_date_bridge_to_objc);
crate::swift_entry!(obuntu_aot_date_bridge_from_objc, body_date_bridge_from_objc);

// --- Foundation.Data (re-exported from `data_overlay` with exact Darwin `_Representation`) ---

pub use crate::data_overlay::{
    swift_data_bridge_from_objc, swift_data_bridge_to_objc, swift_data_count,
    swift_data_init_empty, SwiftData, SwiftDataStorage,
};

// --- Foundation.UUID (16-byte raw RFC 4122 UUID) ---

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SwiftUUID {
    pub bytes: [u8; 16],
}

impl SwiftUUID {
    pub fn format_canonical(self) -> String {
        let b = self.bytes;
        format!(
            "{:02X}{:02X}{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}",
            b[0], b[1], b[2], b[3],
            b[4], b[5],
            b[6], b[7],
            b[8], b[9],
            b[10], b[11], b[12], b[13], b[14], b[15]
        )
    }

    pub fn parse_canonical(s: &str) -> Option<Self> {
        let b = s.as_bytes();
        if b.len() == 36 && b[8] == b'-' && b[13] == b'-' && b[18] == b'-' && b[23] == b'-' {
            let mut bytes = [0u8; 16];
            let mut bi = 0usize;
            let mut i = 0usize;
            while i < 36 {
                if b[i] == b'-' {
                    i += 1;
                    continue;
                }
                bytes[bi] = u8::from_str_radix(std::str::from_utf8(&b[i..i + 2]).ok()?, 16).ok()?;
                bi += 1;
                i += 2;
            }
            return Some(Self { bytes });
        }
        None
    }
}

pub extern "C" fn swift_uuid_init() -> SwiftUUID {
    let mut bytes = [0u8; 16];
    swift_stdlib_random(bytes.as_mut_ptr() as *mut c_void, 16);
    bytes[6] = (bytes[6] & 0x0f) | 0x40; // RFC 4122 version 4
    bytes[8] = (bytes[8] & 0x3f) | 0x80; // RFC 4122 variant 1
    SwiftUUID { bytes }
}

pub extern "C" fn swift_uuid_string(u: SwiftUUID) -> SwiftString {
    let formatted = u.format_canonical();
    SwiftString::from_bytes(formatted.as_bytes())
}

pub extern "C" fn swift_uuid_eq(lhs: SwiftUUID, rhs: SwiftUUID) -> bool {
    lhs.bytes == rhs.bytes
}

#[cfg(target_arch = "x86_64")]
extern "C" fn body_uuid_init(f: &mut SwiftFrame) {
    let u = swift_uuid_init();
    let dst = f.indirect as usize;
    if (0x1000..0x0000_8000_0000_0000).contains(&dst) {
        unsafe {
            std::ptr::copy_nonoverlapping(u.bytes.as_ptr(), dst as *mut u8, 16);
        }
    }
    let lo = u64::from_ne_bytes([
        u.bytes[0], u.bytes[1], u.bytes[2], u.bytes[3],
        u.bytes[4], u.bytes[5], u.bytes[6], u.bytes[7],
    ]);
    let hi = u64::from_ne_bytes([
        u.bytes[8], u.bytes[9], u.bytes[10], u.bytes[11],
        u.bytes[12], u.bytes[13], u.bytes[14], u.bytes[15],
    ]);
    f.ret2(lo, hi);
}

#[cfg(target_arch = "x86_64")]
extern "C" fn body_uuid_string(f: &mut SwiftFrame) {
    let mut bytes = [0u8; 16];
    let self_ptr = f.self_ as usize;
    if (0x1000..0x0000_8000_0000_0000).contains(&self_ptr) {
        unsafe {
            std::ptr::copy_nonoverlapping(self_ptr as *const u8, bytes.as_mut_ptr(), 16);
        }
    } else {
        bytes[0..8].copy_from_slice(&f.arg(0).to_ne_bytes());
        bytes[8..16].copy_from_slice(&f.arg(1).to_ne_bytes());
    }
    let s = swift_uuid_string(SwiftUUID { bytes });
    f.ret2(s.count_and_flags, s.object);
}

#[cfg(target_arch = "x86_64")]
extern "C" fn body_uuid_eq(f: &mut SwiftFrame) {
    let p0 = f.arg(0) as usize;
    let p1 = f.arg(1) as usize;
    let eq = if (0x1000..0x0000_8000_0000_0000).contains(&p0)
        && (0x1000..0x0000_8000_0000_0000).contains(&p1)
    {
        let mut a = [0u8; 16];
        let mut b = [0u8; 16];
        unsafe {
            std::ptr::copy_nonoverlapping(p0 as *const u8, a.as_mut_ptr(), 16);
            std::ptr::copy_nonoverlapping(p1 as *const u8, b.as_mut_ptr(), 16);
        }
        a == b
    } else {
        p0 == p1
    };
    f.ret1(eq as u64);
}

#[cfg(target_arch = "x86_64")]
extern "C" fn body_uuid_init_bytes(f: &mut SwiftFrame) {
    let mut bytes = [0u8; 16];
    for (i, b) in bytes.iter_mut().enumerate() {
        *b = f.arg(i) as u8;
    }
    let dst = f.indirect as usize;
    if (0x1000..0x0000_8000_0000_0000).contains(&dst) {
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), dst as *mut u8, 16);
        }
    }
    let lo = u64::from_ne_bytes([bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7]]);
    let hi = u64::from_ne_bytes([bytes[8], bytes[9], bytes[10], bytes[11], bytes[12], bytes[13], bytes[14], bytes[15]]);
    f.ret2(lo, hi);
}

#[cfg(target_arch = "x86_64")]
extern "C" fn body_uuid_init_string(f: &mut SwiftFrame) {
    let s = SwiftString {
        count_and_flags: f.arg(0),
        object: f.arg(1),
    }
    .to_utf8_string();
    let dst = f.indirect as usize;
    let uuid_meta = foundation_types().t_uuid.meta as u64;
    if let Some(u) = SwiftUUID::parse_canonical(&s) {
        if (0x1000..0x0000_8000_0000_0000).contains(&dst) {
            unsafe {
                std::ptr::copy_nonoverlapping(u.bytes.as_ptr(), dst as *mut u8, 16);
            }
            crate::rt::store_nil(uuid_meta, dst as u64, false);
        }
    } else if (0x1000..0x0000_8000_0000_0000).contains(&dst) {
        crate::rt::store_nil(uuid_meta, dst as u64, true);
    }
}

#[cfg(target_arch = "x86_64")]
extern "C" fn body_uuid_bridge_to_objc(f: &mut SwiftFrame) {
    init_foundation_classes();
    let mut bytes = [0u8; 16];
    let self_ptr = f.self_ as usize;
    if (0x1000..0x0000_8000_0000_0000).contains(&self_ptr) {
        unsafe {
            std::ptr::copy_nonoverlapping(self_ptr as *const u8, bytes.as_mut_ptr(), 16);
        }
    }
    let cls = objc_getClass(c"NSUUID".as_ptr());
    let alloc = objc_msgSend(cls as *mut c_void, intern_sel("alloc"), 0, 0, 0, 0);
    let nsuuid = objc_msgSend(alloc, intern_sel("initWithUUIDBytes:"), bytes.as_ptr() as usize, 0, 0, 0);
    f.ret1(nsuuid as u64);
}

#[cfg(target_arch = "x86_64")]
extern "C" fn body_uuid_bridge_from_objc(f: &mut SwiftFrame) {
    init_foundation_classes();
    let obj = f.arg(0) as *mut c_void;
    let bytes = if !obj.is_null() {
        let ns_str = objc_msgSend(obj, intern_sel("UUIDString"), 0, 0, 0, 0);
        obuntu_abi_foundation::strings::nsstring_to_string(ns_str)
            .and_then(|s| SwiftUUID::parse_canonical(&s))
            .map(|u| u.bytes)
            .unwrap_or([0u8; 16])
    } else {
        [0u8; 16]
    };
    if f.indirect >= 0x1000 {
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), f.indirect as *mut u8, 16) };
    }
}

#[cfg(target_arch = "x86_64")]
extern "C" fn body_date_advanced(f: &mut SwiftFrame) {
    let base = if f.self_ >= 0x1000 { f64::from_bits(crate::rt::rd64(f.self_)) } else { 0.0 };
    let out = base + f.f64_arg(0);
    if f.indirect >= 0x1000 {
        crate::rt::wr64(f.indirect, out.to_bits());
    } else {
        f.ret_f64(&[out]);
    }
}

#[cfg(target_arch = "x86_64")]
extern "C" fn body_date_distance(f: &mut SwiftFrame) {
    let a = if f.self_ >= 0x1000 { f64::from_bits(crate::rt::rd64(f.self_)) } else { 0.0 };
    let b = if f.arg(0) >= 0x1000 { f64::from_bits(crate::rt::rd64(f.arg(0))) } else { 0.0 };
    f.ret_f64(&[b - a]);
}

#[cfg(target_arch = "x86_64")]
extern "C" fn body_date_description(f: &mut SwiftFrame) {
    let secs = if f.self_ >= 0x1000 { f64::from_bits(crate::rt::rd64(f.self_)) } else { 0.0 };
    let text = format!("{:.0}", secs + APPLE_REF_EPOCH_OFFSET);
    let sw = SwiftString::from_bytes(text.as_bytes());
    f.ret2(sw.count_and_flags, sw.object);
}

#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_uuid_init, body_uuid_init);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_uuid_init_bytes, body_uuid_init_bytes);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_uuid_init_string, body_uuid_init_string);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_uuid_string, body_uuid_string);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_uuid_eq, body_uuid_eq);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_uuid_bridge_to_objc, body_uuid_bridge_to_objc);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_uuid_bridge_from_objc, body_uuid_bridge_from_objc);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_date_advanced, body_date_advanced);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_date_distance, body_date_distance);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_date_description, body_date_description);

pub extern "C" fn swift_objc_wrapper_identity(obj: *mut c_void) -> *mut c_void {
    if !obj.is_null() && is_objc_instance(obj) {
        objc_retain(obj);
    }
    obj
}

pub extern "C" fn swift_json_decoder_init() -> *mut SwiftHeapObject {
    swift_allocObject(foundation_types().t_json_decoder.meta, 32, 15)
}

pub extern "C" fn swift_json_encoder_init() -> *mut SwiftHeapObject {
    swift_allocObject(foundation_types().t_json_encoder.meta, 32, 15)
}

pub extern "C" fn swift_plist_decoder_init() -> *mut SwiftHeapObject {
    swift_allocObject(foundation_types().t_plist_decoder.meta, 32, 15)
}

/// Exact 20-byte Darwin `Foundation.Decimal` / `NSDecimal` layout.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SwiftDecimal {
    pub exponent: i8,
    pub length_and_flags: u8,
    pub reserved: u16,
    pub mantissa: [u16; 8],
}

impl SwiftDecimal {
    pub fn from_i64(v: i64) -> Self {
        if v == 0 {
            return Self::default();
        }
        let neg = v < 0;
        let mag = v.unsigned_abs();
        let limbs = [
            (mag & 0xffff) as u16,
            ((mag >> 16) & 0xffff) as u16,
            ((mag >> 32) & 0xffff) as u16,
            ((mag >> 48) & 0xffff) as u16,
            0, 0, 0, 0,
        ];
        let len = if limbs[3] != 0 { 4u8 } else if limbs[2] != 0 { 3 } else if limbs[1] != 0 { 2 } else { 1 };
        Self {
            exponent: 0,
            length_and_flags: len | if neg { 0x10 } else { 0 } | 0x20,
            reserved: 0,
            mantissa: limbs,
        }
    }

    pub fn from_f64(v: f64) -> Self {
        if !v.is_finite() || v == 0.0 {
            return Self::default();
        }
        let neg = v.is_sign_negative();
        let mut mag = v.abs();
        let mut exp: i32 = 0;
        while mag != mag.trunc() && exp > -15 && mag < 1e15 {
            mag *= 10.0;
            exp -= 1;
        }
        while mag >= 1e18 && exp < 127 {
            mag = (mag / 10.0).round();
            exp += 1;
        }
        let int_mag = mag.round() as u64;
        if int_mag == 0 {
            return Self::default();
        }
        let mut d = Self::from_i64(int_mag as i64);
        d.exponent = exp.clamp(-128, 127) as i8;
        if neg {
            d.length_and_flags |= 0x10;
        }
        d
    }

    pub fn to_words(self) -> (u64, u64, u64) {
        let bytes: [u8; 20] = unsafe { std::mem::transmute(self) };
        let w0 = u64::from_le_bytes(bytes[0..8].try_into().unwrap());
        let w1 = u64::from_le_bytes(bytes[8..16].try_into().unwrap());
        let w2 = u32::from_le_bytes(bytes[16..20].try_into().unwrap()) as u64;
        (w0, w1, w2)
    }

    pub fn from_words(w0: u64, w1: u64, w2: u64) -> Self {
        let mut bytes = [0u8; 20];
        bytes[0..8].copy_from_slice(&w0.to_le_bytes());
        bytes[8..16].copy_from_slice(&w1.to_le_bytes());
        bytes[16..20].copy_from_slice(&(w2 as u32).to_le_bytes());
        unsafe { std::mem::transmute(bytes) }
    }

    pub fn to_f64(self) -> f64 {
        let len = (self.length_and_flags & 0x0f) as usize;
        let negative = (self.length_and_flags & 0x10) != 0;
        let mut val = 0.0f64;
        let mut mult = 1.0f64;
        for i in 0..len.min(8) {
            val += (self.mantissa[i] as f64) * mult;
            mult *= 65536.0;
        }
        val *= 10.0f64.powi(self.exponent as i32);
        if negative { -val } else { val }
    }

    pub fn from_decimal_str(raw: &str) -> Option<Self> {
        let s = raw.trim();
        if s.is_empty() {
            return None;
        }
        let (neg, rest) = if let Some(r) = s.strip_prefix('-') {
            (true, r)
        } else if let Some(r) = s.strip_prefix('+') {
            (false, r)
        } else {
            (false, s)
        };
        let (mant_str, exp_part) = match rest.find(['e', 'E']) {
            Some(i) => (&rest[..i], rest[i + 1..].parse::<i32>().ok()?),
            None => (rest, 0i32),
        };
        let mut digits = String::with_capacity(mant_str.len());
        let mut frac = 0i32;
        let mut seen_dot = false;
        for ch in mant_str.chars() {
            if ch == '.' {
                if seen_dot {
                    return None;
                }
                seen_dot = true;
            } else if ch.is_ascii_digit() {
                digits.push(ch);
                if seen_dot {
                    frac += 1;
                }
            } else {
                return None;
            }
        }
        if digits.is_empty() {
            return None;
        }
        let mut exp = exp_part - frac;
        while digits.len() > 1 && digits.ends_with('0') {
            digits.pop();
            exp += 1;
        }
        let trimmed = digits.trim_start_matches('0');
        if trimmed.is_empty() {
            return Some(Self::default());
        }
        let mut val: u128 = 0;
        for b in trimmed.bytes() {
            let d = (b - b'0') as u128;
            if let Some(next) = val.checked_mul(10).and_then(|x| x.checked_add(d)) {
                val = next;
            } else {
                exp += 1;
            }
        }
        let mut mantissa = [0u16; 8];
        let mut len = 0u8;
        let mut tmp = val;
        while tmp > 0 && (len as usize) < 8 {
            mantissa[len as usize] = (tmp & 0xffff) as u16;
            tmp >>= 16;
            len += 1;
        }
        let length_and_flags = (len & 0x0f) | if neg { 0x10 } else { 0 };
        Some(Self {
            exponent: exp.clamp(i8::MIN as i32, i8::MAX as i32) as i8,
            length_and_flags,
            reserved: 0,
            mantissa,
        })
    }
}

#[cfg(target_arch = "x86_64")]
extern "C" fn body_decimal_init_double(f: &mut crate::swiftcc::SwiftFrame) {
    let v = f64::from_bits(f.xmm[0]);
    let d = SwiftDecimal::from_f64(v);
    if f.indirect >= 0x1000 {
        unsafe { *(f.indirect as *mut SwiftDecimal) = d };
    }
}

#[cfg(target_arch = "x86_64")]
extern "C" fn body_decimal_init_string(f: &mut crate::swiftcc::SwiftFrame) {
    let s = SwiftString { count_and_flags: f.arg(0), object: f.arg(1) }.to_utf8_string();
    if f.indirect >= 0x1000 {
        match SwiftDecimal::from_decimal_str(&s) {
            Some(d) => unsafe {
                *(f.indirect as *mut SwiftDecimal) = d;
                *((f.indirect + 20) as *mut u8) = 0;
            },
            None => unsafe {
                std::ptr::write_bytes(f.indirect as *mut u8, 0, 20);
                *((f.indirect + 20) as *mut u8) = 1;
            },
        }
    }
}

#[cfg(target_arch = "x86_64")]
extern "C" fn body_decimal_eq(f: &mut crate::swiftcc::SwiftFrame) {
    let a = if f.arg(0) >= 0x1000 { unsafe { *(f.arg(0) as *const SwiftDecimal) }.to_f64() } else { 0.0 };
    let b = if f.arg(1) >= 0x1000 { unsafe { *(f.arg(1) as *const SwiftDecimal) }.to_f64() } else { 0.0 };
    f.ret1((a == b) as u64);
}

#[cfg(target_arch = "x86_64")]
extern "C" fn body_decimal_hash_into(f: &mut crate::swiftcc::SwiftFrame) {
    let v = if f.self_ >= 0x1000 { unsafe { *(f.self_ as *const SwiftDecimal) }.to_f64() } else { 0.0 };
    let bits = if v == 0.0 { 0u64 } else { v.to_bits() };
    let hasher = f.arg(0) as *mut crate::hasher::SwiftHasher;
    if !hasher.is_null() {
        unsafe { (*hasher).u64(bits) };
    }
}

#[cfg(target_arch = "x86_64")]
extern "C" fn body_decimal_description(f: &mut crate::swiftcc::SwiftFrame) {
    let v = if f.self_ >= 0x1000 { unsafe { *(f.self_ as *const SwiftDecimal) }.to_f64() } else { 0.0 };
    let sw = SwiftString::from_bytes(format!("{v}").as_bytes());
    f.ret2(sw.count_and_flags, sw.object);
}

#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_decimal_init_double, body_decimal_init_double);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_decimal_init_string, body_decimal_init_string);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_decimal_eq, body_decimal_eq);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_decimal_hash_into, body_decimal_hash_into);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_decimal_description, body_decimal_description);

#[cfg(target_arch = "x86_64")]
extern "C" fn body_decimal_bridge_to_objc(f: &mut crate::swiftcc::SwiftFrame) {
    init_foundation_classes();
    let words = [f.arg(0), f.arg(1), f.arg(2)];
    let dec = unsafe { *(words.as_ptr() as *const SwiftDecimal) };
    f.ret1(nsnumber_double(dec.to_f64()) as u64);
}

#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_decimal_bridge_to_objc, body_decimal_bridge_to_objc);
extern "C" fn body_decimal_from_int(f: &mut crate::swiftcc::SwiftFrame) {
    let (w0, w1, w2) = SwiftDecimal::from_i64(f.arg(0) as i64).to_words();
    f.ret4(w0, w1, w2, 0);
}
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_decimal_from_int, body_decimal_from_int);

#[cfg(target_arch = "x86_64")]
extern "C" fn body_decimal_mul(f: &mut crate::swiftcc::SwiftFrame) {
    let a = SwiftDecimal::from_words(f.arg(0), f.arg(1), f.arg(2)).to_f64();
    let b = SwiftDecimal::from_words(f.arg(3), f.arg(4), f.arg(5)).to_f64();
    let (w0, w1, w2) = SwiftDecimal::from_f64(a * b).to_words();
    f.ret4(w0, w1, w2, 0);
}
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_decimal_mul, body_decimal_mul);

#[cfg(target_arch = "x86_64")]
extern "C" fn body_decimal_pow(f: &mut crate::swiftcc::SwiftFrame) {
    let base = SwiftDecimal::from_words(f.arg(0), f.arg(1), f.arg(2)).to_f64();
    let exp = f.arg(3) as i32;
    let (w0, w1, w2) = SwiftDecimal::from_f64(base.powi(exp)).to_words();
    f.ret4(w0, w1, w2, 0);
}
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_decimal_pow, body_decimal_pow);

#[cfg(target_arch = "x86_64")]
extern "C" fn body_decimal_desc(f: &mut crate::swiftcc::SwiftFrame) {
    let v = if f.self_ >= 0x1000 {
        unsafe { (*(f.self_ as *const SwiftDecimal)).to_f64() }
    } else {
        0.0
    };
    let s = if v.fract() == 0.0 && v.abs() < 1e15 {
        format!("{}", v as i64)
    } else {
        format!("{v}")
    };
    let sw = SwiftString::from_bytes(s.as_bytes());
    f.ret2(sw.count_and_flags, sw.object);
}
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_decimal_desc, body_decimal_desc);

#[cfg(target_arch = "x86_64")]
extern "C" fn body_decimal_from_str(f: &mut crate::swiftcc::SwiftFrame) {
    let s = SwiftString { count_and_flags: f.arg(0), object: f.arg(1) }.to_utf8_string();
    if let Ok(v) = s.trim().parse::<f64>() {
        let (w0, w1, w2) = SwiftDecimal::from_f64(v).to_words();
        f.ret4(w0, w1, w2, 0);
    } else {
        // Optional<Decimal>.none: spare bit / extra tag word 3 = 1
        f.ret4(0, 0, 0, 1);
    }
}
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_decimal_from_str, body_decimal_from_str);

#[cfg(target_arch = "x86_64")]
extern "C" fn body_cferror_domain(f: &mut crate::swiftcc::SwiftFrame) {
    let obj = if f.self_ >= 0x1000 { unsafe { *(f.self_ as *const u64) } } else { 0 };
    let dom = if obj >= 0x1000 && is_objc_instance(obj as *const c_void) {
        let sel = intern_sel("domain");
        let s = objc_msgSend(obj as *mut c_void, sel, 0, 0, 0, 0);
        nsstring_to_string(s).unwrap_or_else(|| "NSCocoaErrorDomain".to_owned())
    } else {
        "NSCocoaErrorDomain".to_owned()
    };
    let sw = SwiftString::from_bytes(dom.as_bytes());
    f.ret2(sw.count_and_flags, sw.object);
}
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_cferror_domain, body_cferror_domain);

#[cfg(target_arch = "x86_64")]
extern "C" fn body_cferror_code(f: &mut crate::swiftcc::SwiftFrame) {
    let obj = if f.self_ >= 0x1000 { unsafe { *(f.self_ as *const u64) } } else { 0 };
    let code = if obj >= 0x1000 && is_objc_instance(obj as *const c_void) {
        let sel = intern_sel("code");
        objc_msgSend(obj as *mut c_void, sel, 0, 0, 0, 0) as isize
    } else {
        0
    };
    f.ret1(code as u64);
}
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_cferror_code, body_cferror_code);

#[cfg(target_arch = "x86_64")]
extern "C" fn body_cferror_userinfo(f: &mut crate::swiftcc::SwiftFrame) {
    let obj = if f.self_ >= 0x1000 { unsafe { *(f.self_ as *const u64) } } else { 0 };
    let info = if obj >= 0x1000 && is_objc_instance(obj as *const c_void) {
        let sel = intern_sel("userInfo");
        let d = objc_msgSend(obj as *mut c_void, sel, 0, 0, 0, 0);
        if !d.is_null() {
            obuntu_abi_objc::runtime::objc_retain(d);
        }
        d as u64
    } else {
        0
    };
    f.ret1(info);
}
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_cferror_userinfo, body_cferror_userinfo);

#[cfg(target_arch = "x86_64")]
extern "C" fn body_cferror_embedded(f: &mut crate::swiftcc::SwiftFrame) {
    let obj = if f.self_ >= 0x1000 { unsafe { *(f.self_ as *const u64) } } else { 0 };
    if obj >= 0x1000 && is_objc_instance(obj as *const c_void) {
        obuntu_abi_objc::runtime::objc_retain(obj as *mut c_void);
        f.ret1(obj);
    } else {
        f.ret1(0);
    }
}
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_cferror_embedded, body_cferror_embedded);

#[cfg(target_arch = "x86_64")]
extern "C" fn body_get_error_default_userinfo(f: &mut crate::swiftcc::SwiftFrame) {
    f.ret1(0);
}
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_get_error_default_userinfo, body_get_error_default_userinfo);

#[cfg(target_arch = "x86_64")]
extern "C" fn body_nsobject_eq(f: &mut crate::swiftcc::SwiftFrame) {
    let a = if f.arg(0) >= 0x1000 { unsafe { *(f.arg(0) as *const u64) } } else { 0 };
    let b = if f.arg(1) >= 0x1000 { unsafe { *(f.arg(1) as *const u64) } } else { 0 };
    f.ret1((a == b) as u64);
}
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_fnd_nsobject_eq, body_nsobject_eq);

#[cfg(target_arch = "x86_64")]
extern "C" fn body_nsobject_hash_val(f: &mut crate::swiftcc::SwiftFrame) {
    let a = if f.self_ >= 0x1000 { unsafe { *(f.self_ as *const u64) } } else { 0 };
    f.ret1(a);
}
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_nsobject_hash_val, body_nsobject_hash_val);

#[cfg(target_arch = "x86_64")]
extern "C" fn body_nsobject_hash_into(f: &mut crate::swiftcc::SwiftFrame) {
    let a = if f.self_ >= 0x1000 { unsafe { *(f.self_ as *const u64) } } else { 0 };
    if f.arg(0) >= 0x1000 {
        crate::hasher::hasher_mix_u64(f.arg(0) as *mut crate::hasher::SwiftHasher, a);
    }
}
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_fnd_nsobject_hash_into, body_nsobject_hash_into);

#[cfg(target_arch = "x86_64")]
extern "C" fn body_cocoa_error_code_eq(f: &mut crate::swiftcc::SwiftFrame) {
    let a = if f.arg(0) >= 0x1000 { unsafe { *(f.arg(0) as *const i64) } } else { 0 };
    let b = if f.arg(1) >= 0x1000 { unsafe { *(f.arg(1) as *const i64) } } else { 0 };
    f.ret1((a == b) as u64);
}
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_cocoa_error_code_eq, body_cocoa_error_code_eq);

#[cfg(target_arch = "x86_64")]
extern "C" fn body_cocoa_error_code_raw(f: &mut crate::swiftcc::SwiftFrame) {
    f.ret1(f.self_);
}
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_cocoa_error_code_raw, body_cocoa_error_code_raw);

#[cfg(target_arch = "x86_64")]
extern "C" fn body_cocoa_error_ns(f: &mut crate::swiftcc::SwiftFrame) {
    let ns = if f.self_ >= 0x1000 { unsafe { *(f.self_ as *const u64) } } else { 0 };
    if ns >= 0x1000 {
        obuntu_abi_objc::runtime::objc_retain(ns as *mut c_void);
    }
    f.ret1(ns);
}
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_cocoa_error_ns, body_cocoa_error_ns);

#[cfg(target_arch = "x86_64")]
extern "C" fn body_cocoa_error_make(f: &mut crate::swiftcc::SwiftFrame) {
    let code = f.arg(0) as isize;
    let ns = obuntu_abi_foundation::extras::nserror_new("NSCocoaErrorDomain", code, "Cocoa error");
    f.ret1(ns as u64);
}
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_fo_cocoa_error_make, body_cocoa_error_make);

macro_rules! cocoa_code_getter {
    ($fn_name:ident, $code:expr) => {
        pub extern "C" fn $fn_name() -> i64 {
            $code
        }
    };
}
cocoa_code_getter!(ce_file_no_such_file, 4);
cocoa_code_getter!(ce_file_read_no_such_file, 260);
cocoa_code_getter!(ce_file_read_corrupt_file, 259);
cocoa_code_getter!(ce_file_read_unsupported_scheme, 262);
cocoa_code_getter!(ce_file_read_unknown_encoding, 264);
cocoa_code_getter!(ce_file_read_inapplicable_encoding, 261);
cocoa_code_getter!(ce_file_write_unknown, 512);
cocoa_code_getter!(ce_file_write_file_exists, 516);
cocoa_code_getter!(ce_user_cancelled, 3072);
cocoa_code_getter!(ce_plist_read_corrupt, 3840);
cocoa_code_getter!(ce_coder_read_corrupt, 4864);

pub extern "C" fn swift_decimal_bridge_to_objc(dec: *const SwiftDecimal) -> *mut c_void {
    init_foundation_classes();
    let v = if dec.is_null() {
        0.0
    } else {
        unsafe { (*dec).to_f64() }
    };
    nsnumber_double(v)
}

pub extern "C" fn swift_notification_name_init(raw: SwiftString) -> SwiftString {
    raw
}

extern "C" fn body_notification_init(f: &mut crate::swiftcc::SwiftFrame) {
    init_foundation_classes();
    let name_ns = f.arg(0) as *mut c_void;
    let obj_any_ptr = f.arg(1) as usize;
    let user_info_storage = f.arg(2) as usize;

    let obj_ns = if obj_any_ptr >= 0x1000 && obj_any_ptr < 0x0000_8000_0000_0000 && (obj_any_ptr & 7) == 0 {
        let meta = unsafe { *((obj_any_ptr + 24) as *const *const c_void) };
        if !meta.is_null() {
            crate::bridge_values::bridge_value_at(obj_any_ptr as *const c_void, meta)
        } else {
            std::ptr::null_mut()
        }
    } else {
        std::ptr::null_mut()
    };

    let user_info_ns = if user_info_storage >= 0x1000 && user_info_storage < 0x0000_8000_0000_0000 {
        crate::bridge_values::bridge_dict_storage(
            user_info_storage as *const c_void,
            crate::any_hashable::any_hashable_type() as *const c_void,
            crate::stdlib::stdlib_types().t_any.meta,
        )
    } else {
        std::ptr::null_mut()
    };

    let cls = objc_getClass(c"NSNotification".as_ptr()) as *mut c_void;
    let ns_notif = objc_msgSend(
        cls,
        intern_sel("notificationWithName:object:userInfo:"),
        name_ns as usize,
        obj_ns as usize,
        user_info_ns as usize,
        0,
    );
    if !ns_notif.is_null() {
        objc_retain(ns_notif);
    }
    let dst = f.indirect as usize;
    if dst >= 0x1000 && dst < 0x0000_8000_0000_0000 && (dst & 7) == 0 {
        unsafe {
            *(dst as *mut usize) = ns_notif as usize;
            *((dst + 8) as *mut usize) = 0;
            *((dst + 16) as *mut usize) = 0;
        }
    }
    f.ret1(ns_notif as u64);
}
crate::swift_entry!(obuntu_aot_notification_init, body_notification_init);

extern "C" fn body_notification_bridge_to_objc(f: &mut crate::swiftcc::SwiftFrame) {
    init_foundation_classes();
    let notif = extract_nsnotification(f.self_ as usize);
    f.ret1(swift_notification_bridge_to_objc(notif) as u64);
}
crate::swift_entry!(obuntu_aot_notification_bridge_to_objc, body_notification_bridge_to_objc);

fn extract_nsnotification(self_ptr: usize) -> *mut c_void {
    if self_ptr >= 0x1000 && self_ptr < 0x0000_8000_0000_0000 && (self_ptr & 7) == 0 {
        if is_objc_instance(self_ptr as *const c_void) {
            return self_ptr as *mut c_void;
        }
        let w0 = unsafe { *(self_ptr as *const usize) };
        if w0 >= 0x1000 && w0 < 0x0000_8000_0000_0000 && is_objc_instance(w0 as *const c_void) {
            return w0 as *mut c_void;
        }
    }
    std::ptr::null_mut()
}

// `Notification.name: Notification.Name` -> SwiftString (NSNotificationName is bridged String)
extern "C" fn body_notification_name(f: &mut SwiftFrame) {
    init_foundation_classes();
    let notif = extract_nsnotification(f.self_ as usize);
    let s = if !notif.is_null() {
        let name = objc_msgSend(notif, intern_sel("name"), 0, 0, 0, 0);
        nsstring_to_string(name).unwrap_or_default()
    } else {
        String::new()
    };
    let sw = SwiftString::from_bytes(s.as_bytes());
    f.ret2(sw.count_and_flags, sw.object);
}
crate::swift_entry!(obuntu_aot_notification_name, body_notification_name);

// `Notification.object: Any?` -> indirect Optional<Any> (32 bytes)
extern "C" fn body_notification_object(f: &mut SwiftFrame) {
    init_foundation_classes();
    let notif = extract_nsnotification(f.self_ as usize);
    let obj = if !notif.is_null() {
        objc_msgSend(notif, intern_sel("object"), 0, 0, 0, 0)
    } else {
        std::ptr::null_mut()
    };
    let dst = f.indirect;
    let any_ty = crate::stdlib::stdlib_types().t_any.meta as u64;
    if dst >= 0x1000 {
        if !obj.is_null() {
            objc_retain(obj);
            crate::rt::wr64(dst, obj as u64);
            crate::rt::wr64(dst + 8, 0);
            crate::rt::wr64(dst + 16, 0);
            crate::rt::wr64(dst + 24, crate::stdlib::stdlib_types().t_any_object_meta as u64);
            crate::rt::store_nil(any_ty, dst, false);
        } else {
            crate::rt::store_nil(any_ty, dst, true);
        }
    }
}
crate::swift_entry!(obuntu_aot_notification_object, body_notification_object);

// `Notification.userInfo: [AnyHashable: Any]?` -> direct nullable Dictionary storage pointer
extern "C" fn body_notification_userinfo(f: &mut SwiftFrame) {
    init_foundation_classes();
    let notif = extract_nsnotification(f.self_ as usize);
    let dict = if !notif.is_null() {
        objc_msgSend(notif, intern_sel("userInfo"), 0, 0, 0, 0)
    } else {
        std::ptr::null_mut()
    };
    let storage = if !dict.is_null() {
        crate::from_objc::nsdict_to_swift_any_hashable(dict as u64)
    } else {
        0
    };
    f.ret1(storage);
}
crate::swift_entry!(obuntu_aot_notification_userinfo, body_notification_userinfo);

// `URLResourceValues.allValues: [URLResourceKey: Any]`
extern "C" fn body_url_rv_all_values(f: &mut SwiftFrame) {
    f.ret1(crate::stdlib::empty_dictionary_singleton_ptr() as u64);
}
crate::swift_entry!(obuntu_aot_url_rv_all_values, body_url_rv_all_values);

// `NSNumber.init(integerLiteral: Int)` / `init(floatLiteral: Double)` / `NSString.init(stringLiteral: StaticString)`
extern "C" fn body_nsnumber_int_lit(f: &mut SwiftFrame) {
    init_foundation_classes();
    let v = f.arg(0) as i64;
    let obj = obuntu_abi_foundation::values::nsnumber_int(v);
    f.ret1(obj as u64);
}
crate::swift_entry!(obuntu_aot_nsnumber_int_lit, body_nsnumber_int_lit);

extern "C" fn swift_nsnumber_float_lit(v: f64) -> *mut c_void {
    init_foundation_classes();
    nsnumber_double(v)
}

extern "C" fn body_nsstring_static_lit(f: &mut SwiftFrame) {
    init_foundation_classes();
    let ptr = f.arg(0) as *const u8;
    let len = f.arg(1) as usize;
    let s = if !ptr.is_null() && len > 0 {
        std::str::from_utf8(unsafe { std::slice::from_raw_parts(ptr, len) }).unwrap_or("")
    } else {
        ""
    };
    f.ret1(nsstring_from_str(s) as u64);
}
crate::swift_entry!(obuntu_aot_nsstring_static_lit, body_nsstring_static_lit);

// `_NSRange.init(_:in:)` (converts Range<String.Index> in StringProtocol to NSRange {location, length})
extern "C" fn body_nsrange_from_str_range(f: &mut SwiftFrame) {
    let range_ptr = f.arg(0);
    let str_ptr = f.arg(1);
    let s = if str_ptr >= 0x1000 {
        crate::string_overlay::read_str_proto(str_ptr)
    } else {
        String::new()
    };
    let (start_b, end_b) = if range_ptr >= 0x1000 {
        ((crate::rt::rd64(range_ptr) >> 16) as usize, (crate::rt::rd64(range_ptr + 8) >> 16) as usize)
    } else {
        (0, 0)
    };
    let sb = start_b.min(s.len());
    let eb = end_b.min(s.len()).max(sb);
    let loc = s[..sb].encode_utf16().count() as u64;
    let len = s[sb..eb].encode_utf16().count() as u64;
    f.ret2(loc, len);
}
crate::swift_entry!(obuntu_aot_nsrange_from_str_range, body_nsrange_from_str_range);

// `ContiguousBytes.withUnsafeBytes<R>(_ body: (UnsafeRawBufferPointer) throws -> R) throws -> R` (`FTj`)
extern "C" fn body_contiguous_bytes_with_unsafe(f: &mut SwiftFrame) {
    let fn_ptr = f.arg(0);
    let ctx_ptr = f.arg(1);
    let self_ty = f.arg(3);
    let bytes: Vec<u8> = if f.self_ >= 0x1000 && self_ty == foundation_types().t_data.meta as u64 {
        SwiftData { w0: crate::rt::rd64(f.self_), w1: crate::rt::rd64(f.self_ + 8) }.to_vec()
    } else if f.self_ >= 0x1000 {
        let storage = crate::rt::rd64(f.self_);
        if storage >= 0x1000 {
            let count = crate::rt::rd64(storage + 16) as usize;
            unsafe { std::slice::from_raw_parts((storage + 32) as *const u8, count) }.to_vec()
        } else {
            Vec::new()
        }
    } else {
        Vec::new()
    };
    let ptr = if bytes.is_empty() { 0u64 } else { bytes.as_ptr() as u64 };
    let res = crate::rt::call(fn_ptr, ctx_ptr, f.indirect, &[ptr, bytes.len() as u64]);
    f.error = res.error;
}
crate::swift_entry!(obuntu_aot_contiguous_bytes_with_unsafe, body_contiguous_bytes_with_unsafe);

// `Darwin.open(_ path: UnsafePointer<CChar>, _ oflag: Int32) -> Int32`
extern "C" fn swift_darwin_open(path: *const std::ffi::c_char, oflag: i32) -> i32 {
    unsafe extern "C" {
        fn open(path: *const std::ffi::c_char, oflag: i32, ...) -> i32;
    }
    if path.is_null() {
        return -1;
    }
    unsafe { open(path, oflag, 0o644) }
}

pub extern "C" fn swift_notification_bridge_to_objc(notif: *mut c_void) -> *mut c_void {
    init_foundation_classes();
    if !notif.is_null() && is_objc_instance(notif) {
        objc_retain(notif);
        return notif;
    }
    let cls_name = CString::new("NSNotification").unwrap();
    let cls = objc_getClass(cls_name.as_ptr()) as *mut c_void;
    objc_msgSend(
        cls,
        intern_sel("notificationWithName:object:"),
        nsstring_from_str("Notification") as usize,
        0,
        0,
        0,
    )
}

#[cfg(target_arch = "x86_64")]
extern "C" fn body_notification_bridge_from_objc(f: &mut crate::swiftcc::SwiftFrame) {
    let obj = f.arg(0) as *mut c_void;
    if !obj.is_null() && is_objc_instance(obj) {
        objc_retain(obj);
    }
    if f.indirect >= 0x1000 {
        unsafe {
            *(f.indirect as *mut u64) = obj as u64;
            *((f.indirect + 8) as *mut u64) = 0;
            *((f.indirect + 16) as *mut u64) = 0;
        }
    }
    f.ret1(obj as u64);
}

#[cfg(target_arch = "x86_64")]
extern "C" fn body_notif_object(f: &mut crate::swiftcc::SwiftFrame) {
    if f.indirect < 0x1000 {
        return;
    }
    unsafe { std::ptr::write_bytes(f.indirect as *mut u8, 0, 32) };
    let notif = if f.self_ >= 0x1000 {
        unsafe { *(f.self_ as *const u64) as *mut c_void }
    } else {
        std::ptr::null_mut()
    };
    if notif.is_null() || !is_objc_instance(notif) {
        return;
    }
    let obj = objc_msgSend(notif, intern_sel("object"), 0, 0, 0, 0);
    if obj.is_null() || !is_objc_instance(obj) {
        return;
    }
    objc_retain(obj);
    let cls = obuntu_abi_objc::runtime::object_getClass(obj);
    let meta = crate::metadata::swift_getObjCClassMetadata(cls as *const c_void) as u64;
    unsafe {
        *(f.indirect as *mut u64) = obj as u64;
        *((f.indirect + 24) as *mut u64) = meta;
    }
}

#[cfg(target_arch = "x86_64")]
extern "C" fn body_notification_user_info(f: &mut crate::swiftcc::SwiftFrame) {
    let notif = if f.self_ >= 0x1000 {
        unsafe { *(f.self_ as *const u64) as *mut c_void }
    } else {
        std::ptr::null_mut()
    };
    if notif.is_null() || !is_objc_instance(notif) {
        f.ret1(0);
        return;
    }
    let dict = objc_msgSend(notif, intern_sel("userInfo"), 0, 0, 0, 0);
    if dict.is_null() || !is_objc_instance(dict) {
        f.ret1(0);
        return;
    }
    let ah_ty = crate::rt::known_type("s11AnyHashableV") as *const c_void;
    let any_ty = crate::metadata::swift_getExistentialTypeMetadata(
        1,
        std::ptr::null(),
        0,
        std::ptr::null(),
    ) as *const c_void;
    let dict_ty = crate::stdlib::ma_dict(0, ah_ty, any_ty, 0).value as u64;
    let mut out = 0u64;
    crate::from_objc::bridge(dict as u64, dict_ty, &mut out as *mut u64 as u64);
    f.ret1(out);
}

#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_notif_bridge_from_objc, body_notification_bridge_from_objc);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_notif_object, body_notif_object);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_notif_user_info, body_notification_user_info);

/// `Foundation.NSLocalizedString(_:tableName:bundle:value:comment:) -> String`
/// Verified against `Sketch 0x1003f4504..0x1003f453e` (x86_64 SysV/Swift 9-arg ABI):
///   `rdi, rsi` = `key: String`, `rdx, rcx` = `tableName: String?`, `r8` = `bundle: Bundle`,
///   `r9, [rsp+8]` = `value: String`, `[rsp+16], [rsp+24]` = `comment: String`; returns `SwiftString` in `(rax, rdx)`.
#[allow(clippy::too_many_arguments)]
pub extern "C" fn swift_foundation_ns_localized_string(
    key_cnt: u64,
    key_obj: u64,
    table_cnt: u64,
    table_obj: u64,
    bundle: *mut c_void,
    val_cnt: u64,
    val_obj: u64,
    _comment_cnt: u64,
    _comment_obj: u64,
) -> SwiftString {
    init_foundation_classes();
    let key = SwiftString {
        count_and_flags: key_cnt,
        object: key_obj,
    }
    .to_utf8_string();
    let val = SwiftString {
        count_and_flags: val_cnt,
        object: val_obj,
    }
    .to_utf8_string();
    let table_opt = if table_obj != 0 {
        Some(
            SwiftString {
                count_and_flags: table_cnt,
                object: table_obj,
            }
            .to_utf8_string(),
        )
    } else {
        None
    };

    if !bundle.is_null() && is_objc_instance(bundle) {
        let ns_key = nsstring_from_str(&key);
        let ns_val = if val.is_empty() {
            std::ptr::null_mut()
        } else {
            nsstring_from_str(&val)
        };
        let ns_table = match &table_opt {
            Some(t) if !t.is_empty() => nsstring_from_str(t),
            _ => std::ptr::null_mut(),
        };
        let res = objc_msgSend(
            bundle,
            intern_sel("localizedStringForKey:value:table:"),
            ns_key as usize,
            ns_val as usize,
            ns_table as usize,
            0,
        );
        if !res.is_null() {
            if let Some(s) = nsstring_to_string(res) {
                return SwiftString::from_bytes(s.as_bytes());
            }
        }
    }
    let fallback = if !val.is_empty() { &val } else { &key };
    SwiftString::from_bytes(fallback.as_bytes())
}

extern "C" fn swift_double_bridge_to_nsnumber(val: f64) -> *mut c_void {
    init_foundation_classes();
    obuntu_abi_foundation::values::nsnumber_double(val)
}

extern "C" fn swift_float_bridge_to_nsnumber(val: f32) -> *mut c_void {
    init_foundation_classes();
    obuntu_abi_foundation::values::nsnumber_double(val as f64)
}

extern "C" fn swift_int_bridge_to_nsnumber(val: i64) -> *mut c_void {
    init_foundation_classes();
    obuntu_abi_foundation::values::nsnumber_int(val)
}

extern "C" fn swift_int32_bridge_to_nsnumber(val: i32) -> *mut c_void {
    init_foundation_classes();
    obuntu_abi_foundation::values::nsnumber_int(val as i64)
}

extern "C" fn swift_int16_bridge_to_nsnumber(val: i16) -> *mut c_void {
    init_foundation_classes();
    obuntu_abi_foundation::values::nsnumber_int(val as i64)
}

extern "C" fn swift_int8_bridge_to_nsnumber(val: i8) -> *mut c_void {
    init_foundation_classes();
    obuntu_abi_foundation::values::nsnumber_int(val as i64)
}

extern "C" fn swift_uint_bridge_to_nsnumber(val: u64) -> *mut c_void {
    init_foundation_classes();
    obuntu_abi_foundation::values::nsnumber_int(val as i64)
}

extern "C" fn swift_uint32_bridge_to_nsnumber(val: u32) -> *mut c_void {
    init_foundation_classes();
    obuntu_abi_foundation::values::nsnumber_int(val as i64)
}

extern "C" fn swift_uint16_bridge_to_nsnumber(val: u16) -> *mut c_void {
    init_foundation_classes();
    obuntu_abi_foundation::values::nsnumber_int(val as i64)
}

extern "C" fn swift_uint8_bridge_to_nsnumber(val: u8) -> *mut c_void {
    init_foundation_classes();
    obuntu_abi_foundation::values::nsnumber_int(val as i64)
}

extern "C" fn swift_bool_bridge_to_nsnumber(val: u8) -> *mut c_void {
    init_foundation_classes();
    obuntu_abi_foundation::values::nsnumber_bool((val & 1) != 0)
}

extern "C" fn swift_darwin_stdin() -> *mut c_void {
    obuntu_abi_darwin::stdio::init_std_streams();
    unsafe { obuntu_abi_darwin::stdio::DARWIN_STDIN_SLOT }
}

extern "C" fn swift_darwin_stdout() -> *mut c_void {
    obuntu_abi_darwin::stdio::init_std_streams();
    unsafe { obuntu_abi_darwin::stdio::DARWIN_STDOUT_SLOT }
}

extern "C" fn swift_darwin_stderr() -> *mut c_void {
    obuntu_abi_darwin::stdio::init_std_streams();
    unsafe { obuntu_abi_darwin::stdio::DARWIN_STDERR_SLOT }
}

unsafe extern "C" {
    fn __errno_location() -> *mut i32;
}

extern "C" fn swift_darwin_errno_get() -> i32 {
    unsafe { *__errno_location() }
}

extern "C" fn swift_darwin_errno_set(val: i32) {
    unsafe {
        *__errno_location() = val;
    }
}

extern "C" fn swift_iokit_ret_success() -> i32 { 0 }
extern "C" fn swift_iokit_ret_error() -> i32 { 0xe000_02bc_u32 as i32 }
extern "C" fn swift_iokit_ret_bad_arg() -> i32 { 0xe000_02c2_u32 as i32 }
extern "C" fn swift_iokit_ret_unsupported() -> i32 { 0xe000_02c7_u32 as i32 }
extern "C" fn swift_iokit_ret_not_found() -> i32 { 0xe000_02f0_u32 as i32 }

extern "C" fn body_posix_error_code_init(f: &mut crate::swiftcc::SwiftFrame) {
    // POSIXErrorCode(rawValue: Int32) -> POSIXErrorCode? (Int32 value + 1-byte nil tag in rdx)
    let raw = f.arg(0) as i32;
    if raw > 0 {
        f.ret2(raw as u32 as u64, 0);
    } else {
        f.ret2(0, 1);
    }
}
crate::swift_entry!(obuntu_aot_posix_error_code_init, body_posix_error_code_init);

/// `String.init(localized:table:bundle:locale:comment:)` / `String.init(localized:defaultValue:...)`
pub extern "C" fn swift_string_init_localized(key_or_val: *const c_void) -> SwiftString {
    if (key_or_val as usize) >= 0x1000 && (key_or_val as usize) < 0x0000_8000_0000_0000 {
        // StaticString / LocalizationValue starts with UTF-8 pointer + length or SwiftString
        let w0 = unsafe { *(key_or_val as *const u64) };
        let w1 = unsafe { *((key_or_val as *const u64).add(1)) };
        if (w0 as usize) >= 0x1000 && (w0 as usize) < 0x0000_8000_0000_0000 && w1 <= 4096 {
            let bytes = unsafe { std::slice::from_raw_parts(w0 as *const u8, w1 as usize) };
            return SwiftString::from_bytes(bytes);
        }
        let s = SwiftString {
            count_and_flags: w0,
            object: w1,
        }
        .to_utf8_string();
        if !s.is_empty() {
            return SwiftString::from_bytes(s.as_bytes());
        }
    }
    SwiftString::from_bytes(b"")
}

// --- Foundation Overlay Metadata & Nominal Descriptors ---

#[derive(Clone, Copy)]
pub struct FoundationTypeRecord {
    pub meta: *const c_void,
    pub desc: *const NominalTypeDescriptor,
}

unsafe impl Sync for FoundationTypeRecord {}
unsafe impl Send for FoundationTypeRecord {}

pub struct FoundationTypes {
    pub t_url: FoundationTypeRecord,
    pub t_data: FoundationTypeRecord,
    pub t_date: FoundationTypeRecord,
    pub t_uuid: FoundationTypeRecord,
    pub t_date_components: FoundationTypeRecord,
    pub t_calendar: FoundationTypeRecord,
    pub t_time_zone: FoundationTypeRecord,
    pub t_locale: FoundationTypeRecord,
    pub t_index_path: FoundationTypeRecord,
    pub t_index_set: FoundationTypeRecord,
    pub t_character_set: FoundationTypeRecord,
    pub t_notification: FoundationTypeRecord,
    pub t_notification_name: FoundationTypeRecord,
    pub t_json_decoder: FoundationTypeRecord,
    pub t_json_encoder: FoundationTypeRecord,
    pub t_plist_decoder: FoundationTypeRecord,
    pub t_decimal: FoundationTypeRecord,
    pub t_cocoa_error: FoundationTypeRecord,
    pub t_cocoa_error_code: FoundationTypeRecord,
    pub t_cferror_ref: FoundationTypeRecord,
    pub t_url_resource_values: FoundationTypeRecord,
    pub t_fast_enum_iter: FoundationTypeRecord,
}

unsafe impl Sync for FoundationTypes {}
unsafe impl Send for FoundationTypes {}

fn make_fnd_type(
    mangled: &str,
    name: &'static str,
    kind: usize,
    size: usize,
    align: usize,
) -> FoundationTypeRecord {
    let flags = if kind == KIND_CLASS { 0x0000_0050 } else { 0x0000_0051 };
    let desc = alloc_nominal_descriptor(flags, name);
    let (meta, _) = intern_mangled_type(mangled, kind, size, align, desc as *const c_void);
    FoundationTypeRecord { meta, desc }
}

/// An 8-byte Foundation struct wrapping one object reference (`URL`, `Locale`, ...). Like on
/// Darwin, a null reference is an extra inhabitant, so `Optional<T>` stays 8 bytes and `nil` is
/// a null pointer (which is what the overlay constructors write for failed initialisers).
/// The same for a type whose values own the object they refer to.
fn make_owning_type(mangled: &str, name: &'static str) -> FoundationTypeRecord {
    let r = make_fnd_ref_type(mangled, name);
    unsafe { *((r.meta as *mut *const crate::metadata::ValueWitnessTable).sub(1)) = crate::metadata::make_class_existential_vwt(8) };
    r
}

fn make_fnd_ref_type(mangled: &str, name: &'static str) -> FoundationTypeRecord {
    let desc = alloc_nominal_descriptor(0x0000_0051, name);
    // Reuse the canonical record if the type was already resolved by mangled name, so type
    // identity never changes; only its value witnesses gain the pointer extra inhabitants.
    let (meta, _) = intern_mangled_type(mangled, KIND_STRUCT, 8, 8, desc as *const c_void);
    let vwt = crate::metadata::make_pod_vwt_with_xi(8, 8, 0x7fff_ffff);
    unsafe { *((meta as *mut *const crate::metadata::ValueWitnessTable).sub(1)) = vwt };
    let bound = crate::metadata::swift_getTypeContextDescriptor(meta) as *const NominalTypeDescriptor;
    FoundationTypeRecord { meta, desc: if bound.is_null() { desc } else { bound } }
}

static FOUNDATION_TYPES: OnceLock<FoundationTypes> = OnceLock::new();

pub fn foundation_types() -> &'static FoundationTypes {
    FOUNDATION_TYPES.get_or_init(|| FoundationTypes {
        t_url: make_owning_type("10Foundation3URLV", "URL"),
        t_data: make_fnd_type("10Foundation4DataV", "Data", KIND_STRUCT, 16, 8),
        t_date: make_fnd_type("10Foundation4DateV", "Date", KIND_STRUCT, 8, 8),
        t_uuid: make_fnd_type("10Foundation4UUIDV", "UUID", KIND_STRUCT, 16, 8),
        t_date_components: make_owning_type("10Foundation14DateComponentsV", "DateComponents"),
        t_calendar: make_owning_type("10Foundation8CalendarV", "Calendar"),
        t_time_zone: make_owning_type("10Foundation8TimeZoneV", "TimeZone"),
        t_locale: make_owning_type("10Foundation6LocaleV", "Locale"),
        t_index_path: make_owning_type("10Foundation9IndexPathV", "IndexPath"),
        t_index_set: make_owning_type("10Foundation8IndexSetV", "IndexSet"),
        t_character_set: make_owning_type("10Foundation12CharacterSetV", "CharacterSet"),
        t_notification: make_fnd_type("10Foundation12NotificationV", "Notification", KIND_STRUCT, 24, 8),
        t_notification_name: make_fnd_type("So18NSNotificationNamea", "Notification.Name", KIND_STRUCT, 16, 8),
        t_json_decoder: make_fnd_type("10Foundation11JSONDecoderC", "JSONDecoder", KIND_CLASS, 32, 8),
        t_json_encoder: make_fnd_type("10Foundation11JSONEncoderC", "JSONEncoder", KIND_CLASS, 32, 8),
        t_plist_decoder: make_fnd_type("10Foundation19PropertyListDecoderC", "PropertyListDecoder", KIND_CLASS, 32, 8),
        t_decimal: make_fnd_type("So9NSDecimala", "Decimal", KIND_STRUCT, 20, 4),
        t_cocoa_error: make_owning_type("10Foundation10CocoaErrorV", "CocoaError"),
        t_cocoa_error_code: make_fnd_type("10Foundation10CocoaErrorV4CodeV", "CocoaError.Code", KIND_STRUCT, 8, 8),
        t_cferror_ref: make_fnd_type("So10CFErrorRefa", "CFError", KIND_CLASS, 8, 8),
        t_url_resource_values: make_owning_type("10Foundation17URLResourceValuesV", "URLResourceValues"),
        t_fast_enum_iter: make_owning_type("10Foundation25NSFastEnumerationIteratorV", "NSFastEnumerationIterator"),
    })
}

macro_rules! def_fnd_accessor {
    ($fn_name:ident, $field:ident) => {
        pub extern "C" fn $fn_name(_request: usize) -> MetadataResponse {
            MetadataResponse {
                value: foundation_types().$field.meta,
                state: 0,
            }
        }
    };
}

def_fnd_accessor!(ma_url, t_url);
def_fnd_accessor!(ma_data, t_data);
def_fnd_accessor!(ma_date, t_date);
def_fnd_accessor!(ma_uuid, t_uuid);
def_fnd_accessor!(ma_date_components, t_date_components);
def_fnd_accessor!(ma_calendar, t_calendar);
def_fnd_accessor!(ma_time_zone, t_time_zone);
def_fnd_accessor!(ma_locale, t_locale);
def_fnd_accessor!(ma_index_path, t_index_path);
def_fnd_accessor!(ma_index_set, t_index_set);
def_fnd_accessor!(ma_character_set, t_character_set);
def_fnd_accessor!(ma_notification, t_notification);
def_fnd_accessor!(ma_notification_name, t_notification_name);
def_fnd_accessor!(ma_json_decoder, t_json_decoder);
def_fnd_accessor!(ma_json_encoder, t_json_encoder);
def_fnd_accessor!(ma_plist_decoder, t_plist_decoder);
def_fnd_accessor!(ma_decimal, t_decimal);
def_fnd_accessor!(ma_cocoa_error, t_cocoa_error);
def_fnd_accessor!(ma_cocoa_error_code, t_cocoa_error_code);
def_fnd_accessor!(ma_url_resource_values, t_url_resource_values);
def_fnd_accessor!(ma_fast_enum_iter, t_fast_enum_iter);

struct FastEnumState {
    items: Vec<*mut c_void>,
    index: usize,
}
impl Drop for FastEnumState {
    fn drop(&mut self) {
        for &obj in &self.items {
            if !obj.is_null() {
                obuntu_abi_objc::runtime::objc_release(obj);
            }
        }
    }
}
fn fast_enum_box() -> &'static crate::rt::BoxClass<std::sync::Mutex<FastEnumState>> {
    static C: OnceLock<crate::rt::BoxClass<std::sync::Mutex<FastEnumState>>> = OnceLock::new();
    C.get_or_init(|| crate::rt::BoxClass::new("_NSFastEnumerationIteratorBox"))
}
fn collect_fast_enum_items(enumerable: *mut c_void) -> Vec<*mut c_void> {
    if enumerable.is_null() || !is_objc_instance(enumerable) {
        return Vec::new();
    }
    if let Some(vec) = obuntu_abi_foundation::collections::nsarray_to_vec(enumerable) {
        for &o in &vec {
            if !o.is_null() {
                objc_retain(o);
            }
        }
        return vec;
    }
    // Fallback for NSOrderedSet / NSSet / NSEnumerator via `allObjects` or `array` or `objectEnumerator`
    for sel_name in ["allObjects", "array"] {
        let sel = intern_sel(sel_name);
        if obuntu_abi_objc::runtime::objc_opt_respondsToSelector(enumerable, sel) {
            let arr = objc_msgSend(enumerable, sel, 0, 0, 0, 0);
            if let Some(vec) = obuntu_abi_foundation::collections::nsarray_to_vec(arr) {
                for &o in &vec {
                    if !o.is_null() {
                        objc_retain(o);
                    }
                }
                return vec;
            }
        }
    }
    Vec::new()
}
extern "C" fn body_fast_enum_init(f: &mut crate::swiftcc::SwiftFrame) {
    init_foundation_classes();
    let enumerable = f.arg(0) as *mut c_void;
    let items = collect_fast_enum_items(enumerable);
    let boxed = fast_enum_box().make(std::sync::Mutex::new(FastEnumState { items, index: 0 }));
    f.write_indirect_u64(boxed);
}
crate::swift_entry!(obuntu_aot_fo_fast_enum_init, body_fast_enum_init);

extern "C" fn body_fast_enum_make_iter(f: &mut crate::swiftcc::SwiftFrame) {
    init_foundation_classes();
    let enumerable = f.self_ as *mut c_void;
    let items = collect_fast_enum_items(enumerable);
    let boxed = fast_enum_box().make(std::sync::Mutex::new(FastEnumState { items, index: 0 }));
    f.write_indirect_u64(boxed);
}
crate::swift_entry!(obuntu_aot_fast_enum_make_iter, body_fast_enum_make_iter);

extern "C" fn body_fast_enum_next(f: &mut crate::swiftcc::SwiftFrame) {
    init_foundation_classes();
    let dst = f.indirect;
    let any_ty = crate::stdlib::stdlib_types().t_any.meta as u64;
    let box_obj = crate::rt::rd64(f.self_);
    let next_obj = fast_enum_box().get(box_obj).and_then(|m| {
        let mut st = m.lock().unwrap();
        if st.index < st.items.len() {
            let obj = st.items[st.index];
            st.index += 1;
            if !obj.is_null() {
                objc_retain(obj);
            }
            Some(obj)
        } else {
            None
        }
    });
    if let Some(obj) = next_obj {
        // Write `Any` existential (32 bytes): [obj, 0, 0, AnyObject metadata]
        crate::rt::wr64(dst, obj as u64);
        crate::rt::wr64(dst + 8, 0);
        crate::rt::wr64(dst + 16, 0);
        crate::rt::wr64(dst + 24, crate::stdlib::stdlib_types().t_any_object_meta as u64);
        crate::rt::store_nil(any_ty, dst, false);
    } else {
        crate::rt::store_nil(any_ty, dst, true);
    }
}
crate::swift_entry!(obuntu_aot_fo_fast_enum_next, body_fast_enum_next);

fn url_rv_path(self_ptr: u64) -> Option<String> {
    let nsurl = crate::rt::rd64(self_ptr) as *mut c_void;
    if nsurl.is_null() || !is_objc_instance(nsurl) {
        return None;
    }
    let path_ns = objc_msgSend(nsurl, intern_sel("path"), 0, 0, 0, 0);
    nsstring_to_string(path_ns)
}

fn system_time_to_ref_secs(t: std::time::SystemTime) -> Option<f64> {
    let unix = t.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs_f64();
    Some(unix - 978_307_200.0)
}

extern "C" fn body_url_resource_values(f: &mut crate::swiftcc::SwiftFrame) {
    init_foundation_classes();
    let nsurl = crate::rt::rd64(f.self_) as *mut c_void;
    if !nsurl.is_null() {
        objc_retain(nsurl);
    }
    f.write_indirect_u64(nsurl as u64);
    f.error = 0;
}
crate::swift_entry!(obuntu_aot_url_resource_values, body_url_resource_values);

extern "C" fn body_url_resource_values_bookmark(f: &mut crate::swiftcc::SwiftFrame) {
    // Bookmark data resolution returns nil cleanly (`URLResourceValues?` extra inhabitant = 0).
    f.write_indirect_u64(0);
    f.ret1(0);
}
crate::swift_entry!(obuntu_aot_url_resource_values_bookmark, body_url_resource_values_bookmark);

extern "C" fn body_url_rv_is_directory(f: &mut crate::swiftcc::SwiftFrame) {
    let res = url_rv_path(f.self_)
        .and_then(|p| std::fs::metadata(p).ok())
        .map(|m| u64::from(m.is_dir()))
        .unwrap_or(2); // Optional<Bool>.none = 2
    f.ret1(res);
}
crate::swift_entry!(obuntu_aot_url_rv_is_directory, body_url_rv_is_directory);

extern "C" fn body_url_rv_is_regular_file(f: &mut crate::swiftcc::SwiftFrame) {
    let res = url_rv_path(f.self_)
        .and_then(|p| std::fs::metadata(p).ok())
        .map(|m| u64::from(m.is_file()))
        .unwrap_or(2);
    f.ret1(res);
}
crate::swift_entry!(obuntu_aot_url_rv_is_regular_file, body_url_rv_is_regular_file);

extern "C" fn body_url_rv_is_symlink(f: &mut crate::swiftcc::SwiftFrame) {
    let res = url_rv_path(f.self_)
        .and_then(|p| std::fs::symlink_metadata(p).ok())
        .map(|m| u64::from(m.file_type().is_symlink()))
        .unwrap_or(2);
    f.ret1(res);
}
crate::swift_entry!(obuntu_aot_url_rv_is_symlink, body_url_rv_is_symlink);

extern "C" fn body_url_rv_volume_is_local(f: &mut crate::swiftcc::SwiftFrame) {
    f.ret1(1); // Optional<Bool>.some(true)
}
crate::swift_entry!(obuntu_aot_url_rv_volume_is_local, body_url_rv_volume_is_local);

extern "C" fn body_url_rv_volume_avail_i64(f: &mut crate::swiftcc::SwiftFrame) {
    #[repr(C)]
    struct StatVfs {
        f_bsize: u64,
        f_frsize: u64,
        f_blocks: u64,
        f_bfree: u64,
        f_bavail: u64,
        _pad: [u64; 16],
    }
    extern "C" {
        fn statvfs(path: *const std::ffi::c_char, buf: *mut StatVfs) -> i32;
    }
    let path = url_rv_path(f.self_).unwrap_or_else(|| "/".to_string());
    if let Ok(cpath) = std::ffi::CString::new(path) {
        let mut st = StatVfs { f_bsize: 0, f_frsize: 0, f_blocks: 0, f_bfree: 0, f_bavail: 0, _pad: [0; 16] };
        if unsafe { statvfs(cpath.as_ptr(), &mut st) } == 0 {
            let unit = if st.f_frsize > 0 { st.f_frsize } else { st.f_bsize };
            let avail = st.f_bavail.saturating_mul(unit).min(i64::MAX as u64);
            f.ret2(avail, 0); // Optional<Int64>.some(avail)
            return;
        }
    }
    f.ret2(0, 1); // Optional<Int64>.none
}
crate::swift_entry!(obuntu_aot_url_rv_volume_avail_i64, body_url_rv_volume_avail_i64);

extern "C" fn body_url_rv_is_readable(f: &mut crate::swiftcc::SwiftFrame) {
    let res = url_rv_path(f.self_)
        .and_then(|p| std::ffi::CString::new(p).ok())
        .map(|c| {
            unsafe extern "C" { fn access(path: *const std::ffi::c_char, mode: i32) -> i32; }
            u64::from(unsafe { access(c.as_ptr(), 4) } == 0)
        })
        .unwrap_or(2);
    f.ret1(res);
}
crate::swift_entry!(obuntu_aot_url_rv_is_readable, body_url_rv_is_readable);

extern "C" fn body_url_rv_is_writable(f: &mut crate::swiftcc::SwiftFrame) {
    let res = url_rv_path(f.self_)
        .and_then(|p| std::ffi::CString::new(p).ok())
        .map(|c| {
            unsafe extern "C" { fn access(path: *const std::ffi::c_char, mode: i32) -> i32; }
            u64::from(unsafe { access(c.as_ptr(), 2) } == 0)
        })
        .unwrap_or(2);
    f.ret1(res);
}
crate::swift_entry!(obuntu_aot_url_rv_is_writable, body_url_rv_is_writable);

extern "C" fn body_url_rv_is_executable(f: &mut crate::swiftcc::SwiftFrame) {
    let res = url_rv_path(f.self_)
        .and_then(|p| std::ffi::CString::new(p).ok())
        .map(|c| {
            unsafe extern "C" { fn access(path: *const std::ffi::c_char, mode: i32) -> i32; }
            u64::from(unsafe { access(c.as_ptr(), 1) } == 0)
        })
        .unwrap_or(2);
    f.ret1(res);
}
crate::swift_entry!(obuntu_aot_url_rv_is_executable, body_url_rv_is_executable);

extern "C" fn body_url_rv_is_hidden(f: &mut crate::swiftcc::SwiftFrame) {
    let res = url_rv_path(f.self_)
        .and_then(|p| std::path::Path::new(&p).file_name().and_then(|n| n.to_str()).map(|s| s.starts_with('.')))
        .map(u64::from)
        .unwrap_or(2);
    f.ret1(res);
}
crate::swift_entry!(obuntu_aot_url_rv_is_hidden, body_url_rv_is_hidden);

extern "C" fn body_url_rv_false(f: &mut crate::swiftcc::SwiftFrame) {
    f.ret1(if url_rv_path(f.self_).is_some() { 0 } else { 2 });
}
crate::swift_entry!(obuntu_aot_url_rv_false, body_url_rv_false);

extern "C" fn body_url_rv_content_type(f: &mut crate::swiftcc::SwiftFrame) {
    let mut ut: *mut c_void = std::ptr::null_mut();
    if let Some(p) = url_rv_path(f.self_) {
        let cls = obuntu_abi_objc::runtime::objc_getClass(c"UTType".as_ptr()) as *mut c_void;
        if !cls.is_null() {
            let path = std::path::Path::new(&p);
            if path.is_dir() {
                let id = nsstring_from_str("public.folder");
                ut = obuntu_abi_objc::runtime::objc_msgSend(
                    cls,
                    obuntu_abi_objc::selector::intern_sel("typeWithIdentifier:"),
                    id as usize, 0, 0, 0,
                );
                obuntu_abi_objc::dispatch::objc_release(id);
            } else if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
                let ns_ext = nsstring_from_str(ext);
                ut = obuntu_abi_objc::runtime::objc_msgSend(
                    cls,
                    obuntu_abi_objc::selector::intern_sel("typeWithFilenameExtension:"),
                    ns_ext as usize, 0, 0, 0,
                );
                obuntu_abi_objc::dispatch::objc_release(ns_ext);
            }
            if ut.is_null() {
                let id = nsstring_from_str("public.data");
                ut = obuntu_abi_objc::runtime::objc_msgSend(
                    cls,
                    obuntu_abi_objc::selector::intern_sel("typeWithIdentifier:"),
                    id as usize, 0, 0, 0,
                );
                obuntu_abi_objc::dispatch::objc_release(id);
            }
        }
    }
    let retained = if ut.is_null() { 0 } else { obuntu_abi_objc::dispatch::objc_retain(ut) as u64 };
    f.write_indirect_u64(retained);
    f.ret1(retained);
}
crate::swift_entry!(obuntu_aot_url_rv_content_type, body_url_rv_content_type);

extern "C" fn body_url_rv_file_size(f: &mut crate::swiftcc::SwiftFrame) {
    if let Some(sz) = url_rv_path(f.self_).and_then(|p| std::fs::metadata(p).ok()).map(|m| m.len()) {
        f.ret2(sz, 0);
    } else {
        f.ret2(0, 1);
    }
}
crate::swift_entry!(obuntu_aot_url_rv_file_size, body_url_rv_file_size);

extern "C" fn body_url_rv_path(f: &mut crate::swiftcc::SwiftFrame) {
    if let Some(p) = url_rv_path(f.self_) {
        let s = SwiftString::from_bytes(p.as_bytes());
        f.ret2(s.count_and_flags, s.object);
    } else {
        f.ret2(0, 0);
    }
}
crate::swift_entry!(obuntu_aot_url_rv_path, body_url_rv_path);

extern "C" fn body_url_rv_name(f: &mut crate::swiftcc::SwiftFrame) {
    if let Some(name) = url_rv_path(f.self_).and_then(|p| {
        std::path::Path::new(&p)
            .file_name()
            .and_then(|n| n.to_str())
            .map(|s| s.to_owned())
    }) {
        let s = SwiftString::from_bytes(name.as_bytes());
        f.ret2(s.count_and_flags, s.object);
    } else {
        f.ret2(0, 0);
    }
}
crate::swift_entry!(obuntu_aot_url_rv_name, body_url_rv_name);

fn write_opt_date(f: &mut crate::swiftcc::SwiftFrame, secs: Option<f64>) {
    if let Some(s) = secs {
        crate::rt::wr64(f.indirect, s.to_bits());
    }
    crate::rt::store_nil(crate::rt::known_type("10Foundation4DateV"), f.indirect, secs.is_none());
}

extern "C" fn body_url_rv_creation_date(f: &mut crate::swiftcc::SwiftFrame) {
    let secs = url_rv_path(f.self_)
        .and_then(|p| std::fs::metadata(p).ok())
        .and_then(|m| m.created().or_else(|_| m.modified()).ok())
        .and_then(system_time_to_ref_secs);
    write_opt_date(f, secs);
}
crate::swift_entry!(obuntu_aot_url_rv_creation_date, body_url_rv_creation_date);

extern "C" fn body_url_rv_access_date(f: &mut crate::swiftcc::SwiftFrame) {
    let secs = url_rv_path(f.self_)
        .and_then(|p| std::fs::metadata(p).ok())
        .and_then(|m| m.accessed().or_else(|_| m.modified()).ok())
        .and_then(system_time_to_ref_secs);
    write_opt_date(f, secs);
}
crate::swift_entry!(obuntu_aot_url_rv_access_date, body_url_rv_access_date);

extern "C" fn body_url_rv_mod_date(f: &mut crate::swiftcc::SwiftFrame) {
    let secs = url_rv_path(f.self_)
        .and_then(|p| std::fs::metadata(p).ok())
        .and_then(|m| m.modified().ok())
        .and_then(system_time_to_ref_secs);
    write_opt_date(f, secs);
}
crate::swift_entry!(obuntu_aot_url_rv_mod_date, body_url_rv_mod_date);

// --- Foundation.Measurement<UnitType> & NSMeasurementFormatter ---

fn measurement_descriptor() -> *const c_void {
    static DESC: OnceLock<usize> = OnceLock::new();
    *DESC.get_or_init(|| {
        fn build(desc: *const c_void, key: &[usize]) -> *const c_void {
            let unit_ty = key.first().copied().unwrap_or(0);
            let dbl_ty = crate::rt::known_type("Sd") as usize;
            crate::tuple_meta::host_struct_metadata(desc, key, &[unit_ty, dbl_ty])
        }
        let fnd = crate::gtype::module_descriptor("Foundation");
        let desc = crate::gtype::struct_descriptor(fnd, "Measurement", 1, &[], 2, build) as *const c_void;
        crate::metadata::register_host_generic_name("10Foundation11MeasurementV", desc);
        desc as usize
    }) as *const c_void
}

pub extern "C" fn ma_measurement(request: usize, unit_meta: *const c_void) -> MetadataResponse {
    let args = [unit_meta];
    crate::metadata::swift_getGenericMetadata(request, args.as_ptr(), measurement_descriptor())
}

extern "C" fn body_measurement_init(f: &mut crate::swiftcc::SwiftFrame) {
    // Measurement(value: Double, unit: UnitType) -> indirect out [unit, value]; `unit` is +1 owned.
    let val = f.f64_arg(0);
    let unit = f.arg(0);
    let out = f.indirect;
    if out >= 0x1000 && (out & 7) == 0 {
        crate::rt::wr64(out, unit);
        crate::rt::wr64(out + 8, val.to_bits());
    }
    f.ret2(unit, val.to_bits());
}
crate::swift_entry!(obuntu_aot_measurement_init, body_measurement_init);

extern "C" fn body_measurement_get_value(f: &mut crate::swiftcc::SwiftFrame) {
    let val = if f.self_ >= 0x1000 && (f.self_ & 7) == 0 {
        f64::from_bits(crate::rt::rd64(f.self_ + 8))
    } else {
        0.0
    };
    f.ret_f64(&[val]);
}
crate::swift_entry!(obuntu_aot_measurement_get_value, body_measurement_get_value);

extern "C" fn body_measurement_set_value(f: &mut crate::swiftcc::SwiftFrame) {
    if f.self_ >= 0x1000 && (f.self_ & 7) == 0 {
        crate::rt::wr64(f.self_ + 8, f.f64_arg(0).to_bits());
    }
}
crate::swift_entry!(obuntu_aot_measurement_set_value, body_measurement_set_value);

extern "C" fn body_measurement_get_unit(f: &mut crate::swiftcc::SwiftFrame) {
    let unit = if f.self_ >= 0x1000 && (f.self_ & 7) == 0 {
        let u = crate::rt::rd64(f.self_);
        if u >= 0x1000 {
            objc_retain(u as *mut c_void);
        }
        u
    } else {
        0
    };
    f.ret1(unit);
}
crate::swift_entry!(obuntu_aot_measurement_get_unit, body_measurement_get_unit);

extern "C" fn body_measurement_convert(f: &mut crate::swiftcc::SwiftFrame) {
    // mutating func convert(to otherUnit: UnitType) (`otherUnit` is borrowed)
    let to_unit = f.arg(0);
    if f.self_ >= 0x1000 && (f.self_ & 7) == 0 {
        let old_unit = crate::rt::rd64(f.self_);
        let old_val = f64::from_bits(crate::rt::rd64(f.self_ + 8));
        let new_val = obuntu_abi_foundation::formatters::nsunit_convert(
            old_val,
            old_unit as *const c_void,
            to_unit as *const c_void,
        );
        if to_unit >= 0x1000 {
            objc_retain(to_unit as *mut c_void);
        }
        if old_unit >= 0x1000 {
            obuntu_abi_objc::dispatch::objc_release(old_unit as *mut c_void);
        }
        crate::rt::wr64(f.self_, to_unit);
        crate::rt::wr64(f.self_ + 8, new_val.to_bits());
    }
}
crate::swift_entry!(obuntu_aot_measurement_convert, body_measurement_convert);

extern "C" fn body_measurement_converted(f: &mut crate::swiftcc::SwiftFrame) {
    // func converted(to otherUnit: UnitType) -> Measurement<UnitType>
    let to_unit = f.arg(0);
    let old_unit = if f.self_ >= 0x1000 && (f.self_ & 7) == 0 { crate::rt::rd64(f.self_) } else { 0 };
    let old_val = if f.self_ >= 0x1000 && (f.self_ & 7) == 0 {
        f64::from_bits(crate::rt::rd64(f.self_ + 8))
    } else {
        0.0
    };
    let new_val = obuntu_abi_foundation::formatters::nsunit_convert(
        old_val,
        old_unit as *const c_void,
        to_unit as *const c_void,
    );
    if to_unit >= 0x1000 {
        objc_retain(to_unit as *mut c_void);
    }
    let out = f.indirect;
    if out >= 0x1000 && (out & 7) == 0 {
        crate::rt::wr64(out, to_unit);
        crate::rt::wr64(out + 8, new_val.to_bits());
    }
    f.ret2(to_unit, new_val.to_bits());
}
crate::swift_entry!(obuntu_aot_measurement_converted, body_measurement_converted);

extern "C" fn body_measurement_formatter_string(f: &mut crate::swiftcc::SwiftFrame) {
    // NSMeasurementFormatter.string(from: Measurement<UnitType>) -> String
    let meas_ptr = f.arg(0);
    let (unit, val) = if meas_ptr >= 0x1000 && (meas_ptr & 7) == 0 {
        (crate::rt::rd64(meas_ptr), f64::from_bits(crate::rt::rd64(meas_ptr + 8)))
    } else {
        (0, 0.0)
    };
    let formatted = obuntu_abi_foundation::formatters::nsmeasurement_format(
        f.self_ as *const c_void,
        val,
        unit as *const c_void,
    );
    let s = SwiftString::from_bytes(formatted.as_bytes());
    f.ret2(s.count_and_flags, s.object);
}
crate::swift_entry!(obuntu_aot_measurement_fmt_string, body_measurement_formatter_string);

// --- URLSessionWebSocketTask.Message ---

static WS_MSG_CASE_DATA: u32 = 0;
static WS_MSG_CASE_STRING: u32 = 1;

fn ws_message_meta() -> (*const c_void, *const c_void) {
    static REC: OnceLock<(usize, usize)> = OnceLock::new();
    let (meta, desc) = *REC.get_or_init(|| {
        let desc = crate::metadata::alloc_nominal_descriptor(0x52, "Message") as *const c_void;
        let data_ty = crate::rt::known_type("10Foundation4DataV") as usize;
        let str_ty = crate::rt::known_type("SS") as usize;
        let meta = crate::tuple_meta::host_enum_metadata(desc, &[], &[data_ty, str_ty], 0);
        crate::metadata::register_mangled_type(
            "So25NSURLSessionWebSocketTaskC10FoundationE7MessageO",
            meta,
        );
        (meta as usize, desc as usize)
    });
    (meta as *const c_void, desc as *const c_void)
}

extern "C" fn ma_ws_message(_request: usize) -> MetadataResponse {
    MetadataResponse { value: ws_message_meta().0, state: 0 }
}

extern "C" fn body_ws_send_noop(f: &mut crate::swiftcc::SwiftFrame) {
    // Release the @escaping completion closure context in arg2 (arg0 = &message, arg1 = fn, arg2 = ctx)
    let ctx = f.arg(2);
    if ctx >= 0x1000 && (ctx & 7) == 0 {
        crate::heap::swift_release(ctx as *mut crate::heap::SwiftHeapObject);
    }
}
crate::swift_entry!(obuntu_aot_ws_send_noop, body_ws_send_noop);

extern "C" fn body_ws_receive_noop(f: &mut crate::swiftcc::SwiftFrame) {
    // Release the @escaping completion closure context in arg1 (arg0 = fn, arg1 = ctx)
    let ctx = f.arg(1);
    if ctx >= 0x1000 && (ctx & 7) == 0 {
        crate::heap::swift_release(ctx as *mut crate::heap::SwiftHeapObject);
    }
}
crate::swift_entry!(obuntu_aot_ws_receive_noop, body_ws_receive_noop);

fn register_fnd_triple(
    syms: &mut HashMap<&'static str, usize>,
    ma_sym: &'static str,
    mn_sym: &'static str,
    n_sym: &'static str,
    rec: FoundationTypeRecord,
    ma_addr: usize,
) {
    syms.insert(ma_sym, ma_addr);
    syms.insert(mn_sym, rec.desc as usize);
    syms.insert(n_sym, rec.meta as usize);
}

// --- NSKeyedUnarchiver.unarchivedObject(ofClass:from:) ---

extern "C" fn body_unarchived_object_of_class(f: &mut crate::swiftcc::SwiftFrame) {
    init_foundation_classes();
    let cls_arg = f.arg(0) as *mut c_void;
    let data = SwiftData { w0: f.arg(1), w1: f.arg(2) };
    let nsdata = swift_data_bridge_to_objc(data);
    let unarchiver_cls = if f.self_ >= 0x1000 {
        f.self_ as *mut c_void
    } else {
        obuntu_abi_objc::runtime::objc_getClass(c"NSKeyedUnarchiver".as_ptr()) as *mut c_void
    };
    let mut err: *mut c_void = std::ptr::null_mut();
    let res = if !unarchiver_cls.is_null() && !nsdata.is_null() {
        obuntu_abi_objc::runtime::objc_msgSend(
            unarchiver_cls,
            obuntu_abi_objc::selector::intern_sel("unarchivedObjectOfClass:fromData:error:"),
            cls_arg as usize,
            nsdata as usize,
            &mut err as *mut *mut c_void as usize,
            0,
        )
    } else {
        std::ptr::null_mut()
    };
    if !nsdata.is_null() {
        obuntu_abi_objc::dispatch::objc_release(nsdata);
    }
    f.error = 0;
    f.ret1(if res.is_null() { 0 } else { obuntu_abi_objc::dispatch::objc_retain(res) as u64 });
}
crate::swift_entry!(obuntu_aot_unarchived_object_of_class, body_unarchived_object_of_class);

extern "C" fn body_noop_setter(_f: &mut crate::swiftcc::SwiftFrame) {}
crate::swift_entry!(obuntu_aot_foundation_noop_setter, body_noop_setter);

pub fn register_foundation_overlay_symbols(syms: &mut HashMap<&'static str, usize>) {
    let ft = foundation_types();

    // Type metadata (*Ma, *Mn, *N) for all Foundation overlay types
    register_fnd_triple(syms, "_$s10Foundation3URLVMa", "_$s10Foundation3URLVMn", "_$s10Foundation3URLVN", ft.t_url, ma_url as *const () as usize);
    register_fnd_triple(syms, "_$s10Foundation4DataVMa", "_$s10Foundation4DataVMn", "_$s10Foundation4DataVN", ft.t_data, ma_data as *const () as usize);
    register_fnd_triple(syms, "_$s10Foundation4DateVMa", "_$s10Foundation4DateVMn", "_$s10Foundation4DateVN", ft.t_date, ma_date as *const () as usize);
    register_fnd_triple(syms, "_$s10Foundation4UUIDVMa", "_$s10Foundation4UUIDVMn", "_$s10Foundation4UUIDVN", ft.t_uuid, ma_uuid as *const () as usize);
    register_fnd_triple(syms, "_$s10Foundation14DateComponentsVMa", "_$s10Foundation14DateComponentsVMn", "_$s10Foundation14DateComponentsVN", ft.t_date_components, ma_date_components as *const () as usize);
    register_fnd_triple(syms, "_$s10Foundation8CalendarVMa", "_$s10Foundation8CalendarVMn", "_$s10Foundation8CalendarVN", ft.t_calendar, ma_calendar as *const () as usize);
    register_fnd_triple(syms, "_$s10Foundation8TimeZoneVMa", "_$s10Foundation8TimeZoneVMn", "_$s10Foundation8TimeZoneVN", ft.t_time_zone, ma_time_zone as *const () as usize);
    register_fnd_triple(syms, "_$s10Foundation6LocaleVMa", "_$s10Foundation6LocaleVMn", "_$s10Foundation6LocaleVN", ft.t_locale, ma_locale as *const () as usize);
    register_fnd_triple(syms, "_$s10Foundation9IndexPathVMa", "_$s10Foundation9IndexPathVMn", "_$s10Foundation9IndexPathVN", ft.t_index_path, ma_index_path as *const () as usize);
    register_fnd_triple(syms, "_$s10Foundation8IndexSetVMa", "_$s10Foundation8IndexSetVMn", "_$s10Foundation8IndexSetVN", ft.t_index_set, ma_index_set as *const () as usize);
    register_fnd_triple(syms, "_$s10Foundation12CharacterSetVMa", "_$s10Foundation12CharacterSetVMn", "_$s10Foundation12CharacterSetVN", ft.t_character_set, ma_character_set as *const () as usize);
    register_fnd_triple(syms, "_$s10Foundation12NotificationVMa", "_$s10Foundation12NotificationVMn", "_$s10Foundation12NotificationVN", ft.t_notification, ma_notification as *const () as usize);
    register_fnd_triple(syms, "_$sSo18NSNotificationNameaMa", "_$sSo18NSNotificationNameaMn", "_$sSo18NSNotificationNameaN", ft.t_notification_name, ma_notification_name as *const () as usize);
    register_fnd_triple(syms, "_$s10Foundation11JSONDecoderCMa", "_$s10Foundation11JSONDecoderCMn", "_$s10Foundation11JSONDecoderCN", ft.t_json_decoder, ma_json_decoder as *const () as usize);
    register_fnd_triple(syms, "_$s10Foundation11JSONEncoderCMa", "_$s10Foundation11JSONEncoderCMn", "_$s10Foundation11JSONEncoderCN", ft.t_json_encoder, ma_json_encoder as *const () as usize);
    register_fnd_triple(syms, "_$s10Foundation19PropertyListDecoderCMa", "_$s10Foundation19PropertyListDecoderCMn", "_$s10Foundation19PropertyListDecoderCN", ft.t_plist_decoder, ma_plist_decoder as *const () as usize);
    register_fnd_triple(syms, "_$sSo9NSDecimalaMa", "_$sSo9NSDecimalaMn", "_$sSo9NSDecimalaN", ft.t_decimal, ma_decimal as *const () as usize);
    register_fnd_triple(syms, "_$s10Foundation7DecimalVMa", "_$s10Foundation7DecimalVMn", "_$s10Foundation7DecimalVN", ft.t_decimal, ma_decimal as *const () as usize);
    register_fnd_triple(syms, "_$s10Foundation10CocoaErrorVMa", "_$s10Foundation10CocoaErrorVMn", "_$s10Foundation10CocoaErrorVN", ft.t_cocoa_error, ma_cocoa_error as *const () as usize);
    register_fnd_triple(syms, "_$s10Foundation10CocoaErrorV4CodeVMa", "_$s10Foundation10CocoaErrorV4CodeVMn", "_$s10Foundation10CocoaErrorV4CodeVN", ft.t_cocoa_error_code, ma_cocoa_error_code as *const () as usize);
    register_fnd_triple(syms, "_$s10Foundation17URLResourceValuesVMa", "_$s10Foundation17URLResourceValuesVMn", "_$s10Foundation17URLResourceValuesVN", ft.t_url_resource_values, ma_url_resource_values as *const () as usize);
    register_fnd_triple(syms, "_$s10Foundation25NSFastEnumerationIteratorVMa", "_$s10Foundation25NSFastEnumerationIteratorVMn", "_$s10Foundation25NSFastEnumerationIteratorVN", ft.t_fast_enum_iter, ma_fast_enum_iter as *const () as usize);

    // Conformances for Decimal & CocoaError
    #[cfg(target_arch = "x86_64")]
    {
        let sq = crate::rt::known_protocol("SQ");
        let err_proto = crate::stdlib::stdlib_types().p_error as u64;
        let dec_eq = crate::conformance::define(ft.t_decimal.desc as u64, sq, None, |_| {
            vec![(1, crate::swift_entry_addr!(obuntu_aot_decimal_eq) as u64)]
        });
        let ce_code_eq = crate::conformance::define(ft.t_cocoa_error_code.desc as u64, sq, None, |_| {
            vec![(1, crate::swift_entry_addr!(obuntu_aot_cocoa_error_code_eq) as u64)]
        });
        let cferr_mc = crate::conformance::define(ft.t_cferror_ref.desc as u64, err_proto, None, |_| {
            vec![
                (1, crate::swift_entry_addr!(obuntu_aot_cferror_domain) as u64),
                (2, crate::swift_entry_addr!(obuntu_aot_cferror_code) as u64),
                (3, crate::swift_entry_addr!(obuntu_aot_cferror_userinfo) as u64),
                (4, crate::swift_entry_addr!(obuntu_aot_cferror_embedded) as u64),
            ]
        });
        syms.insert("_$sSo9NSDecimalaSQ10FoundationMc", dec_eq as usize);
        syms.insert("_$s10Foundation10CocoaErrorV4CodeVSQAAMc", ce_code_eq as usize);
        syms.insert("_$sSo10CFErrorRefas5Error10FoundationMc", cferr_mc as usize);
        let uuid_desc_mc = crate::conformance::define(
            ft.t_uuid.desc as u64,
            crate::rt::known_protocol("s23CustomStringConvertibleP"),
            None,
            |_| vec![(1, crate::swift_entry_addr!(obuntu_aot_uuid_string) as u64)],
        );
        syms.insert("_$s10Foundation4UUIDVs23CustomStringConvertibleAAMc", uuid_desc_mc as usize);
        let fast_enum_st = crate::conformance::define(
            ft.t_fast_enum_iter.desc as u64,
            crate::rt::known_protocol("St"),
            None,
            |_| {
                vec![
                    (crate::stdlib_collections::slot("_$s7ElementStTl"), crate::stdlib::stdlib_types().t_any.meta as u64),
                    (crate::stdlib_collections::slot("_$sSt4next7ElementQzSgyFTq"), crate::swift_entry_addr!(obuntu_aot_fo_fast_enum_next) as u64),
                ]
            },
        );
        syms.insert("_$s10Foundation25NSFastEnumerationIteratorVStAAMc", fast_enum_st as usize);
        syms.insert("_$s10Foundation24_getErrorDefaultUserInfoyyXlSgxs0C0RzlF", crate::swift_entry_addr!(obuntu_aot_get_error_default_userinfo));
        syms.insert("_$sSo9NSDecimala10FoundationE14integerLiteralABSi_tcfC", crate::swift_entry_addr!(obuntu_aot_decimal_from_int));
        syms.insert("_$sSo9NSDecimala10FoundationEyABSicfC", crate::swift_entry_addr!(obuntu_aot_decimal_from_int));
        syms.insert("_$sSo9NSDecimala10FoundationE1moiyA2B_ABtFZ", crate::swift_entry_addr!(obuntu_aot_decimal_mul));
        syms.insert("_$s10Foundation3powySo9NSDecimalaAD_SitF", crate::swift_entry_addr!(obuntu_aot_decimal_pow));
        syms.insert("_$sSo9NSDecimala10FoundationE11descriptionSSvg", crate::swift_entry_addr!(obuntu_aot_decimal_desc));
        syms.insert("_$sSo9NSDecimala10FoundationE6string6localeABSgSSh_AC6LocaleVSghtcfC", crate::swift_entry_addr!(obuntu_aot_decimal_from_str));
        syms.insert("_$s10Foundation10CocoaErrorV4CodeV8rawValueSivg", crate::swift_entry_addr!(obuntu_aot_cocoa_error_code_raw));
        syms.insert("_$s10Foundation10CocoaErrorV03_nsC0So7NSErrorCvg", crate::swift_entry_addr!(obuntu_aot_cocoa_error_ns));
        syms.insert("_$s10Foundation10CocoaErrorV5error_8userInfo3urls0C0_pAC4CodeV_SDys11AnyHashableVypGSgAA3URLVSgtFZ", crate::swift_entry_addr!(obuntu_aot_fo_cocoa_error_make));
    }
    for &(sym, f) in &[
        ("_$s10Foundation10CocoaErrorV14fileNoSuchFileAC4CodeVvgZ", ce_file_no_such_file as *const () as usize),
        ("_$s10Foundation10CocoaErrorV4CodeV14fileNoSuchFileAEvgZ", ce_file_no_such_file as *const () as usize),
        ("_$s10Foundation10CocoaErrorV18fileReadNoSuchFileAC4CodeVvgZ", ce_file_read_no_such_file as *const () as usize),
        ("_$s10Foundation10CocoaErrorV4CodeV18fileReadNoSuchFileAEvgZ", ce_file_read_no_such_file as *const () as usize),
        ("_$s10Foundation10CocoaErrorV4CodeV19fileReadCorruptFileAEvgZ", ce_file_read_corrupt_file as *const () as usize),
        ("_$s10Foundation10CocoaErrorV4CodeV25fileReadUnsupportedSchemeAEvgZ", ce_file_read_unsupported_scheme as *const () as usize),
        ("_$s10Foundation10CocoaErrorV4CodeV29fileReadUnknownStringEncodingAEvgZ", ce_file_read_unknown_encoding as *const () as usize),
        ("_$s10Foundation10CocoaErrorV4CodeV34fileReadInapplicableStringEncodingAEvgZ", ce_file_read_inapplicable_encoding as *const () as usize),
        ("_$s10Foundation10CocoaErrorV4CodeV16fileWriteUnknownAEvgZ", ce_file_write_unknown as *const () as usize),
        ("_$s10Foundation10CocoaErrorV19fileWriteFileExistsAC4CodeVvgZ", ce_file_write_file_exists as *const () as usize),
        ("_$s10Foundation10CocoaErrorV4CodeV19fileWriteFileExistsAEvgZ", ce_file_write_file_exists as *const () as usize),
        ("_$s10Foundation10CocoaErrorV4CodeV13userCancelledAEvgZ", ce_user_cancelled as *const () as usize),
        ("_$s10Foundation10CocoaErrorV4CodeV23propertyListReadCorruptAEvgZ", ce_plist_read_corrupt as *const () as usize),
        ("_$s10Foundation10CocoaErrorV4CodeV16coderReadCorruptAEvgZ", ce_coder_read_corrupt as *const () as usize),
    ] {
        syms.entry(sym).or_insert(f);
    }

    // Top-missing Foundation overlay method & bridge symbols
    #[cfg(target_arch = "x86_64")]
    let url_entries: &[(&'static str, usize)] = &[
        ("_$s10Foundation4UUIDVACycfC", crate::swift_entry_addr!(obuntu_aot_uuid_init)),
        ("_$s10Foundation4UUIDV4uuidACs5UInt8V_A15Ft_tcfC", crate::swift_entry_addr!(obuntu_aot_uuid_init_bytes)),
        ("_$s10Foundation4UUIDV10uuidStringACSgSSh_tcfC", crate::swift_entry_addr!(obuntu_aot_uuid_init_string)),
        ("_$s10Foundation4UUIDV10uuidStringACSgSS_tcfC", crate::swift_entry_addr!(obuntu_aot_uuid_init_string)),
        ("_$s10Foundation4UUIDV10uuidStringSSvg", crate::swift_entry_addr!(obuntu_aot_uuid_string)),
        ("_$s10Foundation4UUIDV11descriptionSSvg", crate::swift_entry_addr!(obuntu_aot_uuid_string)),
        ("_$s10Foundation4UUIDV2eeoiySbAC_ACtFZ", crate::swift_entry_addr!(obuntu_aot_uuid_eq)),
        ("_$s10Foundation4UUIDV19_bridgeToObjectiveCSo6NSUUIDCyF", crate::swift_entry_addr!(obuntu_aot_uuid_bridge_to_objc)),
        ("_$s10Foundation4UUIDV36_unconditionallyBridgeFromObjectiveCyACSo6NSUUIDCSgFZ", crate::swift_entry_addr!(obuntu_aot_uuid_bridge_from_objc)),
        ("_$s10Foundation4DateV8advanced2byACSd_tF", crate::swift_entry_addr!(obuntu_aot_date_advanced)),
        ("_$s10Foundation4DateV8distance2toSdAC_tF", crate::swift_entry_addr!(obuntu_aot_date_distance)),
        ("_$s10Foundation4DateV7compareySo18NSComparisonResultVACF", crate::swift_entry_addr!(obuntu_aot_date_compare)),
        ("_$s10Foundation4DateV9formattedSSyF", crate::swift_entry_addr!(obuntu_aot_date_description)),
        ("_$s10Foundation4DateV11descriptionSSvg", crate::swift_entry_addr!(obuntu_aot_date_description)),
        // Resilient Locale / Calendar / TimeZone overlays
    ];
    #[cfg(not(target_arch = "x86_64"))]
    let url_entries: &[(&'static str, usize)] = &[
        ("_$s10Foundation4UUIDVACycfC", swift_uuid_init as *const () as usize),
        ("_$s10Foundation4UUIDV10uuidStringSSvg", swift_uuid_string as *const () as usize),
        ("_$s10Foundation4UUIDV2eeoiySbAC_ACtFZ", swift_uuid_eq as *const () as usize),
    ];
    for &(k, v) in url_entries {
        syms.insert(k, v);
    }

    let methods: &[(&'static str, usize)] = &[
        // Date (resilient struct: indirect return via rax/x8, self via r13/x20)
        ("_$s10Foundation4DateVACycfC", crate::swift_entry_addr!(obuntu_aot_date_init_now)),
        ("_$s10Foundation4DateV3nowACvgZ", crate::swift_entry_addr!(obuntu_aot_date_init_now)),
        ("_$s10Foundation4DateV11distantPastACvgZ", crate::swift_entry_addr!(obuntu_aot_date_distant_past)),
        ("_$s10Foundation4DateV13distantFutureACvgZ", crate::swift_entry_addr!(obuntu_aot_date_distant_future)),
        ("_$s10Foundation4DateV21timeIntervalSince1970ACSd_tcfC", crate::swift_entry_addr!(obuntu_aot_date_init_since_1970)),
        ("_$s10Foundation4DateV026timeIntervalSinceReferenceB0ACSd_tcfC", crate::swift_entry_addr!(obuntu_aot_date_init_since_ref)),
        ("_$s10Foundation4DateV20timeIntervalSinceNowACSd_tcfC", crate::swift_entry_addr!(obuntu_aot_date_init_since_now)),
        ("_$s10Foundation4DateV18addingTimeIntervalyACSdF", crate::swift_entry_addr!(obuntu_aot_date_adding_ti)),
        ("_$s10Foundation4DateV15addTimeIntervalyySdF", crate::swift_entry_addr!(obuntu_aot_date_add_ti_mut)),
        ("_$s10Foundation4DateV17timeIntervalSinceySdACF", crate::swift_entry_addr!(obuntu_aot_date_ti_since)),
        ("_$s10Foundation4DateV21timeIntervalSince1970Sdvg", crate::swift_entry_addr!(obuntu_aot_date_get_1970)),
        ("_$s10Foundation4DateV026timeIntervalSinceReferenceB0Sdvg", crate::swift_entry_addr!(obuntu_aot_date_get_ref)),
        ("_$s10Foundation4DateV20timeIntervalSinceNowSdvg", crate::swift_entry_addr!(obuntu_aot_date_get_since_now)),
        ("_$s10Foundation4DateV1poiyA2C_SdtFZ", crate::swift_entry_addr!(obuntu_aot_date_add_op)),
        ("_$s10Foundation4DateV1soiyA2C_SdtFZ", crate::swift_entry_addr!(obuntu_aot_date_sub_op)),
        ("_$s10Foundation4DateV7compareySo18NSComparisonResultVACF", crate::swift_entry_addr!(obuntu_aot_date_compare)),
        ("_$s10Foundation4DateV026timeIntervalSinceReferenceB0SdvgZ", crate::swift_entry_addr!(obuntu_aot_date_static_ref_now)),
        ("_$s10Foundation4DateV2eeoiySbAC_ACtFZ", crate::swift_entry_addr!(obuntu_aot_date_eq)),
        ("_$s10Foundation4DateV1loiySbAC_ACtFZ", crate::swift_entry_addr!(obuntu_aot_date_lt)),
        ("_$s10Foundation4DateV1goiySbAC_ACtFZ", crate::swift_entry_addr!(obuntu_aot_date_gt)),
        ("_$s10Foundation4DateV2leoiySbAC_ACtFZ", crate::swift_entry_addr!(obuntu_aot_date_le)),
        ("_$s10Foundation4DateV2geoiySbAC_ACtFZ", crate::swift_entry_addr!(obuntu_aot_date_ge)),
        ("_$s10Foundation4DateV19_bridgeToObjectiveCSo6NSDateCyF", crate::swift_entry_addr!(obuntu_aot_date_bridge_to_objc)),
        ("_$s10Foundation4DateV36_unconditionallyBridgeFromObjectiveCyACSo6NSDateCSgFZ", crate::swift_entry_addr!(obuntu_aot_date_bridge_from_objc)),
        // Data
        ("_$s10Foundation4DataVACycfC", swift_data_init_empty as *const () as usize),
        ("_$s10Foundation4DataV5countSivg", swift_data_count as *const () as usize),
        ("_$s10Foundation4DataV19_bridgeToObjectiveCSo6NSDataCyF", swift_data_bridge_to_objc as *const () as usize),
        ("_$s10Foundation4DataV36_unconditionallyBridgeFromObjectiveCyACSo6NSDataCSgFZ", swift_data_bridge_from_objc as *const () as usize),
        ("_$s10Foundation4DataV11referencingACSo6NSDataCh_tcfC", swift_data_bridge_from_objc as *const () as usize),
        // NSKeyedUnarchiver / Coders
        ("_$sSo17NSKeyedUnarchiverC10FoundationE16unarchivedObject7ofClass4fromxSgxm_AC4DataVtKSo8NSObjectCRbzSo8NSCodingRzlFZ", crate::swift_entry_addr!(obuntu_aot_unarchived_object_of_class)),
        ("_$s10Foundation11JSONDecoderC11allowsJSON5SbvsTj", crate::swift_entry_addr!(obuntu_aot_foundation_noop_setter)),
        ("_$s10Foundation19PropertyListEncoderC12outputFormatSo010NSPropertycF0VvsTj", crate::swift_entry_addr!(obuntu_aot_foundation_noop_setter)),
        // Notification / Coders / Decimal
        ("_$s10Foundation12NotificationV19_bridgeToObjectiveCSo14NSNotificationCyF", crate::swift_entry_addr!(obuntu_aot_notification_bridge_to_objc)),
        ("_$s10Foundation12NotificationV4name6object8userInfoACSo18NSNotificationNamea_ypSgSDys11AnyHashableVypGSgtcfC", crate::swift_entry_addr!(obuntu_aot_notification_init)),
        ("_$s10Foundation12NotificationV4nameSo18NSNotificationNameavg", crate::swift_entry_addr!(obuntu_aot_notification_name)),
        ("_$s10Foundation12NotificationV6objectypSgvg", crate::swift_entry_addr!(obuntu_aot_notification_object)),
        ("_$s10Foundation12NotificationV8userInfoSDys11AnyHashableVypGSgvg", crate::swift_entry_addr!(obuntu_aot_notification_userinfo)),
        #[cfg(target_arch = "x86_64")]
        ("_$s10Foundation12NotificationV36_unconditionallyBridgeFromObjectiveCyACSo14NSNotificationCSgFZ", crate::swift_entry_addr!(obuntu_aot_notif_bridge_from_objc)),
        #[cfg(not(target_arch = "x86_64"))]
        ("_$s10Foundation12NotificationV36_unconditionallyBridgeFromObjectiveCyACSo14NSNotificationCSgFZ", swift_objc_wrapper_identity as *const () as usize),
        #[cfg(target_arch = "x86_64")]
        ("_$s10Foundation12NotificationV6objectypSgvg", crate::swift_entry_addr!(obuntu_aot_notif_object)),
        #[cfg(target_arch = "x86_64")]
        ("_$s10Foundation12NotificationV8userInfoSDys11AnyHashableVypGSgvg", crate::swift_entry_addr!(obuntu_aot_notif_user_info)),
        ("_$s10Foundation15ContiguousBytesP010withUnsafeC0yqd__qd__SWKXEKlFTj", crate::swift_entry_addr!(obuntu_aot_contiguous_bytes_with_unsafe)),
        ("_$s10Foundation17URLResourceValuesV03allC0SDySo16NSURLResourceKeyaypGvg", crate::swift_entry_addr!(obuntu_aot_url_rv_all_values)),
        ("_$sSo8NSNumberC10FoundationE14integerLiteralABSi_tcfC", crate::swift_entry_addr!(obuntu_aot_nsnumber_int_lit)),
        ("_$sSo8NSNumberC10FoundationE12floatLiteralABSd_tcfC", swift_nsnumber_float_lit as *const () as usize),
        ("_$sSo8NSStringC10FoundationE13stringLiteralABs12StaticStringV_tcfC", crate::swift_entry_addr!(obuntu_aot_nsstring_static_lit)),
        ("_$sSo8_NSRangeV10FoundationE_2inABx_q_tcSXRzSyR_SS5IndexV5BoundRtzr0_lufC", crate::swift_entry_addr!(obuntu_aot_nsrange_from_str_range)),
        ("_$s6Darwin4openys5Int32VSPys4Int8VG_ADtF", swift_darwin_open as *const () as usize),
        ("_$sSo18NSNotificationNamea8rawValueABSS_tcfC", swift_notification_name_init as *const () as usize),
        ("_$s10Foundation11JSONDecoderCACycfC", swift_json_decoder_init as *const () as usize),
        ("_$s10Foundation11JSONEncoderCACycfC", swift_json_encoder_init as *const () as usize),
        ("_$s10Foundation19PropertyListDecoderCACycfC", swift_plist_decoder_init as *const () as usize),
        #[cfg(target_arch = "x86_64")]
        ("_$sSo9NSDecimala10FoundationE19_bridgeToObjectiveCSo0A6NumberCyF", crate::swift_entry_addr!(obuntu_aot_decimal_bridge_to_objc)),
        #[cfg(not(target_arch = "x86_64"))]
        ("_$sSo9NSDecimala10FoundationE19_bridgeToObjectiveCSo0A6NumberCyF", swift_decimal_bridge_to_objc as *const () as usize),
        #[cfg(target_arch = "x86_64")]
        ("_$sSo9NSDecimala10FoundationEyABSdcfC", crate::swift_entry_addr!(obuntu_aot_decimal_init_double)),
        #[cfg(target_arch = "x86_64")]
        ("_$sSo9NSDecimala10FoundationE6string6localeABSgSSh_AC6LocaleVSghtcfC", crate::swift_entry_addr!(obuntu_aot_decimal_init_string)),
        #[cfg(target_arch = "x86_64")]
        ("_$sSo9NSDecimala10FoundationE2eeoiySbAB_ABtFZ", crate::swift_entry_addr!(obuntu_aot_decimal_eq)),
        #[cfg(target_arch = "x86_64")]
        ("_$sSo9NSDecimala10FoundationE4hash4intoys6HasherVz_tF", crate::swift_entry_addr!(obuntu_aot_decimal_hash_into)),
        #[cfg(target_arch = "x86_64")]
        ("_$sSo9NSDecimala10FoundationE11descriptionSSvg", crate::swift_entry_addr!(obuntu_aot_decimal_description)),
        // NSLocalizedString & String(localized:)
        ("_$s10Foundation17NSLocalizedString_9tableName6bundle5value7commentS2S_SSSgSo8NSBundleCS2StF", swift_foundation_ns_localized_string as *const () as usize),
        ("_$sSS10FoundationE9localized5table6bundle6locale7commentS2SAAE17LocalizationValueV_SSSgSo8NSBundleCSgAA6LocaleVs12StaticStringVSgtcfC", swift_string_init_localized as *const () as usize),
        ("_$sSS10FoundationE9localized12defaultValue5table6bundle6locale7commentSSs12StaticStringV_SSAAE012LocalizationD0VSSSgSo8NSBundleCSgAA6LocaleVAISgtcfC", swift_string_init_localized as *const () as usize),
        // Darwin overlay stdio / errno getters
        ("_$s6Darwin5stdinSpySo7__sFILEVGvg", swift_darwin_stdin as *const () as usize),
        ("_$s6Darwin6stdoutSpySo7__sFILEVGvg", swift_darwin_stdout as *const () as usize),
        ("_$s6Darwin6stderrSpySo7__sFILEVGvg", swift_darwin_stderr as *const () as usize),
        ("_$s6Darwin5errnos5Int32Vvg", swift_darwin_errno_get as *const () as usize),
        ("_$s6Darwin5errnos5Int32Vvs", swift_darwin_errno_set as *const () as usize),
        ("_$s6Darwin14POSIXErrorCodeO8rawValueACSgs5Int32V_tcfC", crate::swift_entry_addr!(obuntu_aot_posix_error_code_init)),
        // IOKit return code getters
        ("_$s5IOKit16kIOReturnSuccesss5Int32Vvg", swift_iokit_ret_success as *const () as usize),
        ("_$s5IOKit14kIOReturnErrors5Int32Vvg", swift_iokit_ret_error as *const () as usize),
        ("_$s5IOKit20kIOReturnBadArguments5Int32Vvg", swift_iokit_ret_bad_arg as *const () as usize),
        ("_$s5IOKit20kIOReturnUnsupporteds5Int32Vvg", swift_iokit_ret_unsupported as *const () as usize),
        ("_$s5IOKit17kIOReturnNotFounds5Int32Vvg", swift_iokit_ret_not_found as *const () as usize),
        // Primitive scalar -> NSNumber Foundation bridging
        ("_$sSd10FoundationE19_bridgeToObjectiveCSo8NSNumberCyF", swift_double_bridge_to_nsnumber as *const () as usize),
        ("_$sSf10FoundationE19_bridgeToObjectiveCSo8NSNumberCyF", swift_float_bridge_to_nsnumber as *const () as usize),
        ("_$s14CoreFoundation7CGFloatV0B0E19_bridgeToObjectiveCSo8NSNumberCyF", swift_double_bridge_to_nsnumber as *const () as usize),
        ("_$s12CoreGraphics7CGFloatV10FoundationE19_bridgeToObjectiveCSo8NSNumberCyF", swift_double_bridge_to_nsnumber as *const () as usize),
        ("_$sSi10FoundationE19_bridgeToObjectiveCSo8NSNumberCyF", swift_int_bridge_to_nsnumber as *const () as usize),
        ("_$ss5Int64V10FoundationE19_bridgeToObjectiveCSo8NSNumberCyF", swift_int_bridge_to_nsnumber as *const () as usize),
        ("_$ss5Int32V10FoundationE19_bridgeToObjectiveCSo8NSNumberCyF", swift_int32_bridge_to_nsnumber as *const () as usize),
        ("_$ss5Int16V10FoundationE19_bridgeToObjectiveCSo8NSNumberCyF", swift_int16_bridge_to_nsnumber as *const () as usize),
        ("_$ss4Int8V10FoundationE19_bridgeToObjectiveCSo8NSNumberCyF", swift_int8_bridge_to_nsnumber as *const () as usize),
        ("_$sSu10FoundationE19_bridgeToObjectiveCSo8NSNumberCyF", swift_uint_bridge_to_nsnumber as *const () as usize),
        ("_$ss6UInt64V10FoundationE19_bridgeToObjectiveCSo8NSNumberCyF", swift_uint_bridge_to_nsnumber as *const () as usize),
        ("_$ss6UInt32V10FoundationE19_bridgeToObjectiveCSo8NSNumberCyF", swift_uint32_bridge_to_nsnumber as *const () as usize),
        ("_$ss6UInt16V10FoundationE19_bridgeToObjectiveCSo8NSNumberCyF", swift_uint16_bridge_to_nsnumber as *const () as usize),
        ("_$ss5UInt8V10FoundationE19_bridgeToObjectiveCSo8NSNumberCyF", swift_uint8_bridge_to_nsnumber as *const () as usize),
        ("_$sSb10FoundationE19_bridgeToObjectiveCSo8NSNumberCyF", swift_bool_bridge_to_nsnumber as *const () as usize),
        // URLResourceValues
        ("_$s10Foundation3URLV14resourceValues7forKeysAA011URLResourceD0VShySo16NSURLResourceKeyaG_tKF", crate::swift_entry_addr!(obuntu_aot_url_resource_values)),
        ("_$s10Foundation3URLV14resourceValues7forKeys16fromBookmarkDataAA011URLResourceD0VSgShySo16NSURLResourceKeyaG_AA0I0VtFZ", crate::swift_entry_addr!(obuntu_aot_url_resource_values_bookmark)),
        ("_$s10Foundation17URLResourceValuesV11isDirectorySbSgvg", crate::swift_entry_addr!(obuntu_aot_url_rv_is_directory)),
        ("_$s10Foundation17URLResourceValuesV13isRegularFileSbSgvg", crate::swift_entry_addr!(obuntu_aot_url_rv_is_regular_file)),
        ("_$s10Foundation17URLResourceValuesV14isSymbolicLinkSbSgvg", crate::swift_entry_addr!(obuntu_aot_url_rv_is_symlink)),
        ("_$s10Foundation17URLResourceValuesV13volumeIsLocalSbSgvg", crate::swift_entry_addr!(obuntu_aot_url_rv_volume_is_local)),
        ("_$s10Foundation17URLResourceValuesV40volumeAvailableCapacityForImportantUsages5Int64VSgvg", crate::swift_entry_addr!(obuntu_aot_url_rv_volume_avail_i64)),
        ("_$s10Foundation17URLResourceValuesV23volumeAvailableCapacitySiSgvg", crate::swift_entry_addr!(obuntu_aot_url_rv_volume_avail_i64)),
        ("_$s10Foundation17URLResourceValuesV10isReadableSbSgvg", crate::swift_entry_addr!(obuntu_aot_url_rv_is_readable)),
        ("_$s10Foundation17URLResourceValuesV10isWritableSbSgvg", crate::swift_entry_addr!(obuntu_aot_url_rv_is_writable)),
        ("_$s10Foundation17URLResourceValuesV12isExecutableSbSgvg", crate::swift_entry_addr!(obuntu_aot_url_rv_is_executable)),
        ("_$s10Foundation17URLResourceValuesV8isHiddenSbSgvg", crate::swift_entry_addr!(obuntu_aot_url_rv_is_hidden)),
        ("_$s10Foundation17URLResourceValuesV11isAliasFileSbSgvg", crate::swift_entry_addr!(obuntu_aot_url_rv_false)),
        ("_$s10Foundation17URLResourceValuesV15isUserImmutableSbSgvg", crate::swift_entry_addr!(obuntu_aot_url_rv_false)),
        ("_$s10Foundation17URLResourceValuesV22UniformTypeIdentifiersE07contentE0AD6UTTypeVSgvg", crate::swift_entry_addr!(obuntu_aot_url_rv_content_type)),
        ("_$s10Foundation17URLResourceValuesV8fileSizeSiSgvg", crate::swift_entry_addr!(obuntu_aot_url_rv_file_size)),
        ("_$s10Foundation17URLResourceValuesV4pathSSSgvg", crate::swift_entry_addr!(obuntu_aot_url_rv_path)),
        ("_$s10Foundation17URLResourceValuesV4nameSSSgvg", crate::swift_entry_addr!(obuntu_aot_url_rv_name)),
        ("_$s10Foundation17URLResourceValuesV13localizedNameSSSgvg", crate::swift_entry_addr!(obuntu_aot_url_rv_name)),
        ("_$s10Foundation17URLResourceValuesV12creationDateAA0E0VSgvg", crate::swift_entry_addr!(obuntu_aot_url_rv_creation_date)),
        ("_$s10Foundation17URLResourceValuesV17contentAccessDateAA0F0VSgvg", crate::swift_entry_addr!(obuntu_aot_url_rv_access_date)),
        ("_$s10Foundation17URLResourceValuesV23contentModificationDateAA0G0VSgvg", crate::swift_entry_addr!(obuntu_aot_url_rv_mod_date)),
        // NSFastEnumerationIterator
        ("_$s10Foundation25NSFastEnumerationIteratorVyACSo0bC0_pcfC", crate::swift_entry_addr!(obuntu_aot_fo_fast_enum_init)),
        ("_$s10Foundation25NSFastEnumerationIteratorV4nextypSgyF", crate::swift_entry_addr!(obuntu_aot_fo_fast_enum_next)),
        ("_$sSo7NSArrayC10FoundationE12makeIteratorAC017NSFastEnumerationD0VyF", crate::swift_entry_addr!(obuntu_aot_fast_enum_make_iter)),
        ("_$sSo12NSOrderedSetC10FoundationE12makeIteratorAC017NSFastEnumerationE0VyF", crate::swift_entry_addr!(obuntu_aot_fast_enum_make_iter)),
        ("_$sSo5NSSetC10FoundationE12makeIteratorAC017NSFastEnumerationD0VyF", crate::swift_entry_addr!(obuntu_aot_fast_enum_make_iter)),
        // Foundation.Measurement<UnitType> & NSMeasurementFormatter
        ("_$s10Foundation11MeasurementVMa", ma_measurement as *const () as usize),
        ("_$s10Foundation11MeasurementVMn", measurement_descriptor() as usize),
        ("_$s10Foundation11MeasurementV5value4unitACyxGSd_xtcfC", crate::swift_entry_addr!(obuntu_aot_measurement_init)),
        ("_$s10Foundation11MeasurementV5valueSdvg", crate::swift_entry_addr!(obuntu_aot_measurement_get_value)),
        ("_$s10Foundation11MeasurementV5valueSdvs", crate::swift_entry_addr!(obuntu_aot_measurement_set_value)),
        ("_$s10Foundation11MeasurementV4unitxvg", crate::swift_entry_addr!(obuntu_aot_measurement_get_unit)),
        ("_$s10Foundation11MeasurementVAASo11NSDimensionCRbzrlE7convert2toyx_tF", crate::swift_entry_addr!(obuntu_aot_measurement_convert)),
        ("_$s10Foundation11MeasurementVAASo11NSDimensionCRbzrlE9converted2toACyxGx_tF", crate::swift_entry_addr!(obuntu_aot_measurement_converted)),
        ("_$sSo22NSMeasurementFormatterC10FoundationE6string4fromSSAC11MeasurementVyxG_tSo6NSUnitCRbzlF", crate::swift_entry_addr!(obuntu_aot_measurement_fmt_string)),
        // URLSessionWebSocketTask.Message
        ("_$sSo25NSURLSessionWebSocketTaskC10FoundationE7MessageOMa", ma_ws_message as *const () as usize),
        ("_$sSo25NSURLSessionWebSocketTaskC10FoundationE7MessageOMn", ws_message_meta().1 as usize),
        ("_$sSo25NSURLSessionWebSocketTaskC10FoundationE7MessageON", ws_message_meta().0 as usize),
        ("_$sSo25NSURLSessionWebSocketTaskC10FoundationE7MessageO4datayAeC4DataVcAEmFWC", (&WS_MSG_CASE_DATA as *const u32) as usize),
        ("_$sSo25NSURLSessionWebSocketTaskC10FoundationE7MessageO6stringyAESScAEmFWC", (&WS_MSG_CASE_STRING as *const u32) as usize),
        ("_$sSo25NSURLSessionWebSocketTaskC10FoundationE4send_17completionHandleryAbCE7MessageO_ys5Error_pSgctF", crate::swift_entry_addr!(obuntu_aot_ws_send_noop)),
        ("_$sSo25NSURLSessionWebSocketTaskC10FoundationE7receive17completionHandleryys6ResultOyAbCE7MessageOs5Error_pGc_tF", crate::swift_entry_addr!(obuntu_aot_ws_receive_noop)),
    ];
    crate::data_overlay::register_data_overlay_symbols(syms);
    for &(k, v) in methods {
        syms.insert(k, v);
    }
}

#[cfg(all(test, target_arch = "x86_64"))]
mod tests {
    use super::*;
    use crate::combine::tests::{symbols, BOTH};

    #[test]
    fn uuid_from_string_and_date_ops_work() {
        symbols();
        let uuid_ty = crate::rt::known_type("10Foundation4UUIDV");
        for arch in BOTH {
            let valid = SwiftString::from_bytes(b"550e8400-e29b-41d4-a716-446655440000");
            let mut out = [0u8; 24];
            arch.call(
                "_$s10Foundation4UUIDV10uuidStringACSgSSh_tcfC",
                0,
                out.as_mut_ptr() as u64,
                &[valid.count_and_flags, valid.object],
            );
            assert!(!crate::rt::is_nil(uuid_ty, out.as_ptr() as u64));
            let s = arch.call("_$s10Foundation4UUIDV10uuidStringSSvg", out.as_ptr() as u64, 0, &[]).ints;
            assert_eq!(
                SwiftString { count_and_flags: s[0], object: s[1] }.to_utf8_string(),
                "550E8400-E29B-41D4-A716-446655440000"
            );

            let bad = SwiftString::from_bytes(b"not-a-uuid");
            let mut out_bad = [0u8; 24];
            arch.call(
                "_$s10Foundation4UUIDV10uuidStringACSgSSh_tcfC",
                0,
                out_bad.as_mut_ptr() as u64,
                &[bad.count_and_flags, bad.object],
            );
            assert!(crate::rt::is_nil(uuid_ty, out_bad.as_ptr() as u64));

            let a = 100.0f64.to_bits();
            let b = 150.0f64.to_bits();
            assert_eq!(
                arch.call("_$s10Foundation4DateV7compareySo18NSComparisonResultVACF", &a as *const u64 as u64, 0, &[&b as *const u64 as u64]).ints[0] as isize,
                -1
            );
        }
    }
}
