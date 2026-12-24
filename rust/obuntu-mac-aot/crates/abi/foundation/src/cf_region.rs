//! `CFLocale` and `CFTimeZone`, which are `NSLocale` and `NSTimeZone`, and a bundle by its name.

use crate::support::*;
use crate::url_date::nsdate_from_reference;
use std::collections::HashMap;

fn locales() -> Id {
    class("NSLocale")
}
fn zones() -> Id {
    class("NSTimeZone")
}
fn kept(f: impl FnOnce() -> Id) -> Id {
    pooled(|| objc_retain(f()))
}
extern "C" fn current() -> Id {
    kept(|| send(locales(), "currentLocale", &[]))
}
extern "C" fn system() -> Id {
    static S: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    // Not given away, so it stays.
    *S.get_or_init(|| kept(|| send(locales(), "systemLocale", &[])) as usize) as Id
}
extern "C" fn create(_alloc: Id, id: Id) -> Id {
    if id.is_null() { NIL } else { send(send(locales(), "alloc", &[]), "initWithLocaleIdentifier:", &[id as usize]) }
}
extern "C" fn copy(_alloc: Id, l: Id) -> Id {
    objc_retain(l)
}
/// What belongs to a locale stays as long as it does, though the app is not given it to keep.
fn of_its_own(l: Id, key: &'static str, f: impl FnOnce() -> Id) -> Id {
    let known = crate::props::load(l, key) as Id;
    if !known.is_null() {
        return known;
    }
    pooled(|| crate::props::store(l, key, crate::props::Kind::Strong, f() as u64));
    crate::props::load(l, key) as Id
}
extern "C" fn identifier(l: Id) -> Id {
    if l.is_null() { NIL } else { of_its_own(l, "cf identifier", || send(l, "localeIdentifier", &[])) }
}
/// Each of these by the name that is the key itself.
const KEYS: [&str; 16] = [
    "kCFLocaleIdentifierKey",
    "kCFLocaleLanguageCodeKey",
    "kCFLocaleCountryCodeKey",
    "kCFLocaleScriptCodeKey",
    "kCFLocaleVariantCodeKey",
    "kCFLocaleExemplarCharacterSetKey",
    "kCFLocaleCalendarIdentifierKey",
    "kCFLocaleCalendarKey",
    "kCFLocaleCollationIdentifierKey",
    "kCFLocaleUsesMetricSystemKey",
    "kCFLocaleMeasurementSystemKey",
    "kCFLocaleDecimalSeparatorKey",
    "kCFLocaleGroupingSeparatorKey",
    "kCFLocaleCurrencySymbolKey",
    "kCFLocaleCurrencyCodeKey",
    "kCFLocaleQuotationBeginDelimiterKey",
];
extern "C" fn value(l: Id, key: Id) -> Id {
    let k = string(key).unwrap_or_default();
    match KEYS.iter().find(|x| **x == k) {
        Some(known) if !l.is_null() => of_its_own(l, known, || match *known {
            "kCFLocaleCalendarIdentifierKey" => send(l, "calendarIdentifier", &[]),
            _ => send(l, "objectForKey:", &[key as usize]),
        }),
        _ if l.is_null() => NIL,
        _ => pooled(|| Held::new(send(l, "objectForKey:", &[key as usize]))).get(),
    }
}
extern "C" fn languages() -> Id {
    kept(|| send(locales(), "preferredLanguages", &[]))
}
extern "C" fn known_ids() -> Id {
    kept(|| send(locales(), "availableLocaleIdentifiers", &[]))
}
/// `en_GB` from whatever way of writing it.
extern "C" fn canonical(_alloc: Id, id: Id) -> Id {
    let s = string(id).unwrap_or_default().replace('-', "_");
    let mut parts = s.splitn(2, '@');
    let mut words = parts.next().unwrap_or_default().split('_').enumerate().map(|(i, w)| match w.len() {
        _ if i == 0 => w.to_lowercase(),
        // A way of writing, and a country.
        4 if w.chars().all(char::is_alphabetic) => w[..1].to_uppercase() + &w[1..].to_lowercase(),
        _ => w.to_uppercase(),
    });
    let first = words.next().unwrap_or_default();
    let whole = words.fold(first, |a, w| a + "_" + &w);
    objc_retain(text(&match parts.next() {
        Some(rest) => format!("{whole}@{rest}"),
        None => whole,
    }))
}
extern "C" fn canonical_language(_alloc: Id, id: Id) -> Id {
    let c = Held::owned(canonical(NIL, id));
    objc_retain(text(&string(c.get()).unwrap_or_default().replace('_', "-")))
}
extern "C" fn parts_of(_alloc: Id, id: Id) -> Id {
    kept(|| send(locales(), "componentsFromLocaleIdentifier:", &[id as usize]))
}
extern "C" fn of_parts(_alloc: Id, d: Id) -> Id {
    let get = |k: &str| string(send(d, "objectForKey:", &[text(k) as usize])).filter(|s| !s.is_empty());
    let all = ["LanguageCode", "ScriptCode", "CountryCode", "VariantCode"].iter().filter_map(|k| get(&format!("kCFLocale{k}Key")));
    objc_retain(text(&all.collect::<Vec<_>>().join("_")))
}
extern "C" fn language_direction(l: Id) -> isize {
    send(locales(), "characterDirectionForLanguage:", &[l as usize]) as isize
}
extern "C" fn line_direction(l: Id) -> isize {
    send(locales(), "lineDirectionForLanguage:", &[l as usize]) as isize
}

