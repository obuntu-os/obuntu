//! ICU, the library Apple's own dates, numbers and calendars are built on. Ubuntu's copy is
//! loaded when first needed, whatever its version.

use std::ffi::{c_char, c_void, CString};
use std::sync::OnceLock;

/// ICU's function `name`, or `None` when ICU is not installed.
pub fn symbol(name: &str) -> Option<usize> {
    unsafe extern "C" {
        fn dlopen(name: *const c_char, flags: i32) -> *mut c_void;
        fn dlsym(h: *mut c_void, name: *const c_char) -> *mut c_void;
    }
    static LIBRARY: OnceLock<Option<(usize, u32)>> = OnceLock::new();
    let &(library, version) = LIBRARY
        .get_or_init(|| {
            (60..=99).rev().find_map(|v| {
                let file = CString::new(format!("libicui18n.so.{v}")).ok()?;
                let h = unsafe { dlopen(file.as_ptr(), 2) };
                (!h.is_null()).then_some((h as usize, v))
            })
        })
        .as_ref()?;
    // Functions of libicuuc are found too: it is a dependency of this library.
    [format!("{name}_{version}"), name.to_owned()].into_iter().find_map(|n| {
        let n = CString::new(n).ok()?;
        let p = unsafe { dlsym(library as *mut c_void, n.as_ptr()) };
        (!p.is_null()).then_some(p as usize)
    })
}

