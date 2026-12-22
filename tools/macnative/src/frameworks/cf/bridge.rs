//! Operations Foundation needs from CoreFoundation. Callers outside `cf` use this
//! module; the storage and C entry points stay in the type modules.

use super::string::ENC_UTF8;
use super::{array, data, date, dict, error, locale, number, plist, prefs, prim, runloop, set, string, url, uuid, bundle};
use super::{CFRange, CFTypeRef, TYPE_BOOLEAN, TYPE_DATA, TYPE_NUMBER, TYPE_STRING};
use std::ffi::VaList;

pub use super::{describe, equal, hash, make_immortal, release, retain, type_id, CFRange as Range, CFTypeRef as Obj};

pub fn is_mutable(p: CFTypeRef) -> bool {
    super::is_mutable(p)
}
pub fn retains(p: CFTypeRef) -> i64 {
    super::retain_count(p)
}
pub fn is_string(p: CFTypeRef) -> bool {
    !p.is_null() && (string::is_const_string(p) || type_id(p) == TYPE_STRING as usize)
}
pub fn is_numberish(p: CFTypeRef) -> bool {
    let t = type_id(p);
    t == TYPE_NUMBER as usize || t == TYPE_BOOLEAN as usize
}

pub fn str_new(s: &str, mutable: bool) -> CFTypeRef {
    if !mutable {
        return string::from_str(s);
    }
    let m = unsafe { string::cf_string_create_mutable(std::ptr::null(), 0) };
    if !s.is_empty() && !m.is_null() {
        let tmp = string::from_str(s);
        unsafe { string::cf_string_set_string(m, tmp) };
        release(tmp);
    }
    m
}
pub fn str_immortal(s: &str) -> CFTypeRef {
    string::immortal(s)
}
pub fn str_text(p: CFTypeRef) -> Option<String> {
    string::to_string(p)
}
pub fn str_len(p: CFTypeRef) -> i64 {
    unsafe { string::cf_string_get_length(p) }
}
pub fn str_at(p: CFTypeRef, i: i64) -> u16 {
    unsafe { string::cf_string_get_character_at_index(p, i) }
}
pub fn str_chars(p: CFTypeRef, loc: i64, len: i64, buf: *mut u16) {
    unsafe { string::cf_string_get_characters(p, CFRange { location: loc, length: len }, buf) }
}
pub fn str_append(p: CFTypeRef, other: CFTypeRef) {
    unsafe { string::cf_string_append(p, other) }
}
pub fn str_set(p: CFTypeRef, other: CFTypeRef) {
    unsafe { string::cf_string_set_string(p, other) }
}
pub fn str_insert(p: CFTypeRef, idx: i64, extra: CFTypeRef) {
    unsafe { string::cf_string_insert(p, idx, extra) }
}
pub fn str_delete(p: CFTypeRef, loc: i64, len: i64) {
    unsafe { string::cf_string_delete(p, CFRange { location: loc, length: len }) }
}
pub fn str_replace(p: CFTypeRef, loc: i64, len: i64, repl: CFTypeRef) {
    unsafe { string::cf_string_replace(p, CFRange { location: loc, length: len }, repl) }
}
pub fn str_copy(p: CFTypeRef) -> CFTypeRef {
    unsafe { string::cf_string_create_copy(std::ptr::null(), p) }
}
pub fn str_mut_copy(p: CFTypeRef) -> CFTypeRef {
    unsafe { string::cf_string_create_mutable_copy(std::ptr::null(), 0, p) }
}
pub fn str_sub(p: CFTypeRef, loc: i64, len: i64) -> CFTypeRef {
    unsafe { string::cf_string_create_with_substring(std::ptr::null(), p, CFRange { location: loc, length: len }) }
}
pub fn str_cmp(a: CFTypeRef, b: CFTypeRef, opts: u64) -> i64 {
    unsafe { string::cf_string_compare(a, b, opts) }
}
pub fn str_prefix(a: CFTypeRef, b: CFTypeRef) -> bool {
    unsafe { string::cf_string_has_prefix(a, b) != 0 }
}
pub fn str_suffix(a: CFTypeRef, b: CFTypeRef) -> bool {
    unsafe { string::cf_string_has_suffix(a, b) != 0 }
}
pub fn str_find(a: CFTypeRef, b: CFTypeRef) -> (i64, i64) {
    let r = unsafe { string::cf_string_find(a, b, 0) };
    (r.location, r.length)
}
pub fn str_lower_inplace(p: CFTypeRef) {
    unsafe { string::cf_string_lowercase(p, std::ptr::null()) }
}
pub fn str_upper_inplace(p: CFTypeRef) {
    unsafe { string::cf_string_uppercase(p, std::ptr::null()) }
}
pub fn str_format(fmt: CFTypeRef, ap: &mut VaList) -> CFTypeRef {
    match string::format_va(fmt, ap) {
        Some(s) => str_new(&s, false),
        None => std::ptr::null(),
    }
}
pub fn str_utf8(p: CFTypeRef) -> *const i8 {
    unsafe { string::cf_string_get_cstring_ptr(p, ENC_UTF8) }
}
pub fn str_write_utf8(p: CFTypeRef, buf: *mut i8, cap: i64) -> bool {
    unsafe { string::cf_string_get_cstring(p, buf, cap, ENC_UTF8) != 0 }
}

