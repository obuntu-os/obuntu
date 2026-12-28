//! `NSTimeZone`, `NSDateComponents`, `NSCalendar` and `NSDateInterval`.

use crate::collections::{nsarray_from_vec, nsdata_from_bytes};
use crate::icu::{self, field, Calendar, DateFormat};
use crate::payload::{add_class_method, add_method, alloc_with_payload, define_class, get_class, payload_ref, set_payload};
use crate::strings::{nsstring_from_str, nsstring_to_string, NSRange};
use crate::url_date::{nsdate_from_reference, nsdate_from_unix_secs, nsdate_to_unix_secs};
use obuntu_abi_objc::dispatch::{objc_autorelease, objc_release, objc_retain};
use obuntu_abi_objc::runtime::{objc_msgSend, objc_opt_isKindOfClass};
use obuntu_abi_objc::selector::intern_sel;
use std::ffi::{c_char, c_void};
use std::sync::Mutex;

type Id = *mut c_void;
type Sel = *const c_char;
const NIL: Id = std::ptr::null_mut();

fn new<T: 'static>(class: &str, value: T) -> Id {
    objc_autorelease(alloc_with_payload(get_class(class), value))
}
fn text(s: &str) -> Id {
    objc_autorelease(nsstring_from_str(s))
}
fn is_a(object: Id, class: &str) -> bool {
    !object.is_null() && objc_opt_isKindOfClass(object, get_class(class))
}
/// A reference that is given back when dropped.
pub struct Held(usize);
impl Held {
    pub fn new(o: Id) -> Held {
        Held(if o.is_null() { 0 } else { objc_retain(o) as usize })
    }
    /// Nothing, for places that are there from the start.
    pub const fn none() -> Held {
        Held(0)
    }
    /// Takes over a reference that the caller has.
    pub fn owned(o: Id) -> Held {
        Held(o as usize)
    }
    pub fn get(&self) -> Id {
        self.0 as Id
    }
}
impl std::fmt::Debug for Held {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:p}", self.get())
    }
}
impl Default for Held {
    fn default() -> Held {
        Held(0)
    }
}
impl Clone for Held {
    fn clone(&self) -> Held {
        Held::new(self.get())
    }
}
impl Drop for Held {
    fn drop(&mut self) {
        if self.0 != 0 {
            objc_release(self.0 as Id);
        }
    }
}
fn now() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64())
}
fn date(millis: f64) -> Id {
    objc_autorelease(nsdate_from_unix_secs(millis / 1000.0))
}
fn millis(date: Id) -> f64 {
    nsdate_to_unix_secs(date).unwrap_or_default() * 1000.0
}

// ---------------------------------------------------------------- NSTimeZone

struct Zone(String);

fn default_zone() -> &'static Mutex<Option<String>> {
    static D: Mutex<Option<String>> = Mutex::new(None);
    &D
}
/// The zone's name, or that of the default zone for nil.
pub(crate) fn zone_name(zone: *const c_void) -> String {
    if is_a(zone as Id, "NSTimeZone") {
        if let Some(z) = unsafe { payload_ref::<Zone>(zone) } {
            return z.0.clone();
        }
    }
    default_zone().lock().unwrap().clone().unwrap_or_else(icu::host_zone)
}
fn zone(name: String) -> Id {
    new("NSTimeZone", Zone(name))
}
/// The zone's calendar at a time.
fn zone_at(this: Id, at: Id) -> Calendar {
    let c = Calendar::new(&zone_name(this), "en");
    c.set_time(if at.is_null() { now() * 1000.0 } else { millis(at) });
    c
}
fn offset_of(c: &Calendar) -> isize {
    ((c.get(field::ZONE_OFFSET) + c.get(field::DST_OFFSET)) / 1000) as isize
}
fn fixed_zone_name(seconds: isize) -> String {
    let (sign, s) = (if seconds < 0 { '-' } else { '+' }, seconds.unsigned_abs());
    if s < 30 { "GMT".into() } else { format!("GMT{sign}{:02}{:02}", s / 3600, s / 60 % 60) }
}
/// The zones abbreviations stand for, as `abbreviationDictionary` has them.
const ABBREVIATIONS: &[(&str, &str)] = &[
    ("ADT", "America/Halifax"), ("AKDT", "America/Juneau"), ("AKST", "America/Juneau"), ("ART", "America/Argentina/Buenos_Aires"),
    ("AST", "America/Halifax"), ("BDT", "Asia/Dhaka"), ("BRST", "America/Sao_Paulo"), ("BRT", "America/Sao_Paulo"),
    ("BST", "Europe/London"), ("CAT", "Africa/Harare"), ("CDT", "America/Chicago"), ("CEST", "Europe/Paris"),
    ("CET", "Europe/Paris"), ("CLST", "America/Santiago"), ("CLT", "America/Santiago"), ("COT", "America/Bogota"),
    ("CST", "America/Chicago"), ("EAT", "Africa/Addis_Ababa"), ("EDT", "America/New_York"), ("EEST", "Europe/Athens"),
    ("EET", "Europe/Athens"), ("EST", "America/New_York"), ("GMT", "GMT"), ("GST", "Asia/Dubai"), ("HKT", "Asia/Hong_Kong"),
    ("HST", "Pacific/Honolulu"), ("ICT", "Asia/Bangkok"), ("IRST", "Asia/Tehran"), ("IST", "Asia/Calcutta"),
    ("JST", "Asia/Tokyo"), ("KST", "Asia/Seoul"), ("MDT", "America/Denver"), ("MSD", "Europe/Moscow"), ("MSK", "Europe/Moscow"),
    ("MST", "America/Phoenix"), ("NDT", "America/St_Johns"), ("NST", "America/St_Johns"), ("NZDT", "Pacific/Auckland"),
    ("NZST", "Pacific/Auckland"), ("PDT", "America/Los_Angeles"), ("PET", "America/Lima"), ("PHT", "Asia/Manila"),
    ("PKT", "Asia/Karachi"), ("PST", "America/Los_Angeles"), ("SGT", "Asia/Singapore"), ("TRT", "Europe/Istanbul"),
    ("UTC", "UTC"), ("WAT", "Africa/Lagos"), ("WEST", "Europe/Lisbon"), ("WET", "Europe/Lisbon"), ("WIT", "Asia/Jakarta"),
];

