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
use obuntu_abi_foundation::payload::payload_ref;
use obuntu_abi_foundation::strings::{nsstring_from_str, nsstring_to_string};
use obuntu_abi_foundation::url_date::{
    nsdate_from_unix_secs, nsdate_to_unix_secs, nsurl_file_path, nsurl_from_string,
    nsurl_to_path, UrlData,
};
use obuntu_abi_foundation::values::nsnumber_double;
use obuntu_abi_objc::runtime::{
    is_objc_instance, objc_getClass, objc_msgSend, objc_release, objc_retain,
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
        if self.nsurl.is_null() {
            return String::new();
        }
        if let Some(u) = unsafe { payload_ref::<UrlData>(self.nsurl) } {
            return u.raw.clone();
        }
        let ns = objc_msgSend(self.nsurl, intern_sel("absoluteString"), 0, 0, 0, 0);
        nsstring_to_string(ns).unwrap_or_default()
    }
}

pub extern "C" fn swift_url_init_string(s: SwiftString) -> SwiftURL {
    init_foundation_classes();
    let raw = s.to_utf8_string();
    if raw.is_empty() || raw.contains(' ') {
        return SwiftURL {
            nsurl: std::ptr::null_mut(),
        };
    }
    SwiftURL {
        nsurl: nsurl_from_string(&raw),
    }
}

pub extern "C" fn swift_url_init_file_path(path: SwiftString) -> SwiftURL {
    init_foundation_classes();
    let p = path.to_utf8_string();
    SwiftURL {
        nsurl: nsurl_file_path(&p),
    }
}

pub extern "C" fn swift_url_init_file_path_dir(path: SwiftString, _is_dir: bool) -> SwiftURL {
    swift_url_init_file_path(path)
}

fn extract_url_parts(url: SwiftURL) -> Option<UrlData> {
    if url.nsurl.is_null() {
        return None;
    }
    if let Some(u) = unsafe { payload_ref::<UrlData>(url.nsurl) } {
        return Some(u.clone());
    }
    if let Some(p) = nsurl_to_path(url.nsurl) {
        return Some(UrlData {
            raw: format!("file://{p}"),
            scheme: "file".to_owned(),
            host: String::new(),
            path: p,
            query: String::new(),
            is_file: true,
        });
    }
    None
}

fn rebuild_url_with_path(base: &UrlData, new_path: &str) -> SwiftURL {
    init_foundation_classes();
    if base.is_file || base.scheme.eq_ignore_ascii_case("file") || base.scheme.is_empty() {
        return SwiftURL {
            nsurl: nsurl_file_path(new_path),
        };
    }
    let mut out = String::new();
    out.push_str(&base.scheme);
    out.push_str("://");
    out.push_str(&base.host);
    if !new_path.is_empty() && !new_path.starts_with('/') {
        out.push('/');
    }
    out.push_str(new_path);
    if !base.query.is_empty() {
        out.push('?');
        out.push_str(&base.query);
    }
    SwiftURL {
        nsurl: nsurl_from_string(&out),
    }
}

fn join_url_path(base_path: &str, comp: &str) -> String {
    let part = comp.trim_start_matches('/');
    if part.is_empty() {
        return base_path.to_owned();
    }
    let trimmed = base_path.trim_end_matches('/');
    if trimmed.is_empty() {
        format!("/{part}")
    } else {
        format!("{trimmed}/{part}")
    }
}

fn normalize_url_path(path: &str) -> String {
    let leading_slash = path.starts_with('/');
    let mut stack: Vec<&str> = Vec::new();
    for seg in path.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                stack.pop();
            }
            other => stack.push(other),
        }
    }
    let joined = stack.join("/");
    if leading_slash {
        format!("/{joined}")
    } else {
        joined
    }
}

pub fn url_appending_path_component(url: SwiftURL, comp: &str, _is_dir: bool) -> SwiftURL {
    init_foundation_classes();
    let Some(parts) = extract_url_parts(url) else {
        let p = join_url_path("", comp);
        return SwiftURL {
            nsurl: nsurl_file_path(&p),
        };
    };
    let joined = join_url_path(&parts.path, comp);
    rebuild_url_with_path(&parts, &joined)
}