pub fn arr_callbacks() -> *const array::Cbs {
    array::type_callbacks()
}
pub fn arr_new(vals: &[CFTypeRef], mutable: bool) -> CFTypeRef {
    let cbs = array::type_callbacks();
    unsafe {
        if mutable {
            let a = array::cf_array_create_mutable(std::ptr::null(), 0, cbs);
            for v in vals {
                array::cf_array_append_value(a, *v);
            }
            a
        } else {
            array::cf_array_create(std::ptr::null(), vals.as_ptr(), vals.len() as i64, cbs)
        }
    }
}
pub fn arr_count(p: CFTypeRef) -> i64 {
    unsafe { array::cf_array_get_count(p) }
}
pub fn arr_get(p: CFTypeRef, i: i64) -> CFTypeRef {
    unsafe { array::cf_array_get_value_at_index(p, i) }
}
pub fn arr_append(p: CFTypeRef, v: CFTypeRef) {
    unsafe { array::cf_array_append_value(p, v) }
}
pub fn arr_insert(p: CFTypeRef, i: i64, v: CFTypeRef) {
    unsafe { array::cf_array_insert_value_at_index(p, i, v) }
}
pub fn arr_set(p: CFTypeRef, i: i64, v: CFTypeRef) {
    unsafe { array::cf_array_set_value_at_index(p, i, v) }
}
pub fn arr_remove(p: CFTypeRef, i: i64) {
    unsafe { array::cf_array_remove_value_at_index(p, i) }
}
pub fn arr_clear(p: CFTypeRef) {
    unsafe { array::cf_array_remove_all_values(p) }
}
pub fn arr_contains(p: CFTypeRef, v: CFTypeRef) -> bool {
    let n = arr_count(p);
    unsafe { array::cf_array_contains_value(p, CFRange { location: 0, length: n }, v) != 0 }
}
pub fn arr_index(p: CFTypeRef, v: CFTypeRef) -> i64 {
    let n = arr_count(p);
    unsafe { array::cf_array_get_first_index_of_value(p, CFRange { location: 0, length: n }, v) }
}
pub fn arr_copy(p: CFTypeRef) -> CFTypeRef {
    unsafe { array::cf_array_create_copy(std::ptr::null(), p) }
}
pub fn arr_mut_copy(p: CFTypeRef) -> CFTypeRef {
    unsafe { array::cf_array_create_mutable_copy(std::ptr::null(), 0, p) }
}
pub fn arr_values(p: CFTypeRef) -> Vec<CFTypeRef> {
    array::values(p).unwrap_or_default()
}

