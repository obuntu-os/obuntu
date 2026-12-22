//! Locale, calendar, dates, character sets, scanning, regular expressions,
//! predicates, JSON and property lists (keyed archives live in `archive.rs`).

use super::super::corefoundation::cf::bridge;
use super::super::objc;
use super::support::*;
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, OnceLock};

pub fn register() {
    reg_locale();
    reg_charset();
    reg_scan();
    reg_regex();
    reg_pred();
    reg_json();
    reg_plist();
    super::archive::register();
}

fn reg_locale() {
    let _ = Class::new("NSLocale", "NSObject")
        .toll()
        .meta("currentLocale", loc_current as *const (), "@@:")
        .meta("systemLocale", loc_current as *const (), "@@:")
        .meta("autoupdatingCurrentLocale", loc_current as *const (), "@@:")
        .meta("localeWithLocaleIdentifier:", loc_ident as *const (), "@@:@")
        .meta("preferredLanguages", loc_langs as *const (), "@@:")
        .meta("availableLocaleIdentifiers", loc_langs as *const (), "@@:")
        .meta("ISOLanguageCodes", loc_langs as *const (), "@@:")
        .meta("ISOCountryCodes", loc_iso_countries as *const (), "@@:")
        .meta("characterDirectionForLanguage:", loc_char_dir as *const (), "Q@:@")
        .meta("lineDirectionForLanguage:", loc_line_dir as *const (), "Q@:@")
        .meta("canonicalLocaleIdentifierFromString:", loc_echo as *const (), "@@:@")
        .meta("componentsFromLocaleIdentifier:", loc_components as *const (), "@@:@")
        .inst("initWithLocaleIdentifier:", loc_init_ident as *const (), "@@:@")
        .inst("localeIdentifier", loc_get_ident as *const (), "@@:")
        .inst("objectForKey:", loc_obj as *const (), "@@:@")
        .inst("languageCode", loc_lang as *const (), "@@:")
        .inst("countryCode", loc_country as *const (), "@@:")
        .inst("calendarIdentifier", loc_cal_id as *const (), "@@:")
        .inst("collationIdentifier", loc_empty as *const (), "@@:")
        .inst("currencyCode", loc_currency_code as *const (), "@@:")
        .inst("currencySymbol", loc_currency_sym as *const (), "@@:")
        .inst("decimalSeparator", loc_dec_sep as *const (), "@@:")
        .inst("groupingSeparator", loc_grp_sep as *const (), "@@:")
        .inst("usesMetricSystem", loc_metric as *const (), "B@:")
        .inst("scriptCode", loc_nil as *const (), "@@:")
        .inst("variantCode", loc_nil as *const (), "@@:")
        .inst("localizedStringForLanguageCode:", loc_echo as *const (), "@@:@")
        .inst("localizedStringForCountryCode:", loc_echo as *const (), "@@:@")
        .inst("localizedStringForLocaleIdentifier:", loc_echo as *const (), "@@:@");
    let _ = Class::new("NSTimeZone", "NSObject")
        .toll()
        .meta("systemTimeZone", tz_sys as *const (), "@@:")
        .meta("localTimeZone", tz_sys as *const (), "@@:")
        .meta("defaultTimeZone", tz_def as *const (), "@@:")
        .meta("timeZoneWithName:", tz_name_m as *const (), "@@:@")
        .meta("timeZoneWithAbbreviation:", tz_name_m as *const (), "@@:@")
        .meta("timeZoneForSecondsFromGMT:", tz_for_secs as *const (), "@@:q")
        .meta("knownTimeZoneNames", tz_known as *const (), "@@:")
        .inst("name", tz_name as *const (), "@@:")
        .inst("abbreviation", tz_name as *const (), "@@:")
        .inst("secondsFromGMT", tz_secs as *const (), "q@:")
        .inst("secondsFromGMTForDate:", tz_secs as *const (), "q@:@")
        .inst("abbreviationForDate:", tz_name as *const (), "@@:@")
        .inst("isDaylightSavingTime", tz_no as *const (), "B@:")
        .inst("isDaylightSavingTimeForDate:", tz_no as *const (), "B@:@")
        .inst("daylightSavingTimeOffsetForDate:", tz_zero_d as *const (), "d@:@")
        .inst("isEqualToTimeZone:", tz_equal as *const (), "B@:@")
        .inst("localizedName:locale:", tz_name as *const (), "@@:Q@");
    let _ = Class::new("NSCalendar", "NSObject")
        .meta("currentCalendar", cal_current as *const (), "@@:")
        .meta("autoupdatingCurrentCalendar", cal_current as *const (), "@@:")
        .meta("calendarWithIdentifier:", cal_current as *const (), "@@:@")
        .inst("initWithCalendarIdentifier:", cal_init_ident as *const (), "@@:@")
        .inst("component:fromDate:", cal_comp as *const (), "q@:Q@")
        .inst("components:fromDate:", cal_comps_from_date as *const (), "@@:Q@")
        .inst("dateFromComponents:", cal_from as *const (), "@@:@")
        .inst("startOfDayForDate:", cal_start_of_day as *const (), "@@:@")
        .inst("isDateInToday:", cal_is_today as *const (), "B@:@")
        .inst("isDateInYesterday:", cal_is_yesterday as *const (), "B@:@")
        .inst("timeZone", cal_tz as *const (), "@@:")
        .inst("setTimeZone:", cal_set_noop as *const (), "v@:@")
        .inst("locale", cal_locale as *const (), "@@:")
        .inst("setLocale:", cal_set_noop as *const (), "v@:@")
        .inst("firstWeekday", cal_first_weekday as *const (), "Q@:")
        .inst("setFirstWeekday:", cal_set_noop as *const (), "v@:Q")
        .inst("calendarIdentifier", cal_ident as *const (), "@@:");
    let _ = Class::new("NSDateComponents", "NSObject")
        .inst("init", comp_init as *const (), "@@:")
        .inst("setYear:", comp_set as *const (), "v@:q")
        .inst("setMonth:", comp_set_m as *const (), "v@:q")
        .inst("setDay:", comp_set_d as *const (), "v@:q")
        .inst("setHour:", comp_set_h as *const (), "v@:q")
        .inst("setMinute:", comp_set_min as *const (), "v@:q")
        .inst("setSecond:", comp_set_s as *const (), "v@:q")
        .inst("year", comp_get as *const (), "q@:")
        .inst("month", comp_get_m as *const (), "q@:")
        .inst("day", comp_get_d as *const (), "q@:")
        .inst("hour", comp_get_h as *const (), "q@:")
        .inst("minute", comp_get_min as *const (), "q@:")
        .inst("second", comp_get_s as *const (), "q@:");
    let _ = Class::new("NSDateFormatter", "NSObject")
        .meta("localizedStringFromDate:dateStyle:timeStyle:", fmt_localized_str as *const (), "@@:@QQ")
        .meta("dateFormatFromTemplate:options:locale:", fmt_from_template as *const (), "@@:@Q@")
        .inst("init", fmt_init as *const (), "@@:")
        .inst("setDateFormat:", fmt_set as *const (), "v@:@")
        .inst("dateFormat", fmt_get as *const (), "@@:")
        .inst("setLocalizedDateFormatFromTemplate:", fmt_set as *const (), "v@:@")
        .inst("setDateStyle:", fmt_set_date_style as *const (), "v@:Q")
        .inst("dateStyle", fmt_get_date_style as *const (), "Q@:")
        .inst("setTimeStyle:", fmt_set_time_style as *const (), "v@:Q")
        .inst("timeStyle", fmt_get_time_style as *const (), "Q@:")
        .inst("setFormatterBehavior:", fmt_ignore as *const (), "v@:Q")
        .inst("formatterBehavior", fmt_zero as *const (), "Q@:")
        .inst("setDoesRelativeDateFormatting:", fmt_ignore as *const (), "v@:B")
        .inst("doesRelativeDateFormatting", fmt_zero as *const (), "B@:")
        .inst("stringFromDate:", fmt_string as *const (), "@@:@")
        .inst("dateFromString:", fmt_date as *const (), "@@:@")
        .inst("setLocale:", fmt_ignore as *const (), "v@:@")
        .inst("locale", fmt_locale as *const (), "@@:")
        .inst("setTimeZone:", fmt_ignore as *const (), "v@:@")
        .inst("timeZone", fmt_tz as *const (), "@@:")
        .inst("setCalendar:", fmt_ignore as *const (), "v@:@")
        .inst("calendar", fmt_cal as *const (), "@@:");
}

#[derive(Clone)]
struct Comp { y: i64, m: i64, d: i64, h: i64, min: i64, s: i64 }
static COMPS: LazyLock<Mutex<HashMap<u64, Comp>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
static FORMATS: LazyLock<Mutex<HashMap<u64, String>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
static FMT_STYLES: LazyLock<Mutex<HashMap<u64, (u64, u64)>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