extern "C-unwind" fn tz_system(_: Id, _: Sel) -> Id {
    zone(icu::host_zone())
}
extern "C-unwind" fn tz_default(_: Id, _: Sel) -> Id {
    zone(zone_name(NIL))
}
extern "C-unwind" fn tz_set_default(_: Id, _: Sel, z: Id) {
    let name = (!z.is_null()).then(|| zone_name(z));
    *default_zone().lock().unwrap() = name;
}
extern "C-unwind" fn tz_reset(_: Id, _: Sel) {}
fn valid(name: Id) -> Option<String> {
    let n = nsstring_to_string(name)?;
    // `GMT+1` and the like are offsets, whose names Foundation writes in full.
    if let Some(o) = n.strip_prefix("GMT").or_else(|| n.strip_prefix("UTC")).filter(|o| o.starts_with(['+', '-'])) {
        let digits: String = o[1..].chars().filter(|c| *c != ':').collect();
        let v: isize = digits.parse().ok()?;
        let s = if digits.len() <= 2 { v * 3600 } else { v / 100 * 3600 + v % 100 * 60 };
        return (s <= 18 * 3600).then(|| fixed_zone_name(if o.starts_with('-') { -s } else { s }));
    }
    icu::known_zone(&n).then_some(n)
}
extern "C-unwind" fn tz_named(_: Id, _: Sel, name: Id) -> Id {
    valid(name).map_or(NIL, zone)
}
extern "C-unwind" fn tz_init(this: Id, _: Sel, name: Id) -> Id {
    match valid(name) {
        Some(n) => {
            set_payload(this, Zone(n));
            this
        }
        None => {
            objc_release(this);
            NIL
        }
    }
}
extern "C-unwind" fn tz_abbreviated(_: Id, _: Sel, name: Id) -> Id {
    let n = nsstring_to_string(name).unwrap_or_default().to_uppercase();
    match ABBREVIATIONS.iter().find(|(a, _)| *a == n) {
        Some((_, z)) => zone((*z).into()),
        None => valid(text(&n)).map_or(NIL, zone),
    }
}
extern "C-unwind" fn tz_fixed(_: Id, _: Sel, seconds: isize) -> Id {
    if seconds.unsigned_abs() > 18 * 3600 { NIL } else { zone(fixed_zone_name(seconds)) }
}
extern "C-unwind" fn tz_name(this: Id, _: Sel) -> Id {
    text(&zone_name(this))
}
extern "C-unwind" fn tz_names(_: Id, _: Sel) -> Id {
    objc_autorelease(nsarray_from_vec(icu::zones().iter().filter(|z| z.contains('/') || *z == "GMT").map(|z| text(z)).collect()))
}
extern "C-unwind" fn tz_offset(this: Id, _: Sel) -> isize {
    offset_of(&zone_at(this, NIL))
}
extern "C-unwind" fn tz_offset_at(this: Id, _: Sel, at: Id) -> isize {
    offset_of(&zone_at(this, at))
}
fn abbreviation(c: &Calendar) -> Id {
    text(&c.zone_name(&crate::system::current_locale_identifier(), true, c.is_daylight()))
}
extern "C-unwind" fn tz_abbreviation(this: Id, _: Sel) -> Id {
    abbreviation(&zone_at(this, NIL))
}
extern "C-unwind" fn tz_abbreviation_at(this: Id, _: Sel, at: Id) -> Id {
    abbreviation(&zone_at(this, at))
}
extern "C-unwind" fn tz_is_daylight(this: Id, _: Sel) -> bool {
    zone_at(this, NIL).is_daylight()
}
extern "C-unwind" fn tz_is_daylight_at(this: Id, _: Sel, at: Id) -> bool {
    zone_at(this, at).is_daylight()
}
extern "C-unwind" fn tz_daylight_offset(this: Id, _: Sel) -> f64 {
    zone_at(this, NIL).get(field::DST_OFFSET) as f64 / 1000.0
}
extern "C-unwind" fn tz_daylight_offset_at(this: Id, _: Sel, at: Id) -> f64 {
    zone_at(this, at).get(field::DST_OFFSET) as f64 / 1000.0
}
extern "C-unwind" fn tz_next(this: Id, _: Sel) -> Id {
    zone_at(this, NIL).next_transition().map_or(NIL, date)
}
extern "C-unwind" fn tz_next_after(this: Id, _: Sel, at: Id) -> Id {
    zone_at(this, at).next_transition().map_or(NIL, date)
}
extern "C-unwind" fn tz_localized_name(this: Id, _: Sel, style: usize, locale: Id) -> Id {
    // Standard, short standard, daylight saving, short daylight saving, generic, short generic.
    let (short, daylight) = (style & 1 != 0, matches!(style, 2 | 3));
    text(&zone_at(this, NIL).zone_name(&locale_id(locale), short, daylight))
}
extern "C-unwind" fn tz_equal(this: Id, _: Sel, other: Id) -> bool {
    this == other || is_a(other, "NSTimeZone") && zone_name(this) == zone_name(other)
}
extern "C-unwind" fn tz_hash(this: Id, _: Sel) -> usize {
    objc_msgSend(text(&zone_name(this)), intern_sel("hash"), 0, 0, 0, 0) as usize
}
extern "C-unwind" fn tz_description(this: Id, _: Sel) -> Id {
    let c = zone_at(this, NIL);
    let short = nsstring_to_string(abbreviation(&c)).unwrap_or_default();
    let daylight = if c.is_daylight() { " (Daylight)" } else { "" };
    text(&format!("{} ({short}) offset {}{daylight}", zone_name(this), offset_of(&c)))
}
extern "C-unwind" fn tz_data(this: Id, _: Sel) -> Id {
    let bytes = std::fs::read(std::path::Path::new("/usr/share/zoneinfo").join(zone_name(this))).unwrap_or_default();
    objc_autorelease(nsdata_from_bytes(&bytes))
}

/// The identifier of an `NSLocale`, or of the user's own for nil.
pub(crate) fn locale_id(locale: Id) -> String {
    if locale.is_null() {
        return crate::system::current_locale_identifier();
    }
    nsstring_to_string(objc_msgSend(locale, intern_sel("localeIdentifier"), 0, 0, 0, 0)).unwrap_or_default()
}

// ---------------------------------------------------------------- NSDateComponents

/// `NSCalendarUnit`, the component's name and the calendar field it is.
const UNITS: [(usize, &str, i32); 15] = [
    (1 << 1, "era", field::ERA),
    (1 << 2, "year", field::YEAR),
    (1 << 14, "yearForWeekOfYear", field::YEAR_FOR_WEEK),
    (1 << 11, "quarter", field::MONTH),
    (1 << 3, "month", field::MONTH),
    (1 << 13, "weekOfYear", field::WEEK_OF_YEAR),
    (1 << 12, "weekOfMonth", field::WEEK_OF_MONTH),
    (1 << 10, "weekdayOrdinal", field::WEEKDAY_ORDINAL),
    (1 << 16, "dayOfYear", field::DAY_OF_YEAR),
    (1 << 4, "day", field::DAY),
    (1 << 9, "weekday", field::WEEKDAY),
    (1 << 5, "hour", field::HOUR),
    (1 << 6, "minute", field::MINUTE),
    (1 << 7, "second", field::SECOND),
    (1 << 15, "nanosecond", field::MILLISECOND),
];
const ERA: usize = 0;
const YEAR: usize = 1;
const WEEK_YEAR: usize = 2;
const QUARTER: usize = 3;
const MONTH: usize = 4;
const WEEK_OF_YEAR: usize = 5;
const WEEK_OF_MONTH: usize = 6;
const WEEKDAY_ORDINAL: usize = 7;
const DAY_OF_YEAR: usize = 8;
const DAY: usize = 9;
const WEEKDAY: usize = 10;
const HOUR: usize = 11;
const MINUTE: usize = 12;
const SECOND: usize = 13;
const NANOSECOND: usize = 14;

/// The place of a unit in [`UNITS`].
fn unit(flag: usize) -> Option<usize> {
    // `NSCalendarUnitWeek`, of old, was the week of the year.
    let flag = if flag == 1 << 8 { 1 << 13 } else { flag };
    UNITS.iter().position(|u| u.0 == flag)
}

/// A component nobody set.
const UNDEFINED: i64 = i64::MAX;