extern "C" fn zone_system() -> Id {
    kept(|| send(zones(), "systemTimeZone", &[]))
}
extern "C" fn zone_default() -> Id {
    kept(|| send(zones(), "defaultTimeZone", &[]))
}
extern "C" fn zone_set_default(z: Id) {
    if !z.is_null() {
        send(zones(), "setDefaultTimeZone:", &[z as usize]);
    }
}
extern "C" fn zone_reset() {
    send(zones(), "resetSystemTimeZone", &[]);
}
extern "C" fn zone_named(_alloc: Id, name: Id, short: bool) -> Id {
    kept(|| {
        let z = send(zones(), "timeZoneWithName:", &[name as usize]);
        if z.is_null() && short { send(zones(), "timeZoneWithAbbreviation:", &[name as usize]) } else { z }
    })
}
extern "C" fn zone_offset(_alloc: Id, seconds: f64) -> Id {
    kept(|| send(zones(), "timeZoneForSecondsFromGMT:", &[seconds as isize as usize]))
}
extern "C" fn zone_name(z: Id) -> Id {
    if z.is_null() { NIL } else { of_its_own(z, "cf name", || send(z, "name", &[])) }
}
extern "C" fn zone_names() -> Id {
    kept(|| send(zones(), "knownTimeZoneNames", &[]))
}
extern "C" fn zone_data(z: Id) -> Id {
    if z.is_null() { NIL } else { of_its_own(z, "cf data", || send(z, "data", &[])) }
}
extern "C" fn zone_seconds(z: Id, at: f64) -> f64 {
    pooled(|| send(z, "secondsFromGMTForDate:", &[nsdate_from_reference(at) as usize]) as isize as f64)
}
extern "C" fn zone_short(z: Id, at: f64) -> Id {
    kept(|| send(z, "abbreviationForDate:", &[nsdate_from_reference(at) as usize]))
}
extern "C" fn zone_is_summer(z: Id, at: f64) -> bool {
    pooled(|| asks(z, "isDaylightSavingTimeForDate:", &[nsdate_from_reference(at) as usize]))
}
extern "C" fn zone_summer_offset(z: Id, at: f64) -> f64 {
    pooled(|| if zone_is_summer(z, at) { zone_seconds(z, at) - (0..26).map(|w| zone_seconds(z, at + w as f64 * 14.0 * 86_400.0)).fold(f64::INFINITY, f64::min) } else { 0.0 })
}
extern "C" fn zone_next(z: Id, at: f64) -> f64 {
    pooled(|| crate::url_date::nsdate_time_interval_since_ref(send(z, "nextDaylightSavingTimeTransitionAfterDate:", &[nsdate_from_reference(at) as usize]))).unwrap_or(0.0)
}
extern "C" fn zone_shown(z: Id, style: isize, l: Id) -> Id {
    kept(|| send(z, "localizedName:locale:", &[style as usize, l as usize]))
}