macro_rules! icu {
    ($($name:ident($($arg:ty),*) -> $ret:ty;)*) => {
        #[allow(non_snake_case)]
        struct Api { $($name: unsafe extern "C" fn($($arg),*) -> $ret,)* }
        fn api() -> &'static Api {
            static A: OnceLock<Option<Api>> = OnceLock::new();
            A.get_or_init(|| unsafe {
                Some(Api { $($name: std::mem::transmute::<usize, unsafe extern "C" fn($($arg),*) -> $ret>(symbol(stringify!($name))?),)* })
            })
            .as_ref()
            .unwrap_or_else(|| {
                eprintln!("[obuntu-mac-aot] ICU (libicu) is needed for dates and numbers, and is not installed");
                std::process::exit(1)
            })
        }
    };
}
type Handle = *mut c_void;
type Status = *mut i32;
type Text = *const u16;
type Buffer = *mut u16;
icu! {
    ucal_open(Text, i32, *const c_char, i32, Status) -> Handle;
    ucal_close(Handle) -> ();
    ucal_setMillis(Handle, f64, Status) -> ();
    ucal_getMillis(Handle, Status) -> f64;
    ucal_get(Handle, i32, Status) -> i32;
    ucal_set(Handle, i32, i32) -> ();
    ucal_clear(Handle) -> ();
    ucal_add(Handle, i32, i32, Status) -> ();
    ucal_roll(Handle, i32, i32, Status) -> ();
    ucal_getFieldDifference(Handle, f64, i32, Status) -> i32;
    ucal_getLimit(Handle, i32, i32, Status) -> i32;
    ucal_getAttribute(Handle, i32) -> i32;
    ucal_setAttribute(Handle, i32, i32) -> ();
    ucal_inDaylightTime(Handle, Status) -> i8;
    ucal_getTimeZoneDisplayName(Handle, i32, *const c_char, Buffer, i32, Status) -> i32;
    ucal_getTimeZoneTransitionDate(Handle, i32, *mut f64, Status) -> i8;
    ucal_getCanonicalTimeZoneID(Text, i32, Buffer, i32, *mut i8, Status) -> i32;
    ucal_getHostTimeZone(Buffer, i32, Status) -> i32;
    ucal_openTimeZones(Status) -> Handle;
    uenum_next(Handle, *mut i32, Status) -> *const c_char;
    uenum_close(Handle) -> ();
    udat_open(i32, i32, *const c_char, Text, i32, Text, i32, Status) -> Handle;
    udat_close(Handle) -> ();
    udat_format(Handle, f64, Buffer, i32, *mut c_void, Status) -> i32;
    udat_parse(Handle, Text, i32, *mut i32, Status) -> f64;
    udat_toPattern(Handle, i8, Buffer, i32, Status) -> i32;
    udat_setLenient(Handle, i8) -> ();
    udat_countSymbols(Handle, i32) -> i32;
    udat_getSymbols(Handle, i32, i32, Buffer, i32, Status) -> i32;
    udat_set2DigitYearStart(Handle, f64, Status) -> ();
    udatpg_open(*const c_char, Status) -> Handle;
    udatpg_close(Handle) -> ();
    udatpg_getBestPattern(Handle, Text, i32, Buffer, i32, Status) -> i32;
    unum_open(i32, Text, i32, *const c_char, *mut c_void, Status) -> Handle;
    unum_close(Handle) -> ();
    unum_formatDouble(Handle, f64, Buffer, i32, *mut c_void, Status) -> i32;
    unum_formatInt64(Handle, i64, Buffer, i32, *mut c_void, Status) -> i32;
    unum_parseDouble(Handle, Text, i32, *mut i32, Status) -> f64;
    unum_setAttribute(Handle, i32, i32) -> ();
    unum_getAttribute(Handle, i32) -> i32;
    unum_setDoubleAttribute(Handle, i32, f64) -> ();
    unum_setTextAttribute(Handle, i32, Text, i32, Status) -> ();
    unum_getTextAttribute(Handle, i32, Buffer, i32, Status) -> i32;
    unum_setSymbol(Handle, i32, Text, i32, Status) -> ();
    unum_getSymbol(Handle, i32, Buffer, i32, Status) -> i32;
    unum_toPattern(Handle, i8, Buffer, i32, Status) -> i32;
    unum_applyPattern(Handle, i8, Text, i32, *mut c_void, Status) -> ();
    uloc_getDisplayName(*const c_char, *const c_char, Buffer, i32, Status) -> i32;
    uloc_getDisplayLanguage(*const c_char, *const c_char, Buffer, i32, Status) -> i32;
    uloc_getDisplayCountry(*const c_char, *const c_char, Buffer, i32, Status) -> i32;
    uloc_getDisplayScript(*const c_char, *const c_char, Buffer, i32, Status) -> i32;
    uloc_countAvailable() -> i32;
    uloc_getAvailable(i32) -> *const c_char;
    uloc_toLanguageTag(*const c_char, *mut c_char, i32, i8, Status) -> i32;
    uloc_canonicalize(*const c_char, *mut c_char, i32, Status) -> i32;
    uloc_minimizeSubtags(*const c_char, *mut c_char, i32, Status) -> i32;
    uloc_getISOLanguages() -> *const *const c_char;
    uplrules_open(*const c_char, Status) -> Handle;
    uplrules_close(Handle) -> ();
    uplrules_select(Handle, f64, Buffer, i32, Status) -> i32;
    uloc_getISOCountries() -> *const *const c_char;
    uregion_getRegionFromCode(*const c_char, Status) -> Handle;
    uregion_getContainedRegions(Handle, Status) -> Handle;
    uloc_isRightToLeft(*const c_char) -> i8;
    ulocdata_getMeasurementSystem(*const c_char, Status) -> i32;
    ureldatefmt_open(*const c_char, Handle, i32, i32, Status) -> Handle;
    ureldatefmt_close(Handle) -> ();
    ureldatefmt_format(Handle, f64, i32, Buffer, i32, Status) -> i32;
    ureldatefmt_formatNumeric(Handle, f64, i32, Buffer, i32, Status) -> i32;
    ulistfmt_openForType(*const c_char, i32, i32, Status) -> Handle;
    ulistfmt_close(Handle) -> ();
    ulistfmt_format(Handle, *const Text, *const i32, i32, Buffer, i32, Status) -> i32;
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}
fn c(s: &str) -> CString {
    CString::new(s).unwrap_or_default()
}
/// Runs a function that fills a buffer and gives the length it needs.
fn filled(f: impl Fn(Buffer, i32, Status) -> i32) -> String {
    let mut buffer = vec![0u16; 128];
    loop {
        let mut status = 0;
        let n = f(buffer.as_mut_ptr(), buffer.len() as i32, &mut status).max(0) as usize;
        const OVERFLOW: i32 = 15;
        if status == OVERFLOW && n > buffer.len() {
            buffer.resize(n + 1, 0);
            continue;
        }
        return if status > 0 { String::new() } else { String::from_utf16_lossy(&buffer[..n.min(buffer.len())]) };
    }
}

// ---------------------------------------------------------------- Calendars