unsafe extern "C" fn loc_current(_c: u64, _: u64) -> u64 {
    autorelease(stamp(bridge::locale_current() as u64, class("NSLocale")))
}
unsafe extern "C" fn loc_ident(_c: u64, _: u64, ident: u64) -> u64 {
    autorelease(stamp(bridge::locale_create(ident as _) as u64, class("NSLocale")))
}
unsafe extern "C" fn loc_init_ident(this: u64, _: u64, ident: u64) -> u64 {
    let made = stamp(bridge::locale_create(ident as _) as u64, class("NSLocale"));
    if this != 0 && this != made { release_msg(this); }
    made
}
unsafe extern "C" fn loc_langs(_c: u64, _: u64) -> u64 {
    autorelease(bridge::locale_langs() as u64)
}
unsafe extern "C" fn loc_get_ident(this: u64, _: u64) -> u64 {
    bridge::locale_ident(this as _) as u64
}
unsafe extern "C" fn loc_obj(this: u64, _: u64, key: u64) -> u64 {
    bridge::locale_value(this as _, key as _) as u64
}
unsafe extern "C" fn loc_lang(this: u64, _: u64) -> u64 {
    let key = ns_kept("kCFLocaleLanguageCode");
    let v = bridge::locale_value(this as _, key as _);
    release_msg(key);
    v as u64
}
unsafe extern "C" fn loc_country(this: u64, _: u64) -> u64 {
    let key = ns_kept("kCFLocaleCountryCode");
    let v = bridge::locale_value(this as _, key as _);
    release_msg(key);
    v as u64
}
unsafe extern "C" fn loc_cal_id(_this: u64, _: u64) -> u64 { autorelease(ns_kept("gregorian")) }
unsafe extern "C" fn loc_empty(_this: u64, _: u64) -> u64 { autorelease(ns_kept("")) }
unsafe extern "C" fn loc_currency_code(_this: u64, _: u64) -> u64 { autorelease(ns_kept("USD")) }
unsafe extern "C" fn loc_currency_sym(_this: u64, _: u64) -> u64 { autorelease(ns_kept("$")) }
unsafe extern "C" fn loc_dec_sep(_this: u64, _: u64) -> u64 { autorelease(ns_kept(".")) }
unsafe extern "C" fn loc_grp_sep(_this: u64, _: u64) -> u64 { autorelease(ns_kept(",")) }
unsafe extern "C" fn loc_metric(_this: u64, _: u64) -> u8 { 1 }
unsafe extern "C" fn loc_nil(_this: u64, _: u64) -> u64 { 0 }
unsafe extern "C" fn loc_echo(_this: u64, _: u64, s: u64) -> u64 { s }
unsafe extern "C" fn loc_iso_countries(_c: u64, _: u64) -> u64 {
    let us = ns_kept("US");
    let gb = ns_kept("GB");
    let arr = bridge::arr_new(&[us as _, gb as _], false);
    release_msg(us);
    release_msg(gb);
    autorelease(arr as u64)
}
unsafe extern "C" fn loc_char_dir(_c: u64, _: u64, lang: u64) -> u64 {
    let s = text(lang).to_ascii_lowercase();
    let base = s.split(['-', '_']).next().unwrap_or("");
    if matches!(base, "ar" | "he" | "iw" | "fa" | "ur" | "yi" | "ps" | "sd") {
        2 // NSLocaleLanguageDirectionRightToLeft
    } else {
        1 // NSLocaleLanguageDirectionLeftToRight
    }
}
unsafe extern "C" fn loc_line_dir(_c: u64, _: u64, _lang: u64) -> u64 {
    3 // NSLocaleLanguageDirectionTopToBottom
}
unsafe extern "C" fn loc_components(_c: u64, _: u64, ident: u64) -> u64 {
    let s = text(ident);
    let mut parts = s.split(['_', '-']);
    let lang = parts.next().unwrap_or("en");
    let country = parts.next().unwrap_or("US");
    let k1 = ns_kept("kCFLocaleLanguageCode");
    let v1 = ns_kept(lang);
    let k2 = ns_kept("kCFLocaleCountryCode");
    let v2 = ns_kept(country);
    let d = bridge::dict_from(&[k1 as _, k2 as _], &[v1 as _, v2 as _], false);
    release_msg(k1); release_msg(v1); release_msg(k2); release_msg(v2);
    autorelease(d as u64)
}
unsafe extern "C" fn tz_sys(_c: u64, _: u64) -> u64 {
    autorelease(stamp(bridge::tz_system() as u64, class("NSTimeZone")))
}
unsafe extern "C" fn tz_def(_c: u64, _: u64) -> u64 {
    autorelease(stamp(bridge::tz_default() as u64, class("NSTimeZone")))
}
unsafe extern "C" fn tz_name_m(_c: u64, _: u64, name: u64) -> u64 {
    let z = bridge::tz_named(name as _);
    if z.is_null() { 0 } else { autorelease(stamp(z as u64, class("NSTimeZone"))) }
}
unsafe extern "C" fn tz_name(this: u64, _: u64) -> u64 {
    bridge::tz_name(this as _) as u64
}
unsafe extern "C" fn tz_secs(this: u64, _: u64) -> u64 {
    bridge::tz_offset(this as _) as i64 as u64
}
unsafe extern "C" fn tz_for_secs(_c: u64, _: u64, secs: i64) -> u64 {
    autorelease(stamp(bridge::tz_with_offset(secs as f64) as u64, class("NSTimeZone")))
}
unsafe extern "C" fn tz_known(_c: u64, _: u64) -> u64 {
    let items = [ns("UTC"), ns("GMT"), ns("localtime")];
    unsafe { objc::msg_send(class("NSArray"), "arrayWithObjects:count:", &[items.as_ptr() as u64, items.len() as u64]) }
}
unsafe extern "C" fn tz_no(_: u64, _: u64) -> u64 { 0 }
unsafe extern "C" fn tz_zero_d(_: u64, _: u64, _: u64) -> f64 { 0.0 }
unsafe extern "C" fn tz_equal(this: u64, _: u64, other: u64) -> u64 {
    u64::from(bridge::tz_offset(this as _) == bridge::tz_offset(other as _))
}
fn calendar() -> u64 {
    static C: OnceLock<u64> = OnceLock::new();
    *C.get_or_init(|| unsafe { objc::msg_send(class("NSCalendar"), "new", &[]) })
}
unsafe extern "C" fn cal_current(_c: u64, _: u64) -> u64 { calendar() }
unsafe extern "C" fn cal_init_ident(this: u64, _: u64, _ident: u64) -> u64 { this }
unsafe extern "C" fn cal_ident(_t: u64, _: u64) -> u64 { ns("gregorian") }
unsafe extern "C" fn cal_tz(_t: u64, _: u64) -> u64 { tz_sys(0, 0) }
unsafe extern "C" fn cal_locale(_t: u64, _: u64) -> u64 {
    objc::msg_send(class("NSLocale"), "currentLocale", &[])
}
unsafe extern "C" fn cal_set_noop(_t: u64, _: u64, _: u64) {}
unsafe extern "C" fn cal_first_weekday(_t: u64, _: u64) -> u64 { 1 }
unsafe extern "C" fn cal_comps_from_date(_t: u64, _: u64, _units: u64, date: u64) -> u64 {
    let abs = bridge::date_abs(date as _) + 978307200.0;
    let secs = abs as i64;
    let days = secs.div_euclid(86400);
    let tod = secs.rem_euclid(86400);
    let (y, m, d) = civil_from_days(days);
    let c = objc::msg_send(class("NSDateComponents"), "new", &[]);
    objc::msg_send(c, "setYear:", &[y as u64]);
    objc::msg_send(c, "setMonth:", &[m as u64]);
    objc::msg_send(c, "setDay:", &[d as u64]);
    objc::msg_send(c, "setHour:", &[(tod / 3600) as u64]);
    objc::msg_send(c, "setMinute:", &[((tod % 3600) / 60) as u64]);
    objc::msg_send(c, "setSecond:", &[(tod % 60) as u64]);
    autorelease(c)
}
unsafe extern "C" fn cal_start_of_day(_t: u64, _: u64, date: u64) -> u64 {
    let abs = bridge::date_abs(date as _) + 978307200.0;
    let day_start = ((abs as i64).div_euclid(86400) * 86400) as f64 - 978307200.0;
    autorelease(stamp(bridge::date_new(day_start) as u64, class("NSDate")))
}
unsafe extern "C" fn cal_is_today(_t: u64, _: u64, date: u64) -> u64 {
    let d1 = ((bridge::date_abs(date as _) + 978307200.0) as i64).div_euclid(86400);
    let d2 = ((bridge::date_now() + 978307200.0) as i64).div_euclid(86400);
    u64::from(d1 == d2)
}
unsafe extern "C" fn cal_is_yesterday(_t: u64, _: u64, date: u64) -> u64 {
    let d1 = ((bridge::date_abs(date as _) + 978307200.0) as i64).div_euclid(86400);
    let d2 = ((bridge::date_now() + 978307200.0) as i64).div_euclid(86400);
    u64::from(d1 + 1 == d2)
}
unsafe extern "C" fn cal_comp(_t: u64, _: u64, unit: u64, date: u64) -> u64 {
    let abs = bridge::date_abs(date as _) + 978307200.0;
    let secs = abs as i64;
    let days = secs.div_euclid(86400);
    let tod = secs.rem_euclid(86400);
    let (y, m, d) = civil_from_days(days);
    let v = match unit {
        4 => y,          // NSCalendarUnitYear
        8 => m,          // month
        16 => d,         // day
        32 => tod / 3600,
        64 => (tod % 3600) / 60,
        128 => tod % 60,
        _ => 0,
    };
    v as u64
}
fn civil_from_days(z: i64) -> (i64, i64, i64) {
    // Howard Hinnant, days since 1970-01-01.
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy as i64 - (153 * mp + 2) as i64 / 5 + 1;
    let m = if mp < 10 { mp as i64 + 3 } else { mp as i64 - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y, m, d)
}
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy as u64;
    era * 146097 + doe as i64 - 719468
}
unsafe extern "C" fn cal_from(_t: u64, _: u64, comp: u64) -> u64 {
    let g = COMPS.lock().unwrap_or_else(|e| e.into_inner());
    let c = g.get(&comp).cloned().unwrap_or(Comp { y: 2001, m: 1, d: 1, h: 0, min: 0, s: 0 });
    drop(g);
    let days = days_from_civil(c.y, c.m.max(1), c.d.max(1));
    let unix = days * 86400 + c.h * 3600 + c.min * 60 + c.s;
    autorelease(bridge::date_new(unix as f64 - 978307200.0) as u64)
}
unsafe extern "C" fn comp_init(this: u64, _: u64) -> u64 {
    COMPS.lock().unwrap_or_else(|e| e.into_inner()).insert(this, Comp { y: i64::MIN, m: i64::MIN, d: i64::MIN, h: i64::MIN, min: i64::MIN, s: i64::MIN });
    this
}
fn set_field(this: u64, f: impl FnOnce(&mut Comp)) {
    let mut g = COMPS.lock().unwrap_or_else(|e| e.into_inner());
    let e = g.entry(this).or_insert(Comp { y: i64::MIN, m: i64::MIN, d: i64::MIN, h: i64::MIN, min: i64::MIN, s: i64::MIN });
    f(e);
}
unsafe extern "C" fn comp_set(this: u64, _: u64, v: i64) { set_field(this, |c| c.y = v); }
unsafe extern "C" fn comp_set_m(this: u64, _: u64, v: i64) { set_field(this, |c| c.m = v); }
unsafe extern "C" fn comp_set_d(this: u64, _: u64, v: i64) { set_field(this, |c| c.d = v); }
unsafe extern "C" fn comp_set_h(this: u64, _: u64, v: i64) { set_field(this, |c| c.h = v); }
unsafe extern "C" fn comp_set_min(this: u64, _: u64, v: i64) { set_field(this, |c| c.min = v); }
unsafe extern "C" fn comp_set_s(this: u64, _: u64, v: i64) { set_field(this, |c| c.s = v); }
fn get_field(this: u64, f: impl FnOnce(&Comp) -> i64) -> u64 {
    COMPS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(f).unwrap_or(i64::MIN) as u64
}
unsafe extern "C" fn comp_get(this: u64, _: u64) -> u64 { get_field(this, |c| c.y) }
unsafe extern "C" fn comp_get_m(this: u64, _: u64) -> u64 { get_field(this, |c| c.m) }
unsafe extern "C" fn comp_get_d(this: u64, _: u64) -> u64 { get_field(this, |c| c.d) }
unsafe extern "C" fn comp_get_h(this: u64, _: u64) -> u64 { get_field(this, |c| c.h) }
unsafe extern "C" fn comp_get_min(this: u64, _: u64) -> u64 { get_field(this, |c| c.min) }
unsafe extern "C" fn comp_get_s(this: u64, _: u64) -> u64 { get_field(this, |c| c.s) }

