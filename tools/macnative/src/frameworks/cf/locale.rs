//! CFLocale and CFTimeZone. The current locale comes from LANG/LC_ALL. The zone offset comes from `localtime_r`.

use super::{alloc_obj, export_cell, header, release, CFTypeRef, TYPE_LOCALE, TYPE_TIMEZONE};
use std::ffi::{CStr, c_char};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

#[repr(C)]
struct LibcTm {
    sec: i32,
    min: i32,
    hour: i32,
    mday: i32,
    mon: i32,
    year: i32,
    wday: i32,
    yday: i32,
    isdst: i32,
    gmtoff: i64,
    zone: *const c_char,
}

extern "C" {
    fn tzset();
    fn time(t: *mut i64) -> i64;
    fn localtime_r(t: *const i64, tm: *mut LibcTm) -> *mut LibcTm;
}

#[repr(C)]
struct LocaleObj {
    _hdr: super::Header,
    ident: CFTypeRef,
    lang: CFTypeRef,
    country: CFTypeRef,
}
#[repr(C)]
struct TzObj {
    _hdr: super::Header,
    name: CFTypeRef,
    offset: f64,
}

fn key(text: &'static str) -> CFTypeRef {
    super::string::immortal(text)
}

fn locale_language() -> CFTypeRef {
    static S: OnceLock<usize> = OnceLock::new();
    *S.get_or_init(|| key("kCFLocaleLanguageCode") as usize) as CFTypeRef
}
fn locale_country() -> CFTypeRef {
    static S: OnceLock<usize> = OnceLock::new();
    *S.get_or_init(|| key("kCFLocaleCountryCode") as usize) as CFTypeRef
}
fn locale_ident() -> CFTypeRef {
    static S: OnceLock<usize> = OnceLock::new();
    *S.get_or_init(|| key("kCFLocaleIdentifier") as usize) as CFTypeRef
}
fn locale_script() -> CFTypeRef {
    static S: OnceLock<usize> = OnceLock::new();
    *S.get_or_init(|| key("kCFLocaleScriptCode") as usize) as CFTypeRef
}

fn parse_ident(raw: &str) -> (String, String, String) {
    let trimmed = raw.split('.').next().unwrap_or(raw).trim();
    let ident = if trimmed.is_empty() { "en_US".to_string() } else { trimmed.replace('-', "_") };
    let mut parts = ident.split('_');
    let lang = parts.next().unwrap_or("en").to_string();
    let country = parts.next().unwrap_or("").to_string();
    (ident, lang, country)
}

fn env_locale() -> (String, String, String) {
    let raw = std::env::var("LC_ALL")
        .or_else(|_| std::env::var("LC_MESSAGES"))
        .or_else(|_| std::env::var("LANG"))
        .unwrap_or_else(|_| "en_US.UTF-8".into());
    parse_ident(&raw)
}

fn make_locale(ident: &str, lang: &str, country: &str) -> CFTypeRef {
    let ident_s = super::string::from_str(ident);
    let lang_s = super::string::from_str(lang);
    let country_s = super::string::from_str(country);
    alloc_obj(LocaleObj { _hdr: header(TYPE_LOCALE, false, false), ident: ident_s, lang: lang_s, country: country_s }) as CFTypeRef
}

fn locale_obj(p: CFTypeRef) -> Option<&'static LocaleObj> {
    if super::type_id(p) != TYPE_LOCALE as usize {
        return None;
    }
    Some(unsafe { &*(p as *const LocaleObj) })
}

pub(super) fn describe_locale(p: CFTypeRef) -> String {
    locale_obj(p)
        .and_then(|o| super::string::to_string(o.ident))
        .map(|s| format!("<CFLocale {s}>"))
        .unwrap_or_else(|| "<CFLocale>".into())
}

fn system_zone() -> (String, f64) {
    unsafe {
        tzset();
        let mut t = 0i64;
        time(&mut t);
        let mut tm = std::mem::zeroed();
        if localtime_r(&t, &mut tm).is_null() {
            return ("UTC".into(), 0.0);
        }
        let name = if tm.zone.is_null() {
            std::env::var("TZ").unwrap_or_else(|_| "UTC".into())
        } else {
            CStr::from_ptr(tm.zone).to_string_lossy().into_owned()
        };
        let name = if name.is_empty() { "UTC".into() } else { name };
        (name, tm.gmtoff as f64)
    }
}

static DEFAULT_TZ: Mutex<Option<(String, f64)>> = Mutex::new(None);

fn current_zone() -> (String, f64) {
    if let Some(z) = DEFAULT_TZ.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        return z;
    }
    system_zone()
}

fn make_tz(name: &str, offset: f64) -> CFTypeRef {
    let name_s = super::string::from_str(name);
    alloc_obj(TzObj { _hdr: header(TYPE_TIMEZONE, false, false), name: name_s, offset }) as CFTypeRef
}

fn tz_obj(p: CFTypeRef) -> Option<&'static TzObj> {
    if super::type_id(p) != TYPE_TIMEZONE as usize {
        return None;
    }
    Some(unsafe { &*(p as *const TzObj) })
}