/// `UCalendarDateFields`.
pub mod field {
    pub const ERA: i32 = 0;
    pub const YEAR: i32 = 1;
    pub const MONTH: i32 = 2;
    pub const WEEK_OF_YEAR: i32 = 3;
    pub const WEEK_OF_MONTH: i32 = 4;
    pub const DAY: i32 = 5;
    pub const DAY_OF_YEAR: i32 = 6;
    pub const WEEKDAY: i32 = 7;
    pub const WEEKDAY_ORDINAL: i32 = 8;
    pub const HOUR: i32 = 11;
    pub const MINUTE: i32 = 12;
    pub const SECOND: i32 = 13;
    pub const MILLISECOND: i32 = 14;
    pub const ZONE_OFFSET: i32 = 15;
    pub const DST_OFFSET: i32 = 16;
    pub const YEAR_FOR_WEEK: i32 = 17;
}

/// A calendar set to a time, in milliseconds since 1970.
pub struct Calendar(Handle);
impl Drop for Calendar {
    fn drop(&mut self) {
        unsafe { (api().ucal_close)(self.0) }
    }
}
impl Calendar {
    /// `locale` may name the kind of calendar (`en_GB@calendar=hebrew`).
    pub fn new(zone: &str, locale: &str) -> Calendar {
        let (z, l, mut status) = (wide(zone), c(locale), 0);
        Calendar(unsafe { (api().ucal_open)(z.as_ptr(), z.len() as i32, l.as_ptr(), 0, &mut status) })
    }
    pub fn set_time(&self, millis: f64) {
        unsafe { (api().ucal_setMillis)(self.0, millis, &mut 0) }
    }
    pub fn time(&self) -> f64 {
        unsafe { (api().ucal_getMillis)(self.0, &mut 0) }
    }
    pub fn get(&self, field: i32) -> i64 {
        unsafe { (api().ucal_get)(self.0, field, &mut 0) as i64 }
    }
    pub fn set(&self, field: i32, value: i64) {
        unsafe { (api().ucal_set)(self.0, field, value.clamp(i32::MIN as i64, i32::MAX as i64) as i32) }
    }
    pub fn clear(&self) {
        unsafe { (api().ucal_clear)(self.0) }
    }
    pub fn add(&self, field: i32, amount: i64) {
        let amount = amount.clamp(i32::MIN as i64, i32::MAX as i64) as i32;
        unsafe { (api().ucal_add)(self.0, field, amount, &mut 0) }
    }
    /// Adds without changing larger fields.
    pub fn roll(&self, field: i32, amount: i64) {
        unsafe { (api().ucal_roll)(self.0, field, amount as i32, &mut 0) }
    }
    /// Whole units from the calendar's time to `to`, by which it moves on.
    pub fn advance_to(&self, to: f64, field: i32) -> i64 {
        unsafe { (api().ucal_getFieldDifference)(self.0, to, field, &mut 0) as i64 }
    }
    /// The smallest and largest value a field has around the calendar's time.
    pub fn limits(&self, field: i32) -> (i64, i64) {
        let limit = |kind| unsafe { (api().ucal_getLimit)(self.0, field, kind, &mut 0) as i64 };
        (limit(4), limit(5))
    }
    /// Sunday is 1.
    pub fn first_weekday(&self) -> i64 {
        unsafe { (api().ucal_getAttribute)(self.0, 1) as i64 }
    }
    pub fn set_first_weekday(&self, day: i64) {
        unsafe { (api().ucal_setAttribute)(self.0, 1, day as i32) }
    }
    pub fn first_week_days(&self) -> i64 {
        unsafe { (api().ucal_getAttribute)(self.0, 2) as i64 }
    }
    pub fn set_first_week_days(&self, days: i64) {
        unsafe { (api().ucal_setAttribute)(self.0, 2, days as i32) }
    }
    pub fn is_daylight(&self) -> bool {
        unsafe { (api().ucal_inDaylightTime)(self.0, &mut 0) != 0 }
    }
    /// When the zone's offset changes next.
    pub fn next_transition(&self) -> Option<f64> {
        let mut at = 0.0;
        (unsafe { (api().ucal_getTimeZoneTransitionDate)(self.0, 0, &mut at, &mut 0) } != 0).then_some(at)
    }
    /// The zone's name in a language: long or short, standard or daylight saving time.
    pub fn zone_name(&self, locale: &str, short: bool, daylight: bool) -> String {
        let l = c(locale);
        let kind = short as i32 + 2 * daylight as i32;
        filled(|b, n, s| unsafe { (api().ucal_getTimeZoneDisplayName)(self.0, kind, l.as_ptr(), b, n, s) })
    }
}