unsafe extern "C" fn fmt_init(this: u64, _: u64) -> u64 {
    FORMATS.lock().unwrap_or_else(|e| e.into_inner()).insert(this, "yyyy-MM-dd HH:mm:ss".into());
    this
}
unsafe extern "C" fn fmt_set(this: u64, _: u64, fmt: u64) {
    FORMATS.lock().unwrap_or_else(|e| e.into_inner()).insert(this, text(fmt));
}
unsafe extern "C" fn fmt_get(this: u64, _: u64) -> u64 {
    ns(&FORMATS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).cloned().unwrap_or_default())
}
unsafe extern "C" fn fmt_ignore(_t: u64, _: u64, _o: u64) {}
unsafe extern "C" fn fmt_zero(_t: u64, _: u64) -> u64 { 0 }
unsafe extern "C" fn fmt_locale(_t: u64, _: u64) -> u64 { loc_current(0, 0) }
unsafe extern "C" fn fmt_tz(_t: u64, _: u64) -> u64 { tz_sys(0, 0) }
unsafe extern "C" fn fmt_cal(_t: u64, _: u64) -> u64 {
    objc::msg_send(class("NSCalendar"), "currentCalendar", &[])
}
fn fmt_for_styles(ds: u64, ts: u64) -> String {
    let d = match ds {
        0 => "",
        1 => "M/d/yy",
        2 => "MMM d, yyyy",
        3 => "MMMM d, yyyy",
        _ => "EEEE, MMMM d, yyyy",
    };
    let t = match ts {
        0 => "",
        1 => "HH:mm",
        _ => "HH:mm:ss",
    };
    match (d.is_empty(), t.is_empty()) {
        (true, true) => String::new(),
        (false, true) => d.to_string(),
        (true, false) => t.to_string(),
        (false, false) => format!("{d}, {t}"),
    }
}
unsafe extern "C" fn fmt_set_date_style(this: u64, _: u64, style: u64) {
    let mut g = FMT_STYLES.lock().unwrap_or_else(|e| e.into_inner());
    let e = g.entry(this).or_insert((0, 0));
    e.0 = style;
    let s = fmt_for_styles(e.0, e.1);
    drop(g);
    FORMATS.lock().unwrap_or_else(|e| e.into_inner()).insert(this, s);
}
unsafe extern "C" fn fmt_get_date_style(this: u64, _: u64) -> u64 {
    FMT_STYLES.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|v| v.0).unwrap_or(0)
}
unsafe extern "C" fn fmt_set_time_style(this: u64, _: u64, style: u64) {
    let mut g = FMT_STYLES.lock().unwrap_or_else(|e| e.into_inner());
    let e = g.entry(this).or_insert((0, 0));
    e.1 = style;
    let s = fmt_for_styles(e.0, e.1);
    drop(g);
    FORMATS.lock().unwrap_or_else(|e| e.into_inner()).insert(this, s);
}
unsafe extern "C" fn fmt_get_time_style(this: u64, _: u64) -> u64 {
    FMT_STYLES.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|v| v.1).unwrap_or(0)
}
unsafe extern "C" fn fmt_from_template(_c: u64, _: u64, tmpl: u64, _opts: u64, _loc: u64) -> u64 {
    tmpl
}
unsafe extern "C" fn fmt_localized_str(_c: u64, _: u64, date: u64, ds: u64, ts: u64) -> u64 {
    let abs = if date != 0 { bridge::date_abs(date as _) } else { 0.0 };
    ns(&format_date(&fmt_for_styles(ds, ts), abs))
}
fn format_date(fmt: &str, abs: f64) -> String {
    let unix = (abs + 978307200.0) as i64;
    let days = unix.div_euclid(86400);
    let tod = unix.rem_euclid(86400);
    let (y, m, d) = civil_from_days(days);
    let h = tod / 3600;
    let min = (tod % 3600) / 60;
    let s = tod % 60;
    let mut out = String::new();
    let b = fmt.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let rest = &fmt[i..];
        if rest.starts_with("yyyy") { out.push_str(&format!("{y:04}")); i += 4; }
        else if rest.starts_with("yy") { out.push_str(&format!("{:02}", y % 100)); i += 2; }
        else if rest.starts_with("MM") { out.push_str(&format!("{m:02}")); i += 2; }
        else if rest.starts_with('M') { out.push_str(&m.to_string()); i += 1; }
        else if rest.starts_with("dd") { out.push_str(&format!("{d:02}")); i += 2; }
        else if rest.starts_with('d') { out.push_str(&d.to_string()); i += 1; }
        else if rest.starts_with("HH") { out.push_str(&format!("{h:02}")); i += 2; }
        else if rest.starts_with('H') { out.push_str(&h.to_string()); i += 1; }
        else if rest.starts_with("mm") { out.push_str(&format!("{min:02}")); i += 2; }
        else if rest.starts_with("ss") { out.push_str(&format!("{s:02}")); i += 2; }
        else { out.push(b[i] as char); i += 1; }
    }
    out
}
unsafe extern "C" fn fmt_string(this: u64, _: u64, date: u64) -> u64 {
    let fmt = FORMATS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).cloned().unwrap_or_else(|| "yyyy-MM-dd HH:mm:ss".into());
    ns(&format_date(&fmt, bridge::date_abs(date as _)))
}
unsafe extern "C" fn fmt_date(this: u64, _: u64, s: u64) -> u64 {
    let fmt = FORMATS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).cloned().unwrap_or_default();
    let text = text(s);
    // Accept the same pattern by extracting digits in order.
    let digits: String = text.chars().filter(|c| c.is_ascii_digit()).collect();
    let mut y = 2001i64;
    let mut m = 1i64;
    let mut d = 1i64;
    let mut h = 0i64;
    let mut min = 0i64;
    let mut sec = 0i64;
    let mut p = 0;
    let take = |n: usize, p: &mut usize| -> i64 {
        if *p + n > digits.len() { return 0; }
        let v = digits[*p..*p + n].parse().unwrap_or(0);
        *p += n;
        v
    };
    let b = fmt.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let rest = &fmt[i..];
        if rest.starts_with("yyyy") { y = take(4, &mut p); i += 4; }
        else if rest.starts_with("MM") { m = take(2, &mut p); i += 2; }
        else if rest.starts_with("dd") { d = take(2, &mut p); i += 2; }
        else if rest.starts_with("HH") { h = take(2, &mut p); i += 2; }
        else if rest.starts_with("mm") { min = take(2, &mut p); i += 2; }
        else if rest.starts_with("ss") { sec = take(2, &mut p); i += 2; }
        else { i += 1; }
    }
    let _ = b;
    let days = days_from_civil(y, m.max(1), d.max(1));
    let unix = days * 86400 + h * 3600 + min * 60 + sec;
    autorelease(bridge::date_new(unix as f64 - 978307200.0) as u64)
}