pub(super) fn describe_tz(p: CFTypeRef) -> String {
    tz_obj(p)
        .and_then(|o| super::string::to_string(o.name))
        .map(|s| format!("<CFTimeZone {s}>"))
        .unwrap_or_else(|| "<CFTimeZone>".into())
}

fn parse_offset_name(name: &str) -> Option<f64> {
    let upper = name.trim().to_ascii_uppercase();
    if matches!(upper.as_str(), "UTC" | "GMT" | "UT" | "Z") {
        return Some(0.0);
    }
    let rest = upper.strip_prefix("GMT").or_else(|| upper.strip_prefix("UTC"))?;
    if rest.is_empty() {
        return Some(0.0);
    }
    let (sign, body) = if let Some(b) = rest.strip_prefix('+') {
        (1.0, b)
    } else if let Some(b) = rest.strip_prefix('-') {
        (-1.0, b)
    } else {
        return None;
    };
    let hours: f64 = if body.len() <= 2 {
        body.parse().ok()?
    } else if body.len() == 4 {
        let h: f64 = body[..2].parse().ok()?;
        let m: f64 = body[2..].parse().ok()?;
        h + m / 60.0
    } else {
        return None;
    };
    Some(sign * hours * 3600.0)
}

pub(super) fn destroy(p: CFTypeRef) {
    match super::type_id(p) as u16 {
        TYPE_LOCALE => {
            let o = unsafe { Box::from_raw(p as *mut LocaleObj) };
            release(o.ident);
            release(o.lang);
            release(o.country);
        }
        TYPE_TIMEZONE => {
            let o = unsafe { Box::from_raw(p as *mut TzObj) };
            release(o.name);
        }
        _ => {}
    }
}

fn cell(slot: &'static AtomicU64, obj: CFTypeRef) -> u64 {
    export_cell(slot, obj)
}

pub(super) fn lookup(n: &str) -> Option<u64> {
    match n {
        "kCFLocaleLanguageCode" => {
            static C: AtomicU64 = AtomicU64::new(0);
            Some(cell(&C, locale_language()))
        }
        "kCFLocaleCountryCode" => {
            static C: AtomicU64 = AtomicU64::new(0);
            Some(cell(&C, locale_country()))
        }
        "kCFLocaleIdentifier" => {
            static C: AtomicU64 = AtomicU64::new(0);
            Some(cell(&C, locale_ident()))
        }
        "kCFLocaleScriptCode" => {
            static C: AtomicU64 = AtomicU64::new(0);
            Some(cell(&C, locale_script()))
        }
        "CFLocaleGetTypeID" => Some(cf_locale_get_type_id as u64),
        "CFLocaleCopyCurrent" => Some(cf_locale_copy_current as u64),
        "CFLocaleGetSystem" => Some(cf_locale_get_system as u64),
        "CFLocaleCreate" => Some(cf_locale_create as u64),
        "CFLocaleGetIdentifier" => Some(cf_locale_get_identifier as u64),
        "CFLocaleGetValue" => Some(cf_locale_get_value as u64),
        "CFLocaleCopyPreferredLanguages" => Some(cf_locale_copy_preferred_languages as u64),
        "CFTimeZoneGetTypeID" => Some(cf_timezone_get_type_id as u64),
        "CFTimeZoneCopyDefault" => Some(cf_timezone_copy_default as u64),
        "CFTimeZoneCopySystem" => Some(cf_timezone_copy_system as u64),
        "CFTimeZoneCreateWithName" => Some(cf_timezone_create_with_name as u64),
        "CFTimeZoneGetName" => Some(cf_timezone_get_name as u64),
        "CFTimeZoneGetSecondsFromGMT" => Some(cf_timezone_get_seconds as u64),
        "CFTimeZoneSetDefault" => Some(cf_timezone_set_default as u64),
        "CFTimeZoneCreateWithTimeIntervalFromGMT" => Some(cf_timezone_create_with_offset as u64),
        "CFTimeZoneCopyAbbreviation" => Some(cf_timezone_get_name as u64),
        _ => None,
    }
}