pub fn url_deleting_last_path_component(url: SwiftURL) -> SwiftURL {
    init_foundation_classes();
    let Some(parts) = extract_url_parts(url) else {
        return SwiftURL {
            nsurl: nsurl_file_path("/"),
        };
    };
    let trimmed = parts.path.trim_end_matches('/');
    let parent = match trimmed.rfind('/') {
        Some(0) => "/",
        Some(idx) => &trimmed[..idx],
        None => {
            if parts.is_file { "/" } else { "" }
        }
    };
    rebuild_url_with_path(&parts, parent)
}

pub fn url_deleting_path_extension(url: SwiftURL) -> SwiftURL {
    init_foundation_classes();
    let Some(parts) = extract_url_parts(url) else {
        return url;
    };
    let trimmed = parts.path.trim_end_matches('/');
    let last_slash = trimmed.rfind('/').map(|i| i + 1).unwrap_or(0);
    let fname = &trimmed[last_slash..];
    if let Some(dot) = fname.rfind('.') {
        if dot > 0 {
            let stripped = format!("{}{}", &trimmed[..last_slash], &fname[..dot]);
            return rebuild_url_with_path(&parts, &stripped);
        }
    }
    rebuild_url_with_path(&parts, &parts.path)
}

pub fn url_last_path_component_str(url: SwiftURL) -> String {
    let Some(parts) = extract_url_parts(url) else {
        return String::new();
    };
    if parts.path == "/" {
        return "/".to_owned();
    }
    let trimmed = parts.path.trim_end_matches('/');
    match trimmed.rfind('/') {
        Some(idx) => trimmed[idx + 1..].to_owned(),
        None => trimmed.to_owned(),
    }
}

pub fn url_path_extension_str(url: SwiftURL) -> String {
    let last = url_last_path_component_str(url);
    if let Some(dot) = last.rfind('.') {
        if dot > 0 && dot + 1 < last.len() {
            return last[dot + 1..].to_owned();
        }
    }
    String::new()
}

pub fn url_is_file(url: SwiftURL) -> bool {
    extract_url_parts(url).is_some_and(|u| u.is_file || u.scheme.eq_ignore_ascii_case("file"))
}

pub fn url_standardized(url: SwiftURL) -> SwiftURL {
    init_foundation_classes();
    let Some(parts) = extract_url_parts(url) else {
        return url;
    };
    let norm = normalize_url_path(&parts.path);
    rebuild_url_with_path(&parts, &norm)
}

pub extern "C" fn swift_url_absolute_string(url: SwiftURL) -> SwiftString {
    SwiftString::from_bytes(url.absolute_string().as_bytes())
}

pub extern "C" fn swift_url_path(url: SwiftURL) -> SwiftString {
    if let Some(parts) = extract_url_parts(url) {
        return SwiftString::from_bytes(parts.path.as_bytes());
    }
    SwiftString::from_bytes(&[])
}

pub extern "C" fn swift_url_last_path_component(url: SwiftURL) -> SwiftString {
    let s = url_last_path_component_str(url);
    SwiftString::from_bytes(s.as_bytes())
}

pub extern "C" fn swift_url_path_extension(url: SwiftURL) -> SwiftString {
    let s = url_path_extension_str(url);
    SwiftString::from_bytes(s.as_bytes())
}

pub extern "C" fn swift_url_is_file_url(url: SwiftURL) -> bool {
    url_is_file(url)
}

pub extern "C" fn swift_url_appending_path_component(
    url: SwiftURL,
    comp: SwiftString,
    is_dir: bool,
) -> SwiftURL {
    url_appending_path_component(url, &comp.to_utf8_string(), is_dir)
}

pub extern "C" fn swift_url_deleting_last_path_component(url: SwiftURL) -> SwiftURL {
    url_deleting_last_path_component(url)
}

pub extern "C" fn swift_url_deleting_path_extension(url: SwiftURL) -> SwiftURL {
    url_deleting_path_extension(url)
}

pub extern "C" fn swift_url_standardized(url: SwiftURL) -> SwiftURL {
    url_standardized(url)
}