pub fn dict_new(mutable: bool) -> CFTypeRef {
    unsafe {
        if mutable {
            dict::cf_dictionary_create_mutable(std::ptr::null(), 0, dict::type_key_callbacks(), dict::type_val_callbacks())
        } else {
            dict::cf_dictionary_create(std::ptr::null(), std::ptr::null(), std::ptr::null(), 0, dict::type_key_callbacks(), dict::type_val_callbacks())
        }
    }
}
pub fn dict_from(keys: &[CFTypeRef], vals: &[CFTypeRef], mutable: bool) -> CFTypeRef {
    let n = keys.len().min(vals.len());
    unsafe {
        let d = dict::cf_dictionary_create(
            std::ptr::null(),
            keys.as_ptr(),
            vals.as_ptr(),
            n as i64,
            dict::type_key_callbacks(),
            dict::type_val_callbacks(),
        );
        if mutable {
            let m = dict::cf_dictionary_create_mutable_copy(std::ptr::null(), 0, d);
            release(d);
            m
        } else {
            d
        }
    }
}
pub fn dict_get(p: CFTypeRef, key: CFTypeRef) -> CFTypeRef {
    unsafe { dict::cf_dictionary_get_value(p, key) }
}
pub fn dict_set(p: CFTypeRef, key: CFTypeRef, val: CFTypeRef) {
    unsafe { dict::cf_dictionary_set_value(p, key, val) }
}
pub fn dict_remove(p: CFTypeRef, key: CFTypeRef) {
    unsafe { dict::cf_dictionary_remove_value(p, key) }
}
pub fn dict_clear(p: CFTypeRef) {
    unsafe { dict::cf_dictionary_remove_all_values(p) }
}
pub fn dict_count(p: CFTypeRef) -> i64 {
    unsafe { dict::cf_dictionary_get_count(p) }
}
pub fn dict_pairs(p: CFTypeRef) -> Vec<(CFTypeRef, CFTypeRef)> {
    dict::pairs_of(p).unwrap_or_default()
}
pub fn dict_copy(p: CFTypeRef) -> CFTypeRef {
    unsafe { dict::cf_dictionary_create_copy(std::ptr::null(), p) }
}
pub fn dict_mut_copy(p: CFTypeRef) -> CFTypeRef {
    unsafe { dict::cf_dictionary_create_mutable_copy(std::ptr::null(), 0, p) }
}

pub fn set_new(vals: &[CFTypeRef], mutable: bool) -> CFTypeRef {
    let cbs = set::type_callbacks();
    unsafe {
        if mutable {
            let s = set::cf_set_create_mutable(std::ptr::null(), 0, cbs);
            for v in vals {
                set::cf_set_add_value(s, *v);
            }
            s
        } else {
            set::cf_set_create(std::ptr::null(), vals.as_ptr(), vals.len() as i64, cbs)
        }
    }
}
pub fn set_count(p: CFTypeRef) -> i64 {
    unsafe { set::cf_set_get_count(p) }
}
pub fn set_contains(p: CFTypeRef, v: CFTypeRef) -> bool {
    unsafe { set::cf_set_contains_value(p, v) != 0 }
}
pub fn set_add(p: CFTypeRef, v: CFTypeRef) {
    unsafe { set::cf_set_add_value(p, v) }
}
pub fn set_remove(p: CFTypeRef, v: CFTypeRef) {
    unsafe { set::cf_set_remove_value(p, v) }
}
pub fn set_clear(p: CFTypeRef) {
    unsafe { set::cf_set_remove_all_values(p) }
}
pub fn set_values(p: CFTypeRef) -> Vec<CFTypeRef> {
    set::values(p).unwrap_or_default()
}
pub fn set_copy(p: CFTypeRef) -> CFTypeRef {
    unsafe { set::cf_set_create_copy(std::ptr::null(), p) }
}
pub fn set_mut_copy(p: CFTypeRef) -> CFTypeRef {
    unsafe { set::cf_set_create_mutable_copy(std::ptr::null(), 0, p) }
}

pub fn num_i64(v: i64) -> CFTypeRef {
    unsafe { number::cf_number_create(std::ptr::null(), number::SINT64, &v as *const i64 as *const u8) }
}
pub fn num_f64(v: f64) -> CFTypeRef {
    unsafe { number::cf_number_create(std::ptr::null(), number::FLOAT64, &v as *const f64 as *const u8) }
}
pub fn num_bool(v: bool) -> CFTypeRef {
    if v { prim::true_obj() } else { prim::false_obj() }
}
pub fn num_as_i64(p: CFTypeRef) -> Option<i64> {
    if type_id(p) == TYPE_BOOLEAN as usize {
        return Some(i64::from(prim::bool_value(p)));
    }
    if type_id(p) != TYPE_NUMBER as usize {
        return None;
    }
    let mut n = 0i64;
    unsafe { number::cf_number_get_value(p, number::SINT64, &mut n as *mut i64 as *mut u8) };
    Some(n)
}
pub fn num_as_f64(p: CFTypeRef) -> Option<f64> {
    if type_id(p) == TYPE_BOOLEAN as usize {
        return Some(if prim::bool_value(p) { 1.0 } else { 0.0 });
    }
    if type_id(p) != TYPE_NUMBER as usize {
        return None;
    }
    let mut n = 0f64;
    unsafe { number::cf_number_get_value(p, number::FLOAT64, &mut n as *mut f64 as *mut u8) };
    Some(n)
}
pub fn num_is_float(p: CFTypeRef) -> bool {
    unsafe { number::cf_number_is_float(p) != 0 }
}
pub fn bool_of(p: CFTypeRef) -> bool {
    if type_id(p) == TYPE_BOOLEAN as usize {
        return prim::bool_value(p);
    }
    num_as_i64(p).unwrap_or(0) != 0
}