#[derive(Clone)]
struct Components {
    values: [i64; 15],
    leap_month: bool,
    calendar: Held,
    zone: Held,
}
impl Default for Components {
    fn default() -> Self {
        Components { values: [UNDEFINED; 15], leap_month: false, calendar: Held(0), zone: Held(0) }
    }
}
impl Components {
    fn has(&self, i: usize) -> bool {
        self.values[i] != UNDEFINED
    }
}
fn components(o: Id) -> Components {
    if !is_a(o, "NSDateComponents") {
        return Components::default();
    }
    unsafe { payload_ref::<Mutex<Components>>(o) }.map(|c| c.lock().unwrap().clone()).unwrap_or_default()
}
fn change(o: Id, f: impl FnOnce(&mut Components)) {
    if let Some(c) = unsafe { crate::payload::payload_init_if_null::<Mutex<Components>>(o) } {
        f(&mut c.lock().unwrap());
    }
}
extern "C-unwind" fn dc_init(this: Id, _: Sel) -> Id {
    change(this, |_| ());
    this
}
extern "C-unwind" fn dc_get<const I: usize>(this: Id, _: Sel) -> isize {
    components(this).values[I] as isize
}
extern "C-unwind" fn dc_set<const I: usize>(this: Id, _: Sel, v: isize) {
    change(this, |c| c.values[I] = v as i64);
}
extern "C-unwind" fn dc_value(this: Id, _: Sel, flag: usize) -> isize {
    unit(flag).map_or(UNDEFINED, |i| components(this).values[i]) as isize
}
extern "C-unwind" fn dc_set_value(this: Id, _: Sel, v: isize, flag: usize) {
    if let Some(i) = unit(flag) {
        change(this, |c| c.values[i] = v as i64);
    }
}
extern "C-unwind" fn dc_calendar(this: Id, _: Sel) -> Id {
    components(this).calendar.get()
}
extern "C-unwind" fn dc_set_calendar(this: Id, _: Sel, v: Id) {
    change(this, |c| c.calendar = Held::new(v));
}
extern "C-unwind" fn dc_zone(this: Id, _: Sel) -> Id {
    components(this).zone.get()
}
extern "C-unwind" fn dc_set_zone(this: Id, _: Sel, v: Id) {
    change(this, |c| c.zone = Held::new(v));
}
extern "C-unwind" fn dc_leap(this: Id, _: Sel) -> bool {
    components(this).leap_month
}
extern "C-unwind" fn dc_set_leap(this: Id, _: Sel, v: bool) {
    change(this, |c| c.leap_month = v);
}
extern "C-unwind" fn dc_date(this: Id, _: Sel) -> Id {
    let c = components(this);
    match c.calendar.0 {
        0 => NIL,
        _ => settings(c.calendar.get()).date_of(&c).map_or(NIL, date),
    }
}
extern "C-unwind" fn dc_is_valid(this: Id, _: Sel) -> bool {
    let c = components(this);
    c.calendar.0 != 0 && settings(c.calendar.get()).matches_itself(&c)
}
extern "C-unwind" fn dc_copy(this: Id, _: Sel, _zone: usize) -> Id {
    alloc_with_payload(get_class("NSDateComponents"), Mutex::new(components(this)))
}
extern "C-unwind" fn dc_equal(this: Id, _: Sel, other: Id) -> bool {
    this == other || is_a(other, "NSDateComponents") && {
        let (a, b) = (components(this), components(other));
        a.values == b.values && a.leap_month == b.leap_month
    }
}
extern "C-unwind" fn dc_hash(this: Id, _: Sel) -> usize {
    components(this).values.iter().fold(17, |h, &v| if v == UNDEFINED { h } else { h.wrapping_mul(31).wrapping_add(v as usize) })
}
extern "C-unwind" fn dc_description(this: Id, _: Sel) -> Id {
    let c = components(this);
    let lines: String = UNITS.iter().zip(c.values).filter(|(_, v)| *v != UNDEFINED).map(|(u, v)| format!("    {}: {v}\n", u.1)).collect();
    text(&format!("<NSDateComponents: {this:p}>\n{lines}"))
}

// ---------------------------------------------------------------- NSCalendar

#[derive(Clone)]
struct Settings {
    identifier: String,
    /// The default zone when empty: it may change.
    zone: Held,
    locale: Held,
    /// 0: as the locale has it.
    first_weekday: i64,
    first_week_days: i64,
}
impl Default for Settings {
    fn default() -> Self {
        Settings { identifier: "gregorian".into(), zone: Held(0), locale: Held(0), first_weekday: 0, first_week_days: 0 }
    }
}
fn settings(calendar: Id) -> Settings {
    if !is_a(calendar, "NSCalendar") {
        return Settings::default();
    }
    unsafe { payload_ref::<Mutex<Settings>>(calendar) }.map(|c| c.lock().unwrap().clone()).unwrap_or_default()
}
fn adjust(calendar: Id, f: impl FnOnce(&mut Settings)) {
    if let Some(c) = unsafe { crate::payload::payload_init_if_null::<Mutex<Settings>>(calendar) } {
        f(&mut c.lock().unwrap());
    }
}
/// The kinds of calendar there are.
const KINDS: &[&str] = &[
    "gregorian", "buddhist", "chinese", "coptic", "ethiopic", "ethiopic-amete-alem", "hebrew", "iso8601", "indian", "islamic",
    "islamic-civil", "japanese", "persian", "roc", "islamic-tbla", "islamic-umalqura",
];

/// What makes a date match components, from large to small, and what may stay open.
const DATE_PARTS: [usize; 11] = [ERA, YEAR, WEEK_YEAR, QUARTER, MONTH, WEEK_OF_YEAR, WEEK_OF_MONTH, WEEKDAY_ORDINAL, DAY_OF_YEAR, DAY, WEEKDAY];

/// The locale a calendar's dates are written in (none: with the kind of calendar alone).
pub(crate) fn locale_with_calendar(locale: &str, calendar: Id) -> String {
    let kind = settings(calendar).identifier;
    if calendar.is_null() { locale.to_owned() } else { format!("{}@calendar={kind}", locale.split('@').next().unwrap_or_default()) }
}

impl Settings {
    fn locale(&self) -> String {
        let id = locale_id(self.locale.get());
        let base = id.split('@').next().unwrap_or_default().to_owned();
        match self.identifier.as_str() {
            "gregorian" => format!("{base}@calendar=gregorian"),
            k => format!("{base}@calendar={k}"),
        }
    }
    fn open_in(&self, zone: Id) -> Calendar {
        let zone = if zone.is_null() { self.zone.get() } else { zone };
        let c = Calendar::new(&zone_name(zone), &self.locale());
        if self.first_weekday != 0 {
            c.set_first_weekday(self.first_weekday);
        }
        if self.first_week_days != 0 {
            c.set_first_week_days(self.first_week_days);
        }
        c
    }
    fn at(&self, millis: f64) -> Calendar {
        let c = self.open_in(NIL);
        c.set_time(millis);
        c
    }

    fn value(&self, c: &Calendar, i: usize, millis: f64) -> i64 {
        let v = c.get(UNITS[i].2);
        match i {
            MONTH => v + 1,
            QUARTER => v / 3 + 1,
            NANOSECOND => ((millis / 1000.0).rem_euclid(1.0) * 1e9).round() as i64,
            _ => v,
        }
    }

    /// The time components give, in milliseconds since 1970.
    fn date_of(&self, c: &Components) -> Option<f64> {
        let cal = self.open_in(c.zone.get());
        cal.clear();
        if !c.has(YEAR) && !c.has(WEEK_YEAR) {
            cal.set(field::YEAR, 1);
        }
        for (i, u) in UNITS.iter().enumerate() {
            match i {
                _ if !c.has(i) => {}
                NANOSECOND => {}
                MONTH => cal.set(u.2, c.values[i] - 1),
                QUARTER if c.has(MONTH) => {}
                QUARTER => cal.set(u.2, (c.values[i] - 1) * 3),
                _ => cal.set(u.2, c.values[i]),
            }
        }
        let nanos = if c.has(NANOSECOND) { c.values[NANOSECOND] as f64 / 1e6 } else { 0.0 };
        Some(cal.time() + nanos)
    }
    fn matches_itself(&self, c: &Components) -> bool {
        let Some(t) = self.date_of(c) else { return false };
        let cal = self.open_in(c.zone.get());
        cal.set_time(t);
        (0..15).all(|i| !c.has(i) || i == NANOSECOND || self.value(&cal, i, t) == c.values[i])
    }