#[repr(u8)]
#[derive(Clone, Copy, PartialEq, Eq)]
enum SetKind {
    Alpha, Digit, White, WhiteNl, Letter, Lower, Upper, Punct, Newline, Control, Illegal, Symbol,
    UrlQuery, UrlHost, UrlPath, UrlUser, UrlPass, UrlFrag, Custom,
}
#[derive(Clone)]
struct CSet {
    kind: SetKind,
    inv: bool,
    chars: Vec<char>,
    excluded: Vec<char>,
    ranges: Vec<(u32, u32)>,
    extra: Vec<CSet>,
}
impl CSet {
    fn of(kind: SetKind) -> Self {
        Self { kind, inv: false, chars: Vec::new(), excluded: Vec::new(), ranges: Vec::new(), extra: Vec::new() }
    }
    fn contains(&self, ch: u32) -> bool {
        let c = char::from_u32(ch).unwrap_or('\u{0}');
        let base = match self.kind {
            SetKind::Alpha => c.is_alphanumeric(),
            SetKind::Digit => c.is_ascii_digit() || c.is_numeric(),
            SetKind::White => c == ' ' || c == '\t' || c == '\u{00A0}',
            SetKind::WhiteNl => c.is_whitespace(),
            SetKind::Letter => c.is_alphabetic(),
            SetKind::Lower => c.is_lowercase(),
            SetKind::Upper => c.is_uppercase(),
            SetKind::Punct => c.is_ascii_punctuation(),
            SetKind::Newline => matches!(c, '\n' | '\r' | '\u{000B}' | '\u{000C}' | '\u{0085}' | '\u{2028}' | '\u{2029}'),
            SetKind::Control => c.is_control(),
            SetKind::Illegal => char::from_u32(ch).is_none() || (0xFDD0..=0xFDEF).contains(&ch) || (ch & 0xFFFE) == 0xFFFE,
            SetKind::Symbol => matches!(c, '$' | '+' | '<' | '=' | '>' | '^' | '`' | '|' | '~') || (!c.is_alphanumeric() && !c.is_whitespace() && !c.is_control() && !c.is_ascii_punctuation()),
            SetKind::UrlQuery | SetKind::UrlFrag => c.is_ascii_alphanumeric() || "-._~!$&'()*+,;=:@/?".contains(c),
            SetKind::UrlHost => c.is_ascii_alphanumeric() || "-._~!$&'()*+,;=:[]".contains(c),
            SetKind::UrlPath => c.is_ascii_alphanumeric() || "-._~!$&'()*+,;=:@/".contains(c),
            SetKind::UrlUser | SetKind::UrlPass => c.is_ascii_alphanumeric() || "-._~!$&'()*+,;=".contains(c),
            SetKind::Custom => false,
        };
        let hit = !self.excluded.contains(&c)
            && (base
                || self.chars.contains(&c)
                || self.ranges.iter().any(|&(lo, hi)| ch >= lo && ch < hi)
                || self.extra.iter().any(|s| s.contains(ch)));
        if self.inv { !hit } else { hit }
    }
}
static SETS: LazyLock<Mutex<HashMap<u64, CSet>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
fn immortal_set(kind: SetKind) -> u64 {
    static CACHE: Mutex<Vec<(u8, u64)>> = Mutex::new(Vec::new());
    let k = kind as u8;
    let mut g = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, p)) = g.iter().find(|(kk, _)| *kk == k) {
        return *p;
    }
    let obj = unsafe { objc::msg_send(class("NSCharacterSet"), "new", &[]) };
    SETS.lock().unwrap_or_else(|e| e.into_inner()).insert(obj, CSet::of(kind));
    g.push((k, obj));
    obj
}
fn reg_charset() {
    let _ = Class::new("NSCharacterSet", "NSObject")
        .meta("alphanumericCharacterSet", set_alpha as *const (), "@@:")
        .meta("decimalDigitCharacterSet", set_digit as *const (), "@@:")
        .meta("whitespaceCharacterSet", set_white as *const (), "@@:")
        .meta("whitespaceAndNewlineCharacterSet", set_wn as *const (), "@@:")
        .meta("letterCharacterSet", set_letter as *const (), "@@:")
        .meta("lowercaseLetterCharacterSet", set_lower as *const (), "@@:")
        .meta("uppercaseLetterCharacterSet", set_upper as *const (), "@@:")
        .meta("capitalizedLetterCharacterSet", set_upper as *const (), "@@:")
        .meta("punctuationCharacterSet", set_punct as *const (), "@@:")
        .meta("newlineCharacterSet", set_nl as *const (), "@@:")
        .meta("controlCharacterSet", set_ctrl as *const (), "@@:")
        .meta("illegalCharacterSet", set_illegal as *const (), "@@:")
        .meta("symbolCharacterSet", set_symbol as *const (), "@@:")
        .meta("nonBaseCharacterSet", set_empty as *const (), "@@:")
        .meta("decomposableCharacterSet", set_empty as *const (), "@@:")
        .meta("URLQueryAllowedCharacterSet", set_url_query as *const (), "@@:")
        .meta("URLHostAllowedCharacterSet", set_url_host as *const (), "@@:")
        .meta("URLPathAllowedCharacterSet", set_url_path as *const (), "@@:")
        .meta("URLUserAllowedCharacterSet", set_url_user as *const (), "@@:")
        .meta("URLPasswordAllowedCharacterSet", set_url_pass as *const (), "@@:")
        .meta("URLFragmentAllowedCharacterSet", set_url_frag as *const (), "@@:")
        .meta("characterSetWithCharactersInString:", set_from as *const (), "@@:@")
        .meta("characterSetWithRange:", set_range as *const (), "@@:{_NSRange=QQ}")
        .inst("characterIsMember:", set_member as *const (), "B@:S")
        .inst("invertedSet", set_inv as *const (), "@@:")
        .inst("longCharacterIsMember:", set_member as *const (), "B@:I")
        .inst("copy", set_copy as *const (), "@@:")
        .inst("copyWithZone:", set_copy_z as *const (), "@@:^v")
        .inst("mutableCopy", set_mut_copy as *const (), "@@:")
        .inst("mutableCopyWithZone:", set_mut_copy_z as *const (), "@@:^v");
    let _ = Class::new("NSMutableCharacterSet", "NSCharacterSet")
        .meta("characterSetWithCharactersInString:", mset_from as *const (), "@@:@")
        .meta("characterSetWithRange:", mset_range as *const (), "@@:{_NSRange=QQ}")
        .inst("addCharactersInString:", mset_add_str as *const (), "v@:@")
        .inst("removeCharactersInString:", mset_rem_str as *const (), "v@:@")
        .inst("addCharactersInRange:", mset_add_range as *const (), "v@:{_NSRange=QQ}")
        .inst("formUnionWithCharacterSet:", mset_union as *const (), "v@:@")
        .inst("invert", mset_invert as *const (), "v@:");
}
unsafe extern "C" fn set_alpha(_c: u64, _: u64) -> u64 { immortal_set(SetKind::Alpha) }
unsafe extern "C" fn set_digit(_c: u64, _: u64) -> u64 { immortal_set(SetKind::Digit) }
unsafe extern "C" fn set_white(_c: u64, _: u64) -> u64 { immortal_set(SetKind::White) }
unsafe extern "C" fn set_wn(_c: u64, _: u64) -> u64 { immortal_set(SetKind::WhiteNl) }
unsafe extern "C" fn set_letter(_c: u64, _: u64) -> u64 { immortal_set(SetKind::Letter) }
unsafe extern "C" fn set_lower(_c: u64, _: u64) -> u64 { immortal_set(SetKind::Lower) }
unsafe extern "C" fn set_upper(_c: u64, _: u64) -> u64 { immortal_set(SetKind::Upper) }
unsafe extern "C" fn set_punct(_c: u64, _: u64) -> u64 { immortal_set(SetKind::Punct) }
unsafe extern "C" fn set_nl(_c: u64, _: u64) -> u64 { immortal_set(SetKind::Newline) }
unsafe extern "C" fn set_ctrl(_c: u64, _: u64) -> u64 { immortal_set(SetKind::Control) }
unsafe extern "C" fn set_illegal(_c: u64, _: u64) -> u64 { immortal_set(SetKind::Illegal) }
unsafe extern "C" fn set_symbol(_c: u64, _: u64) -> u64 { immortal_set(SetKind::Symbol) }
unsafe extern "C" fn set_empty(_c: u64, _: u64) -> u64 { immortal_set(SetKind::Custom) }
unsafe extern "C" fn set_url_query(_c: u64, _: u64) -> u64 { immortal_set(SetKind::UrlQuery) }
unsafe extern "C" fn set_url_host(_c: u64, _: u64) -> u64 { immortal_set(SetKind::UrlHost) }
unsafe extern "C" fn set_url_path(_c: u64, _: u64) -> u64 { immortal_set(SetKind::UrlPath) }
unsafe extern "C" fn set_url_user(_c: u64, _: u64) -> u64 { immortal_set(SetKind::UrlUser) }
unsafe extern "C" fn set_url_pass(_c: u64, _: u64) -> u64 { immortal_set(SetKind::UrlPass) }
unsafe extern "C" fn set_url_frag(_c: u64, _: u64) -> u64 { immortal_set(SetKind::UrlFrag) }
unsafe extern "C" fn set_from(cls: u64, _: u64, s: u64) -> u64 {
    let target_cls = if cls != 0 { cls } else { class("NSCharacterSet") };
    let obj = objc::msg_send(target_cls, "new", &[]);
    let mut cs = CSet::of(SetKind::Custom);
    cs.chars = text(s).chars().collect();
    SETS.lock().unwrap_or_else(|e| e.into_inner()).insert(obj, cs);
    autorelease(obj)
}
unsafe extern "C" fn set_range(cls: u64, _: u64, r: NSRange) -> u64 {
    let target_cls = if cls != 0 { cls } else { class("NSCharacterSet") };
    let obj = objc::msg_send(target_cls, "new", &[]);
    let mut cs = CSet::of(SetKind::Custom);
    cs.ranges.push((r.location as u32, r.location.saturating_add(r.length) as u32));
    SETS.lock().unwrap_or_else(|e| e.into_inner()).insert(obj, cs);
    autorelease(obj)
}
unsafe extern "C" fn mset_from(_c: u64, _: u64, s: u64) -> u64 { set_from(class("NSMutableCharacterSet"), 0, s) }
unsafe extern "C" fn mset_range(_c: u64, _: u64, r: NSRange) -> u64 { set_range(class("NSMutableCharacterSet"), 0, r) }
unsafe extern "C" fn mset_add_str(this: u64, _: u64, s: u64) {
    let chars: Vec<char> = text(s).chars().collect();
    let mut g = SETS.lock().unwrap_or_else(|e| e.into_inner());
    let cs = g.entry(this).or_insert_with(|| CSet::of(SetKind::Custom));
    cs.excluded.retain(|c| !chars.contains(c));
    cs.chars.extend(chars);
}
unsafe extern "C" fn mset_rem_str(this: u64, _: u64, s: u64) {
    let rm: Vec<char> = text(s).chars().collect();
    let mut g = SETS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(cs) = g.get_mut(&this) {
        cs.chars.retain(|c| !rm.contains(c));
        for c in rm {
            if !cs.excluded.contains(&c) {
                cs.excluded.push(c);
            }
        }
    }
}
unsafe extern "C" fn mset_add_range(this: u64, _: u64, r: NSRange) {
    let mut g = SETS.lock().unwrap_or_else(|e| e.into_inner());
    g.entry(this).or_insert_with(|| CSet::of(SetKind::Custom)).ranges.push((r.location as u32, r.location.saturating_add(r.length) as u32));
}
unsafe extern "C" fn mset_union(this: u64, _: u64, other: u64) {
    let mut g = SETS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(o) = g.get(&other).cloned() {
        g.entry(this).or_insert_with(|| CSet::of(SetKind::Custom)).extra.push(o);
    }
}
unsafe extern "C" fn mset_invert(this: u64, _: u64) {
    let mut g = SETS.lock().unwrap_or_else(|e| e.into_inner());
    let e = g.entry(this).or_insert_with(|| CSet::of(SetKind::Custom));
    e.inv = !e.inv;
}
pub fn char_in_set(set: u64, ch: u32) -> bool {
    let g = SETS.lock().unwrap_or_else(|e| e.into_inner());
    let Some(s) = g.get(&set) else { return false };
    s.contains(ch)
}
unsafe extern "C" fn set_member(this: u64, _: u64, ch: u64) -> u64 {
    yes(char_in_set(this, ch as u32))
}
unsafe extern "C" fn set_copy(this: u64, _: u64) -> u64 {
    let src = SETS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).cloned();
    let obj = objc::msg_send(class("NSCharacterSet"), "new", &[]);
    if let Some(s) = src { SETS.lock().unwrap_or_else(|e| e.into_inner()).insert(obj, s); }
    obj
}
unsafe extern "C" fn set_copy_z(this: u64, _: u64, _z: u64) -> u64 { set_copy(this, 0) }
unsafe extern "C" fn set_mut_copy(this: u64, _: u64) -> u64 {
    let src = SETS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).cloned();
    let obj = objc::msg_send(class("NSMutableCharacterSet"), "new", &[]);
    if let Some(s) = src { SETS.lock().unwrap_or_else(|e| e.into_inner()).insert(obj, s); }
    obj
}
unsafe extern "C" fn set_mut_copy_z(this: u64, _: u64, _z: u64) -> u64 { set_mut_copy(this, 0) }
unsafe extern "C" fn set_inv(this: u64, _: u64) -> u64 {
    let src = SETS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).cloned();
    let obj = objc::msg_send(class("NSCharacterSet"), "new", &[]);
    if let Some(mut s) = src {
        s.inv = !s.inv;
        SETS.lock().unwrap_or_else(|e| e.into_inner()).insert(obj, s);
    }
    autorelease(obj)
}