pub(super) unsafe extern "C" fn cf_locale_get_type_id() -> usize {
    TYPE_LOCALE as usize
}
pub(super) unsafe extern "C" fn cf_locale_copy_current() -> CFTypeRef {
    let (ident, lang, country) = env_locale();
    make_locale(&ident, &lang, &country)
}
pub(super) unsafe extern "C" fn cf_locale_get_system() -> CFTypeRef {
    // Get rule: a stable object the caller does not release.
    static S: OnceLock<usize> = OnceLock::new();
    *S.get_or_init(|| {
        let (ident, lang, country) = env_locale();
        let p = make_locale(&ident, &lang, &country);
        // mark immortal by leaking an extra retain that is never balanced; header is not immortal,
        // so bump retain and never drop the cache. Callers of Get must not release.
        super::retain(p);
        p as usize
    }) as CFTypeRef
}
pub(super) unsafe extern "C" fn cf_locale_create(_a: CFTypeRef, ident: CFTypeRef) -> CFTypeRef {
    let Some(text) = super::string::to_string(ident) else { return std::ptr::null() };
    let (ident, lang, country) = parse_ident(&text);
    make_locale(&ident, &lang, &country)
}
pub(super) unsafe extern "C" fn cf_locale_get_identifier(p: CFTypeRef) -> CFTypeRef {
    locale_obj(p).map(|o| o.ident).unwrap_or(std::ptr::null())
}
pub(super) unsafe extern "C" fn cf_locale_get_value(p: CFTypeRef, key: CFTypeRef) -> CFTypeRef {
    let Some(o) = locale_obj(p) else { return std::ptr::null() };
    if super::equal(key, locale_language()) {
        o.lang
    } else if super::equal(key, locale_country()) {
        o.country
    } else if super::equal(key, locale_ident()) {
        o.ident
    } else {
        std::ptr::null()
    }
}
pub(super) unsafe extern "C" fn cf_locale_copy_preferred_languages() -> CFTypeRef {
    // Most specific first, in language-tag form: "en-GB", then "en".
    let (_, lang, country) = env_locale();
    let tag = if country.is_empty() { lang.clone() } else { format!("{lang}-{country}") };
    let a = super::string::from_str(&tag);
    let b = super::string::from_str(&lang);
    let vals = [a, b];
    let arr = super::array::from_values(&vals);
    release(a);
    release(b);
    arr
}
pub(super) unsafe extern "C" fn cf_timezone_get_type_id() -> usize {
    TYPE_TIMEZONE as usize
}
pub(super) unsafe extern "C" fn cf_timezone_copy_default() -> CFTypeRef {
    let (name, offset) = current_zone();
    make_tz(&name, offset)
}
pub(super) unsafe extern "C" fn cf_timezone_copy_system() -> CFTypeRef {
    let (name, offset) = system_zone();
    make_tz(&name, offset)
}
pub(super) unsafe extern "C" fn cf_timezone_create_with_name(_a: CFTypeRef, name: CFTypeRef, _abbr: u8) -> CFTypeRef {
    let Some(text) = super::string::to_string(name) else { return std::ptr::null() };
    if let Some(offset) = parse_offset_name(&text) {
        return make_tz(&text, offset);
    }
    let (sys_name, sys_off) = system_zone();
    if text == sys_name {
        return make_tz(&text, sys_off);
    }
    std::ptr::null()
}
pub(super) unsafe extern "C" fn cf_timezone_get_name(p: CFTypeRef) -> CFTypeRef {
    tz_obj(p).map(|o| o.name).unwrap_or(std::ptr::null())
}
pub(super) unsafe extern "C" fn cf_timezone_get_seconds(p: CFTypeRef, _at: f64) -> f64 {
    tz_obj(p).map(|o| o.offset).unwrap_or(0.0)
}
pub(super) unsafe extern "C" fn cf_timezone_create_with_offset(_a: CFTypeRef, seconds: f64) -> CFTypeRef {
    let secs = seconds as i64;
    let name = if secs == 0 {
        "GMT".to_string()
    } else {
        let sign = if secs < 0 { '-' } else { '+' };
        let a = secs.abs();
        format!("GMT{sign}{:02}{:02}", a / 3600, (a % 3600) / 60)
    };
    make_tz(&name, seconds)
}
pub(super) unsafe extern "C" fn cf_timezone_set_default(p: CFTypeRef) {
    let mut g = DEFAULT_TZ.lock().unwrap_or_else(|e| e.into_inner());
    if p.is_null() {
        *g = None;
        return;
    }
    if let Some(o) = tz_obj(p) {
        let name = super::string::to_string(o.name).unwrap_or_else(|| "UTC".into());
        *g = Some((name, o.offset));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locale_parts_and_utc_zone() {
        assert_eq!(std::mem::size_of::<LibcTm>(), 56);
        let loc = unsafe { cf_locale_create(std::ptr::null(), super::super::string::from_str("en_GB.UTF-8")) };
        assert_eq!(super::super::string::to_string(unsafe { cf_locale_get_identifier(loc) }).as_deref(), Some("en_GB"));
        let lang = unsafe { cf_locale_get_value(loc, locale_language()) };
        assert_eq!(super::super::string::to_string(lang).as_deref(), Some("en"));
        let country = unsafe { cf_locale_get_value(loc, locale_country()) };
        assert_eq!(super::super::string::to_string(country).as_deref(), Some("GB"));
        let tz = unsafe { cf_timezone_create_with_name(std::ptr::null(), super::super::string::from_str("UTC"), 1) };
        assert_eq!(unsafe { cf_timezone_get_seconds(tz, 0.0) }, 0.0);
        let cur = unsafe { cf_locale_copy_current() };
        assert!(super::super::string::to_string(unsafe { cf_locale_get_identifier(cur) }).is_some());
        super::super::release(loc);
        super::super::release(tz);
        super::super::release(cur);
    }
}