extern "C" fn bundle_named(id: Id) -> Id {
    // Bundles that are open stay, so it is not given away.
    if id.is_null() { NIL } else { send(class("NSBundle"), "bundleWithIdentifier:", &[id as usize]) }
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    let functions: &[(&'static str, P)] = &[
        ("_CFLocaleCopyCurrent", current as P),
        ("_CFLocaleGetSystem", system as P),
        ("_CFLocaleCreate", create as P),
        ("_CFLocaleCreateCopy", copy as P),
        ("_CFLocaleGetIdentifier", identifier as P),
        ("_CFLocaleGetValue", value as P),
        ("_CFLocaleCopyPreferredLanguages", languages as P),
        ("_CFLocaleCopyAvailableLocaleIdentifiers", known_ids as P),
        ("_CFLocaleCreateCanonicalLocaleIdentifierFromString", canonical as P),
        ("_CFLocaleCreateCanonicalLanguageIdentifierFromString", canonical_language as P),
        ("_CFLocaleCreateComponentsFromLocaleIdentifier", parts_of as P),
        ("_CFLocaleCreateLocaleIdentifierFromComponents", of_parts as P),
        ("_CFLocaleGetLanguageCharacterDirection", language_direction as P),
        ("_CFLocaleGetLanguageLineDirection", line_direction as P),
        ("_CFTimeZoneCopySystem", zone_system as P),
        ("_CFTimeZoneCopyDefault", zone_default as P),
        ("_CFTimeZoneSetDefault", zone_set_default as P),
        ("_CFTimeZoneResetSystem", zone_reset as P),
        ("_CFTimeZoneCreateWithName", zone_named as P),
        ("_CFTimeZoneCreateWithTimeIntervalFromGMT", zone_offset as P),
        ("_CFTimeZoneCopyKnownNames", zone_names as P),
        ("_CFTimeZoneGetName", zone_name as P),
        ("_CFTimeZoneGetData", zone_data as P),
        ("_CFTimeZoneGetSecondsFromGMT", zone_seconds as P),
        ("_CFTimeZoneCopyAbbreviation", zone_short as P),
        ("_CFTimeZoneIsDaylightSavingTime", zone_is_summer as P),
        ("_CFTimeZoneGetDaylightSavingTimeOffset", zone_summer_offset as P),
        ("_CFTimeZoneGetNextDaylightSavingTimeTransition", zone_next as P),
        ("_CFTimeZoneCopyLocalizedName", zone_shown as P),
        ("_CFBundleGetBundleWithIdentifier", bundle_named as P),
    ];
    syms.extend(functions.iter().map(|&(n, f)| (n, f as usize)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_region_and_its_time_are_the_real_ones() {
        crate::init_foundation_classes();
        pooled(|| {
            let gb = Held::owned(create(NIL, text("en_GB")));
            let said = |k: &str| string(value(gb.get(), text(k))).unwrap_or_default();
            assert_eq!((string(identifier(gb.get())).unwrap(), said("kCFLocaleCountryCodeKey"), said("kCFLocaleCurrencyCodeKey"), said("kCFLocaleMeasurementSystemKey")), ("en_GB".into(), "GB".into(), "GBP".into(), "U.K.".into()));
            assert_eq!(value(gb.get(), text("kCFLocaleCountryCodeKey")), value(gb.get(), text("kCFLocaleCountryCodeKey")));
            for (from, to) in [("EN-gb", "en_GB"), ("zh-hant-tw", "zh_Hant_TW"), ("de", "de")] {
                assert_eq!(string(objc_autorelease(canonical(NIL, text(from)))).as_deref(), Some(to));
            }
            let z = Held::owned(zone_named(NIL, text("Europe/London"), false));
            // January and July of 2026.
            const WINTER: f64 = 788_918_400.0;
            const SUMMER: f64 = WINTER + 181.0 * 86_400.0;
            assert_eq!((zone_seconds(z.get(), WINTER), zone_seconds(z.get(), SUMMER), zone_is_summer(z.get(), SUMMER), zone_summer_offset(z.get(), SUMMER)), (0.0, 3600.0, true, 3600.0));
            assert_eq!(string(objc_autorelease(zone_short(z.get(), SUMMER))).as_deref(), Some("BST"));
            assert!(zone_next(z.get(), WINTER) > WINTER && zone_named(NIL, text("No/Where"), false).is_null());
            assert_eq!(string(zone_name(z.get())).as_deref(), Some("Europe/London"));
            assert!(bundle_named(text("org.obuntu.none")).is_null());
        });
    }
}