    fn components(&self, flags: usize, millis: f64) -> Components {
        let c = self.at(millis);
        let mut out = Components::default();
        for (i, u) in UNITS.iter().enumerate() {
            if flags & u.0 != 0 || i == WEEK_OF_YEAR && flags & 1 << 8 != 0 {
                out.values[i] = self.value(&c, i, millis);
            }
        }
        if flags & 1 << 20 != 0 {
            let copy = Mutex::new(self.clone());
            out.calendar = Held::new(new("NSCalendar", copy));
        }
        if flags & 1 << 21 != 0 {
            out.zone = Held::new(zone(zone_name(self.zone.get())));
        }
        out
    }

    /// How far `to` is from `from` in the given units, largest first.
    fn difference(&self, flags: usize, from: f64, to: f64) -> Components {
        let c = self.at(from);
        let mut out = Components::default();
        for (i, u) in UNITS.iter().enumerate().filter(|(_, u)| flags & u.0 != 0) {
            out.values[i] = match i {
                QUARTER => {
                    let copy = self.at(c.time());
                    let quarters = copy.advance_to(to, field::MONTH) / 3;
                    c.add(field::MONTH, quarters * 3);
                    quarters
                }
                NANOSECOND => ((to - c.time()) * 1e6).round() as i64,
                WEEKDAY | DAY_OF_YEAR => c.advance_to(to, field::DAY),
                WEEKDAY_ORDINAL | WEEK_OF_MONTH => c.advance_to(to, field::WEEK_OF_YEAR),
                _ => c.advance_to(to, u.2),
            };
        }
        out
    }

    fn add(&self, i: usize, amount: i64, millis: f64, wrapping: bool) -> f64 {
        let c = self.at(millis);
        // Below a millisecond the calendar does not see.
        let rest = millis - millis.floor();
        let (f, n) = match i {
            NANOSECOND => return millis + amount as f64 / 1e6,
            QUARTER => (field::MONTH, amount * 3),
            WEEKDAY | DAY_OF_YEAR => (field::DAY, amount),
            WEEK_OF_MONTH | WEEKDAY_ORDINAL => (field::WEEK_OF_YEAR, amount),
            _ => (UNITS[i].2, amount),
        };
        if wrapping { c.roll(f, n) } else { c.add(f, n) }
        c.time() + rest
    }

    /// Where the unit that holds a time begins.
    fn start(&self, i: usize, millis: f64) -> f64 {
        let c = self.at(millis);
        if i == NANOSECOND {
            return millis;
        }
        c.set(field::MILLISECOND, 0);
        if i == SECOND {
            return c.time();
        }
        c.set(field::SECOND, 0);
        if i == MINUTE {
            return c.time();
        }
        c.set(field::MINUTE, 0);
        if i == HOUR {
            return c.time();
        }
        c.set(field::HOUR, 0);
        match i {
            WEEK_OF_YEAR | WEEK_OF_MONTH | WEEKDAY_ORDINAL => c.add(field::DAY, -((c.get(field::WEEKDAY) - c.first_weekday()).rem_euclid(7))),
            WEEK_YEAR => {
                c.set(field::WEEK_OF_YEAR, 1);
                c.set(field::WEEKDAY, c.first_weekday());
            }
            MONTH => c.set(field::DAY, 1),
            QUARTER => {
                let month = c.get(field::MONTH);
                c.set(field::DAY, 1);
                c.set(field::MONTH, month - month % 3);
            }
            YEAR => c.set(field::DAY_OF_YEAR, 1),
            ERA => {
                // Eras are long: this one began with its year 1.
                c.set(field::YEAR, 1);
                c.set(field::DAY_OF_YEAR, 1);
            }
            _ => {}
        }
        c.time()
    }
    /// Start and end of the unit that holds a time.
    fn interval(&self, i: usize, millis: f64) -> (f64, f64) {
        let start = self.start(i, millis);
        let whole = if matches!(i, WEEK_OF_MONTH | WEEKDAY_ORDINAL) { WEEK_OF_YEAR } else { i };
        (start, if i == NANOSECOND { start + 1e-6 } else { self.add(whole, 1, start, false) })
    }
    fn same(&self, i: usize, a: f64, b: f64) -> bool {
        self.start(i, a) == self.start(i, b)
    }

    /// The values a unit takes within a larger one.
    fn range(&self, small: usize, large: usize, millis: f64) -> Option<(i64, i64)> {
        if small <= large && !(small == WEEKDAY && large == WEEKDAY) || small == ERA {
            return None;
        }
        let c = self.at(millis);
        Some(match (small, large) {
            (HOUR, _) => (0, 24),
            (MINUTE | SECOND, _) => (0, 60),
            (NANOSECOND, _) => (0, 1_000_000_000),
            (WEEKDAY, _) => (1, 8),
            (MONTH, QUARTER) => {
                let first = c.get(field::MONTH) / 3 * 3 + 1;
                (first, first + 3)
            }
            (QUARTER, _) => (1, 5),
            (MONTH, _) => {
                let (a, b) = c.limits(field::MONTH);
                (a + 1, b + 2)
            }
            // Days of the year, whatever they are called.
            (DAY | DAY_OF_YEAR, YEAR | WEEK_YEAR) => (1, c.limits(field::DAY_OF_YEAR).1 + 1),
            (DAY, WEEK_OF_YEAR | WEEK_OF_MONTH) => {
                let (from, to) = self.interval(WEEK_OF_YEAR, millis);
                let (month_from, month_to) = self.interval(MONTH, millis);
                let first = self.at(from.max(month_from)).get(field::DAY);
                (first, self.at(to.min(month_to) - 1.0).get(field::DAY) + 1)
            }
            _ => {
                let (a, b) = c.limits(UNITS[small].2);
                (a, b + 1)
            }
        })
    }
    /// The number, from 1, of the small unit within the large one.
    fn ordinal(&self, small: usize, large: usize, millis: f64) -> Option<i64> {
        let start = self.start(large, millis);
        let c = self.at(start);
        Some(1 + match small {
            NANOSECOND => ((millis - start) * 1e6) as i64,
            QUARTER => c.advance_to(millis, field::MONTH) / 3,
            WEEK_OF_YEAR | WEEK_OF_MONTH => {
                let first = self.at(self.start(WEEK_OF_YEAR, start));
                first.advance_to(millis, field::WEEK_OF_YEAR)
            }
            WEEKDAY | DAY_OF_YEAR => c.advance_to(millis, field::DAY),
            ERA => return None,
            _ => c.advance_to(millis, UNITS[small].2),
        })
    }