struct Scan { text: String, loc: usize, skip: u64 }
static SCANS: LazyLock<Mutex<HashMap<u64, Scan>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
fn reg_scan() {
    let _ = Class::new("NSScanner", "NSObject")
        .meta("scannerWithString:", scan_new as *const (), "@@:@")
        .inst("initWithString:", scan_init as *const (), "@@:@")
        .inst("string", scan_string as *const (), "@@:")
        .inst("scanLocation", scan_loc as *const (), "Q@:")
        .inst("setScanLocation:", scan_set_loc as *const (), "v@:Q")
        .inst("isAtEnd", scan_end as *const (), "B@:")
        .inst("setCharactersToBeSkipped:", scan_skip as *const (), "v@:@")
        .inst("scanInt:", scan_int as *const (), "B@:^i")
        .inst("scanInteger:", scan_int as *const (), "B@:^q")
        .inst("scanLongLong:", scan_int as *const (), "B@:^q")
        .inst("scanDouble:", scan_double as *const (), "B@:^d")
        .inst("scanFloat:", scan_double as *const (), "B@:^f")
        .inst("scanString:intoString:", scan_str as *const (), "B@:@@")
        .inst("scanUpToString:intoString:", scan_upto as *const (), "B@:@@")
        .inst("scanCharactersFromSet:intoString:", scan_set as *const (), "B@:@@");
}
fn skip_ws(s: &mut Scan) {
    let b = s.text.as_bytes();
    while s.loc < b.len() && b[s.loc].is_ascii_whitespace() {
        s.loc += 1;
    }
}
unsafe extern "C" fn scan_new(_c: u64, _: u64, s: u64) -> u64 {
    let obj = objc::msg_send(class("NSScanner"), "new", &[]);
    SCANS.lock().unwrap_or_else(|e| e.into_inner()).insert(obj, Scan { text: text(s), loc: 0, skip: 0 });
    autorelease(obj)
}
unsafe extern "C" fn scan_init(this: u64, _: u64, s: u64) -> u64 {
    SCANS.lock().unwrap_or_else(|e| e.into_inner()).insert(this, Scan { text: text(s), loc: 0, skip: 0 });
    this
}
unsafe extern "C" fn scan_string(this: u64, _: u64) -> u64 {
    ns(&SCANS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|s| s.text.clone()).unwrap_or_default())
}
unsafe extern "C" fn scan_loc(this: u64, _: u64) -> u64 {
    SCANS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|s| s.loc as u64).unwrap_or(0)
}
unsafe extern "C" fn scan_set_loc(this: u64, _: u64, loc: u64) {
    if let Some(s) = SCANS.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&this) {
        s.loc = (loc as usize).min(s.text.len());
    }
}
unsafe extern "C" fn scan_end(this: u64, _: u64) -> u64 {
    let mut g = SCANS.lock().unwrap_or_else(|e| e.into_inner());
    let Some(s) = g.get_mut(&this) else { return 1 };
    skip_ws(s);
    yes(s.loc >= s.text.len())
}
unsafe extern "C" fn scan_skip(this: u64, _: u64, set: u64) {
    if let Some(s) = SCANS.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&this) {
        s.skip = set;
    }
}
unsafe extern "C" fn scan_int(this: u64, _: u64, out: *mut i64) -> u64 {
    let mut g = SCANS.lock().unwrap_or_else(|e| e.into_inner());
    let Some(s) = g.get_mut(&this) else { return 0 };
    skip_ws(s);
    let rest = &s.text[s.loc..];
    let end = rest.find(|c: char| !(c.is_ascii_digit() || c == '-' || c == '+')).unwrap_or(rest.len());
    if end == 0 { return 0; }
    let v: i64 = rest[..end].parse().unwrap_or(0);
    s.loc += end;
    if !out.is_null() { *out = v; }
    1
}
unsafe extern "C" fn scan_double(this: u64, _: u64, out: *mut f64) -> u64 {
    let mut g = SCANS.lock().unwrap_or_else(|e| e.into_inner());
    let Some(s) = g.get_mut(&this) else { return 0 };
    skip_ws(s);
    let rest = &s.text[s.loc..];
    let end = rest.find(|c: char| !(c.is_ascii_digit() || matches!(c, '-' | '+' | '.' | 'e' | 'E'))).unwrap_or(rest.len());
    if end == 0 { return 0; }
    let v: f64 = rest[..end].parse().unwrap_or(0.0);
    s.loc += end;
    if !out.is_null() { *out = v; }
    1
}
unsafe extern "C" fn scan_str(this: u64, _: u64, needle: u64, into: *mut u64) -> u64 {
    let want = text(needle);
    let mut g = SCANS.lock().unwrap_or_else(|e| e.into_inner());
    let Some(s) = g.get_mut(&this) else { return 0 };
    skip_ws(s);
    if s.text[s.loc..].starts_with(&want) {
        s.loc += want.len();
        if !into.is_null() { *into = ns(&want); }
        1
    } else { 0 }
}
unsafe extern "C" fn scan_upto(this: u64, _: u64, needle: u64, into: *mut u64) -> u64 {
    let want = text(needle);
    let mut g = SCANS.lock().unwrap_or_else(|e| e.into_inner());
    let Some(s) = g.get_mut(&this) else { return 0 };
    if let Some(i) = s.text[s.loc..].find(&want) {
        let part = s.text[s.loc..s.loc + i].to_string();
        s.loc += i;
        if !into.is_null() { *into = ns(&part); }
        1
    } else { 0 }
}
unsafe extern "C" fn scan_set(this: u64, _: u64, set: u64, into: *mut u64) -> u64 {
    let mut g = SCANS.lock().unwrap_or_else(|e| e.into_inner());
    let Some(s) = g.get_mut(&this) else { return 0 };
    let start = s.loc;
    let chars: Vec<char> = s.text[s.loc..].chars().collect();
    let mut n = 0usize;
    for c in &chars {
        if !char_in_set(set, *c as u32) { break; }
        n += c.len_utf8();
    }
    if n == 0 { return 0; }
    let part = s.text[start..start + n].to_string();
    s.loc = start + n;
    if !into.is_null() { *into = ns(&part); }
    1
}