pub fn data_new(bytes: &[u8], mutable: bool) -> CFTypeRef {
    unsafe {
        if mutable {
            let d = data::cf_data_create_mutable(std::ptr::null(), 0);
            if !bytes.is_empty() {
                data::cf_data_append_bytes(d, bytes.as_ptr(), bytes.len() as i64);
            }
            d
        } else {
            data::cf_data_create(std::ptr::null(), bytes.as_ptr(), bytes.len() as i64)
        }
    }
}
pub fn data_bytes(p: CFTypeRef) -> Option<Vec<u8>> {
    if type_id(p) != TYPE_DATA as usize {
        return None;
    }
    data::bytes(p)
}
pub fn data_len(p: CFTypeRef) -> i64 {
    unsafe { data::cf_data_get_length(p) }
}
pub fn data_ptr(p: CFTypeRef) -> *const u8 {
    unsafe { data::cf_data_get_byte_ptr(p) }
}
pub fn data_set_len(p: CFTypeRef, n: i64) {
    unsafe { data::cf_data_set_length(p, n) }
}
pub fn data_append(p: CFTypeRef, bytes: &[u8]) {
    if bytes.is_empty() {
        return;
    }
    unsafe { data::cf_data_append_bytes(p, bytes.as_ptr(), bytes.len() as i64) }
}
pub fn data_copy(p: CFTypeRef) -> CFTypeRef {
    unsafe { data::cf_data_create_copy(std::ptr::null(), p) }
}
pub fn data_mut_copy(p: CFTypeRef) -> CFTypeRef {
    unsafe { data::cf_data_create_mutable_copy(std::ptr::null(), 0, p) }
}

pub fn date_new(at: f64) -> CFTypeRef {
    unsafe { date::cf_date_create(std::ptr::null(), at) }
}
pub fn date_abs(p: CFTypeRef) -> f64 {
    unsafe { date::cf_date_get_absolute_time(p) }
}
pub fn date_now() -> f64 {
    date::absolute_now()
}

pub fn url_from_string(s: CFTypeRef, base: CFTypeRef) -> CFTypeRef {
    unsafe { url::cf_url_create_with_string(std::ptr::null(), s, base) }
}
pub fn url_from_path(path: CFTypeRef, is_dir: bool) -> CFTypeRef {
    unsafe { url::cf_url_create_with_fs_path(std::ptr::null(), path, 0, u8::from(is_dir)) }
}
pub fn url_string(p: CFTypeRef) -> CFTypeRef {
    unsafe { url::cf_url_get_string(p) }
}
pub fn url_fs_path(p: CFTypeRef) -> Option<String> {
    url::fs_path(p)
}
pub fn url_copy_scheme(p: CFTypeRef) -> CFTypeRef {
    unsafe { url::cf_url_copy_scheme(p) }
}
pub fn url_copy_host(p: CFTypeRef) -> CFTypeRef {
    unsafe { url::cf_url_copy_host(p) }
}
pub fn url_copy_user(p: CFTypeRef) -> CFTypeRef {
    unsafe { url::cf_url_copy_user(p) }
}
pub fn url_copy_password(p: CFTypeRef) -> CFTypeRef {
    unsafe { url::cf_url_copy_password(p) }
}
pub fn url_copy_path(p: CFTypeRef) -> CFTypeRef {
    unsafe { url::cf_url_copy_path(p) }
}
pub fn url_copy_query(p: CFTypeRef) -> CFTypeRef {
    unsafe { url::cf_url_copy_query(p) }
}
pub fn url_copy_fragment(p: CFTypeRef) -> CFTypeRef {
    unsafe { url::cf_url_copy_fragment(p) }
}
pub fn url_copy_last(p: CFTypeRef) -> CFTypeRef {
    unsafe { url::cf_url_copy_last(p) }
}
pub fn url_copy_ext(p: CFTypeRef) -> CFTypeRef {
    unsafe { url::cf_url_copy_extension(p) }
}
pub fn url_port(p: CFTypeRef) -> i32 {
    unsafe { url::cf_url_get_port(p) }
}
pub fn url_append(p: CFTypeRef, component: CFTypeRef, is_dir: bool) -> CFTypeRef {
    unsafe { url::cf_url_append_component(std::ptr::null(), p, component, u8::from(is_dir)) }
}
pub fn url_delete_last(p: CFTypeRef) -> CFTypeRef {
    unsafe { url::cf_url_delete_last(std::ptr::null(), p) }
}
pub fn url_append_ext(p: CFTypeRef, ext: CFTypeRef) -> CFTypeRef {
    unsafe { url::cf_url_append_extension(std::ptr::null(), p, ext) }
}
pub fn url_delete_ext(p: CFTypeRef) -> CFTypeRef {
    unsafe { url::cf_url_delete_extension(std::ptr::null(), p) }
}

