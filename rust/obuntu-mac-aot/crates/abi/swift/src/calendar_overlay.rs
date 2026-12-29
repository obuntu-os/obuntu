//! `Calendar`, `TimeZone`, `Locale`, `DateComponents` and `DateInterval`.
//!
//! Each value is a reference to the Objective-C object it is bridged to. A change is made to a
//! copy of the object, which then takes the place of the old one.
//!
//! Not provided: `Codable` for these types.

use crate::codable::enums;
use crate::conformance;
use crate::metadata::{self, MetadataResponse, KIND_STRUCT};
use crate::rt::*;
use crate::stdlib::SwiftString;
use crate::swiftcc::SwiftFrame;
use obuntu_abi_foundation::icu;
use obuntu_abi_foundation::strings::{nsstring_from_str, nsstring_to_string, NSRange};
use obuntu_abi_foundation::url_date::{nsdate_from_reference, nsdate_time_interval_since_ref};
use obuntu_abi_objc::dispatch::{objc_autorelease, objc_release};
use obuntu_abi_objc::runtime::{objc_getClass, objc_msgSend, ObjcClass};
use obuntu_abi_objc::selector::intern_sel;
use std::collections::HashMap;
use std::ffi::{c_void, CStr};
use std::sync::OnceLock;

pub(crate) fn send(object: u64, message: &str, a: &[u64]) -> u64 {
    let arg = |i: usize| a.get(i).copied().unwrap_or(0) as usize;
    objc_msgSend(object as *mut c_void, intern_sel(message), arg(0), arg(1), arg(2), arg(3)) as u64
}
pub(crate) fn class(name: &CStr) -> u64 {
    objc_getClass(name.as_ptr()) as u64
}
pub(crate) fn ns(text: &str) -> u64 {
    objc_autorelease(nsstring_from_str(text)) as u64
}
pub(crate) fn text_of(object: u64) -> Option<String> {
    if object == 0 { None } else { nsstring_to_string(object as *const c_void) }
}
pub(crate) fn string(f: &SwiftFrame, i: usize) -> String {
    SwiftString { count_and_flags: f.arg(i), object: f.arg(i + 1) }.to_utf8_string()
}
pub(crate) fn give_string(f: &mut SwiftFrame, text: Option<String>) {
    match text {
        Some(t) => {
            let s = SwiftString::from_bytes(t.as_bytes());
            f.ret2(s.count_and_flags, s.object);
        }
        None => f.ret2(0, 0),
    }
}
/// Gives back a value that is a reference to `object`; none for nil.
pub(crate) fn give(f: &SwiftFrame, object: u64) {
    wr64(f.indirect, retain(object));
}
fn date_object(p: u64) -> u64 {
    objc_autorelease(nsdate_from_reference(f64::from_bits(rd64(p)))) as u64
}
/// Gives back a `Date?`.
fn give_date(f: &SwiftFrame, object: u64) {
    let seconds = if object == 0 { None } else { nsdate_time_interval_since_ref(object as *const c_void) };
    wr64(f.indirect, seconds.unwrap_or(0.0).to_bits());
    store_nil(known_type("10Foundation4DateV"), f.indirect, seconds.is_none());
}
const UNDEFINED: u64 = i64::MAX as u64;
/// Gives back an `Int?`, which Objective-C has an undefined value for.
fn give_int(f: &mut SwiftFrame, v: u64) {
    if v == UNDEFINED { f.ret2(0, 1) } else { f.ret2(v, 0) }
}
fn strings(items: &[String]) -> u64 {
    let a = crate::stdlib::swift_allocate_uninitialized_array(items.len(), known_type("SS") as *const c_void);
    for (i, t) in items.iter().enumerate() {
        let s = SwiftString::from_bytes(t.as_bytes());
        wr64(a.elem_ptr as u64 + 16 * i as u64, s.count_and_flags);
        wr64(a.elem_ptr as u64 + 16 * i as u64 + 8, s.object);
    }
    a.array_storage as u64
}
/// `[T]` of a type whose values are references to strings.
fn named_values(ty: u64, items: &[String]) -> u64 {
    let a = crate::stdlib::swift_allocate_uninitialized_array(items.len(), ty as *const c_void);
    items.iter().enumerate().for_each(|(i, t)| wr64(a.elem_ptr as u64 + 8 * i as u64, nsstring_from_str(t) as u64));
    a.array_storage as u64
}
/// Changes the value at `p` by sending its object's copy a message.
fn change(p: u64, message: &str, argument: u64) {
    let new = send(rd64(p), "copy", &[]);
    send(new, message, &[argument]);
    objc_release(rd64(p) as *mut c_void);
    wr64(p, new);
}

// ---------------------------------------------------------------- Types

/// `Calendar.Component`'s cases as apps' symbols have them, with their `NSCalendarUnit`s.
const COMPONENTS: [(&str, u64); 17] = [
    ("3era", 1 << 1),
    ("4year", 1 << 2),
    ("5month", 1 << 3),
    ("3day", 1 << 4),
    ("4hour", 1 << 5),
    ("6minute", 1 << 6),
    ("6second", 1 << 7),
    ("7weekday", 1 << 9),
    ("15weekdayOrdinal", 1 << 10),
    ("7quarter", 1 << 11),
    ("11weekOfMonth", 1 << 12),
    ("10weekOfYear", 1 << 13),
    ("17yearForWeekOfYear", 1 << 14),
    ("10nanosecond", 1 << 15),
    ("8calendar", 1 << 20),
    ("8timeZone", 1 << 21),
    ("9dayOfYear", 1 << 16),
];
const IDENTIFIERS: [(&str, &str); 16] = [
    ("9gregorian", "gregorian"),
    ("8buddhist", "buddhist"),
    ("7chinese", "chinese"),
    ("6coptic", "coptic"),
    ("18ethiopicAmeteMihret", "ethiopic"),
    ("16ethiopicAmeteAlem", "ethiopic-amete-alem"),
    ("6hebrew", "hebrew"),
    ("7iso8601", "iso8601"),
    ("6indian", "indian"),
    ("7islamic", "islamic"),
    ("12islamicCivil", "islamic-civil"),
    ("8japanese", "japanese"),
    ("7persian", "persian"),
    ("15republicOfChina", "roc"),
    ("14islamicTabular", "islamic-tbla"),
    ("16islamicUmmAlQura", "islamic-umalqura"),
];
const MATCHING: [&str; 4] = ["8nextTime", "27nextTimePreservingSmallerComponents", "31previousTimePreservingSmallerComponents", "6strict"];
const DIRECTIONS: [&str; 2] = ["7forward", "8backward"];
static CASES: [u32; 17] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16];