fn reg_regex() {
    let _ = Class::new("NSTextCheckingResult", "NSObject")
        .inst("range", re_range as *const (), "{_NSRange=QQ}@:")
        .inst("rangeAtIndex:", re_range_at as *const (), "{_NSRange=QQ}@:Q")
        .inst("numberOfRanges", re_nranges as *const (), "Q@:");
    let _ = Class::new("NSRegularExpression", "NSObject")
        .meta("regularExpressionWithPattern:options:error:", re_make as *const (), "@@:@Q^@")
        .meta("escapedPatternForString:", re_escape as *const (), "@@:@")
        .inst("initWithPattern:options:error:", re_init as *const (), "@@:@Q^@")
        .inst("pattern", re_pat as *const (), "@@:")
        .inst("options", re_opts as *const (), "Q@:")
        .inst("numberOfCaptureGroups", re_ncaptures as *const (), "Q@:")
        .inst("numberOfMatchesInString:options:range:", re_count as *const (), "Q@:@Q{_NSRange=QQ}")
        .inst("matchesInString:options:range:", re_matches as *const (), "@@:@Q{_NSRange=QQ}")
        .inst("firstMatchInString:options:range:", re_first as *const (), "@@:@Q{_NSRange=QQ}")
        .inst("rangeOfFirstMatchInString:options:range:", re_first_range as *const (), "{_NSRange=QQ}@:@Q{_NSRange=QQ}")
        .inst("stringByReplacingMatchesInString:options:range:withTemplate:", re_replace as *const (), "@@:@Q{_NSRange=QQ}@");
}
struct Re { pattern: String, options: u64 }
static RES: LazyLock<Mutex<HashMap<u64, Re>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
static RANGES: LazyLock<Mutex<HashMap<u64, Vec<NSRange>>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

struct Pcre2Api {
    compile: unsafe extern "C" fn(*const u8, usize, u32, *mut i32, *mut usize, *mut u8) -> *mut u8,
    code_free: unsafe extern "C" fn(*mut u8),
    match_data_create: unsafe extern "C" fn(*const u8, *mut u8) -> *mut u8,
    match_data_free: unsafe extern "C" fn(*mut u8),
    do_match: unsafe extern "C" fn(*const u8, *const u8, usize, usize, u32, *mut u8, *mut u8) -> i32,
    get_ovector: unsafe extern "C" fn(*const u8) -> *const usize,
}
unsafe impl Send for Pcre2Api {}
unsafe impl Sync for Pcre2Api {}

fn pcre2() -> Option<&'static Pcre2Api> {
    static API: LazyLock<Option<Pcre2Api>> = LazyLock::new(|| unsafe {
        let h = dlopen(c"libpcre2-8.so.0".as_ptr(), 2);
        if h.is_null() {
            return None;
        }
        let s = |n: &std::ffi::CStr| dlsym(h, n.as_ptr());
        let compile = s(c"pcre2_compile_8");
        let code_free = s(c"pcre2_code_free_8");
        let match_data_create = s(c"pcre2_match_data_create_from_pattern_8");
        let match_data_free = s(c"pcre2_match_data_free_8");
        let do_match = s(c"pcre2_match_8");
        let get_ovector = s(c"pcre2_get_ovector_pointer_8");
        if compile.is_null() || code_free.is_null() || match_data_create.is_null() || match_data_free.is_null() || do_match.is_null() || get_ovector.is_null() {
            return None;
        }
        Some(Pcre2Api {
            compile: std::mem::transmute(compile),
            code_free: std::mem::transmute(code_free),
            match_data_create: std::mem::transmute(match_data_create),
            match_data_free: std::mem::transmute(match_data_free),
            do_match: std::mem::transmute(do_match),
            get_ovector: std::mem::transmute(get_ovector),
        })
    });
    API.as_ref()
}

extern "C" {
    fn dlopen(path: *const i8, mode: i32) -> *mut u8;
    fn dlsym(handle: *mut u8, sym: *const i8) -> *mut u8;
    fn regcomp(preg: *mut u8, pattern: *const i8, cflags: i32) -> i32;
    fn regexec(preg: *const u8, s: *const i8, nmatch: usize, matches: *mut RegMatch, eflags: i32) -> i32;
    fn regfree(preg: *mut u8);
}
#[repr(C)]
struct RegMatch { so: i64, eo: i64 }
const REG_EXTENDED: i32 = 1;
const REG_ICASE: i32 = 2;

fn ns_opts_to_pcre2(opts: u64) -> u32 {
    let mut f = 0x0008_0000u32; // PCRE2_UTF
    if opts & (1 << 0) != 0 { f |= 0x0000_0008; } // CASELESS
    if opts & (1 << 1) != 0 { f |= 0x0000_0080; } // EXTENDED
    if opts & (1 << 2) != 0 { f |= 0x0000_0020; } // LITERAL? handled via DOTALL/MULTILINE
    if opts & (1 << 3) != 0 { f |= 0x0000_0020; } // DOTALL
    if opts & (1 << 4) != 0 { f |= 0x0000_0400; } // MULTILINE
    f
}

fn regex_compile_ok(pat: &str, opts: u64) -> bool {
    if let Some(api) = pcre2() {
        let mut errc = 0i32;
        let mut erroff = 0usize;
        let code = unsafe { (api.compile)(pat.as_ptr(), pat.len(), ns_opts_to_pcre2(opts), &mut errc, &mut erroff, std::ptr::null_mut()) };
        if !code.is_null() {
            unsafe { (api.code_free)(code) };
            return true;
        }
        return false;
    }
    let Ok(cpat) = std::ffi::CString::new(pat) else { return false };
    unsafe {
        let mut re = vec![0u8; 256];
        let ok = regcomp(re.as_mut_ptr(), cpat.as_ptr(), REG_EXTENDED) == 0;
        if ok { regfree(re.as_mut_ptr()); }
        ok
    }
}

fn regex_find_all(pat: &str, opts: u64, text: &str) -> Vec<Vec<NSRange>> {
    let mut out = Vec::new();
    if let Some(api) = pcre2() {
        let mut errc = 0i32;
        let mut erroff = 0usize;
        let code = unsafe { (api.compile)(pat.as_ptr(), pat.len(), ns_opts_to_pcre2(opts), &mut errc, &mut erroff, std::ptr::null_mut()) };
        if code.is_null() {
            return out;
        }
        let md = unsafe { (api.match_data_create)(code, std::ptr::null_mut()) };
        let bytes = text.as_bytes();
        let mut offset = 0usize;
        while offset <= bytes.len() {
            let rc = unsafe { (api.do_match)(code, bytes.as_ptr(), bytes.len(), offset, 0, md, std::ptr::null_mut()) };
            if rc <= 0 {
                break;
            }
            let ov = unsafe { (api.get_ovector)(md) };
            let mut groups = Vec::with_capacity(rc as usize);
            let mut main_a = 0usize;
            let mut main_b = 0usize;
            for i in 0..(rc as usize) {
                let a = unsafe { *ov.add(2 * i) };
                let b = unsafe { *ov.add(2 * i + 1) };
                if i == 0 { main_a = a; main_b = b; }
                if a == usize::MAX || b == usize::MAX || b < a {
                    groups.push(NSRange::not_found());
                } else {
                    groups.push(NSRange::new(a as u64, (b - a) as u64));
                }
            }
            out.push(groups);
            offset = if main_b == main_a { main_b + 1 } else { main_b };
            if offset > bytes.len() { break; }
        }
        unsafe {
            (api.match_data_free)(md);
            (api.code_free)(code);
        }
        return out;
    }
    let cpat = std::ffi::CString::new(pat).unwrap_or_else(|_| std::ffi::CString::new("").unwrap());
    let ctext = std::ffi::CString::new(text).unwrap_or_else(|_| std::ffi::CString::new("").unwrap());
    unsafe {
        let mut re = vec![0u8; 256];
        let flags = REG_EXTENDED | if opts & 1 != 0 { REG_ICASE } else { 0 };
        if regcomp(re.as_mut_ptr(), cpat.as_ptr(), flags) != 0 {
            return out;
        }
        let bytes = ctext.as_bytes();
        let mut offset = 0usize;
        while offset <= bytes.len() {
            let mut m = RegMatch { so: 0, eo: 0 };
            let rc = regexec(re.as_ptr(), ctext.as_ptr().add(offset), 1, &mut m, 0);
            if rc != 0 || m.so < 0 { break; }
            let a = offset + m.so as usize;
            let b = offset + m.eo as usize;
            out.push(vec![NSRange::new(a as u64, (b - a) as u64)]);
            offset = if b == a { b + 1 } else { b };
            if offset >= bytes.len() { break; }
        }
        regfree(re.as_mut_ptr());
    }
    out
}