pub fn uuid_new() -> CFTypeRef {
    unsafe { uuid::cf_uuid_create(std::ptr::null()) }
}
pub fn uuid_from_string(s: CFTypeRef) -> CFTypeRef {
    unsafe { uuid::cf_uuid_create_from_string(std::ptr::null(), s) }
}
pub fn uuid_string(p: CFTypeRef) -> CFTypeRef {
    unsafe { uuid::cf_uuid_create_string(std::ptr::null(), p) }
}
pub fn uuid_bytes(p: CFTypeRef) -> [u8; 16] {
    unsafe { uuid::cf_uuid_get_bytes(p).b }
}

pub fn err_cocoa() -> CFTypeRef {
    error::domain_cocoa()
}
pub fn err_posix() -> CFTypeRef {
    error::domain_posix()
}
pub fn err_osstatus() -> CFTypeRef {
    error::domain_osstatus()
}
pub fn err_mach() -> CFTypeRef {
    error::domain_mach()
}
pub fn err_key_desc() -> CFTypeRef {
    error::key_description()
}
pub fn err_new(domain: CFTypeRef, code: i64, info: CFTypeRef) -> CFTypeRef {
    unsafe { error::cf_error_create(std::ptr::null(), domain, code, info) }
}
pub fn err_domain(p: CFTypeRef) -> CFTypeRef {
    unsafe { error::cf_error_get_domain(p) }
}
pub fn err_code(p: CFTypeRef) -> i64 {
    unsafe { error::cf_error_get_code(p) }
}
pub fn err_info(p: CFTypeRef) -> CFTypeRef {
    unsafe { error::cf_error_copy_user_info(p) }
}
pub fn err_desc(p: CFTypeRef) -> CFTypeRef {
    unsafe { error::cf_error_copy_description(p) }
}

pub fn bundle_main() -> CFTypeRef {
    unsafe { bundle::cf_bundle_get_main_bundle() }
}
pub fn bundle_with_id(id: CFTypeRef) -> CFTypeRef {
    unsafe { bundle::cf_bundle_get_with_identifier(id) }
}
pub fn bundle_create(url: CFTypeRef) -> CFTypeRef {
    unsafe { bundle::cf_bundle_create(std::ptr::null(), url) }
}
pub fn bundle_id(p: CFTypeRef) -> CFTypeRef {
    unsafe { bundle::cf_bundle_get_identifier(p) }
}
pub fn bundle_info(p: CFTypeRef) -> CFTypeRef {
    unsafe { bundle::cf_bundle_get_info_dictionary(p) }
}
pub fn bundle_info_value(p: CFTypeRef, key: CFTypeRef) -> CFTypeRef {
    unsafe { bundle::cf_bundle_get_info_value(p, key) }
}
pub fn bundle_url(p: CFTypeRef) -> CFTypeRef {
    unsafe { bundle::cf_bundle_copy_bundle_url(p) }
}
pub fn bundle_exec_url(p: CFTypeRef) -> CFTypeRef {
    unsafe { bundle::cf_bundle_copy_executable_url(p) }
}
pub fn bundle_resource(p: CFTypeRef, name: CFTypeRef, typ: CFTypeRef, sub: CFTypeRef) -> CFTypeRef {
    unsafe { bundle::cf_bundle_copy_resource_url(p, name, typ, sub) }
}
pub fn bundle_identifier_string() -> Option<String> {
    bundle::main_identifier()
}

pub fn pref_copy(key: CFTypeRef) -> CFTypeRef {
    unsafe { prefs::cf_preferences_copy_app_value(key, std::ptr::null()) }
}
pub fn pref_set(key: CFTypeRef, value: CFTypeRef) {
    unsafe { prefs::cf_preferences_set_app_value(key, value, std::ptr::null()) }
}
pub fn pref_sync() -> bool {
    unsafe { prefs::cf_preferences_app_synchronize(std::ptr::null()) != 0 }
}
pub fn pref_keys() -> CFTypeRef {
    unsafe { prefs::cf_preferences_copy_key_list(std::ptr::null(), std::ptr::null(), std::ptr::null()) }
}