/// `zone` if it is a time zone.
pub fn known_zone(zone: &str) -> bool {
    let (z, mut status, mut system) = (wide(zone), 0, 0i8);
    let mut b = [0u16; 128];
    unsafe { (api().ucal_getCanonicalTimeZoneID)(z.as_ptr(), z.len() as i32, b.as_mut_ptr(), 128, &mut system, &mut status) };
    status <= 0 && !zone.is_empty()
}
/// The zone this computer is set to.
pub fn host_zone() -> String {
    let z = filled(|b, n, s| unsafe { (api().ucal_getHostTimeZone)(b, n, s) });
    if z.is_empty() || z == "Etc/Unknown" { "GMT".into() } else { z }
}
pub fn zones() -> Vec<String> {
    drain(unsafe { (api().ucal_openTimeZones)(&mut 0) })
}
/// Everything in an enumeration, which is closed.
fn drain(e: Handle) -> Vec<String> {
    let mut all = Vec::new();
    loop {
        let z = unsafe { (api().uenum_next)(e, std::ptr::null_mut(), &mut 0) };
        if z.is_null() {
            break;
        }
        all.push(unsafe { std::ffi::CStr::from_ptr(z) }.to_string_lossy().into_owned());
    }
    unsafe { (api().uenum_close)(e) };
    all
}

// ---------------------------------------------------------------- Dates as text

pub struct DateFormat(Handle);
// SAFETY: a format is used by one thread at a time (behind a lock, or a local value).
unsafe impl Send for DateFormat {}
impl Drop for DateFormat {
    fn drop(&mut self) {
        unsafe { (api().udat_close)(self.0) }
    }
}
/// `UDateFormatStyle`s.
pub const NO_STYLE: i32 = -1;
const PATTERN: i32 = -2;
impl DateFormat {
    pub fn styled(date: i32, time: i32, locale: &str, zone: &str) -> DateFormat {
        let (l, z) = (c(locale), wide(zone));
        DateFormat(unsafe { (api().udat_open)(time, date, l.as_ptr(), z.as_ptr(), z.len() as i32, std::ptr::null(), 0, &mut 0) })
    }
    pub fn with_pattern(pattern: &str, locale: &str, zone: &str) -> DateFormat {
        let (l, z, p) = (c(locale), wide(zone), wide(pattern));
        DateFormat(unsafe { (api().udat_open)(PATTERN, PATTERN, l.as_ptr(), z.as_ptr(), z.len() as i32, p.as_ptr(), p.len() as i32, &mut 0) })
    }
    pub fn format(&self, millis: f64) -> String {
        filled(|b, n, s| unsafe { (api().udat_format)(self.0, millis, b, n, std::ptr::null_mut(), s) })
    }
    /// The time the start of `text` gives, and how much of it (in UTF-16) was read.
    pub fn parse(&self, text: &str) -> Option<(f64, usize)> {
        let (t, mut at, mut status) = (wide(text), 0, 0);
        let v = unsafe { (api().udat_parse)(self.0, t.as_ptr(), t.len() as i32, &mut at, &mut status) };
        (status <= 0).then_some((v, at as usize))
    }
    pub fn pattern(&self) -> String {
        filled(|b, n, s| unsafe { (api().udat_toPattern)(self.0, 0, b, n, s) })
    }
    pub fn set_lenient(&self, on: bool) {
        unsafe { (api().udat_setLenient)(self.0, on as i8) }
    }
    pub fn set_two_digit_start(&self, millis: f64) {
        unsafe { (api().udat_set2DigitYearStart)(self.0, millis, &mut 0) }
    }
    /// The names of months, days and so on (`UDateFormatSymbolType`).
    pub fn symbols(&self, kind: i32) -> Vec<String> {
        let count = unsafe { (api().udat_countSymbols)(self.0, kind) };
        (0..count).map(|i| filled(|b, n, s| unsafe { (api().udat_getSymbols)(self.0, kind, i, b, n, s) })).collect()
    }
}
/// The pattern a language uses to show the fields of `skeleton`, such as `yMMMd`.
pub fn best_pattern(skeleton: &str, locale: &str) -> String {
    let (l, k) = (c(locale), wide(skeleton));
    let g = unsafe { (api().udatpg_open)(l.as_ptr(), &mut 0) };
    let p = filled(|b, n, s| unsafe { (api().udatpg_getBestPattern)(g, k.as_ptr(), k.len() as i32, b, n, s) });
    unsafe { (api().udatpg_close)(g) };
    p
}