pub extern "C" fn swift_url_bridge_to_objc(url: SwiftURL) -> *mut c_void {
    init_foundation_classes();
    if !url.nsurl.is_null() && is_objc_instance(url.nsurl) {
        objc_retain(url.nsurl);
    }
    url.nsurl
}

pub extern "C" fn swift_url_bridge_from_objc(nsurl: *mut c_void) -> SwiftURL {
    init_foundation_classes();
    if nsurl.is_null() {
        return SwiftURL {
            nsurl: nsurl_from_string(""),
        };
    }
    if is_objc_instance(nsurl) {
        objc_retain(nsurl);
    }
    SwiftURL { nsurl }
}

// --- Darwin x86_64 `swiftcc` entry points for resilient `Foundation.URL` ---
// On x86_64 `swiftcc`, resilient `URL` methods receive `&self` / `&mut self` in `r13`
// and write `-> URL` / `-> URL?` results indirectly through `rax` (`frame.indirect`).

fn read_swift_url_self(f: &SwiftFrame) -> SwiftURL {
    let raw = f.self_ as usize;
    if raw >= 0x1000 && raw < 0x0000_8000_0000_0000 && (raw & 7) == 0 {
        let ptr = raw as *mut c_void;
        if is_objc_instance(ptr) {
            return SwiftURL { nsurl: ptr };
        }
        let inner = unsafe { *(raw as *const *mut c_void) };
        return SwiftURL { nsurl: inner };
    }
    let arg0 = f.arg(0) as *mut c_void;
    if is_objc_instance(arg0) {
        return SwiftURL { nsurl: arg0 };
    }
    SwiftURL {
        nsurl: std::ptr::null_mut(),
    }
}

fn mutate_swift_url_self(f: &SwiftFrame, new_url: SwiftURL) {
    let raw = f.self_ as usize;
    if raw >= 0x1000 && raw < 0x0000_8000_0000_0000 && (raw & 7) == 0 {
        let slot = raw as *mut *mut c_void;
        let old = unsafe { *slot };
        if !new_url.nsurl.is_null() && is_objc_instance(new_url.nsurl) {
            objc_retain(new_url.nsurl);
        }
        unsafe {
            *slot = new_url.nsurl;
        }
        if !old.is_null() && old != new_url.nsurl && is_objc_instance(old) {
            objc_release(old);
        }
    }
}

fn frame_swift_string(f: &SwiftFrame, idx: usize) -> SwiftString {
    SwiftString {
        count_and_flags: f.arg(idx),
        object: f.arg(idx + 1),
    }
}

extern "C" fn body_url_init_string(f: &mut SwiftFrame) {
    let u = swift_url_init_string(frame_swift_string(f, 0));
    f.write_indirect_u64(u.nsurl as u64);
}

extern "C" fn body_url_init_file_path(f: &mut SwiftFrame) {
    let u = swift_url_init_file_path(frame_swift_string(f, 0));
    f.write_indirect_u64(u.nsurl as u64);
}

extern "C" fn body_url_init_file_path_dir(f: &mut SwiftFrame) {
    let u = swift_url_init_file_path_dir(frame_swift_string(f, 0), (f.arg(2) & 1) != 0);
    f.write_indirect_u64(u.nsurl as u64);
}

extern "C" fn body_url_mut_append_path_dir(f: &mut SwiftFrame) {
    let cur = read_swift_url_self(f);
    let comp = frame_swift_string(f, 0).to_utf8_string();
    let is_dir = (f.arg(2) & 1) != 0;
    let next = url_appending_path_component(cur, &comp, is_dir);
    mutate_swift_url_self(f, next);
}

extern "C" fn body_url_mut_append_path(f: &mut SwiftFrame) {
    let cur = read_swift_url_self(f);
    let comp = frame_swift_string(f, 0).to_utf8_string();
    let next = url_appending_path_component(cur, &comp, false);
    mutate_swift_url_self(f, next);
}

extern "C" fn body_url_appending_path_dir(f: &mut SwiftFrame) {
    let cur = read_swift_url_self(f);
    let comp = frame_swift_string(f, 0).to_utf8_string();
    let is_dir = (f.arg(2) & 1) != 0;
    let next = url_appending_path_component(cur, &comp, is_dir);
    f.write_indirect_u64(next.nsurl as u64);
}