pub fn locale_current() -> CFTypeRef {
    unsafe { locale::cf_locale_copy_current() }
}
pub fn locale_create(ident: CFTypeRef) -> CFTypeRef {
    unsafe { locale::cf_locale_create(std::ptr::null(), ident) }
}
pub fn locale_ident(p: CFTypeRef) -> CFTypeRef {
    unsafe { locale::cf_locale_get_identifier(p) }
}
pub fn locale_value(p: CFTypeRef, key: CFTypeRef) -> CFTypeRef {
    unsafe { locale::cf_locale_get_value(p, key) }
}
pub fn locale_langs() -> CFTypeRef {
    unsafe { locale::cf_locale_copy_preferred_languages() }
}
pub fn tz_default() -> CFTypeRef {
    unsafe { locale::cf_timezone_copy_default() }
}
pub fn tz_system() -> CFTypeRef {
    unsafe { locale::cf_timezone_copy_system() }
}
pub fn tz_named(name: CFTypeRef) -> CFTypeRef {
    unsafe { locale::cf_timezone_create_with_name(std::ptr::null(), name, 0) }
}
pub fn tz_name(p: CFTypeRef) -> CFTypeRef {
    unsafe { locale::cf_timezone_get_name(p) }
}
pub fn tz_offset(p: CFTypeRef) -> f64 {
    unsafe { locale::cf_timezone_get_seconds(p, 0.0) }
}
pub fn tz_with_offset(seconds: f64) -> CFTypeRef {
    unsafe { locale::cf_timezone_create_with_offset(std::ptr::null(), seconds) }
}
pub fn rl_source_noop() -> CFTypeRef {
    extern "C" fn nop(_: *mut std::ffi::c_void) {}
    runloop::source_with_perform(std::ptr::null_mut(), nop, 0)
}

pub fn rl_current() -> CFTypeRef {
    unsafe { runloop::cf_run_loop_get_current() }
}
pub fn rl_main() -> CFTypeRef {
    unsafe { runloop::cf_run_loop_get_main() }
}
pub fn rl_run() {
    unsafe { runloop::cf_run_loop_run() }
}
pub fn rl_run_mode(mode: CFTypeRef, seconds: f64, once: bool) -> i32 {
    unsafe { runloop::cf_run_loop_run_in_mode(mode, seconds, u8::from(once)) }
}
pub fn rl_stop(p: CFTypeRef) {
    unsafe { runloop::cf_run_loop_stop(p) }
}
pub fn rl_default_mode() -> CFTypeRef {
    runloop::default_mode()
}
pub fn timer_create(fire: f64, interval: f64, cb: extern "C" fn(CFTypeRef, *mut std::ffi::c_void)) -> CFTypeRef {
    unsafe { runloop::cf_run_loop_timer_create(std::ptr::null(), fire, interval, 0, 0, Some(cb), std::ptr::null()) }
}
pub fn timer_add(rl: CFTypeRef, t: CFTypeRef, mode: CFTypeRef) {
    unsafe { runloop::cf_run_loop_add_timer(rl, t, mode) }
}
pub fn timer_invalidate(t: CFTypeRef) {
    unsafe { runloop::cf_run_loop_timer_invalidate(t) }
}
pub fn timer_valid(t: CFTypeRef) -> bool {
    unsafe { runloop::cf_run_loop_timer_is_valid(t) != 0 }
}
pub fn timer_next(t: CFTypeRef) -> f64 {
    unsafe { runloop::cf_run_loop_timer_get_next(t) }
}

pub fn null_obj() -> CFTypeRef {
    prim::null_obj()
}

pub fn plist_read(data: CFTypeRef, mutable: bool) -> CFTypeRef {
    let opt = if mutable { 1usize } else { 0 };
    unsafe { plist::cf_property_list_create_with_data(std::ptr::null(), data, opt, std::ptr::null_mut(), std::ptr::null_mut()) }
}
pub fn plist_write(plist: CFTypeRef, format: i64) -> CFTypeRef {
    unsafe { plist::cf_property_list_create_data(std::ptr::null(), plist, format, 0, std::ptr::null_mut()) }
}
pub const PLIST_XML: i64 = plist::FMT_XML;
pub const PLIST_BINARY: i64 = plist::FMT_BINARY;
pub const PLIST_OPENSTEP: i64 = plist::FMT_OPENSTEP;