struct Types {
    component: u64,
    identifier: u64,
    matching: u64,
    repeated: u64,
    direction: u64,
    identifier_kind: u64,
    region: u64,
    language_code: u64,
    language: u64,
    interval: u64,
}
fn types() -> &'static Types {
    static T: OnceLock<Types> = OnceLock::new();
    T.get_or_init(|| {
        crate::foundation_overlay::foundation_types();
        let foundation = crate::gtype::module_descriptor("Foundation");
        let (calendar, locale) = (descriptor_of(known_type("10Foundation8CalendarV")), descriptor_of(known_type("10Foundation6LocaleV")));
        let choice = |parent, name: &str, key: String, cases: usize| enums::define(parent, name, &key, &[], cases as u32);
        let of_calendar = |name: &str, cases| choice(calendar, name, format!("10Foundation8CalendarV{}{name}O", name.len()), cases);
        let reference = |parent, name: &str, key: &str| {
            let d = crate::gtype::plain_descriptor(parent, name, false);
            let md = metadata::alloc_type_metadata_with_vwt_args(metadata::make_class_existential_vwt(8), KIND_STRUCT, d as *const c_void, [0; 4]);
            metadata::register_mangled_type(key, md);
            md as u64
        };
        Types {
            component: of_calendar("Component", COMPONENTS.len()),
            identifier: of_calendar("Identifier", IDENTIFIERS.len()),
            matching: of_calendar("MatchingPolicy", MATCHING.len()),
            repeated: of_calendar("RepeatedTimePolicy", 2),
            direction: of_calendar("SearchDirection", DIRECTIONS.len()),
            identifier_kind: choice(locale, "IdentifierType", "10Foundation6LocaleV14IdentifierTypeO".into(), 3),
            region: reference(locale, "Region", "10Foundation6LocaleV6RegionV"),
            language_code: reference(locale, "LanguageCode", "10Foundation6LocaleV12LanguageCodeV"),
            language: reference(locale, "Language", "10Foundation6LocaleV8LanguageV"),
            interval: reference(foundation, "DateInterval", "10Foundation12DateIntervalV"),
        }
    })
}
macro_rules! metadata_accessors {
    ($($name:ident => $field:ident),* $(,)?) => {
        $(extern "C" fn $name(_request: usize) -> MetadataResponse {
            MetadataResponse { value: types().$field as *const c_void, state: 0 }
        })*
    };
}
metadata_accessors! {
    m_component => component, m_identifier => identifier, m_matching => matching, m_repeated => repeated, m_direction => direction,
    m_identifier_kind => identifier_kind, m_region => region, m_language_code => language_code, m_language => language, m_interval => interval,
}

/// The `NSCalendarUnit` of the `Calendar.Component` at `p`.
fn unit(p: u64) -> u64 {
    COMPONENTS[enum_case(types().component, p) as usize].1
}
/// The units in a `Set<Calendar.Component>`.
fn units(set: u64) -> u64 {
    crate::hash_table::set_elements(set, types().component).into_iter().fold(0, |u, p| u | unit(p))
}
/// `NSCalendarOptions` for a search in the direction at `p`.
fn search_options(p: u64) -> u64 {
    const NEXT_TIME: u64 = 1 << 10;
    const BACKWARDS: u64 = 1 << 2;
    if enum_case(types().direction, p) == 1 { NEXT_TIME | BACKWARDS } else { NEXT_TIME }
}
fn date_components(units: u64, calendar: u64, from: u64, to: Option<u64>) -> u64 {
    match to {
        None => send(calendar, "components:fromDate:", &[units, from]),
        Some(to) => send(calendar, "components:fromDate:toDate:options:", &[units, from, to, 0]),
    }
}
/// A method that gives a range, whose length comes back in a second register.
fn range(calendar: u64, small: u64, large: u64, date: u64) -> NSRange {
    let sel = intern_sel("rangeOfUnit:inUnit:forDate:");
    let c = obuntu_abi_objc::runtime::object_getClass(calendar as *const c_void);
    let imp = obuntu_abi_objc::runtime::class_getMethodImplementation(c as *const ObjcClass, sel);
    let f: extern "C" fn(u64, *const std::ffi::c_char, u64, u64, u64) -> NSRange = unsafe { std::mem::transmute(imp) };
    f(calendar, sel, small, large, date)
}

// ---------------------------------------------------------------- Functions