extern "C" fn body_url_appending_path(f: &mut SwiftFrame) {
    let cur = read_swift_url_self(f);
    let comp = frame_swift_string(f, 0).to_utf8_string();
    let next = url_appending_path_component(cur, &comp, false);
    f.write_indirect_u64(next.nsurl as u64);
}

extern "C" fn body_url_deleting_last(f: &mut SwiftFrame) {
    let cur = read_swift_url_self(f);
    let next = url_deleting_last_path_component(cur);
    f.write_indirect_u64(next.nsurl as u64);
}

extern "C" fn body_url_mut_delete_last(f: &mut SwiftFrame) {
    let cur = read_swift_url_self(f);
    let next = url_deleting_last_path_component(cur);
    mutate_swift_url_self(f, next);
}

extern "C" fn body_url_deleting_ext(f: &mut SwiftFrame) {
    let cur = read_swift_url_self(f);
    let next = url_deleting_path_extension(cur);
    f.write_indirect_u64(next.nsurl as u64);
}

extern "C" fn body_url_last_comp(f: &mut SwiftFrame) {
    let cur = read_swift_url_self(f);
    let s = swift_url_last_path_component(cur);
    f.ret2(s.count_and_flags, s.object);
}

extern "C" fn body_url_path_ext(f: &mut SwiftFrame) {
    let cur = read_swift_url_self(f);
    let s = swift_url_path_extension(cur);
    f.ret2(s.count_and_flags, s.object);
}

extern "C" fn body_url_path(f: &mut SwiftFrame) {
    let cur = read_swift_url_self(f);
    let s = swift_url_path(cur);
    f.ret2(s.count_and_flags, s.object);
}

extern "C" fn body_url_abs_string(f: &mut SwiftFrame) {
    let cur = read_swift_url_self(f);
    let s = swift_url_absolute_string(cur);
    f.ret2(s.count_and_flags, s.object);
}

extern "C" fn body_url_is_file(f: &mut SwiftFrame) {
    let cur = read_swift_url_self(f);
    f.ret1(url_is_file(cur) as u64);
}

extern "C" fn body_url_standardized(f: &mut SwiftFrame) {
    let cur = read_swift_url_self(f);
    let next = url_standardized(cur);
    f.write_indirect_u64(next.nsurl as u64);
}

extern "C" fn body_url_to_objc(f: &mut SwiftFrame) {
    let cur = read_swift_url_self(f);
    let ns = swift_url_bridge_to_objc(cur);
    f.ret1(ns as u64);
}

extern "C" fn body_url_from_objc(f: &mut SwiftFrame) {
    let ns = f.arg(0) as *mut c_void;
    let u = swift_url_bridge_from_objc(ns);
    f.write_indirect_u64(u.nsurl as u64);
}

