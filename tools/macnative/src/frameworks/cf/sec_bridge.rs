//! Small helpers so Security and IOKit can build CoreFoundation values.

use super::{export_cell, release, retain, type_id, CFTypeRef, TYPE_BOOLEAN, TYPE_NUMBER, TYPE_STRING};
use std::sync::atomic::{AtomicU64, Ordering};

pub fn export_object(cell: &'static AtomicU64, obj: CFTypeRef) -> u64 {
    if cell.load(Ordering::Acquire) == 0 {
        let kept = retain(obj);
        if cell.compare_exchange(0, kept as u64, Ordering::Release, Ordering::Acquire).is_err() {
            release(kept);
        }
    }
    cell as *const AtomicU64 as u64
}

pub fn export_string(cell: &'static AtomicU64, text: &str) -> u64 {
    if cell.load(Ordering::Acquire) == 0 {
        let s = super::string::immortal(text);
        if cell.compare_exchange(0, s as u64, Ordering::Release, Ordering::Acquire).is_err() {
            release(s);
        }
    }
    export_cell(cell, cell.load(Ordering::Acquire) as CFTypeRef)
}

pub fn str_new(s: &str) -> CFTypeRef {
    super::string::from_str(s)
}
pub fn str_get(p: CFTypeRef) -> Option<String> {
    super::string::to_string(p)
}
pub fn is_string(p: CFTypeRef) -> bool {
    type_id(p) == TYPE_STRING as usize
}

pub fn data_new(bytes: &[u8]) -> CFTypeRef {
    unsafe { super::data::cf_data_create(std::ptr::null(), bytes.as_ptr(), bytes.len() as i64) }
}
pub fn data_get(p: CFTypeRef) -> Option<Vec<u8>> {
    super::data::bytes(p)
}

pub fn num_i64(n: i64) -> CFTypeRef {
    let p = &n as *const i64 as *const u8;
    unsafe { super::number::cf_number_create(std::ptr::null(), super::number::SINT64, p) }
}
pub fn as_i64(p: CFTypeRef) -> Option<i64> {
    if type_id(p) != TYPE_NUMBER as usize {
        return None;
    }
    let mut out = 0i64;
    let ok = unsafe { super::number::cf_number_get_value(p, super::number::SINT64, &mut out as *mut i64 as *mut u8) };
    (ok != 0).then_some(out)
}

pub fn bool_new(v: bool) -> CFTypeRef {
    if v { super::prim::true_obj() } else { super::prim::false_obj() }
}
pub fn as_bool(p: CFTypeRef) -> Option<bool> {
    if type_id(p) != TYPE_BOOLEAN as usize {
        return None;
    }
    Some(super::prim::bool_value(p))
}

pub fn array_new(vals: &[CFTypeRef]) -> CFTypeRef {
    super::array::from_values(vals)
}
pub fn array_get(p: CFTypeRef) -> Option<Vec<CFTypeRef>> {
    super::array::values(p)
}

pub fn dict_new() -> CFTypeRef {
    unsafe {
        super::dict::cf_dictionary_create_mutable(
            std::ptr::null(),
            0,
            super::dict::type_key_callbacks(),
            super::dict::type_val_callbacks(),
        )
    }
}
pub fn dict_pairs(keys: &[CFTypeRef], vals: &[CFTypeRef]) -> CFTypeRef {
    super::dict::create_typed(keys, vals)
}
pub fn dict_set(d: CFTypeRef, k: CFTypeRef, v: CFTypeRef) {
    unsafe { super::dict::cf_dictionary_set_value(d, k, v) }
}
pub fn dict_get(d: CFTypeRef, k: CFTypeRef) -> CFTypeRef {
    super::dict::get(d, k)
}
pub fn dict_items(d: CFTypeRef) -> Vec<(CFTypeRef, CFTypeRef)> {
    super::dict::pairs_of(d).unwrap_or_default()
}

pub fn set_empty() -> CFTypeRef {
    super::set::empty()
}

pub fn error_status(code: i64, message: &str) -> CFTypeRef {
    super::error::create_simple(super::error::domain_osstatus(), code, message)
}

pub fn plist_cf(bytes: &[u8]) -> Option<CFTypeRef> {
    let v = super::plist::parse_bytes(bytes).ok()?;
    Some(super::plist::to_cf(&v, false, false))
}

pub fn url_path(p: CFTypeRef) -> Option<String> {
    super::url::fs_path(p)
}
pub fn file_url(path: &str) -> CFTypeRef {
    let s = super::string::from_str(path);
    let url = unsafe { super::url::cf_url_create_with_fs_path(std::ptr::null(), s, 0, 0) };
    super::release(s);
    url
}

pub fn bundle_id() -> String {
    super::bundle::main_identifier().unwrap_or_else(|| "obuntu.mac".into())
}
pub fn main_exe() -> Option<std::path::PathBuf> {
    super::bundle::current_exe()
}
pub fn absolute_time(p: CFTypeRef) -> Option<f64> {
    super::date::at_of(p)
}

pub fn keep(p: CFTypeRef) -> CFTypeRef {
    retain(p)
}
pub fn drop_cf(p: CFTypeRef) {
    release(p)
}