macro_rules! functions {
    ($($entry:ident, $body:ident, [$($symbol:literal),*], |$f:ident| $e:expr;)*) => {
        $(
            extern "C" fn $body($f: &mut SwiftFrame) {
                $e
            }
            crate::swift_entry!($entry, $body);
        )*
        fn register_functions(syms: &mut HashMap<&'static str, usize>) {
            $($(syms.insert(concat!("_$s10Foundation", $symbol), crate::swift_entry_addr!($entry));)*)*
        }
    };
}
functions! {
    // --- Calendar: self = &calendar
    obuntu_aot_calendar_current, c_current, ["8CalendarV7currentACvgZ", "8CalendarV19autoupdatingCurrentACvgZ"], |f|
        give(f, send(class(c"NSCalendar"), "currentCalendar", &[]));
    obuntu_aot_calendar_init, c_init, ["8CalendarV10identifierA2C10IdentifierOh_tcfC"], |f| {
        let name = IDENTIFIERS[enum_case(types().identifier, f.arg(0)) as usize].1;
        give(f, send(class(c"NSCalendar"), "calendarWithIdentifier:", &[ns(name)]));
    };
    obuntu_aot_calendar_identifier, c_identifier, ["8CalendarV10identifierAC10IdentifierOvg"], |f| {
        let name = text_of(send(rd64(f.self_), "calendarIdentifier", &[])).unwrap_or_default();
        let case = IDENTIFIERS.iter().position(|(_, n)| *n == name).unwrap_or(0);
        enum_inject(types().identifier, f.indirect, case as u32);
    };
    obuntu_aot_calendar_months, c_months, ["8CalendarV12monthSymbolsSaySSGvg"], |f| symbols(f, "monthSymbols");
    obuntu_aot_calendar_short_months, c_short_months, ["8CalendarV17shortMonthSymbolsSaySSGvg"], |f| symbols(f, "shortMonthSymbols");
    obuntu_aot_calendar_weekdays, c_weekdays, ["8CalendarV14weekdaySymbolsSaySSGvg"], |f| symbols(f, "weekdaySymbols");
    obuntu_aot_calendar_short_weekdays, c_short_weekdays, ["8CalendarV19shortWeekdaySymbolsSaySSGvg"], |f| symbols(f, "shortWeekdaySymbols");
    obuntu_aot_calendar_locale, c_locale, ["8CalendarV6localeAA6LocaleVSgvg"], |f| give(f, send(rd64(f.self_), "locale", &[]));
    obuntu_aot_calendar_set_locale, c_set_locale, ["8CalendarV6localeAA6LocaleVSgvs"], |f| set_reference(f, "setLocale:");
    obuntu_aot_calendar_zone, c_zone, ["8CalendarV8timeZoneAA04TimeD0Vvg"], |f| give(f, send(rd64(f.self_), "timeZone", &[]));
    obuntu_aot_calendar_set_zone, c_set_zone, ["8CalendarV8timeZoneAA04TimeD0Vvs"], |f| set_reference(f, "setTimeZone:");
    obuntu_aot_calendar_first_weekday, c_first_weekday, ["8CalendarV12firstWeekdaySivg"], |f| f.ret1(send(rd64(f.self_), "firstWeekday", &[]));
    obuntu_aot_calendar_set_first_weekday, c_set_first_weekday, ["8CalendarV12firstWeekdaySivs"], |f| change(f.self_, "setFirstWeekday:", f.arg(0));
    // component(_:from:)
    obuntu_aot_calendar_component, c_component, ["8CalendarV9component_4fromSiAC9ComponentO_AA4DateVtF"], |f|
        f.ret1(send(rd64(f.self_), "component:fromDate:", &[unit(f.arg(0)), date_object(f.arg(1))]));
    // dateComponents(_:from:), and from a date to another
    obuntu_aot_calendar_components, c_components, ["8CalendarV14dateComponents_4fromAA04DateD0VShyAC9ComponentOG_AA0F0VtF"], |f|
        give(f, date_components(units(f.arg(0)), rd64(f.self_), date_object(f.arg(1)), None));
    obuntu_aot_calendar_difference, c_difference, ["8CalendarV14dateComponents_4from2toAA04DateD0VShyAC9ComponentOG_AA0G0VAMtF"], |f|
        give(f, date_components(units(f.arg(0)), rd64(f.self_), date_object(f.arg(1)), Some(date_object(f.arg(2)))));
    obuntu_aot_calendar_date_from, c_date_from, ["8CalendarV4date4fromAA4DateVSgAA0E10ComponentsV_tF"], |f|
        give_date(f, send(rd64(f.self_), "dateFromComponents:", &[rd64(f.arg(0))]));
    // date(byAdding:value:to:wrappingComponents:), date(byAdding:to:wrappingComponents:)
    obuntu_aot_calendar_adding, c_adding, ["8CalendarV4date8byAdding5value2to18wrappingComponentsAA4DateVSgAC9ComponentO_SiAJSbtF"], |f|
        give_date(f, send(rd64(f.self_), "dateByAddingUnit:value:toDate:options:", &[unit(f.arg(0)), f.arg(1), date_object(f.arg(2)), f.arg(3) & 1]));
    obuntu_aot_calendar_adding_all, c_adding_all, ["8CalendarV4date8byAdding2to18wrappingComponentsAA4DateVSgAA0iH0V_AISbtF"], |f|
        give_date(f, send(rd64(f.self_), "dateByAddingComponents:toDate:options:", &[rd64(f.arg(0)), date_object(f.arg(1)), f.arg(2) & 1]));
    // date(bySettingHour:minute:second:of:matchingPolicy:repeatedTimePolicy:direction:)
    obuntu_aot_calendar_setting_time, c_setting_time, ["8CalendarV4date13bySettingHour6minute6second2of14matchingPolicy012repeatedTimeK09directionAA4DateVSgSi_S2iAmC08MatchingK0OAC08RepeatedmK0OAC15SearchDirectionOtF"], |f| {
        let c = rd64(f.self_);
        let day = send(c, "startOfDayForDate:", &[date_object(f.arg(3))]);
        let parts = components_object(&[(1 << 5, f.arg(0)), (1 << 6, f.arg(1)), (1 << 7, f.arg(2))]);
        give_date(f, send(c, "dateByAddingComponents:toDate:options:", &[parts, day, 0]));
    };
    // nextDate(after:matching:matchingPolicy:repeatedTimePolicy:direction:)
    obuntu_aot_calendar_next, c_next, ["8CalendarV8nextDate5after8matching0F6Policy012repeatedTimeG09directionAA0D0VSgAK_AA0D10ComponentsVAC08MatchingG0OAC08RepeatediG0OAC15SearchDirectionOtF"], |f|
        give_date(f, send(rd64(f.self_), "nextDateAfterDate:matchingComponents:options:", &[date_object(f.arg(0)), rd64(f.arg(1)), search_options(f.arg(4))]));
    obuntu_aot_calendar_start_of_day, c_start_of_day, ["8CalendarV10startOfDay3forAA4DateVAG_tF"], |f| {
        let day = send(rd64(f.self_), "startOfDayForDate:", &[date_object(f.arg(0))]);
        wr64(f.indirect, nsdate_time_interval_since_ref(day as *const c_void).unwrap_or_default().to_bits());
    };
    obuntu_aot_calendar_today, c_today, ["8CalendarV13isDateInTodayySbAA0D0VF"], |f| f.ret1(send(rd64(f.self_), "isDateInToday:", &[date_object(f.arg(0))]) & 1);
    obuntu_aot_calendar_yesterday, c_yesterday, ["8CalendarV17isDateInYesterdayySbAA0D0VF"], |f| f.ret1(send(rd64(f.self_), "isDateInYesterday:", &[date_object(f.arg(0))]) & 1);
    obuntu_aot_calendar_tomorrow, c_tomorrow, ["8CalendarV16isDateInTomorrowySbAA0D0VF"], |f| f.ret1(send(rd64(f.self_), "isDateInTomorrow:", &[date_object(f.arg(0))]) & 1);
    obuntu_aot_calendar_weekend, c_weekend, ["8CalendarV15isDateInWeekendySbAA0D0VF"], |f| f.ret1(send(rd64(f.self_), "isDateInWeekend:", &[date_object(f.arg(0))]) & 1);
    obuntu_aot_calendar_same_day, c_same_day, ["8CalendarV6isDate_11inSameDayAsSbAA0D0V_AGtF"], |f|
        f.ret1(send(rd64(f.self_), "isDate:inSameDayAsDate:", &[date_object(f.arg(0)), date_object(f.arg(1))]) & 1);
    obuntu_aot_calendar_same, c_same, ["8CalendarV6isDate_7equalTo13toGranularitySbAA0D0V_AhC9ComponentOtF"], |f|
        f.ret1(send(rd64(f.self_), "isDate:equalToDate:toUnitGranularity:", &[date_object(f.arg(0)), date_object(f.arg(1)), unit(f.arg(2))]) & 1);
    obuntu_aot_calendar_ordinality, c_ordinality, ["8CalendarV10ordinality2of2in3forSiSgAC9ComponentO_AjA4DateVtF"], |f| {
        let v = send(rd64(f.self_), "ordinalityOfUnit:inUnit:forDate:", &[unit(f.arg(0)), unit(f.arg(1)), date_object(f.arg(2))]);
        give_int(f, v);
    };
    obuntu_aot_calendar_range, c_range, ["8CalendarV5range2of2in3forSnySiGSgAC9ComponentO_AkA4DateVtF"], |f| {
        let r = range(rd64(f.self_), unit(f.arg(0)), unit(f.arg(1)), date_object(f.arg(2)));
        let (from, to) = (r.location as u64, (r.location + r.length) as u64);
        if r.length == 0 { f.ret4(0, 0, 1, 0) } else { f.ret4(from, to, 0, 0) }
    };
    obuntu_aot_calendar_interval, c_interval, ["8CalendarV12dateInterval2of3forAA04DateD0VSgAC9ComponentO_AA0G0VtF"], |f| {
        let (mut start, mut length) = (0u64, 0f64);
        let sel = intern_sel("rangeOfUnit:startDate:interval:forDate:");
        let args = [unit(f.arg(0)), &mut start as *mut u64 as u64, &mut length as *mut f64 as u64, date_object(f.arg(1))].map(|a| a as usize);
        let found = objc_msgSend(rd64(f.self_) as *mut c_void, sel, args[0], args[1], args[2], args[3]) as usize & 1 != 0;
        let at = nsdate_time_interval_since_ref(start as *const c_void).unwrap_or_default();
        wr64(f.indirect, if found { interval_object(at, at + length) } else { 0 });
    };
    obuntu_aot_calendar_month_symbols, c_month_symbols, [
        "8CalendarV12monthSymbolsSaySSGvg",
        "8CalendarV22standaloneMonthSymbolsSaySSGvg"
    ], |f| {
        let months = [
            "January", "February", "March", "April", "May", "June",
            "July", "August", "September", "October", "November", "December",
        ]
        .map(str::to_string);
        f.ret1(strings(&months));
    };

    // --- TimeZone
    obuntu_aot_zone_known_ids, z_known_ids, ["8TimeZoneV05knownbC11IdentifiersSaySSGvgZ"], |f| {
        let known = string_array(send(class(c"NSTimeZone"), "knownTimeZoneNames", &[]));
        f.ret1(known);
    };
    obuntu_aot_zone_current, z_current, ["8TimeZoneV7currentACvgZ", "8TimeZoneV19autoupdatingCurrentACvgZ"], |f|
        give(f, send(class(c"NSTimeZone"), "localTimeZone", &[]));
    obuntu_aot_zone_gmt, z_gmt, ["8TimeZoneV3gmtACvgZ"], |f| give(f, send(class(c"NSTimeZone"), "timeZoneWithName:", &[ns("GMT")]));
    obuntu_aot_zone_named, z_named, ["8TimeZoneV10identifierACSgSSh_tcfC"], |f| give(f, send(class(c"NSTimeZone"), "timeZoneWithName:", &[ns(&string(f, 0))]));
    obuntu_aot_zone_abbreviated, z_abbreviated, ["8TimeZoneV12abbreviationACSgSSh_tcfC"], |f|
        give(f, send(class(c"NSTimeZone"), "timeZoneWithAbbreviation:", &[ns(&string(f, 0))]));
    obuntu_aot_zone_fixed, z_fixed, ["8TimeZoneV14secondsFromGMTACSgSi_tcfC"], |f| give(f, send(class(c"NSTimeZone"), "timeZoneForSecondsFromGMT:", &[f.arg(0)]));
    obuntu_aot_zone_identifier, z_identifier, ["8TimeZoneV10identifierSSvg"], |f| {
        let name = text_of(send(rd64(f.self_), "name", &[]));
        give_string(f, name);
    };
    obuntu_aot_zone_offset, z_offset, ["8TimeZoneV14secondsFromGMT3forSiAA4DateV_tF"], |f| f.ret1(send(rd64(f.self_), "secondsFromGMTForDate:", &[date_object(f.arg(0))]));
    obuntu_aot_zone_abbreviation, z_abbreviation, ["8TimeZoneV12abbreviation3forSSSgAA4DateV_tF"], |f| {
        let name = text_of(send(rd64(f.self_), "abbreviationForDate:", &[date_object(f.arg(0))]));
        give_string(f, name);
    };
    obuntu_aot_zone_is_daylight, z_is_daylight, ["8TimeZoneV20isDaylightSavingTime3forSbAA4DateV_tF"], |f|
        f.ret1(send(rd64(f.self_), "isDaylightSavingTimeForDate:", &[date_object(f.arg(0))]) & 1);

    // --- Locale
    obuntu_aot_locale_current, l_current, ["6LocaleV7currentACvgZ", "6LocaleV19autoupdatingCurrentACvgZ"], |f| give(f, send(class(c"NSLocale"), "currentLocale", &[]));
    obuntu_aot_locale_init, l_init, ["6LocaleV10identifierACSS_tcfC"], |f| {
        give(f, send(class(c"NSLocale"), "localeWithLocaleIdentifier:", &[ns(&string(f, 0))]));
        crate::heap::swift_bridgeObjectRelease(f.arg(1) as *mut _);
    };
    obuntu_aot_locale_preferred, l_preferred, ["6LocaleV18preferredLanguagesSaySSGvgZ"], |f| f.ret1(string_array(send(class(c"NSLocale"), "preferredLanguages", &[])));
    obuntu_aot_locale_identifier, l_identifier, ["6LocaleV10identifierSSvg"], |f| locale_text(f, "localeIdentifier");
    obuntu_aot_locale_language, l_language, ["6LocaleV12languageCodeSSSgvg"], |f| locale_text(f, "languageCode");
    obuntu_aot_locale_region_code, l_region_code, ["6LocaleV10regionCodeSSSgvg"], |f| locale_text(f, "countryCode");
    obuntu_aot_locale_currency, l_currency, ["6LocaleV14currencySymbolSSSgvg"], |f| locale_text(f, "currencySymbol");
    obuntu_aot_locale_currency_code, l_currency_code, ["6LocaleV12currencyCodeSSSgvg"], |f| locale_text(f, "currencyCode");
    obuntu_aot_locale_decimal, l_decimal, ["6LocaleV16decimalSeparatorSSSgvg"], |f| locale_text(f, "decimalSeparator");
    obuntu_aot_locale_grouping, l_grouping, ["6LocaleV17groupingSeparatorSSSgvg"], |f| locale_text(f, "groupingSeparator");
    obuntu_aot_locale_metric, l_metric, ["6LocaleV16usesMetricSystemSbvg"], |f| f.ret1(send(rd64(f.self_), "usesMetricSystem", &[]) & 1);
    obuntu_aot_locale_name_identifier, l_name_identifier, ["6LocaleV15localizedString13forIdentifierSSSgSS_tF"], |f| locale_name(f, "localizedStringForLocaleIdentifier:");
    obuntu_aot_locale_name_region, l_name_region, ["6LocaleV15localizedString13forRegionCodeSSSgSS_tF"], |f| locale_name(f, "localizedStringForCountryCode:");
    obuntu_aot_locale_name_language, l_name_language, ["6LocaleV15localizedString15forLanguageCodeSSSgSS_tF"], |f| locale_name(f, "localizedStringForLanguageCode:");
    obuntu_aot_locale_canonical, l_canonical, ["6LocaleV27canonicalLanguageIdentifier4fromS2S_tFZ"], |f| {
        let t = icu::canonical_language(&string(f, 0));
        give_string(f, Some(t));
    };
    // identifier(_:from:): arg0 = &kind (ICU, BCP 47, CLDR), arg1-2 = text
    obuntu_aot_locale_identifier_as, l_identifier_as, ["6LocaleV10identifier_4fromSSAC14IdentifierTypeO_SStFZ"], |f| {
        let (kind, t) = (enum_case(types().identifier_kind, f.arg(0)), string(f, 1));
        give_string(f, Some(if kind == 1 { icu::canonical_language(&t) } else { icu::canonical_locale(&t) }));
    };
    obuntu_aot_locale_of_language, l_of_language, ["6LocaleV8languageAC8LanguageVvg"], |f| {
        let id = text_of(send(rd64(f.self_), "localeIdentifier", &[])).unwrap_or_default();
        wr64(f.indirect, nsstring_from_str(id.split('@').next().unwrap_or_default()) as u64);
    };
    obuntu_aot_locale_region, l_region, ["6LocaleV6regionAC6RegionVSgvg"], |f| give(f, send(rd64(f.self_), "countryCode", &[]));
    obuntu_aot_language_code, l_language_code, ["6LocaleV8LanguageV12languageCodeAC0cE0VSgvg"], |f| {
        let id = text_of(rd64(f.self_)).unwrap_or_default();
        wr64(f.indirect, nsstring_from_str(id.split(['_', '-']).next().unwrap_or_default()) as u64);
    };
    obuntu_aot_language_minimal, l_minimal, ["6LocaleV8LanguageV17minimalIdentifierSSvg"], |f| {
        let id = text_of(rd64(f.self_)).unwrap_or_default();
        give_string(f, Some(icu::minimal_language(&id)));
    };
    obuntu_aot_locale_named_text, l_named_text, ["6LocaleV12LanguageCodeV10identifierSSvg", "6LocaleV6RegionV10identifierSSvg"], |f| {
        let t = text_of(rd64(f.self_));
        give_string(f, t);
    };
    obuntu_aot_locale_languages, l_languages, ["6LocaleV12LanguageCodeV03isoC5CodesSayAEGvgZ"], |f| f.ret1(named_values(types().language_code, &icu::languages()));
    obuntu_aot_locale_regions, l_regions, ["6LocaleV6RegionV10isoRegionsSayAEGvgZ"], |f| f.ret1(named_values(types().region, &icu::regions()));
    obuntu_aot_region_parts, l_region_parts, ["6LocaleV6RegionV10subRegionsSayAEGvg"], |f| {
        let parts = icu::regions_in(&text_of(rd64(f.self_)).unwrap_or_default());
        f.ret1(named_values(types().region, &parts));
    };
    obuntu_aot_region_init, l_region_init, ["6LocaleV6RegionVyAESScfC", "6LocaleV12LanguageCodeVyAESScfC"], |f| {
        wr64(f.indirect, nsstring_from_str(&string(f, 0)) as u64);
        crate::heap::swift_bridgeObjectRelease(f.arg(1) as *mut _);
    };

    // --- DateComponents
    // arg0 = &calendar, arg1 = &time zone (given away), then 14 optional numbers of two words
    obuntu_aot_components_init, d_init, ["14DateComponentsV8calendar8timeZone3era4year5month3day4hour6minute6second10nanosecond7weekday0O7Ordinal7quarter11weekOfMonth0rS4Year0h7ForWeeksU0AcA8CalendarVSg_AA04TimeF0VSgSiSgA13ZtcfC"], |f| {
        const ORDER: [u64; 14] = [1 << 1, 1 << 2, 1 << 3, 1 << 4, 1 << 5, 1 << 6, 1 << 7, 1 << 15, 1 << 9, 1 << 10, 1 << 11, 1 << 12, 1 << 13, 1 << 14];
        let given: Vec<(u64, u64)> = ORDER.iter().enumerate().filter(|(i, _)| f.arg(3 + 2 * i) & 1 == 0).map(|(i, &u)| (u, f.arg(2 + 2 * i))).collect();
        let c = components_object(&given);
        let (calendar, zone) = (rd64(f.arg(0)), rd64(f.arg(1)));
        send(c, "setCalendar:", &[calendar]);
        send(c, "setTimeZone:", &[zone]);
        release(calendar);
        release(zone);
        give(f, c);
    };
    obuntu_aot_components_eq, d_eq, ["14DateComponentsV2eeoiySbAC_ACtFZ"], |f| f.ret1(send(rd64(f.arg(0)), "isEqual:", &[rd64(f.arg(1))]) & 1);
    obuntu_aot_components_date, d_date, ["14DateComponentsV4dateAA0B0VSgvg"], |f| give_date(f, send(rd64(f.self_), "date", &[]));
    obuntu_aot_components_set_calendar, d_set_calendar, ["14DateComponentsV8calendarAA8CalendarVSgvs"], |f| set_reference(f, "setCalendar:");
    obuntu_aot_components_set_zone, d_set_zone, ["14DateComponentsV8timeZoneAA04TimeE0VSgvs"], |f| set_reference(f, "setTimeZone:");
    obuntu_aot_components_year, d_year, ["14DateComponentsV4yearSiSgvg"], |f| part(f, 1 << 2);
    obuntu_aot_components_month, d_month, ["14DateComponentsV5monthSiSgvg"], |f| part(f, 1 << 3);
    obuntu_aot_components_day, d_day, ["14DateComponentsV3daySiSgvg"], |f| part(f, 1 << 4);
    obuntu_aot_components_hour, d_hour, ["14DateComponentsV4hourSiSgvg"], |f| part(f, 1 << 5);
    obuntu_aot_components_minute, d_minute, ["14DateComponentsV6minuteSiSgvg"], |f| part(f, 1 << 6);
    obuntu_aot_components_second, d_second, ["14DateComponentsV6secondSiSgvg"], |f| part(f, 1 << 7);
    obuntu_aot_components_weekday, d_weekday, ["14DateComponentsV7weekdaySiSgvg"], |f| part(f, 1 << 9);
    obuntu_aot_components_nanosecond, d_nanosecond, ["14DateComponentsV10nanosecondSiSgvg"], |f| part(f, 1 << 15);
    obuntu_aot_components_week, d_week, ["14DateComponentsV10weekOfYearSiSgvg"], |f| part(f, 1 << 13);
    obuntu_aot_components_set_year, d_set_year, ["14DateComponentsV4yearSiSgvs"], |f| set_part(f, 1 << 2);
    obuntu_aot_components_set_month, d_set_month, ["14DateComponentsV5monthSiSgvs"], |f| set_part(f, 1 << 3);
    obuntu_aot_components_set_day, d_set_day, ["14DateComponentsV3daySiSgvs"], |f| set_part(f, 1 << 4);
    obuntu_aot_components_set_hour, d_set_hour, ["14DateComponentsV4hourSiSgvs"], |f| set_part(f, 1 << 5);
    obuntu_aot_components_set_minute, d_set_minute, ["14DateComponentsV6minuteSiSgvs"], |f| set_part(f, 1 << 6);
    obuntu_aot_components_set_second, d_set_second, ["14DateComponentsV6secondSiSgvs"], |f| set_part(f, 1 << 7);
    obuntu_aot_components_set_weekday, d_set_weekday, ["14DateComponentsV7weekdaySiSgvs"], |f| set_part(f, 1 << 9);
    obuntu_aot_components_set_nanosecond, d_set_nanosecond, ["14DateComponentsV10nanosecondSiSgvs"], |f| set_part(f, 1 << 15);

    // --- DateInterval
    obuntu_aot_interval_init, i_init, ["12DateIntervalVACycfC"], |f| wr64(f.indirect, send(class(c"NSDateInterval"), "new", &[]));
    obuntu_aot_interval_between, i_between, ["12DateIntervalV5start3endAcA0B0V_AGtcfC"], |f|
        wr64(f.indirect, interval_object(f64::from_bits(rd64(f.arg(0))), f64::from_bits(rd64(f.arg(1)))));
    obuntu_aot_interval_start, i_start, ["12DateIntervalV5startAA0B0Vvg"], |f| wr64(f.indirect, bounds(rd64(f.self_)).0.to_bits());
    obuntu_aot_interval_end, i_end, ["12DateIntervalV3endAA0B0Vvg"], |f| wr64(f.indirect, bounds(rd64(f.self_)).1.to_bits());
    obuntu_aot_interval_duration, i_duration, ["12DateIntervalV8durationSdvg"], |f| {
        let (a, b) = bounds(rd64(f.self_));
        f.ret_f64(&[b - a]);
    };

    // --- To and from Objective-C
    obuntu_aot_object_out, b_out, [
        "8CalendarV19_bridgeToObjectiveCSo10NSCalendarCyF", "8TimeZoneV19_bridgeToObjectiveCSo06NSTimeC0CyF", "6LocaleV19_bridgeToObjectiveCSo8NSLocaleCyF",
        "14DateComponentsV19_bridgeToObjectiveCSo06NSDateC0CyF", "12DateIntervalV19_bridgeToObjectiveCSo06NSDateC0CyF"
    ], |f| f.ret1(retain(rd64(f.self_)));
    obuntu_aot_object_in, b_in, [
        "8CalendarV36_unconditionallyBridgeFromObjectiveCyACSo10NSCalendarCSgFZ", "8TimeZoneV36_unconditionallyBridgeFromObjectiveCyACSo06NSTimeC0CSgFZ",
        "6LocaleV36_unconditionallyBridgeFromObjectiveCyACSo8NSLocaleCSgFZ", "14DateComponentsV36_unconditionallyBridgeFromObjectiveCyACSo06NSDateC0CSgFZ",
        "12DateIntervalV36_unconditionallyBridgeFromObjectiveCyACSo06NSDateC0CSgFZ"
    ], |f| {
        if f.arg(0) == 0 {
            fatal("Unexpectedly found nil while unwrapping an Optional value");
        }
        wr64(f.indirect, send(f.arg(0), "copy", &[]));
    };

    // Witnesses of descriptions and of components in sets
    obuntu_aot_object_description, b_description, [], |f| {
        let t = text_of(send(rd64(f.self_), "description", &[]));
        give_string(f, t);
    };
    obuntu_aot_component_eq_w, w_eq, [], |f| f.ret1((unit(f.arg(0)) == unit(f.arg(1))) as u64);
    obuntu_aot_component_hash_value_w, w_hash_value, [], |f| f.ret1(crate::hasher::hash_u64(0, unit(f.self_)));
    obuntu_aot_component_hash_into_w, w_hash_into, [], |f| crate::hasher::SwiftHasher::at(f.arg(0)).u64(unit(f.self_));
    obuntu_aot_component_raw_hash_w, w_raw_hash, [], |f| f.ret1(crate::hasher::hash_u64(f.arg(0), unit(f.self_)));
}