    /// The first time after `from` (or the last before it) whose components are those given.
    fn next(&self, from: f64, want: &Components, backwards: bool) -> Option<f64> {
        let step = if backwards { -1 } else { 1 };
        let finest = (0..15).filter(|&i| want.has(i)).max()?;
        // Parts smaller than those asked for are at their start.
        let time = |i: usize, all: i64| match want.has(i) {
            true => vec![want.values[i]],
            false if i > finest || finest < HOUR => vec![0],
            false => (0..all).collect(),
        };
        let (hours, minutes, seconds) = (time(HOUR, 24), time(MINUTE, 60), time(SECOND, 60));
        let nanos = if want.has(NANOSECOND) { want.values[NANOSECOND] as f64 / 1e6 } else { 0.0 };
        let dates: Vec<usize> = DATE_PARTS.iter().copied().filter(|&i| want.has(i)).collect();
        let finest_date = dates.iter().copied().max();
        // Only a unit's first day will do when no day is named.
        let whole = finest_date.filter(|&i| i < DAY_OF_YEAR && i != WEEKDAY_ORDINAL && finest < HOUR);
        let mut day = self.start(DAY, from);
        // Everything repeats within 400 years; weekdays and leap days much sooner.
        for _ in 0..366 * 401 {
            let c = self.at(day);
            let fits = dates.iter().all(|&i| self.value(&c, i, day) == want.values[i]);
            if fits && whole.is_none_or(|i| self.start(i, day) == day) {
                let mut found = None;
                'times: for &h in &hours {
                    // Skips what cannot be in time without looking at every second of the day.
                    if !backwards && day + (h + 2) as f64 * 3_600_000.0 < from {
                        continue;
                    }
                    for &m in &minutes {
                        for &s in &seconds {
                            let t = self.at(day);
                            t.set(field::HOUR, h);
                            t.set(field::MINUTE, m);
                            t.set(field::SECOND, s);
                            let t = t.time() + nanos;
                            if !backwards && t > from {
                                found = Some(t);
                                break 'times;
                            }
                            if backwards && t < from {
                                found = Some(t);
                            } else if backwards {
                                break 'times;
                            }
                        }
                    }
                }
                if found.is_some() {
                    return found;
                }
            }
            // From noon, so that a day of 23 or 25 hours is still one day.
            let next = self.start(DAY, self.add(DAY, step, day + 43_200_000.0, false));
            let past_era = want.has(YEAR) && !want.has(ERA) && {
                let y = self.at(next).get(field::YEAR);
                if backwards { y < want.values[YEAR] } else { y > want.values[YEAR] }
            };
            if past_era {
                return None;
            }
            day = next;
        }
        None
    }
}

fn new_calendar(s: Settings) -> Id {
    new("NSCalendar", Mutex::new(s))
}
extern "C-unwind" fn cal_current(_: Id, _: Sel) -> Id {
    new_calendar(Settings::default())
}
fn kind(identifier: Id) -> Option<String> {
    nsstring_to_string(identifier).filter(|k| KINDS.contains(&k.as_str()))
}
extern "C-unwind" fn cal_with(_: Id, _: Sel, identifier: Id) -> Id {
    kind(identifier).map_or(NIL, |identifier| new_calendar(Settings { identifier, ..Default::default() }))
}
extern "C-unwind" fn cal_init(this: Id, _: Sel, identifier: Id) -> Id {
    match kind(identifier) {
        Some(identifier) => {
            set_payload(this, Mutex::new(Settings { identifier, ..Default::default() }));
            this
        }
        None => {
            objc_release(this);
            NIL
        }
    }
}
extern "C-unwind" fn cal_identifier(this: Id, _: Sel) -> Id {
    text(&settings(this).identifier)
}
extern "C-unwind" fn cal_zone(this: Id, _: Sel) -> Id {
    match settings(this).zone.get() {
        z if z.is_null() => zone(zone_name(NIL)),
        z => objc_autorelease(objc_retain(z)),
    }
}
extern "C-unwind" fn cal_set_zone(this: Id, _: Sel, z: Id) {
    adjust(this, |s| s.zone = Held::new(z));
}
extern "C-unwind" fn cal_locale(this: Id, _: Sel) -> Id {
    match settings(this).locale.get() {
        l if l.is_null() => objc_msgSend(get_class("NSLocale") as Id, intern_sel("currentLocale"), 0, 0, 0, 0),
        l => objc_autorelease(objc_retain(l)),
    }
}
extern "C-unwind" fn cal_set_locale(this: Id, _: Sel, l: Id) {
    adjust(this, |s| s.locale = Held::new(l));
}
extern "C-unwind" fn cal_first_weekday(this: Id, _: Sel) -> usize {
    settings(this).at(0.0).first_weekday() as usize
}
extern "C-unwind" fn cal_set_first_weekday(this: Id, _: Sel, v: usize) {
    adjust(this, |s| s.first_weekday = v as i64);
}
extern "C-unwind" fn cal_first_week_days(this: Id, _: Sel) -> usize {
    settings(this).at(0.0).first_week_days() as usize
}
extern "C-unwind" fn cal_set_first_week_days(this: Id, _: Sel, v: usize) {
    adjust(this, |s| s.first_week_days = v as i64);
}
extern "C-unwind" fn cal_copy(this: Id, _: Sel, _zone: usize) -> Id {
    alloc_with_payload(get_class("NSCalendar"), Mutex::new(settings(this)))
}
extern "C-unwind" fn cal_equal(this: Id, _: Sel, other: Id) -> bool {
    this == other || is_a(other, "NSCalendar") && {
        let (a, b) = (settings(this), settings(other));
        let (x, y) = (a.at(0.0), b.at(0.0));
        a.locale() == b.locale() && zone_name(a.zone.get()) == zone_name(b.zone.get()) && x.first_weekday() == y.first_weekday() && x.first_week_days() == y.first_week_days()
    }
}
extern "C-unwind" fn cal_hash(this: Id, _: Sel) -> usize {
    objc_msgSend(text(&settings(this).identifier), intern_sel("hash"), 0, 0, 0, 0) as usize
}