// ---------------------------------------------------------------- Numbers

/// `UNumberFormatAttribute`s.
pub mod number {
    pub const GROUPING: i32 = 1;
    pub const MAX_INTEGER: i32 = 3;
    pub const MIN_INTEGER: i32 = 4;
    pub const MAX_FRACTION: i32 = 6;
    pub const MIN_FRACTION: i32 = 7;
    pub const MULTIPLIER: i32 = 9;
    pub const GROUPING_SIZE: i32 = 10;
    pub const ROUNDING_MODE: i32 = 11;
    pub const ROUNDING_INCREMENT: i32 = 12;
    pub const FORMAT_WIDTH: i32 = 13;
    pub const SECONDARY_GROUPING_SIZE: i32 = 15;
    pub const SIGNIFICANT_DIGITS: i32 = 16;
    pub const MIN_SIGNIFICANT: i32 = 17;
    pub const MAX_SIGNIFICANT: i32 = 18;
    pub const LENIENT_PARSE: i32 = 19;
    /// `UNumberFormatTextAttribute`s.
    pub const POSITIVE_PREFIX: i32 = 0;
    pub const POSITIVE_SUFFIX: i32 = 1;
    pub const NEGATIVE_PREFIX: i32 = 2;
    pub const NEGATIVE_SUFFIX: i32 = 3;
    pub const PADDING_CHARACTER: i32 = 4;
    pub const CURRENCY_CODE: i32 = 5;
    /// `UNumberFormatSymbol`s.
    pub const DECIMAL_SEPARATOR: i32 = 0;
    pub const GROUPING_SEPARATOR: i32 = 1;
    pub const PERCENT: i32 = 3;
    pub const MINUS: i32 = 6;
    pub const PLUS: i32 = 7;
    pub const CURRENCY: i32 = 8;
    pub const CURRENCY_NAME: i32 = 9;
    pub const NOT_A_NUMBER: i32 = 15;
    pub const INFINITY: i32 = 14;
}
pub struct NumberFormat(Handle);
// SAFETY: as for `DateFormat`.
unsafe impl Send for NumberFormat {}
impl Drop for NumberFormat {
    fn drop(&mut self) {
        unsafe { (api().unum_close)(self.0) }
    }
}
impl NumberFormat {
    /// `style` is a `UNumberFormatStyle`.
    pub fn new(style: i32, locale: &str) -> NumberFormat {
        let l = c(locale);
        NumberFormat(unsafe { (api().unum_open)(style, std::ptr::null(), 0, l.as_ptr(), std::ptr::null_mut(), &mut 0) })
    }
    pub fn format(&self, v: f64) -> String {
        filled(|b, n, s| unsafe { (api().unum_formatDouble)(self.0, v, b, n, std::ptr::null_mut(), s) })
    }
    pub fn format_int(&self, v: i64) -> String {
        filled(|b, n, s| unsafe { (api().unum_formatInt64)(self.0, v, b, n, std::ptr::null_mut(), s) })
    }
    pub fn parse(&self, text: &str) -> Option<(f64, usize)> {
        let (t, mut at, mut status) = (wide(text), 0, 0);
        let v = unsafe { (api().unum_parseDouble)(self.0, t.as_ptr(), t.len() as i32, &mut at, &mut status) };
        (status <= 0).then_some((v, at as usize))
    }
    pub fn set(&self, attribute: i32, value: i64) {
        unsafe { (api().unum_setAttribute)(self.0, attribute, value.clamp(i32::MIN as i64, i32::MAX as i64) as i32) }
    }
    pub fn get(&self, attribute: i32) -> i64 {
        unsafe { (api().unum_getAttribute)(self.0, attribute) as i64 }
    }
    pub fn set_double(&self, attribute: i32, value: f64) {
        unsafe { (api().unum_setDoubleAttribute)(self.0, attribute, value) }
    }
    pub fn set_text(&self, attribute: i32, value: &str) {
        let v = wide(value);
        unsafe { (api().unum_setTextAttribute)(self.0, attribute, v.as_ptr(), v.len() as i32, &mut 0) }
    }
    pub fn text(&self, attribute: i32) -> String {
        filled(|b, n, s| unsafe { (api().unum_getTextAttribute)(self.0, attribute, b, n, s) })
    }
    pub fn set_symbol(&self, symbol: i32, value: &str) {
        let v = wide(value);
        unsafe { (api().unum_setSymbol)(self.0, symbol, v.as_ptr(), v.len() as i32, &mut 0) }
    }
    pub fn symbol(&self, symbol: i32) -> String {
        filled(|b, n, s| unsafe { (api().unum_getSymbol)(self.0, symbol, b, n, s) })
    }
    pub fn pattern(&self) -> String {
        filled(|b, n, s| unsafe { (api().unum_toPattern)(self.0, 0, b, n, s) })
    }
    pub fn set_pattern(&self, pattern: &str) {
        let p = wide(pattern);
        unsafe { (api().unum_applyPattern)(self.0, 0, p.as_ptr(), p.len() as i32, std::ptr::null_mut(), &mut 0) }
    }
}