pub(crate) fn string_array(array: u64) -> u64 {
    let items = obuntu_abi_foundation::collections::nsarray_to_vec(array as *const c_void).unwrap_or_default();
    strings(&items.into_iter().filter_map(|i| text_of(i as u64)).collect::<Vec<_>>())
}
fn symbols(f: &mut SwiftFrame, message: &str) {
    f.ret1(string_array(send(rd64(f.self_), message, &[])));
}
/// A setter whose new value (given away) is a reference: self = &value, arg0 = &new value.
fn set_reference(f: &mut SwiftFrame, message: &str) {
    let new = rd64(f.arg(0));
    change(f.self_, message, new);
    release(new);
}
fn locale_text(f: &mut SwiftFrame, message: &str) {
    let t = text_of(send(rd64(f.self_), message, &[]));
    give_string(f, t);
}
fn locale_name(f: &mut SwiftFrame, message: &str) {
    let t = text_of(send(rd64(f.self_), message, &[ns(&string(f, 0))]));
    give_string(f, t);
}
/// A new `NSDateComponents` with these units set.
fn components_object(values: &[(u64, u64)]) -> u64 {
    let c = objc_autorelease(send(class(c"NSDateComponents"), "new", &[]) as *mut c_void) as u64;
    for &(unit, v) in values {
        send(c, "setValue:forComponent:", &[v, unit]);
    }
    c
}
fn part(f: &mut SwiftFrame, unit: u64) {
    let v = send(rd64(f.self_), "valueForComponent:", &[unit]);
    give_int(f, v);
}
/// Setter of an `Int?`: arg0 = the number, arg1 = whether there is none.
fn set_part(f: &mut SwiftFrame, unit: u64) {
    let v = if f.arg(1) & 1 != 0 { UNDEFINED } else { f.arg(0) };
    let new = send(rd64(f.self_), "copy", &[]);
    send(new, "setValue:forComponent:", &[v, unit]);
    release(rd64(f.self_));
    wr64(f.self_, new);
}
/// A new (+1) `NSDateInterval` between two times.
fn interval_object(from: f64, to: f64) -> u64 {
    let [a, b] = [from, to].map(|t| objc_autorelease(nsdate_from_reference(t)) as u64);
    send(send(class(c"NSDateInterval"), "alloc", &[]), "initWithStartDate:endDate:", &[a, b])
}
fn bounds(interval: u64) -> (f64, f64) {
    let at = |m| nsdate_time_interval_since_ref(send(interval, m, &[]) as *const c_void).unwrap_or_default();
    (at("startDate"), at("endDate"))
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    use crate::swift_entry_addr as addr;
    obuntu_abi_foundation::init_foundation_classes();
    register_functions(syms);
    let t = types();
    let mut put = |name: String, value: u64| {
        syms.insert(format!("_$s10Foundation{name}").leak(), value as usize);
    };
    for (stem, ty, accessor) in [
        ("8CalendarV9ComponentO", t.component, m_component as *const () as u64),
        ("8CalendarV10IdentifierO", t.identifier, m_identifier as *const () as u64),
        ("8CalendarV14MatchingPolicyO", t.matching, m_matching as *const () as u64),
        ("8CalendarV18RepeatedTimePolicyO", t.repeated, m_repeated as *const () as u64),
        ("8CalendarV15SearchDirectionO", t.direction, m_direction as *const () as u64),
        ("6LocaleV14IdentifierTypeO", t.identifier_kind, m_identifier_kind as *const () as u64),
        ("6LocaleV6RegionV", t.region, m_region as *const () as u64),
        ("6LocaleV12LanguageCodeV", t.language_code, m_language_code as *const () as u64),
        ("6LocaleV8LanguageV", t.language, m_language as *const () as u64),
        ("12DateIntervalV", t.interval, m_interval as *const () as u64),
    ] {
        put(format!("{stem}Ma"), accessor);
        put(format!("{stem}Mn"), descriptor_of(ty));
        put(format!("{stem}N"), ty);
    }
    let mut cases = |stem: &str, names: &[&str]| {
        for (name, tag) in names.iter().zip(&CASES) {
            put(format!("{stem}{name}yA2EmFWC"), tag as *const u32 as u64);
        }
    };
    cases("8CalendarV9ComponentO", &COMPONENTS.map(|c| c.0));
    cases("8CalendarV10IdentifierO", &IDENTIFIERS.map(|c| c.0));
    cases("8CalendarV14MatchingPolicyO", &MATCHING);
    cases("8CalendarV18RepeatedTimePolicyO", &["5first", "4last"]);
    cases("8CalendarV15SearchDirectionO", &DIRECTIONS);
    cases("6LocaleV14IdentifierTypeO", &["3icu", "5bcp47", "4cldr"]);

    let component = descriptor_of(t.component);
    let eq = conformance::define(component, known_protocol("SQ"), None, |_| vec![(1, addr!(obuntu_aot_component_eq_w) as u64)]);
    let hash = conformance::define(component, known_protocol("SH"), None, |ty| {
        vec![
            (1, conforms(ty, known_protocol("SQ"))),
            (2, addr!(obuntu_aot_component_hash_value_w) as u64),
            (3, addr!(obuntu_aot_component_hash_into_w) as u64),
            (4, addr!(obuntu_aot_component_raw_hash_w) as u64),
        ]
    });
    put("8CalendarV9ComponentOSQAAMc".into(), eq);
    put("8CalendarV9ComponentOSHAAMc".into(), hash);
    for stem in ["6LocaleV", "14DateComponentsV", "8CalendarV", "8TimeZoneV"] {
        let d = descriptor_of(known_type(&format!("10Foundation{stem}")));
        let described = conformance::define(d, known_protocol("s23CustomStringConvertibleP"), None, |_| vec![(1, addr!(obuntu_aot_object_description) as u64)]);
        put(format!("{stem}s23CustomStringConvertibleAAMc"), described);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swift_code_reads_and_changes_dates() {
        let mut syms = HashMap::new();
        crate::register_symbols(&mut syms);
        let f = |name: &str| syms[format!("_$s10Foundation{name}").as_str()] as u64;
        let value = || Box::leak(Box::new([0u64; 2])).as_mut_ptr() as u64;
        let text = |t: &str| {
            let s = SwiftString::from_bytes(t.as_bytes());
            [s.count_and_flags, s.object]
        };
        let (calendar, zone) = (value(), value());
        call(f("8CalendarV7currentACvgZ"), 0, calendar, &[]);
        call(f("8TimeZoneV10identifierACSgSSh_tcfC"), 0, zone, &text("Europe/London"));
        call(f("8CalendarV8timeZoneAA04TimeD0Vvs"), calendar, 0, &[zone]);

        // DateComponents(year: 2026, month: 7, day: 10, hour: 15)
        let mut args = vec![value(), value()];
        for v in [None, Some(2026), Some(7), Some(10), Some(15), None, None, None, None, None, None, None, None, None] {
            args.extend([v.unwrap_or(0), v.is_none() as u64]);
        }
        let parts = value();
        // More arguments than `call` passes: the frame as compiled code leaves it.
        let mut frame: SwiftFrame = unsafe { std::mem::zeroed() };
        frame.gpr.copy_from_slice(&args[..6]);
        frame.stack = args[6..].as_ptr() as u64;
        frame.indirect = parts;
        d_init(&mut frame);
        let kept = value();
        init_copy(known_type("10Foundation14DateComponentsV"), kept, parts);
        call(f("14DateComponentsV4hourSiSgvs"), parts, 0, &[16, 0]);
        let hour = |p| call(f("14DateComponentsV4hourSiSgvg"), p, 0, &[]).ints[0];
        assert_eq!((hour(parts), hour(kept)), (16, 15));
        assert_eq!(call(f("14DateComponentsV6minuteSiSgvg"), parts, 0, &[]).ints[1] & 1, 1);

        let date = value();
        call(f("8CalendarV4date4fromAA4DateVSgAA0E10ComponentsV_tF"), calendar, date, &[parts]);
        assert_eq!(f64::from_bits(rd64(date)), 1_783_695_600.0 - 978_307_200.0);
        assert_eq!(call(f("8TimeZoneV14secondsFromGMT3forSiAA4DateV_tF"), zone, 0, &[date]).ints[0], 3600);

        let unit = value();
        let case = |name: &str| rd32(f(&format!("8CalendarV9ComponentO{name}yA2EmFWC")));
        enum_inject(types().component, unit, case("7weekday"));
        assert_eq!(call(f("8CalendarV9component_4fromSiAC9ComponentO_AA4DateVtF"), calendar, 0, &[unit, date]).ints[0], 6);
        enum_inject(types().component, unit, case("5month"));
        let interval = value();
        call(f("8CalendarV12dateInterval2of3forAA04DateD0VSgAC9ComponentO_AA0G0VtF"), calendar, interval, &[unit, date]);
        assert_eq!(call(f("12DateIntervalV8durationSdvg"), interval, 0, &[]).fps[0], 31.0 * 86_400.0);

        let locale = value();
        call(f("6LocaleV10identifierACSS_tcfC"), 0, locale, &text("de_DE"));
        let r = call(f("6LocaleV14currencySymbolSSSgvg"), locale, 0, &[]);
        assert_eq!(SwiftString { count_and_flags: r.ints[0], object: r.ints[1] }.to_utf8_string(), "€");
    }
}