fn give(c: Components) -> Id {
    new("NSDateComponents", Mutex::new(c))
}
extern "C-unwind" fn cal_components(this: Id, _: Sel, flags: usize, at: Id) -> Id {
    give(settings(this).components(flags, millis(at)))
}
extern "C-unwind" fn cal_components_in_zone(this: Id, _: Sel, z: Id, at: Id) -> Id {
    let mut s = settings(this);
    s.zone = Held::new(z);
    give(s.components(usize::MAX, millis(at)))
}
extern "C-unwind" fn cal_component(this: Id, _: Sel, flag: usize, at: Id) -> isize {
    unit(flag).map_or(UNDEFINED, |i| settings(this).components(UNITS[i].0, millis(at)).values[i]) as isize
}
extern "C-unwind" fn cal_difference(this: Id, _: Sel, flags: usize, from: Id, to: Id, _options: usize) -> Id {
    give(settings(this).difference(flags, millis(from), millis(to)))
}
extern "C-unwind" fn cal_difference_of(this: Id, _: Sel, flags: usize, from: Id, to: Id, _options: usize) -> Id {
    let cal = settings(this);
    let (a, b) = (cal.date_of(&components(from)), cal.date_of(&components(to)));
    give(cal.difference(flags, a.unwrap_or_default(), b.unwrap_or_default()))
}
extern "C-unwind" fn cal_date_of(this: Id, _: Sel, c: Id) -> Id {
    settings(this).date_of(&components(c)).map_or(NIL, date)
}
const WRAP: usize = 1;
const BACKWARDS: usize = 1 << 2;
extern "C-unwind" fn cal_adding(this: Id, _: Sel, c: Id, to: Id, options: usize) -> Id {
    let (s, c, mut t) = (settings(this), components(c), millis(to));
    for i in (0..15).filter(|&i| c.has(i)) {
        t = s.add(i, c.values[i], t, options & WRAP != 0);
    }
    date(t)
}
extern "C-unwind" fn cal_adding_unit(this: Id, _: Sel, flag: usize, value: isize, to: Id, options: usize) -> Id {
    unit(flag).map_or(NIL, |i| date(settings(this).add(i, value as i64, millis(to), options & WRAP != 0)))
}
extern "C-unwind" fn cal_range(this: Id, _: Sel, small: usize, large: usize, at: Id) -> NSRange {
    let range = unit(small).zip(unit(large)).and_then(|(s, l)| settings(this).range(s, l, millis(at)));
    match range {
        Some((a, b)) => NSRange { location: a as usize, length: (b - a) as usize },
        None => NSRange { location: isize::MAX as usize, length: 0 },
    }
}
extern "C-unwind" fn cal_any_range<const LARGEST: bool>(this: Id, _: Sel, flag: usize) -> NSRange {
    let c = settings(this).at(0.0);
    let length = unit(flag).map_or(0, |i| match i {
        DAY => if LARGEST { 31 } else { 28 },
        DAY_OF_YEAR => 365 + LARGEST as i64,
        _ => c.limits(UNITS[i].2).1 - c.limits(UNITS[i].2).0 + 1,
    });
    NSRange { location: matches!(unit(flag), Some(0..=WEEKDAY)) as usize, length: length as usize }
}
extern "C-unwind" fn cal_unit_interval(this: Id, _: Sel, flag: usize, start: *mut Id, length: *mut f64, at: Id) -> bool {
    let Some(i) = unit(flag) else { return false };
    let (a, b) = settings(this).interval(i, millis(at));
    unsafe {
        if !start.is_null() {
            *start = date(a);
        }
        if !length.is_null() {
            *length = (b - a) / 1000.0;
        }
    }
    true
}
extern "C-unwind" fn cal_ordinal(this: Id, _: Sel, small: usize, large: usize, at: Id) -> isize {
    let n = unit(small).zip(unit(large)).and_then(|(s, l)| settings(this).ordinal(s, l, millis(at)));
    n.map_or(isize::MAX, |n| n as isize)
}
extern "C-unwind" fn cal_start_of_day(this: Id, _: Sel, at: Id) -> Id {
    date(settings(this).start(DAY, millis(at)))
}
extern "C-unwind" fn cal_same_day(this: Id, _: Sel, a: Id, b: Id) -> bool {
    settings(this).same(DAY, millis(a), millis(b))
}
extern "C-unwind" fn cal_same(this: Id, _: Sel, a: Id, b: Id, flag: usize) -> bool {
    unit(flag).is_some_and(|i| settings(this).same(i, millis(a), millis(b)))
}
extern "C-unwind" fn cal_compare(this: Id, _: Sel, a: Id, b: Id, flag: usize) -> isize {
    let s = settings(this);
    let at = |d| unit(flag).map_or(millis(d), |i| s.start(i, millis(d)));
    at(a).total_cmp(&at(b)) as isize
}
fn days_from_today(this: Id, at: Id, days: i64) -> bool {
    let s = settings(this);
    s.same(DAY, millis(at), s.add(DAY, days, now() * 1000.0, false))
}
extern "C-unwind" fn cal_is_today(this: Id, _: Sel, at: Id) -> bool {
    days_from_today(this, at, 0)
}
extern "C-unwind" fn cal_is_yesterday(this: Id, _: Sel, at: Id) -> bool {
    days_from_today(this, at, -1)
}
extern "C-unwind" fn cal_is_tomorrow(this: Id, _: Sel, at: Id) -> bool {
    days_from_today(this, at, 1)
}
extern "C-unwind" fn cal_is_weekend(this: Id, _: Sel, at: Id) -> bool {
    matches!(settings(this).at(millis(at)).get(field::WEEKDAY), 1 | 7)
}
extern "C-unwind" fn cal_setting_time(this: Id, _: Sel, h: isize, m: isize, s: isize, of: Id, _options: usize) -> Id {
    let c = settings(this).at(settings(this).start(DAY, millis(of)));
    c.set(field::HOUR, h as i64);
    c.set(field::MINUTE, m as i64);
    c.set(field::SECOND, s as i64);
    date(c.time())
}
fn one(i: usize, value: i64) -> Components {
    let mut c = Components::default();
    c.values[i] = value;
    c
}
extern "C-unwind" fn cal_setting(this: Id, _: Sel, flag: usize, value: isize, of: Id, options: usize) -> Id {
    let Some(i) = unit(flag) else { return NIL };
    let (s, t) = (settings(this), millis(of));
    if s.components(UNITS[i].0, t).values[i] == value as i64 {
        return of;
    }
    s.next(t, &one(i, value as i64), options & BACKWARDS != 0).map_or(NIL, date)
}
extern "C-unwind" fn cal_matches(this: Id, _: Sel, at: Id, want: Id) -> bool {
    let (want, have) = (components(want), settings(this).components(usize::MAX, millis(at)));
    (0..15).all(|i| !want.has(i) || want.values[i] == have.values[i])
}
extern "C-unwind" fn cal_next(this: Id, _: Sel, after: Id, want: Id, options: usize) -> Id {
    settings(this).next(millis(after), &components(want), options & BACKWARDS != 0).map_or(NIL, date)
}
extern "C-unwind" fn cal_next_unit(this: Id, _: Sel, after: Id, flag: usize, value: isize, options: usize) -> Id {
    let want = unit(flag).map(|i| one(i, value as i64));
    want.and_then(|w| settings(this).next(millis(after), &w, options & BACKWARDS != 0)).map_or(NIL, date)
}
extern "C-unwind" fn cal_next_time(this: Id, _: Sel, after: Id, h: isize, m: isize, s: isize, options: usize) -> Id {
    let mut want = one(HOUR, h as i64);
    want.values[MINUTE] = m as i64;
    want.values[SECOND] = s as i64;
    settings(this).next(millis(after), &want, options & BACKWARDS != 0).map_or(NIL, date)
}
// block(date, exact, &stop)
extern "C-unwind" fn cal_enumerate(this: Id, _: Sel, after: Id, want: Id, options: usize, block: Id) {
    let (s, want, mut t) = (settings(this), components(want), millis(after));
    let mut stop = false;
    while let Some(next) = s.next(t, &want, options & BACKWARDS != 0).filter(|_| !stop) {
        t = next;
        let invoke = unsafe { *(block as *const usize).add(2) };
        obuntu_abi_darwin::guest_call::call_c(invoke, &[block as u64, date(t) as u64, 1, &mut stop as *mut bool as u64]);
    }
}
/// Names of months, days, eras: `UDateFormatSymbolType`.
extern "C-unwind" fn cal_symbols<const KIND: i32>(this: Id, _: Sel) -> Id {
    let names = DateFormat::styled(0, 0, &settings(this).locale(), "GMT").symbols(KIND);
    // Days are numbered from 1; the name before the first is empty.
    objc_autorelease(nsarray_from_vec(names.iter().filter(|n| !n.is_empty()).map(|n| text(n)).collect()))
}
extern "C-unwind" fn cal_half_day<const PM: bool>(this: Id, _: Sel) -> Id {
    const AM_PMS: i32 = 5;
    text(&DateFormat::styled(0, 0, &settings(this).locale(), "GMT").symbols(AM_PMS)[PM as usize])
}

// ---------------------------------------------------------------- NSDateInterval