// ---------------------------------------------------------------- Languages, lists, relative times

pub enum Part {
    All,
    Language,
    Region,
    Script,
}
/// What `locale`, or a part of it, is called in the language `of`. Empty if it has no name.
pub fn locale_name(part: Part, locale: &str, of: &str) -> String {
    let (l, o) = (c(locale), c(of));
    let f = match part {
        Part::All => api().uloc_getDisplayName,
        Part::Language => api().uloc_getDisplayLanguage,
        Part::Region => api().uloc_getDisplayCountry,
        Part::Script => api().uloc_getDisplayScript,
    };
    filled(|b, n, s| unsafe { f(l.as_ptr(), o.as_ptr(), b, n, s) })
}
/// Runs a function that writes a short plain name. The name given stands if it cannot.
fn renamed(name: &str, f: impl Fn(*const c_char, *mut c_char, i32, Status) -> i32) -> String {
    let (n, mut b, mut status) = (c(name), [0u8; 256], 0);
    let length = f(n.as_ptr(), b.as_mut_ptr() as *mut c_char, 256, &mut status);
    if status > 0 || length <= 0 { name.to_owned() } else { String::from_utf8_lossy(&b[..length.min(256) as usize]).into_owned() }
}
/// Such as `en-GB` for `en_gb`.
pub fn canonical_language(id: &str) -> String {
    renamed(id, |n, b, l, s| unsafe { (api().uloc_toLanguageTag)(n, b, l, 0, s) })
}
/// Such as `en_GB` for `en-gb`.
pub fn canonical_locale(id: &str) -> String {
    renamed(id, |n, b, l, s| unsafe { (api().uloc_canonicalize)(n, b, l, s) })
}
/// Such as `en` for `en_US`, which goes without saying.
pub fn minimal_language(id: &str) -> String {
    canonical_language(&renamed(id, |n, b, l, s| unsafe { (api().uloc_minimizeSubtags)(n, b, l, s) }))
}
fn names(list: *const *const c_char) -> Vec<String> {
    let name = |p: *const c_char| unsafe { std::ffi::CStr::from_ptr(p) }.to_string_lossy().into_owned();
    (0..).map(|i| unsafe { *list.add(i) }).take_while(|p| !p.is_null()).map(name).collect()
}
/// Which form a number of things takes in a language: `one`, `few`, `other` and so on.
pub fn plural_kind(locale: &str, number: f64) -> String {
    let mut status = 0;
    let rules = unsafe { (api().uplrules_open)(c(locale).as_ptr(), &mut status) };
    if status > 0 || rules.is_null() {
        return "other".into();
    }
    let kind = filled(|b, n, s| unsafe { (api().uplrules_select)(rules, number, b, n, s) });
    unsafe { (api().uplrules_close)(rules) };
    kind
}
pub fn languages() -> Vec<String> {
    names(unsafe { (api().uloc_getISOLanguages)() })
}
pub fn regions() -> Vec<String> {
    names(unsafe { (api().uloc_getISOCountries)() })
}
/// The regions a region (such as `150`, Europe) is made of.
pub fn regions_in(region: &str) -> Vec<String> {
    let mut status = 0;
    let r = unsafe { (api().uregion_getRegionFromCode)(c(region).as_ptr(), &mut status) };
    if status > 0 || r.is_null() { Vec::new() } else { drain(unsafe { (api().uregion_getContainedRegions)(r, &mut status) }) }
}
/// Every locale there is data for.
pub fn locales() -> Vec<String> {
    let name = |i| unsafe { std::ffi::CStr::from_ptr((api().uloc_getAvailable)(i)) }.to_string_lossy().into_owned();
    (0..unsafe { (api().uloc_countAvailable)() }).map(name).collect()
}
pub fn is_right_to_left(locale: &str) -> bool {
    unsafe { (api().uloc_isRightToLeft)(c(locale).as_ptr()) != 0 }
}
/// 0 is metric, 1 American, 2 British.
pub fn measurement_system(locale: &str) -> i32 {
    unsafe { (api().ulocdata_getMeasurementSystem)(c(locale).as_ptr(), &mut 0) }
}
/// Such as `in 3 days`, or `tomorrow` if `named`. `unit` is a `URelativeDateTimeUnit`,
/// `width` 0 (long) to 2 (narrow).
pub fn relative_time(amount: f64, unit: i32, named: bool, width: i32, locale: &str) -> String {
    const NO_CONTEXT: i32 = 0x100;
    let l = c(locale);
    let f = unsafe { (api().ureldatefmt_open)(l.as_ptr(), std::ptr::null_mut(), width, NO_CONTEXT, &mut 0) };
    let format = if named { api().ureldatefmt_format } else { api().ureldatefmt_formatNumeric };
    let text = filled(|b, n, s| unsafe { format(f, amount, unit, b, n, s) });
    unsafe { (api().ureldatefmt_close)(f) };
    text
}
/// Such as `a, b and c`.
pub fn list(items: &[String], locale: &str) -> String {
    let l = c(locale);
    let f = unsafe { (api().ulistfmt_openForType)(l.as_ptr(), 0, 0, &mut 0) };
    let texts: Vec<Vec<u16>> = items.iter().map(|i| wide(i)).collect();
    let (pointers, lengths): (Vec<_>, Vec<_>) = texts.iter().map(|t| (t.as_ptr(), t.len() as i32)).unzip();
    let text = filled(|b, n, s| unsafe { (api().ulistfmt_format)(f, pointers.as_ptr(), lengths.as_ptr(), items.len() as i32, b, n, s) });
    unsafe { (api().ulistfmt_close)(f) };
    text
}