unsafe extern "C" fn re_init(this: u64, _: u64, pat: u64, opt: u64, err: *mut u64) -> u64 {
    let p = text(pat);
    if !regex_compile_ok(&p, opt) {
        write_ns_error(err, bridge::err_cocoa() as u64, 2048, "invalid regular expression pattern");
        return 0;
    }
    RES.lock().unwrap_or_else(|e| e.into_inner()).insert(this, Re { pattern: p, options: opt });
    this
}
unsafe extern "C" fn re_make(_c: u64, _: u64, pat: u64, opt: u64, err: *mut u64) -> u64 {
    let obj = objc::msg_send(class("NSRegularExpression"), "alloc", &[]);
    let init = re_init(obj, 0, pat, opt, err);
    if init == 0 { 0 } else { autorelease(init) }
}
unsafe extern "C" fn re_escape(_c: u64, _: u64, s: u64) -> u64 {
    let src = text(s);
    let mut out = String::with_capacity(src.len() * 2);
    for ch in src.chars() {
        if "\\*+?[](){}^$.|#".contains(ch) {
            out.push('\\');
        }
        out.push(ch);
    }
    ns(&out)
}
unsafe extern "C" fn re_pat(this: u64, _: u64) -> u64 {
    ns(&RES.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|r| r.pattern.clone()).unwrap_or_default())
}
unsafe extern "C" fn re_opts(this: u64, _: u64) -> u64 {
    RES.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|r| r.options).unwrap_or(0)
}
unsafe extern "C" fn re_ncaptures(this: u64, _: u64) -> u64 {
    let pat = RES.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|r| r.pattern.clone()).unwrap_or_default();
    pat.chars().filter(|&c| c == '(').count() as u64
}
fn matches_of(this: u64, s: u64) -> Vec<Vec<NSRange>> {
    let (pat, opts) = RES.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|r| (r.pattern.clone(), r.options)).unwrap_or_default();
    regex_find_all(&pat, opts, &text(s))
}
unsafe extern "C" fn re_count(this: u64, _: u64, s: u64, _o: u64, _loc: u64, _len: u64) -> u64 {
    matches_of(this, s).len() as u64
}
fn result_obj(ranges: Vec<NSRange>) -> u64 {
    let obj = unsafe { objc::msg_send(class("NSTextCheckingResult"), "new", &[]) };
    RANGES.lock().unwrap_or_else(|e| e.into_inner()).insert(obj, ranges);
    obj
}
unsafe extern "C" fn re_matches(this: u64, _: u64, s: u64, _o: u64, _loc: u64, _len: u64) -> u64 {
    let hits = matches_of(this, s);
    let mut objs = Vec::new();
    for groups in hits {
        objs.push(result_obj(groups) as bridge::Obj);
    }
    let arr = bridge::arr_new(&objs, false);
    autorelease(arr as u64)
}
unsafe extern "C" fn re_first(this: u64, _: u64, s: u64, _o: u64, _loc: u64, _len: u64) -> u64 {
    let hits = matches_of(this, s);
    if hits.is_empty() { 0 } else { autorelease(result_obj(hits[0].clone())) }
}
unsafe extern "C" fn re_first_range(this: u64, _: u64, s: u64, _o: u64, _loc: u64, _len: u64) -> NSRange {
    let hits = matches_of(this, s);
    hits.first().and_then(|g| g.first().copied()).unwrap_or_else(NSRange::not_found)
}
unsafe extern "C" fn re_replace(this: u64, _: u64, s: u64, _o: u64, _loc: u64, _len: u64, tmpl: u64) -> u64 {
    let (pat, opts) = RES.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|r| (r.pattern.clone(), r.options)).unwrap_or_default();
    let src = text(s);
    let repl = text(tmpl);
    let mut out = String::new();
    let mut at = 0usize;
    for groups in regex_find_all(&pat, opts, &src) {
        if let Some(r) = groups.first() {
            let a = r.location as usize;
            let b = (r.location + r.length) as usize;
            if a >= at && b <= src.len() {
                out.push_str(&src[at..a]);
                out.push_str(&repl);
                at = b;
            }
        }
    }
    out.push_str(&src[at..]);
    ns(&out)
}
unsafe extern "C" fn re_range(this: u64, _: u64) -> NSRange {
    RANGES.lock().unwrap_or_else(|e| e.into_inner()).get(&this).and_then(|v| v.first().copied()).unwrap_or_else(NSRange::not_found)
}
unsafe extern "C" fn re_range_at(this: u64, _: u64, i: u64) -> NSRange {
    RANGES.lock().unwrap_or_else(|e| e.into_inner()).get(&this).and_then(|v| v.get(i as usize).copied()).unwrap_or_else(NSRange::not_found)
}
unsafe extern "C" fn re_nranges(this: u64, _: u64) -> u64 {
    RANGES.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|v| v.len() as u64).unwrap_or(0)
}

#[derive(Clone)]
enum Pred { True, False, Eq(String, String), Contains(String, String), Prefix(String, String), Block(u64) }
static PREDS: LazyLock<Mutex<HashMap<u64, Pred>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
fn reg_pred() {
    let _ = Class::new("NSPredicate", "NSObject")
        .meta("predicateWithFormat:", pred_fmt as *const (), "@@:@")
        .meta("predicateWithValue:", pred_val as *const (), "@@:B")
        .meta("predicateWithBlock:", pred_block as *const (), "@@:@?")
        .inst("evaluateWithObject:", pred_eval as *const (), "B@:@")
        .inst("evaluateWithObject:substitutionVariables:", pred_eval_vars as *const (), "B@:@@")
        .inst("predicateFormat", pred_desc as *const (), "@@:");
}
unsafe extern "C" fn pred_val(_c: u64, _: u64, v: u64) -> u64 {
    let obj = objc::msg_send(class("NSPredicate"), "new", &[]);
    PREDS.lock().unwrap_or_else(|e| e.into_inner()).insert(obj, if v != 0 { Pred::True } else { Pred::False });
    autorelease(obj)
}
unsafe extern "C" fn pred_block(_c: u64, _: u64, block: u64) -> u64 {
    let obj = objc::msg_send(class("NSPredicate"), "new", &[]);
    let copied = if block != 0 {
        let c = objc::msg_send(block, "copy", &[]);
        if c != 0 { c } else { block }
    } else { 0 };
    PREDS.lock().unwrap_or_else(|e| e.into_inner()).insert(obj, if copied != 0 { Pred::Block(copied) } else { Pred::False });
    autorelease(obj)
}
unsafe extern "C" fn pred_fmt(_c: u64, _: u64, fmt: u64, mut ap: ...) -> u64 {
    let raw = text(fmt);
    let subst = if raw.contains("%@") {
        let obj: u64 = ap.next_arg();
        raw.replacen("%@", &text(obj), 1)
    } else { raw };
    let pred = parse_pred(&subst);
    let obj = objc::msg_send(class("NSPredicate"), "new", &[]);
    PREDS.lock().unwrap_or_else(|e| e.into_inner()).insert(obj, pred);
    autorelease(obj)
}
fn parse_pred(s: &str) -> Pred {
    let t = s.trim();
    if t.eq_ignore_ascii_case("TRUEPREDICATE") { return Pred::True; }
    if t.eq_ignore_ascii_case("FALSEPREDICATE") { return Pred::False; }
    let ops = [" BEGINSWITH ", " CONTAINS ", " == ", " = "];
    for op in ops {
        if let Some(i) = t.to_ascii_uppercase().find(&op.trim().to_ascii_uppercase()).or_else(|| t.find(op)) {
            let _ = i;
        }
    }
    if let Some((k, v)) = split_op(t, "BEGINSWITH") { return Pred::Prefix(unquote(&k), unquote(&v)); }
    if let Some((k, v)) = split_op(t, "CONTAINS") { return Pred::Contains(unquote(&k), unquote(&v)); }
    if let Some((k, v)) = split_op(t, "==") { return Pred::Eq(unquote(&k), unquote(&v)); }
    if let Some((k, v)) = split_op(t, "=") { return Pred::Eq(unquote(&k), unquote(&v)); }
    Pred::False
}
fn split_op(s: &str, op: &str) -> Option<(String, String)> {
    let up = s.to_ascii_uppercase();
    let opu = op.to_ascii_uppercase();
    let i = up.find(&opu)?;
    Some((s[..i].trim().to_string(), s[i + op.len()..].trim().to_string()))
}
fn unquote(s: &str) -> String {
    let s = s.trim().trim_matches('"').trim_matches('\'').to_string();
    s
}
fn value_for(obj: u64, key: &str) -> String {
    if key == "SELF" || key.is_empty() {
        return text(obj);
    }
    let k = ns_kept(key);
    let v = if bridge::dict_count(obj as _) > 0 { bridge::dict_get(obj as _, k as _) as u64 } else { 0 };
    release_msg(k);
    if v == 0 { String::new() } else { text(v) }
}
unsafe extern "C" fn pred_eval(this: u64, _: u64, obj: u64) -> u64 {
    pred_eval_vars(this, 0, obj, 0)
}
unsafe extern "C" fn pred_eval_vars(this: u64, _: u64, obj: u64, vars: u64) -> u64 {
    let pred = PREDS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).cloned();
    let ok = match pred {
        Some(Pred::True) => true,
        Some(Pred::False) | None => false,
        Some(Pred::Eq(k, v)) => value_for(obj, &k) == v,
        Some(Pred::Contains(k, v)) => value_for(obj, &k).contains(&v),
        Some(Pred::Prefix(k, v)) => value_for(obj, &k).starts_with(&v),
        Some(Pred::Block(blk)) => {
            if blk == 0 {
                false
            } else {
                let raw_inv = *((blk + 16) as *const u64);
                let inv = crate::rosetta::bridge::ensure_host_callable(raw_inv);
                if inv == 0 {
                    false
                } else {
                    let f: extern "C" fn(u64, u64, u64) -> u8 = std::mem::transmute(inv);
                    f(blk, obj, vars) != 0
                }
            }
        }
    };
    yes(ok)
}
unsafe extern "C" fn pred_desc(this: u64, _: u64) -> u64 {
    let d = match PREDS.lock().unwrap_or_else(|e| e.into_inner()).get(&this) {
        Some(Pred::True) => "TRUEPREDICATE".into(),
        Some(Pred::False) => "FALSEPREDICATE".into(),
        Some(Pred::Eq(k, v)) => format!("{k} == \"{v}\""),
        Some(Pred::Contains(k, v)) => format!("{k} CONTAINS \"{v}\""),
        Some(Pred::Prefix(k, v)) => format!("{k} BEGINSWITH \"{v}\""),
        Some(Pred::Block(_)) => "BLOCKPREDICATE(...)".into(),
        None => String::new(),
    };
    ns(&d)
}