struct Interval(f64, f64);
fn interval(o: Id) -> (f64, f64) {
    unsafe { payload_ref::<Interval>(o) }.map_or((0.0, 0.0), |i| (i.0, i.1))
}
fn seconds(d: Id) -> f64 {
    crate::url_date::nsdate_time_interval_since_ref(d).unwrap_or_default()
}
extern "C-unwind" fn di_init(this: Id, _: Sel) -> Id {
    set_payload(this, Interval(now() - 978_307_200.0, 0.0));
    this
}
extern "C-unwind" fn di_init_length(this: Id, _: Sel, start: Id, length: f64) -> Id {
    set_payload(this, Interval(seconds(start), length));
    this
}
extern "C-unwind" fn di_init_end(this: Id, _: Sel, start: Id, end: Id) -> Id {
    set_payload(this, Interval(seconds(start), seconds(end) - seconds(start)));
    this
}
extern "C-unwind" fn di_start(this: Id, _: Sel) -> Id {
    objc_autorelease(nsdate_from_reference(interval(this).0))
}
extern "C-unwind" fn di_end(this: Id, _: Sel) -> Id {
    let (a, n) = interval(this);
    objc_autorelease(nsdate_from_reference(a + n))
}
extern "C-unwind" fn di_duration(this: Id, _: Sel) -> f64 {
    interval(this).1
}
extern "C-unwind" fn di_contains(this: Id, _: Sel, d: Id) -> bool {
    let (a, n) = interval(this);
    (a..=a + n).contains(&seconds(d))
}
extern "C-unwind" fn di_intersects(this: Id, _: Sel, other: Id) -> bool {
    let ((a, n), (b, m)) = (interval(this), interval(other));
    a <= b + m && b <= a + n
}
extern "C-unwind" fn di_intersection(this: Id, s: Sel, other: Id) -> Id {
    if !di_intersects(this, s, other) {
        return NIL;
    }
    let ((a, n), (b, m)) = (interval(this), interval(other));
    let start = a.max(b);
    new("NSDateInterval", Interval(start, (a + n).min(b + m) - start))
}
extern "C-unwind" fn di_equal(this: Id, _: Sel, other: Id) -> bool {
    is_a(other, "NSDateInterval") && interval(this) == interval(other)
}
extern "C-unwind" fn di_compare(this: Id, _: Sel, other: Id) -> isize {
    interval(this).partial_cmp(&interval(other)).map_or(0, |o| o as isize)
}