#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_url_init_string, body_url_init_string);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_url_init_file_path, body_url_init_file_path);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_url_init_file_path_dir, body_url_init_file_path_dir);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_url_mut_append_path_dir, body_url_mut_append_path_dir);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_url_mut_append_path, body_url_mut_append_path);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_url_appending_path_dir, body_url_appending_path_dir);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_url_appending_path, body_url_appending_path);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_url_deleting_last, body_url_deleting_last);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_url_mut_delete_last, body_url_mut_delete_last);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_url_deleting_ext, body_url_deleting_ext);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_url_last_comp, body_url_last_comp);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_url_path_ext, body_url_path_ext);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_url_path, body_url_path);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_url_abs_string, body_url_abs_string);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_url_is_file, body_url_is_file);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_url_standardized, body_url_standardized);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_url_to_objc, body_url_to_objc);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_url_from_objc, body_url_from_objc);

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
        let hex: String = s.chars().filter(|&c| c != '-').collect();
        if hex.len() != 32 {
            return None;
        }
        let mut bytes = [0u8; 16];
        for (i, slot) in bytes.iter_mut().enumerate() {
            *slot = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok()?;
        }
        Some(Self { bytes })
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
crate::swift_entry!(obuntu_aot_uuid_init, body_uuid_init);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_uuid_string, body_uuid_string);
#[cfg(target_arch = "x86_64")]
crate::swift_entry!(obuntu_aot_uuid_eq, body_uuid_eq);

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
}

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
        t_url: make_fnd_ref_type("10Foundation3URLV", "URL"),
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

    // Top-missing Foundation overlay method & bridge symbols
    #[cfg(target_arch = "x86_64")]
    let url_entries: &[(&'static str, usize)] = &[
        ("_$s10Foundation3URLV6stringACSgSSh_tcfC", crate::swift_entry_addr!(obuntu_aot_url_init_string)),
        ("_$s10Foundation3URLV6stringACSgSS_tcfC", crate::swift_entry_addr!(obuntu_aot_url_init_string)),
        ("_$s10Foundation3URLV15fileURLWithPathACSSh_tcfC", crate::swift_entry_addr!(obuntu_aot_url_init_file_path)),
        ("_$s10Foundation3URLV15fileURLWithPathACSS_tcfC", crate::swift_entry_addr!(obuntu_aot_url_init_file_path)),
        ("_$s10Foundation3URLV15fileURLWithPath11isDirectoryACSSh_SbtcfC", crate::swift_entry_addr!(obuntu_aot_url_init_file_path_dir)),
        ("_$s10Foundation3URLV15fileURLWithPath11isDirectoryACSS_SbtcfC", crate::swift_entry_addr!(obuntu_aot_url_init_file_path_dir)),
        ("_$s10Foundation3URLV19appendPathComponent_11isDirectoryySS_SbtF", crate::swift_entry_addr!(obuntu_aot_url_mut_append_path_dir)),
        ("_$s10Foundation3URLV19appendPathComponentyySSF", crate::swift_entry_addr!(obuntu_aot_url_mut_append_path)),
        ("_$s10Foundation3URLV22appendingPathComponent_11isDirectoryACSS_SbtF", crate::swift_entry_addr!(obuntu_aot_url_appending_path_dir)),
        ("_$s10Foundation3URLV22appendingPathComponentyACSSF", crate::swift_entry_addr!(obuntu_aot_url_appending_path)),
        ("_$s10Foundation3URLV25deletingLastPathComponentACyF", crate::swift_entry_addr!(obuntu_aot_url_deleting_last)),
        ("_$s10Foundation3URLV23deleteLastPathComponentyyF", crate::swift_entry_addr!(obuntu_aot_url_mut_delete_last)),
        ("_$s10Foundation3URLV21deletingPathExtensionACyF", crate::swift_entry_addr!(obuntu_aot_url_deleting_ext)),
        ("_$s10Foundation3URLV17lastPathComponentSSvg", crate::swift_entry_addr!(obuntu_aot_url_last_comp)),
        ("_$s10Foundation3URLV13pathExtensionSSvg", crate::swift_entry_addr!(obuntu_aot_url_path_ext)),
        ("_$s10Foundation3URLV4pathSSvg", crate::swift_entry_addr!(obuntu_aot_url_path)),
        ("_$s10Foundation3URLV14absoluteStringSSvg", crate::swift_entry_addr!(obuntu_aot_url_abs_string)),
        ("_$s10Foundation3URLV9isFileURLSbvg", crate::swift_entry_addr!(obuntu_aot_url_is_file)),
        ("_$s10Foundation3URLV12standardizedACvg", crate::swift_entry_addr!(obuntu_aot_url_standardized)),
        ("_$s10Foundation3URLV19standardizedFileURLACvg", crate::swift_entry_addr!(obuntu_aot_url_standardized)),
        ("_$s10Foundation3URLV19_bridgeToObjectiveCSo5NSURLCyF", crate::swift_entry_addr!(obuntu_aot_url_to_objc)),
        ("_$s10Foundation3URLV36_unconditionallyBridgeFromObjectiveCyACSo5NSURLCSgFZ", crate::swift_entry_addr!(obuntu_aot_url_from_objc)),
        ("_$s10Foundation4UUIDVACycfC", crate::swift_entry_addr!(obuntu_aot_uuid_init)),
        ("_$s10Foundation4UUIDV10uuidStringSSvg", crate::swift_entry_addr!(obuntu_aot_uuid_string)),
        ("_$s10Foundation4UUIDV2eeoiySbAC_ACtFZ", crate::swift_entry_addr!(obuntu_aot_uuid_eq)),
        // Resilient Locale / Calendar / TimeZone overlays
    ];
    #[cfg(not(target_arch = "x86_64"))]
    let url_entries: &[(&'static str, usize)] = &[
        ("_$s10Foundation3URLV6stringACSgSSh_tcfC", swift_url_init_string as *const () as usize),
        ("_$s10Foundation3URLV6stringACSgSS_tcfC", swift_url_init_string as *const () as usize),
        ("_$s10Foundation3URLV15fileURLWithPathACSSh_tcfC", swift_url_init_file_path as *const () as usize),
        ("_$s10Foundation3URLV15fileURLWithPathACSS_tcfC", swift_url_init_file_path as *const () as usize),
        ("_$s10Foundation3URLV15fileURLWithPath11isDirectoryACSSh_SbtcfC", swift_url_init_file_path_dir as *const () as usize),
        ("_$s10Foundation3URLV15fileURLWithPath11isDirectoryACSS_SbtcfC", swift_url_init_file_path_dir as *const () as usize),
        ("_$s10Foundation3URLV19appendPathComponent_11isDirectoryySS_SbtF", swift_url_appending_path_component as *const () as usize),
        ("_$s10Foundation3URLV19appendPathComponentyySSF", swift_url_appending_path_component as *const () as usize),
        ("_$s10Foundation3URLV22appendingPathComponent_11isDirectoryACSS_SbtF", swift_url_appending_path_component as *const () as usize),
        ("_$s10Foundation3URLV22appendingPathComponentyACSSF", swift_url_appending_path_component as *const () as usize),
        ("_$s10Foundation3URLV25deletingLastPathComponentACyF", swift_url_deleting_last_path_component as *const () as usize),
        ("_$s10Foundation3URLV23deleteLastPathComponentyyF", swift_url_deleting_last_path_component as *const () as usize),
        ("_$s10Foundation3URLV21deletingPathExtensionACyF", swift_url_deleting_path_extension as *const () as usize),
        ("_$s10Foundation3URLV17lastPathComponentSSvg", swift_url_last_path_component as *const () as usize),
        ("_$s10Foundation3URLV13pathExtensionSSvg", swift_url_path_extension as *const () as usize),
        ("_$s10Foundation3URLV4pathSSvg", swift_url_path as *const () as usize),
        ("_$s10Foundation3URLV14absoluteStringSSvg", swift_url_absolute_string as *const () as usize),
        ("_$s10Foundation3URLV9isFileURLSbvg", swift_url_is_file_url as *const () as usize),
        ("_$s10Foundation3URLV12standardizedACvg", swift_url_standardized as *const () as usize),
        ("_$s10Foundation3URLV19standardizedFileURLACvg", swift_url_standardized as *const () as usize),
        ("_$s10Foundation3URLV19_bridgeToObjectiveCSo5NSURLCyF", swift_url_bridge_to_objc as *const () as usize),
        ("_$s10Foundation3URLV36_unconditionallyBridgeFromObjectiveCyACSo5NSURLCSgFZ", swift_url_bridge_from_objc as *const () as usize),
        ("_$s10Foundation4UUIDVACycfC", swift_uuid_init as *const () as usize),
        ("_$s10Foundation4UUIDV10uuidStringSSvg", swift_uuid_string as *const () as usize),
        ("_$s10Foundation4UUIDV2eeoiySbAC_ACtFZ", swift_uuid_eq as *const () as usize),
    ];
    for &(k, v) in url_entries {
        syms.insert(k, v);
    }

    let methods: &[(&'static str, usize)] = &[
        // Date
        ("_$s10Foundation4DateVACycfC", swift_date_init_now as *const () as usize),
        ("_$s10Foundation4DateV3nowACvgZ", swift_date_init_now as *const () as usize),
        ("_$s10Foundation4DateV21timeIntervalSince1970ACSd_tcfC", swift_date_init_since_1970 as *const () as usize),
        ("_$s10Foundation4DateV026timeIntervalSinceReferenceB0ACSd_tcfC", swift_date_init_since_ref as *const () as usize),
        ("_$s10Foundation4DateV20timeIntervalSinceNowACSd_tcfC", swift_date_init_since_now as *const () as usize),
        ("_$s10Foundation4DateV17timeIntervalSinceySdACF", swift_date_time_interval_since as *const () as usize),
        ("_$s10Foundation4DateV21timeIntervalSince1970Sdvg", swift_date_get_1970 as *const () as usize),
        ("_$s10Foundation4DateV026timeIntervalSinceReferenceB0Sdvg", swift_date_get_ref as *const () as usize),
        ("_$s10Foundation4DateV026timeIntervalSinceReferenceB0SdvgZ", swift_date_static_ref_now as *const () as usize),
        ("_$s10Foundation4DateV2eeoiySbAC_ACtFZ", swift_date_eq as *const () as usize),
        ("_$s10Foundation4DateV1loiySbAC_ACtFZ", swift_date_lt as *const () as usize),
        ("_$s10Foundation4DateV1goiySbAC_ACtFZ", swift_date_gt as *const () as usize),
        ("_$s10Foundation4DateV19_bridgeToObjectiveCSo6NSDateCyF", swift_date_bridge_to_objc as *const () as usize),
        ("_$s10Foundation4DateV36_unconditionallyBridgeFromObjectiveCyACSo6NSDateCSgFZ", swift_date_bridge_from_objc as *const () as usize),
        // Data
        ("_$s10Foundation4DataVACycfC", swift_data_init_empty as *const () as usize),
        ("_$s10Foundation4DataV5countSivg", swift_data_count as *const () as usize),
        ("_$s10Foundation4DataV19_bridgeToObjectiveCSo6NSDataCyF", swift_data_bridge_to_objc as *const () as usize),
        ("_$s10Foundation4DataV36_unconditionallyBridgeFromObjectiveCyACSo6NSDataCSgFZ", swift_data_bridge_from_objc as *const () as usize),
        // Notification / Coders / Decimal
        ("_$s10Foundation12NotificationV19_bridgeToObjectiveCSo14NSNotificationCyF", swift_notification_bridge_to_objc as *const () as usize),
        ("_$s10Foundation12NotificationV36_unconditionallyBridgeFromObjectiveCyACSo14NSNotificationCSgFZ", swift_objc_wrapper_identity as *const () as usize),
        ("_$sSo18NSNotificationNamea8rawValueABSS_tcfC", swift_notification_name_init as *const () as usize),
        ("_$s10Foundation11JSONDecoderCACycfC", swift_json_decoder_init as *const () as usize),
        ("_$s10Foundation11JSONEncoderCACycfC", swift_json_encoder_init as *const () as usize),
        ("_$s10Foundation19PropertyListDecoderCACycfC", swift_plist_decoder_init as *const () as usize),
        ("_$sSo9NSDecimala10FoundationE19_bridgeToObjectiveCSo0A6NumberCyF", swift_decimal_bridge_to_objc as *const () as usize),
        // NSLocalizedString & String(localized:)
        ("_$s10Foundation17NSLocalizedString_9tableName6bundle5value7commentS2S_SSSgSo8NSBundleCS2StF", swift_foundation_ns_localized_string as *const () as usize),
        ("_$sSS10FoundationE9localized5table6bundle6locale7commentS2SAAE17LocalizationValueV_SSSgSo8NSBundleCSgAA6LocaleVs12StaticStringVSgtcfC", swift_string_init_localized as *const () as usize),
        ("_$sSS10FoundationE9localized12defaultValue5table6bundle6locale7commentSSs12StaticStringV_SSAAE012LocalizationD0VSSSgSo8NSBundleCSgAA6LocaleVAISgtcfC", swift_string_init_localized as *const () as usize),
    ];
    crate::data_overlay::register_data_overlay_symbols(syms);
    for &(k, v) in methods {
        syms.insert(k, v);
    }
}