fn reg_json() {
    let _ = Class::new("NSJSONSerialization", "NSObject")
        .meta("JSONObjectWithData:options:error:", json_read as *const (), "@@:@Q^@")
        .meta("dataWithJSONObject:options:error:", json_write as *const (), "@@:@Q^@")
        .meta("isValidJSONObject:", json_valid as *const (), "B@:@");
}
unsafe extern "C" fn json_read(_c: u64, _: u64, data: u64, _opt: u64, err: *mut u64) -> u64 {
    let bytes = bridge::data_bytes(data as _).unwrap_or_default();
    match parse_json(&String::from_utf8_lossy(&bytes)) {
        Ok(v) => autorelease(v),
        Err(e) => {
            write_ns_error(err, bridge::err_cocoa() as u64, 3840, &e);
            0
        }
    }
}
unsafe extern "C" fn json_write(_c: u64, _: u64, obj: u64, opt: u64, err: *mut u64) -> u64 {
    match write_json(obj, opt & 1 != 0) {
        Some(s) => autorelease(bridge::data_new(s.as_bytes(), false) as u64),
        None => {
            write_ns_error(err, bridge::err_cocoa() as u64, 3840, "not JSON");
            0
        }
    }
}
unsafe extern "C" fn json_valid(_c: u64, _: u64, obj: u64) -> u64 {
    yes(write_json(obj, false).is_some())
}

struct Js<'a> { s: &'a [u8], i: usize }
impl<'a> Js<'a> {
    fn skip(&mut self) { while self.i < self.s.len() && self.s[self.i].is_ascii_whitespace() { self.i += 1; } }
    fn peek(&mut self) -> Option<u8> { self.skip(); self.s.get(self.i).copied() }
    fn eat(&mut self, c: u8) -> bool { if self.peek() == Some(c) { self.i += 1; true } else { false } }
    fn parse(&mut self) -> Result<u64, String> {
        match self.peek() {
            Some(b'{') => self.object(),
            Some(b'[') => self.array(),
            Some(b'"') => Ok(bridge::str_new(&self.string()?, false) as u64),
            Some(b't') => { self.i += 4; Ok(bridge::num_bool(true) as u64) }
            Some(b'f') => { self.i += 5; Ok(bridge::num_bool(false) as u64) }
            Some(b'n') => { self.i += 4; Ok(bridge::null_obj() as u64) }
            Some(c) if c == b'-' || c.is_ascii_digit() => self.number(),
            _ => Err("bad json".into()),
        }
    }
    fn object(&mut self) -> Result<u64, String> {
        self.eat(b'{');
        let d = bridge::dict_new(true);
        self.skip();
        if self.eat(b'}') { return Ok(d as u64); }
        loop {
            let k = bridge::str_new(&self.string()?, false);
            if !self.eat(b':') { return Err("expected :".into()); }
            let v = self.parse()?;
            bridge::dict_set(d, k, v as _);
            bridge::release(k);
            bridge::release(v as _);
            self.skip();
            if self.eat(b'}') { break; }
            if !self.eat(b',') { return Err("expected ,".into()); }
        }
        Ok(d as u64)
    }
    fn array(&mut self) -> Result<u64, String> {
        self.eat(b'[');
        let a = bridge::arr_new(&[], true);
        self.skip();
        if self.eat(b']') { return Ok(a as u64); }
        loop {
            let v = self.parse()?;
            bridge::arr_append(a, v as _);
            bridge::release(v as _);
            self.skip();
            if self.eat(b']') { break; }
            if !self.eat(b',') { return Err("expected ,".into()); }
        }
        Ok(a as u64)
    }
    fn string(&mut self) -> Result<String, String> {
        if !self.eat(b'"') { return Err("expected string".into()); }
        let mut o = String::new();
        while self.i < self.s.len() {
            let c = self.s[self.i];
            self.i += 1;
            if c == b'"' { return Ok(o); }
            if c == b'\\' {
                let e = *self.s.get(self.i).ok_or("bad escape")?;
                self.i += 1;
                o.push(match e { b'n' => '\n', b't' => '\t', b'r' => '\r', b'\\' => '\\', b'"' => '"', b'/' => '/', other => other as char });
            } else { o.push(c as char); }
        }
        Err("unterminated".into())
    }
    fn number(&mut self) -> Result<u64, String> {
        let start = self.i;
        if self.peek() == Some(b'-') { self.i += 1; }
        while self.i < self.s.len() && (self.s[self.i].is_ascii_digit() || matches!(self.s[self.i], b'.' | b'e' | b'E' | b'+' | b'-')) {
            self.i += 1;
        }
        let t = std::str::from_utf8(&self.s[start..self.i]).unwrap_or("0");
        if t.contains('.') || t.contains('e') || t.contains('E') {
            Ok(bridge::num_f64(t.parse().unwrap_or(0.0)) as u64)
        } else {
            Ok(bridge::num_i64(t.parse().unwrap_or(0)) as u64)
        }
    }
}
fn parse_json(s: &str) -> Result<u64, String> {
    let mut j = Js { s: s.as_bytes(), i: 0 };
    j.parse()
}
fn write_json(obj: u64, pretty: bool) -> Option<String> {
    let sp = if pretty { " " } else { "" };
    if obj == 0 { return None; }
    if bridge::is_string(obj as _) { return Some(format!("\"{}\"", text(obj).replace('\\', "\\\\").replace('"', "\\\""))); }
    if bridge::is_numberish(obj as _) {
        if bridge::num_is_float(obj as _) { return Some(bridge::num_as_f64(obj as _).unwrap_or(0.0).to_string()); }
        return Some(bridge::num_as_i64(obj as _).unwrap_or(0).to_string());
    }
    if bridge::type_id(obj as _) == 2 { return Some("null".into()); }
    let n = bridge::arr_count(obj as _);
    if bridge::type_id(obj as _) == 8 || (n > 0 && bridge::dict_count(obj as _) == 0) {
        let parts: Vec<_> = (0..n).map(|i| write_json(bridge::arr_get(obj as _, i) as u64, pretty).unwrap_or_else(|| "null".into())).collect();
        return Some(format!("[{}]", parts.join(&format!(",{sp}"))));
    }
    if bridge::dict_count(obj as _) > 0 || bridge::type_id(obj as _) == 9 {
        let parts: Vec<_> = bridge::dict_pairs(obj as _).into_iter().map(|(k, v)| {
            format!("\"{}\":{sp}{}", text(k as u64).replace('"', "\\\""), write_json(v as u64, pretty).unwrap_or_else(|| "null".into()))
        }).collect();
        return Some(format!("{{{}}}", parts.join(&format!(",{sp}"))));
    }
    if n == 0 && bridge::dict_count(obj as _) == 0 {
        // empty array or dict: prefer array when the class says so
        if inherits(objc::object_get_class(obj), "NSDictionary") || bridge::type_id(obj as _) == 9 {
            return Some("{}".into());
        }
        return Some("[]".into());
    }
    None
}

fn reg_plist() {
    let _ = Class::new("NSPropertyListSerialization", "NSObject")
        .meta("propertyListWithData:options:format:error:", plist_read as *const (), "@@:@Q^Q^@")
        .meta("dataWithPropertyList:format:options:error:", plist_write as *const (), "@@:@QQ^@");
}
unsafe extern "C" fn plist_read(_c: u64, _: u64, data: u64, opt: u64, fmt: *mut i64, err: *mut u64) -> u64 {
    let v = bridge::plist_read(data as _, opt & 1 != 0);
    if v.is_null() {
        write_ns_error(err, bridge::err_cocoa() as u64, 3840, "property list");
        return 0;
    }
    if !fmt.is_null() {
        let bytes = bridge::data_bytes(data as _).unwrap_or_default();
        *fmt = if bytes.starts_with(b"bplist") { bridge::PLIST_BINARY } else { bridge::PLIST_XML };
    }
    autorelease(v as u64)
}
unsafe extern "C" fn plist_write(_c: u64, _: u64, obj: u64, fmt: u64, _opt: u64, err: *mut u64) -> u64 {
    let format = if fmt == 0 { bridge::PLIST_XML } else { fmt as i64 };
    let d = bridge::plist_write(obj as _, format);
    if d.is_null() {
        write_ns_error(err, bridge::err_cocoa() as u64, 3840, "property list");
        return 0;
    }
    autorelease(d as u64)
}