pub fn register() {
    type P = *const c_void;
    let root = get_class("NSObject");
    let tz = define_class::<Zone>("NSTimeZone", root);
    for (sel, f) in [
        ("systemTimeZone", tz_system as P), ("localTimeZone", tz_default as P), ("defaultTimeZone", tz_default as P),
        ("setDefaultTimeZone:", tz_set_default as P), ("resetSystemTimeZone", tz_reset as P), ("timeZoneWithName:", tz_named as P),
        ("timeZoneWithAbbreviation:", tz_abbreviated as P), ("timeZoneForSecondsFromGMT:", tz_fixed as P), ("knownTimeZoneNames", tz_names as P),
    ] {
        add_class_method(tz, sel, f);
    }
    for (sel, f) in [
        ("initWithName:", tz_init as P), ("name", tz_name as P), ("abbreviation", tz_abbreviation as P), ("abbreviationForDate:", tz_abbreviation_at as P),
        ("secondsFromGMT", tz_offset as P), ("secondsFromGMTForDate:", tz_offset_at as P), ("isDaylightSavingTime", tz_is_daylight as P),
        ("isDaylightSavingTimeForDate:", tz_is_daylight_at as P), ("daylightSavingTimeOffset", tz_daylight_offset as P),
        ("daylightSavingTimeOffsetForDate:", tz_daylight_offset_at as P), ("nextDaylightSavingTimeTransition", tz_next as P),
        ("nextDaylightSavingTimeTransitionAfterDate:", tz_next_after as P), ("localizedName:locale:", tz_localized_name as P),
        ("isEqualToTimeZone:", tz_equal as P), ("isEqual:", tz_equal as P), ("hash", tz_hash as P), ("description", tz_description as P), ("data", tz_data as P),
    ] {
        add_method(tz, sel, f);
    }

    let dc = define_class::<Mutex<Components>>("NSDateComponents", root);
    macro_rules! accessors {
        ($($i:literal)*) => { [$((dc_get::<$i> as P, dc_set::<$i> as P)),*] };
    }
    for ((get, set), (_, name, _)) in accessors!(0 1 2 3 4 5 6 7 8 9 10 11 12 13 14).into_iter().zip(UNITS) {
        add_method(dc, name, get);
        add_method(dc, &format!("set{}{}:", name[..1].to_uppercase(), &name[1..]), set);
    }
    for (sel, f) in [
        ("init", dc_init as P), ("week", dc_get::<WEEK_OF_YEAR> as P), ("setWeek:", dc_set::<WEEK_OF_YEAR> as P),
        ("valueForComponent:", dc_value as P), ("setValue:forComponent:", dc_set_value as P), ("calendar", dc_calendar as P),
        ("setCalendar:", dc_set_calendar as P), ("timeZone", dc_zone as P), ("setTimeZone:", dc_set_zone as P), ("isLeapMonth", dc_leap as P),
        ("setLeapMonth:", dc_set_leap as P), ("date", dc_date as P), ("isValidDate", dc_is_valid as P), ("copyWithZone:", dc_copy as P),
        ("isEqual:", dc_equal as P), ("hash", dc_hash as P), ("description", dc_description as P),
    ] {
        add_method(dc, sel, f);
    }

    let cal = define_class::<Mutex<Settings>>("NSCalendar", root);
    add_class_method(cal, "currentCalendar", cal_current as P);
    add_class_method(cal, "autoupdatingCurrentCalendar", cal_current as P);
    add_class_method(cal, "calendarWithIdentifier:", cal_with as P);
    for (sel, f) in [
        ("initWithCalendarIdentifier:", cal_init as P), ("calendarIdentifier", cal_identifier as P), ("timeZone", cal_zone as P),
        ("setTimeZone:", cal_set_zone as P), ("locale", cal_locale as P), ("setLocale:", cal_set_locale as P), ("firstWeekday", cal_first_weekday as P),
        ("setFirstWeekday:", cal_set_first_weekday as P), ("minimumDaysInFirstWeek", cal_first_week_days as P),
        ("setMinimumDaysInFirstWeek:", cal_set_first_week_days as P), ("copyWithZone:", cal_copy as P), ("isEqual:", cal_equal as P), ("hash", cal_hash as P),
        ("components:fromDate:", cal_components as P), ("componentsInTimeZone:fromDate:", cal_components_in_zone as P), ("component:fromDate:", cal_component as P),
        ("components:fromDate:toDate:options:", cal_difference as P), ("components:fromDateComponents:toDateComponents:options:", cal_difference_of as P),
        ("dateFromComponents:", cal_date_of as P), ("dateByAddingComponents:toDate:options:", cal_adding as P),
        ("dateByAddingUnit:value:toDate:options:", cal_adding_unit as P), ("rangeOfUnit:inUnit:forDate:", cal_range as P),
        ("maximumRangeOfUnit:", cal_any_range::<true> as P), ("minimumRangeOfUnit:", cal_any_range::<false> as P),
        ("rangeOfUnit:startDate:interval:forDate:", cal_unit_interval as P), ("ordinalityOfUnit:inUnit:forDate:", cal_ordinal as P),
        ("startOfDayForDate:", cal_start_of_day as P), ("isDate:inSameDayAsDate:", cal_same_day as P), ("isDate:equalToDate:toUnitGranularity:", cal_same as P),
        ("compareDate:toDate:toUnitGranularity:", cal_compare as P), ("isDateInToday:", cal_is_today as P), ("isDateInYesterday:", cal_is_yesterday as P),
        ("isDateInTomorrow:", cal_is_tomorrow as P), ("isDateInWeekend:", cal_is_weekend as P),
        ("dateBySettingHour:minute:second:ofDate:options:", cal_setting_time as P), ("dateBySettingUnit:value:ofDate:options:", cal_setting as P),
        ("date:matchesComponents:", cal_matches as P), ("nextDateAfterDate:matchingComponents:options:", cal_next as P),
        ("nextDateAfterDate:matchingUnit:value:options:", cal_next_unit as P), ("nextDateAfterDate:matchingHour:minute:second:options:", cal_next_time as P),
        ("enumerateDatesStartingAfterDate:matchingComponents:options:usingBlock:", cal_enumerate as P),
        ("eraSymbols", cal_symbols::<0> as P), ("monthSymbols", cal_symbols::<1> as P), ("shortMonthSymbols", cal_symbols::<2> as P),
        ("weekdaySymbols", cal_symbols::<3> as P), ("shortWeekdaySymbols", cal_symbols::<4> as P), ("longEraSymbols", cal_symbols::<7> as P),
        ("veryShortMonthSymbols", cal_symbols::<8> as P), ("veryShortWeekdaySymbols", cal_symbols::<9> as P),
        ("standaloneMonthSymbols", cal_symbols::<10> as P), ("shortStandaloneMonthSymbols", cal_symbols::<11> as P),
        ("veryShortStandaloneMonthSymbols", cal_symbols::<12> as P), ("standaloneWeekdaySymbols", cal_symbols::<13> as P),
        ("shortStandaloneWeekdaySymbols", cal_symbols::<14> as P), ("veryShortStandaloneWeekdaySymbols", cal_symbols::<15> as P),
        ("quarterSymbols", cal_symbols::<16> as P), ("shortQuarterSymbols", cal_symbols::<17> as P),
        ("standaloneQuarterSymbols", cal_symbols::<18> as P), ("shortStandaloneQuarterSymbols", cal_symbols::<19> as P),
        ("AMSymbol", cal_half_day::<false> as P), ("PMSymbol", cal_half_day::<true> as P),
    ] {
        add_method(cal, sel, f);
    }

    let di = define_class::<Interval>("NSDateInterval", root);
    for (sel, f) in [
        ("init", di_init as P), ("initWithStartDate:duration:", di_init_length as P), ("initWithStartDate:endDate:", di_init_end as P),
        ("startDate", di_start as P), ("endDate", di_end as P), ("duration", di_duration as P), ("containsDate:", di_contains as P),
        ("intersectsDateInterval:", di_intersects as P), ("intersectionWithDateInterval:", di_intersection as P),
        ("isEqualToDateInterval:", di_equal as P), ("isEqual:", di_equal as P), ("compare:", di_compare as P),
    ] {
        add_method(di, sel, f);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn london() -> Settings {
        crate::init_foundation_classes();
        Settings { zone: Held::new(zone("Europe/London".into())), ..Default::default() }
    }
    fn at(s: &Settings, y: i64, mo: i64, d: i64, h: i64, mi: i64) -> f64 {
        let mut c = Components::default();
        for (i, v) in [(YEAR, y), (MONTH, mo), (DAY, d), (HOUR, h), (MINUTE, mi)] {
            c.values[i] = v;
        }
        s.date_of(&c).unwrap()
    }
    fn part(s: &Settings, t: f64, i: usize) -> i64 {
        s.components(UNITS[i].0, t).values[i]
    }

    #[test]
    fn zones_change_with_the_seasons() {
        crate::init_foundation_classes();
        let z = zone("Europe/London".into());
        let s = london();
        assert_eq!(tz_offset_at(z, std::ptr::null(), date(at(&s, 2026, 1, 10, 0, 0))), 0);
        assert_eq!(tz_offset_at(z, std::ptr::null(), date(at(&s, 2026, 7, 10, 0, 0))), 3600);
        assert!(tz_named(NIL, std::ptr::null(), text("Mars/Base")).is_null());
        assert_eq!(tz_offset(tz_named(NIL, std::ptr::null(), text("GMT-5:30")), std::ptr::null()), -19800);
        assert_eq!(zone_name(tz_fixed(NIL, std::ptr::null(), 3600)), "GMT+0100");
        assert!(tz_equal(tz_abbreviated(NIL, std::ptr::null(), text("PST")), std::ptr::null(), zone("America/Los_Angeles".into())));
    }

    #[test]
    fn dates_and_components_convert_both_ways() {
        let s = london();
        let t = at(&s, 2026, 7, 10, 15, 30);
        assert_eq!(t, 1_783_693_800_000.0);
        let have: Vec<i64> = [YEAR, QUARTER, MONTH, DAY, WEEKDAY, HOUR, MINUTE, DAY_OF_YEAR].iter().map(|&i| part(&s, t, i)).collect();
        assert_eq!(have, [2026, 3, 7, 10, 6, 15, 30, 191]);
        assert_eq!(part(&s, t + 250.0, NANOSECOND), 250_000_000);
        let mut c = one(YEAR, 2026);
        c.values[MONTH] = 2;
        c.values[DAY] = 30;
        assert!(!s.matches_itself(&c));
    }

    #[test]
    fn adding_and_subtracting_follow_the_calendar() {
        let s = london();
        let jan = at(&s, 2026, 1, 31, 12, 0);
        assert_eq!(part(&s, s.add(MONTH, 1, jan, false), DAY), 28);
        // A day later is the same time of day, across the change to summer time.
        let before = at(&s, 2026, 3, 28, 12, 0);
        assert_eq!(s.add(DAY, 1, before, false) - before, 23.0 * 3_600_000.0);
        let d = s.difference(1 << 2 | 1 << 3 | 1 << 4 | 1 << 5, at(&s, 2025, 11, 20, 10, 0), at(&s, 2026, 12, 23, 9, 0));
        assert_eq!([YEAR, MONTH, DAY, HOUR].map(|i| d.values[i]), [1, 1, 2, 23]);
        assert_eq!(s.start(MONTH, jan), at(&s, 2026, 1, 1, 0, 0));
        // Weeks start on Monday in Britain.
        assert_eq!(s.start(WEEK_OF_YEAR, at(&s, 2026, 12, 23, 9, 0)), at(&s, 2026, 12, 21, 0, 0));
        assert_eq!(s.range(DAY, MONTH, at(&s, 2028, 2, 5, 0, 0)), Some((1, 30)));
        assert_eq!(s.ordinal(DAY, YEAR, at(&s, 2026, 2, 1, 5, 0)), Some(32));
    }

    #[test]
    fn the_next_match_is_found() {
        let s = london();
        let from = at(&s, 2026, 12, 23, 9, 0);
        let mut nine = one(HOUR, 9);
        nine.values[MINUTE] = 0;
        assert_eq!(s.next(from, &nine, false), Some(at(&s, 2026, 12, 24, 9, 0)));
        assert_eq!(s.next(from, &nine, true), Some(at(&s, 2026, 12, 22, 9, 0)));
        assert_eq!(s.next(from, &one(MONTH, 3), false), Some(at(&s, 2027, 3, 1, 0, 0)));
        let mut leap = one(MONTH, 2);
        leap.values[DAY] = 29;
        assert_eq!(s.next(from, &leap, false), Some(at(&s, 2028, 2, 29, 0, 0)));
        assert_eq!(s.next(from, &one(WEEKDAY, 2), false), Some(at(&s, 2026, 12, 28, 0, 0)));
        assert_eq!(s.next(from, &one(YEAR, 2020), false), None);
    }
}