/// Text in upper or lower case (`u_strToUpper`, `u_strToLower`) as a language writes it.
pub fn change_case(text: &str, how: &str, locale: &str) -> Option<String> {
    type Case = unsafe extern "C" fn(Buffer, i32, Text, i32, *const c_char, Status) -> i32;
    let from: Vec<u16> = text.encode_utf16().collect();
    let id = CString::new(locale).ok()?;
    // SAFETY: the function's own declaration.
    let f: Case = unsafe { std::mem::transmute(symbol(how)?) };
    Some(filled(|b, n, s| unsafe { f(b, n, from.as_ptr(), from.len() as i32, id.as_ptr(), s) }))
}
/// Where the pieces of a text end: characters (0), words (1), lines (2) or sentences (3); and
/// whether each is a word, rather than what is between words.
pub fn breaks(text: &[u16], kind: i32) -> Vec<(usize, bool)> {
    type Open = unsafe extern "C" fn(i32, *const c_char, *const u16, i32, *mut i32) -> *mut c_void;
    let [Some(open), Some(next), Some(status), Some(close)] = ["ubrk_open", "ubrk_next", "ubrk_getRuleStatus", "ubrk_close"].map(symbol) else { return Vec::new() };
    let mut all = Vec::new();
    // SAFETY: the functions' own declarations, over text that stays until the end.
    unsafe {
        let open: Open = std::mem::transmute(open);
        let next: unsafe extern "C" fn(*mut c_void) -> i32 = std::mem::transmute(next);
        let status: unsafe extern "C" fn(*mut c_void) -> i32 = std::mem::transmute(status);
        let close: unsafe extern "C" fn(*mut c_void) = std::mem::transmute(close);
        let mut error = 0;
        let b = open(kind, c"".as_ptr(), text.as_ptr(), text.len() as i32, &mut error);
        if b.is_null() {
            return all;
        }
        loop {
            let end = next(b);
            if end < 0 {
                break;
            }
            const NO_WORD: i32 = 100;
            all.push((end as usize, status(b) >= NO_WORD));
        }
        close(b);
    }
    all
}
/// Text put through one of ICU's transforms, such as `Cyrillic-Latin`; `None` if there is none
/// of that name.
pub fn transform(text: &str, id: &str, back: bool) -> Option<String> {
    type Open = unsafe extern "C" fn(*const u16, i32, i32, *const u16, i32, *mut c_void, *mut i32) -> *mut c_void;
    type Change = unsafe extern "C" fn(*mut c_void, *mut u16, *mut i32, i32, i32, *mut i32, *mut i32);
    let [open, change, close] = ["utrans_openU", "utrans_transUChars", "utrans_close"].map(symbol);
    // SAFETY: the functions' own declarations.
    let (open, change, close): (Open, Change, unsafe extern "C" fn(*mut c_void)) = unsafe { (std::mem::transmute(open?), std::mem::transmute(change?), std::mem::transmute(close?)) };
    let id: Vec<u16> = id.encode_utf16().collect();
    let from: Vec<u16> = text.encode_utf16().collect();
    let mut error = 0;
    let t = unsafe { open(id.as_ptr(), id.len() as i32, back as i32, std::ptr::null(), 0, std::ptr::null_mut(), &mut error) };
    if t.is_null() || error > 0 {
        return None;
    }
    let mut room = from.len() * 4 + 64;
    let made = loop {
        let mut buffer = from.clone();
        buffer.resize(room, 0);
        let (mut n, mut limit, mut error) = (from.len() as i32, from.len() as i32, 0);
        unsafe { change(t, buffer.as_mut_ptr(), &mut n, room as i32, 0, &mut limit, &mut error) };
        const OVERFLOW: i32 = 15;
        if error == OVERFLOW {
            room = room.max(n.max(0) as usize) * 2;
            continue;
        }
        break (error <= 0).then(|| String::from_utf16_lossy(&buffer[..n.max(0) as usize]));
    };
    unsafe { close(t) };
    made
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icu_knows_zones_languages_and_numbers() {
        assert!(known_zone("Europe/London") && known_zone("GMT+0530") && !known_zone("Mars/Base"));
        let c = Calendar::new("Europe/London", "en_GB");
        c.set_time(1_783_000_000_000.0); // 2 July 2026
        assert!(c.is_daylight());
        assert_eq!(c.get(field::ZONE_OFFSET) + c.get(field::DST_OFFSET), 3_600_000);
        assert_eq!(DateFormat::with_pattern("d MMMM yyyy HH:mm zzz", "de_DE", "Europe/Berlin").format(0.0), "1 Januar 1970 01:00 MEZ");
        assert_eq!(NumberFormat::new(1, "de_DE").format(1234.5), "1.234,5");
        assert_eq!(locale_name(Part::Language, "fr", "en"), "French");
        assert_eq!(relative_time(1.0, 2 + 2, true, 0, "en"), "tomorrow");
        assert_eq!(list(&["a".into(), "b".into(), "c".into()], "en_GB"), "a, b and c");
        assert!(is_right_to_left("ar") && !is_right_to_left("en"));
    }
}

/// How many UTF-16 units the character that `text` begins with takes, as a reader sees it: a
/// letter with its accents, or a whole emoji.
pub fn first_character(text: &[u16]) -> usize {
    const CHARACTERS: i32 = 0;
    type Open = unsafe extern "C" fn(i32, *const c_char, *const u16, i32, *mut i32) -> *mut c_void;
    let [Some(open), Some(next), Some(close)] = ["ubrk_open", "ubrk_next", "ubrk_close"].map(symbol) else {
        return char::decode_utf16(text.iter().copied()).next().map_or(0, |c| c.map_or(1, char::len_utf16));
    };
    // No character is longer than this in practice, and the rest need not be looked at.
    let text = &text[..text.len().min(256)];
    unsafe {
        let open: Open = std::mem::transmute(open);
        let next: unsafe extern "C" fn(*mut c_void) -> i32 = std::mem::transmute(next);
        let close: unsafe extern "C" fn(*mut c_void) = std::mem::transmute(close);
        let mut error = 0;
        let b = open(CHARACTERS, c"".as_ptr(), text.as_ptr(), text.len() as i32, &mut error);
        if b.is_null() {
            return 0;
        }
        let n = next(b).max(0) as usize;
        close(b);
        n
    }
}
