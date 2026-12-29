//! `NSFormatter` and its kinds: dates, numbers, sizes, durations, relative times and lists.

use crate::calendar::{locale_id, locale_with_calendar, zone_name, Held};
use crate::icu::{self, number, DateFormat, NumberFormat, NO_STYLE};
use crate::payload::{add_class_method, add_method, define_class, get_class, payload_init_if_null, payload_ref};
use crate::strings::{nsstring_from_str, nsstring_to_string, NSRange};
use crate::url_date::{nsdate_from_unix_secs, nsdate_to_unix_secs};
use crate::values::{nsnumber_double, nsnumber_int, nsnumber_to_val, NumberVal};
use obuntu_abi_objc::dispatch::{objc_autorelease, objc_retain};
use obuntu_abi_objc::runtime::{objc_msgSend, ObjcClass};
use obuntu_abi_objc::selector::intern_sel;
use std::collections::HashMap;
use std::ffi::{c_char, c_void};
use std::sync::Mutex;

type Id = *mut c_void;
type Sel = *const c_char;
type P = *const c_void;
const NIL: Id = std::ptr::null_mut();

fn text(s: &str) -> Id {
    objc_autorelease(nsstring_from_str(s))
}
fn string(o: Id) -> Option<String> {
    if o.is_null() { None } else { nsstring_to_string(o) }
}
fn read<T: Default + Clone + 'static>(o: Id) -> T {
    unsafe { payload_ref::<Mutex<T>>(o) }.map(|m| m.lock().unwrap().clone()).unwrap_or_default()
}
fn change<T: Default + 'static>(o: Id, f: impl FnOnce(&mut T)) {
    if let Some(m) = unsafe { payload_init_if_null::<Mutex<T>>(o) } {
        f(&mut m.lock().unwrap());
    }
}
extern "C-unwind" fn copy<T: Default + Clone + 'static>(this: Id, _: Sel, _zone: usize) -> Id {
    let class = obuntu_abi_objc::runtime::object_getClass(this);
    crate::payload::alloc_with_payload(class, Mutex::new(read::<T>(this)))
}
extern "C-unwind" fn init<T: Default + 'static>(this: Id, _: Sel) -> Id {
    change::<T>(this, |_| ());
    this
}

/// Getter and setter of a field of the formatter's settings.
macro_rules! accessors {
    ($settings:ty; $($get:ident, $set:ident: $ty:ty, |$s:ident| $read:expr, |$t:ident, $v:ident| $write:expr;)*) => {
        $(
            extern "C-unwind" fn $get(this: Id, _: Sel) -> $ty {
                let $s = read::<$settings>(this);
                $read
            }
            extern "C-unwind" fn $set(this: Id, _: Sel, $v: $ty) {
                change::<$settings>(this, |$t| $write);
            }
        )*
    };
}

// ---------------------------------------------------------------- NSDateFormatter

#[derive(Clone, Default)]
struct Dates {
    /// Chosen by the app; otherwise the styles say what it is.
    pattern: Option<String>,
    date_style: usize,
    time_style: usize,
    locale: Held,
    zone: Held,
    calendar: Held,
    lenient: bool,
    relative: bool,
    two_digit_start: Option<f64>,
    default_date: Held,
}

/// ICU's formats are slow to open, so they are kept, by what they were opened with.
fn with_date_format<R>(d: &Dates, f: impl FnOnce(&DateFormat) -> R) -> R {
    static OPEN: Mutex<Option<HashMap<String, DateFormat>>> = Mutex::new(None);
    let (locale, zone) = (d.locale(), d.zone());
    let key = format!("{:?}|{}|{}|{locale}|{zone}|{}|{}|{:?}", d.pattern, d.date_style, d.time_style, d.lenient, d.relative, d.two_digit_start);
    let mut open = OPEN.lock().unwrap();
    let open = open.get_or_insert_with(HashMap::new);
    if open.len() > 64 {
        open.clear();
    }
    f(open.entry(key).or_insert_with(|| {
        let format = match &d.pattern {
            Some(p) => DateFormat::with_pattern(p, &locale, &zone),
            None => {
                // `NSDateFormatterStyle` counts from none (0) to full (4); ICU from full (0).
                const RELATIVE: i32 = 1 << 7;
                let style = |s: usize| if s == 0 { NO_STYLE } else { 4 - s.min(4) as i32 };
                let date = style(d.date_style);
                DateFormat::styled(if d.relative && date >= 0 { date | RELATIVE } else { date }, style(d.time_style), &locale, &zone)
            }
        };
        format.set_lenient(d.lenient);
        if let Some(t) = d.two_digit_start {
            format.set_two_digit_start(t);
        }
        format
    }))
}
impl Dates {
    fn locale(&self) -> String {
        locale_with_calendar(&locale_id(self.locale.get()), self.calendar.get())
    }
    fn zone(&self) -> String {
        if self.zone.get().is_null() && !self.calendar.get().is_null() {
            return zone_name(objc_msgSend(self.calendar.get(), intern_sel("timeZone"), 0, 0, 0, 0));
        }
        zone_name(self.zone.get())
    }
    fn format(&self, seconds: f64) -> String {
        if self.pattern.is_none() && self.date_style == 0 && self.time_style == 0 {
            return String::new();
        }
        with_date_format(self, |f| f.format(seconds * 1000.0))
    }
    /// The time in `text`, and how much of it was read.
    fn parse(&self, text: &str) -> Option<(f64, usize)> {
        if self.pattern.is_none() && self.date_style == 0 && self.time_style == 0 {
            return None;
        }
        with_date_format(self, |f| f.parse(text)).map(|(t, n)| (t / 1000.0, n))
    }
}
accessors! { Dates;
    df_locale, df_set_locale: Id, |s| match s.locale.get() {
        l if l.is_null() => objc_msgSend(get_class("NSLocale") as Id, intern_sel("currentLocale"), 0, 0, 0, 0),
        l => objc_autorelease(objc_retain(l)),
    }, |s, v| s.locale = Held::new(v);
    df_zone, df_set_zone: Id, |s| match s.zone.get() {
        z if z.is_null() => objc_msgSend(get_class("NSTimeZone") as Id, intern_sel("timeZoneWithName:"), text(&s.zone()) as usize, 0, 0, 0),
        z => objc_autorelease(objc_retain(z)),
    }, |s, v| s.zone = Held::new(v);
    df_calendar, df_set_calendar: Id, |s| match s.calendar.get() {
        c if c.is_null() => objc_msgSend(get_class("NSCalendar") as Id, intern_sel("currentCalendar"), 0, 0, 0, 0),
        c => objc_autorelease(objc_retain(c)),
    }, |s, v| s.calendar = Held::new(v);
    df_date_style, df_set_date_style: usize, |s| s.date_style, |s, v| { s.date_style = v; s.pattern = None };
    df_time_style, df_set_time_style: usize, |s| s.time_style, |s, v| { s.time_style = v; s.pattern = None };
    df_lenient, df_set_lenient: bool, |s| s.lenient, |s, v| s.lenient = v;
    df_relative, df_set_relative: bool, |s| s.relative, |s, v| s.relative = v;
    df_default, df_set_default: Id, |s| objc_autorelease(objc_retain(s.default_date.get())), |s, v| s.default_date = Held::new(v);
    df_two_digit, df_set_two_digit: Id, |s| s.two_digit_start.map_or(NIL, |t| objc_autorelease(nsdate_from_unix_secs(t / 1000.0))),
        |s, v| s.two_digit_start = nsdate_to_unix_secs(v).map(|t| t * 1000.0);
    df_format, df_set_format: Id, |s| match &s.pattern {
        Some(p) => text(p),
        None if s.date_style == 0 && s.time_style == 0 => text(""),
        None => text(&with_date_format(&s, |f| f.pattern())),
    }, |s, v| s.pattern = Some(string(v).unwrap_or_default());
}
extern "C-unwind" fn df_template(this: Id, _: Sel, template: Id) {
    let locale = read::<Dates>(this).locale();
    let pattern = icu::best_pattern(&string(template).unwrap_or_default(), &locale);
    change::<Dates>(this, |s| s.pattern = Some(pattern));
}
extern "C-unwind" fn df_from_template(_: Id, _: Sel, template: Id, _options: usize, locale: Id) -> Id {
    text(&icu::best_pattern(&string(template).unwrap_or_default(), &locale_id(locale)))
}
extern "C-unwind" fn df_string(this: Id, _: Sel, date: Id) -> Id {
    nsdate_to_unix_secs(date).map_or(NIL, |t| text(&read::<Dates>(this).format(t)))
}
extern "C-unwind" fn df_date(this: Id, _: Sel, from: Id) -> Id {
    let Some(t) = string(from) else { return NIL };
    // The whole text has to be a date.
    match read::<Dates>(this).parse(&t).filter(|(_, n)| *n == t.encode_utf16().count()) {
        Some((s, _)) => objc_autorelease(nsdate_from_unix_secs(s)),
        None => NIL,
    }
}
extern "C-unwind" fn df_object(this: Id, _: Sel, out: *mut Id, from: Id, range: *mut NSRange, error: *mut Id) -> bool {
    let found = string(from).and_then(|t| read::<Dates>(this).parse(&t));
    match found {
        Some((s, n)) => unsafe {
            if !out.is_null() {
                *out = objc_autorelease(nsdate_from_unix_secs(s));
            }
            if !range.is_null() {
                *range = NSRange { location: 0, length: n };
            }
            true
        },
        None => {
            if !error.is_null() {
                let message = "The value is invalid.";
                unsafe { *error = objc_autorelease(crate::extras::nserror_new("NSCocoaErrorDomain", 2048, message)) };
            }
            false
        }
    }
}
extern "C-unwind" fn df_localized(_: Id, _: Sel, date: Id, date_style: usize, time_style: usize) -> Id {
    let d = Dates { date_style, time_style, ..Default::default() };
    nsdate_to_unix_secs(date).map_or(NIL, |t| text(&d.format(t)))
}
/// Month, day and half-day names, from the formatter's own calendar and locale.
extern "C-unwind" fn df_symbols<const KIND: i32>(this: Id, _: Sel) -> Id {
    let names = DateFormat::styled(0, 0, &read::<Dates>(this).locale(), "GMT").symbols(KIND);
    objc_autorelease(crate::collections::nsarray_from_vec(names.iter().filter(|n| !n.is_empty()).map(|n| text(n)).collect()))
}

// ---------------------------------------------------------------- NSISO8601DateFormatter

#[derive(Clone)]
struct Iso {
    options: usize,
    zone: Held,
}
/// `NSISO8601DateFormatWithInternetDateTime`.
const INTERNET: usize = 1 | 2 | 16 | 32 | 64 | 256 | 512 | 1024;
impl Default for Iso {
    fn default() -> Iso {
        Iso { options: INTERNET, zone: Held::default() }
    }
}
impl Iso {
    /// The ICU pattern for the options.
    fn pattern(&self) -> String {
        let on = |bit: usize| self.options & bit != 0;
        let (year, month, week, day, time, zone) = (on(1), on(2), on(4), on(16), on(32), on(64));
        let dash = if on(256) { "-" } else { "" };
        let mut date = Vec::new();
        if year {
            date.push(if week { "YYYY" } else { "yyyy" });
        }
        if month {
            date.push("MM");
        }
        if week {
            date.push("'W'ww");
        }
        if day {
            date.push(if week { "ee" } else if month { "dd" } else { "DDD" });
        }
        let mut p = date.join(dash);
        if time {
            if !p.is_empty() {
                p += if on(128) { " " } else { "'T'" };
            }
            p += if on(512) { "HH:mm:ss" } else { "HHmmss" };
            if on(2048) {
                p += ".SSS";
            }
        }
        if zone {
            p += if on(1024) { "XXX" } else { "XX" };
        }
        p
    }
    fn dates(&self) -> Dates {
        let zone = if self.zone.get().is_null() {
            Held::new(objc_msgSend(get_class("NSTimeZone") as Id, intern_sel("timeZoneWithName:"), text("GMT") as usize, 0, 0, 0))
        } else {
            self.zone.clone()
        };
        let locale = objc_msgSend(get_class("NSLocale") as Id, intern_sel("localeWithLocaleIdentifier:"), text("en_US_POSIX") as usize, 0, 0, 0);
        let calendar = objc_msgSend(get_class("NSCalendar") as Id, intern_sel("calendarWithIdentifier:"), text("iso8601") as usize, 0, 0, 0);
        Dates { pattern: Some(self.pattern()), zone, locale: Held::new(locale), calendar: Held::new(calendar), ..Default::default() }
    }
}
accessors! { Iso;
    iso_options, iso_set_options: usize, |s| s.options, |s, v| s.options = v;
    iso_zone, iso_set_zone: Id, |s| objc_autorelease(objc_retain(s.dates().zone.get())), |s, v| s.zone = Held::new(v);
}
extern "C-unwind" fn iso_string(this: Id, _: Sel, date: Id) -> Id {
    nsdate_to_unix_secs(date).map_or(NIL, |t| text(&read::<Iso>(this).dates().format(t)))
}
extern "C-unwind" fn iso_date(this: Id, _: Sel, from: Id) -> Id {
    let Some(t) = string(from) else { return NIL };
    let found = read::<Iso>(this).dates().parse(&t).filter(|(_, n)| *n == t.encode_utf16().count());
    found.map_or(NIL, |(s, _)| objc_autorelease(nsdate_from_unix_secs(s)))
}
extern "C-unwind" fn iso_class_string(_: Id, _: Sel, date: Id, zone: Id, options: usize) -> Id {
    let f = Iso { options, zone: Held::new(zone) };
    nsdate_to_unix_secs(date).map_or(NIL, |t| text(&f.dates().format(t)))
}

// ---------------------------------------------------------------- NSNumberFormatter

/// Attributes, texts and symbols the app set, by ICU's numbers for them.
#[derive(Clone, Default)]
struct Numbers {
    style: usize,
    locale: Held,
    positive: Option<String>,
    negative: Option<String>,
    attributes: HashMap<i32, i64>,
    texts: HashMap<i32, String>,
    symbols: HashMap<i32, String>,
    increment: Option<f64>,
    multiplier: Option<f64>,
    nil_symbol: Option<String>,
    zero_symbol: Option<String>,
    minimum: Option<f64>,
    maximum: Option<f64>,
    no_floats: bool,
    decimals: bool,
    partial_validation: bool,
}
impl Numbers {
    fn open(&self) -> NumberFormat {
        // None, decimal, currency, percent, scientific, spelled out, ordinal, currency codes,
        // currency names, accounting.
        const STYLES: [i32; 11] = [1, 1, 2, 3, 4, 5, 6, 1, 10, 11, 12];
        let f = NumberFormat::new(STYLES[self.style.min(10)], &locale_id(self.locale.get()));
        if self.style == 0 {
            f.set_pattern("#");
        }
        // Halves go to the even neighbour, as `NSNumberFormatter` rounds by default.
        f.set(number::ROUNDING_MODE, 4);
        if let Some(p) = &self.positive {
            f.set_pattern(&match &self.negative {
                Some(n) => format!("{p};{n}"),
                None => p.clone(),
            });
        }
        let ordered = |m: &HashMap<i32, i64>| {
            let mut v: Vec<_> = m.iter().map(|(&k, &v)| (k, v)).collect();
            v.sort_unstable();
            v
        };
        for (k, v) in ordered(&self.attributes) {
            f.set(k, v);
        }
        self.texts.iter().for_each(|(&k, v)| f.set_text(k, v));
        self.symbols.iter().for_each(|(&k, v)| f.set_symbol(k, v));
        if let Some(i) = self.increment {
            f.set_double(number::ROUNDING_INCREMENT, i);
        }
        f
    }
    fn format(&self, n: NumberVal) -> String {
        let v = match n {
            NumberVal::Int(v) => v as f64,
            NumberVal::UInt(v) => v as f64,
            NumberVal::Double(v) => v,
            NumberVal::Bool(v) => v as u8 as f64,
        };
        if let Some(z) = self.zero_symbol.as_ref().filter(|_| v == 0.0) {
            return z.clone();
        }
        match (n, self.multiplier) {
            // Whole numbers beyond a double's precision keep every digit.
            (NumberVal::Int(v), None) => self.open().format_int(v),
            (NumberVal::UInt(v), None) if v <= i64::MAX as u64 => self.open().format_int(v as i64),
            (_, m) => self.open().format(v * m.unwrap_or(1.0)),
        }
    }
    fn parse(&self, t: &str) -> Option<(f64, usize)> {
        let (v, n) = self.open().parse(t)?;
        let v = v / self.multiplier.unwrap_or(1.0);
        let fits = self.minimum.is_none_or(|m| v >= m) && self.maximum.is_none_or(|m| v <= m) && !(self.no_floats && v.fract() != 0.0);
        fits.then_some((v, n))
    }
}
fn number_object(v: f64) -> Id {
    objc_autorelease(if v.fract() == 0.0 && v.abs() < 9.0e15 { nsnumber_int(v as i64) } else { nsnumber_double(v) })
}
fn double_of(n: Id) -> Option<f64> {
    match nsnumber_to_val(n)? {
        NumberVal::Int(v) => Some(v as f64),
        NumberVal::UInt(v) => Some(v as f64),
        NumberVal::Double(v) => Some(v),
        NumberVal::Bool(v) => Some(v as u8 as f64),
    }
}
extern "C-unwind" fn nf_string(this: Id, _: Sel, n: Id) -> Id {
    let f = read::<Numbers>(this);
    match nsnumber_to_val(n) {
        Some(v) => text(&f.format(v)),
        None => f.nil_symbol.as_deref().map_or(NIL, text),
    }
}
extern "C-unwind" fn nf_number(this: Id, _: Sel, from: Id) -> Id {
    let Some(t) = string(from) else { return NIL };
    let found = read::<Numbers>(this).parse(&t).filter(|(_, n)| *n == t.encode_utf16().count());
    found.map_or(NIL, |(v, _)| number_object(v))
}
/// `getObjectValue:forString:range:error:` and, without the range, `…errorDescription:`.
extern "C-unwind" fn nf_object(this: Id, _: Sel, out: *mut Id, from: Id, range: *mut NSRange, error: *mut Id) -> bool {
    let found = string(from).and_then(|t| read::<Numbers>(this).parse(&t));
    if let Some((v, n)) = found {
        unsafe {
            if !out.is_null() {
                *out = number_object(v);
            }
            if !range.is_null() {
                *range = NSRange { location: 0, length: n };
            }
        }
    } else if !error.is_null() {
        unsafe { *error = objc_autorelease(crate::extras::nserror_new("NSCocoaErrorDomain", 2048, "Formatting error.")) };
    }
    found.is_some()
}
/// `-getObjectValue:forString:errorDescription:` of any formatter, by its method for whole texts.
fn object_described(value: Id, out: *mut Id, message: *mut Id) -> bool {
    unsafe {
        if value.is_null() {
            if !message.is_null() {
                *message = text("Formatting error.");
            }
        } else if !out.is_null() {
            *out = value;
        }
    }
    !value.is_null()
}
extern "C-unwind" fn nf_object_described(this: Id, s: Sel, out: *mut Id, from: Id, message: *mut Id) -> bool {
    object_described(nf_number(this, s, from), out, message)
}
extern "C-unwind" fn df_object_described(this: Id, s: Sel, out: *mut Id, from: Id, message: *mut Id) -> bool {
    object_described(df_date(this, s, from), out, message)
}
extern "C-unwind" fn nf_localized(_: Id, _: Sel, n: Id, style: usize) -> Id {
    let f = Numbers { style, ..Default::default() };
    nsnumber_to_val(n).map_or(NIL, |v| text(&f.format(v)))
}
extern "C-unwind" fn nf_style(this: Id, _: Sel) -> usize {
    read::<Numbers>(this).style
}
extern "C-unwind" fn nf_set_style(this: Id, _: Sel, v: usize) {
    change::<Numbers>(this, |s| {
        s.style = v;
        s.positive = None;
        s.negative = None;
        s.attributes.clear();
    });
}
extern "C-unwind" fn nf_get<const A: i32>(this: Id, _: Sel) -> isize {
    read::<Numbers>(this).open().get(A) as isize
}
extern "C-unwind" fn nf_set<const A: i32>(this: Id, _: Sel, v: isize) {
    change::<Numbers>(this, |s| {
        s.attributes.insert(A, v as i64);
    });
}
extern "C-unwind" fn nf_get_bool<const A: i32>(this: Id, _: Sel) -> bool {
    read::<Numbers>(this).open().get(A) != 0
}
extern "C-unwind" fn nf_set_bool<const A: i32>(this: Id, _: Sel, v: bool) {
    change::<Numbers>(this, |s| {
        s.attributes.insert(A, v as i64);
    });
}
extern "C-unwind" fn nf_text<const A: i32>(this: Id, _: Sel) -> Id {
    text(&read::<Numbers>(this).open().text(A))
}
extern "C-unwind" fn nf_set_text<const A: i32>(this: Id, _: Sel, v: Id) {
    change::<Numbers>(this, |s| match string(v) {
        Some(v) => drop(s.texts.insert(A, v)),
        None => drop(s.texts.remove(&A)),
    });
}
extern "C-unwind" fn nf_symbol<const A: i32>(this: Id, _: Sel) -> Id {
    text(&read::<Numbers>(this).open().symbol(A))
}
extern "C-unwind" fn nf_set_symbol<const A: i32>(this: Id, _: Sel, v: Id) {
    change::<Numbers>(this, |s| match string(v) {
        Some(v) => drop(s.symbols.insert(A, v)),
        None => drop(s.symbols.remove(&A)),
    });
}
fn number_or_nil(v: Option<f64>) -> Id {
    v.map_or(NIL, number_object)
}
// `NSNumberFormatterRoundingMode` (ceiling, floor, down, up, half even, half down, half up)
// has the numbers ICU gives its own.
accessors! { Numbers;
    nf_locale, nf_set_locale: Id, |s| match s.locale.get() {
        l if l.is_null() => objc_msgSend(get_class("NSLocale") as Id, intern_sel("currentLocale"), 0, 0, 0, 0),
        l => objc_autorelease(objc_retain(l)),
    }, |s, v| s.locale = Held::new(v);
    nf_positive, nf_set_positive: Id, |s| text(s.open().pattern().split(';').next().unwrap_or_default()), |s, v| s.positive = string(v);
    nf_negative, nf_set_negative: Id, |s| match s.open().pattern().split_once(';') {
        Some((_, n)) => text(n),
        None => text(&format!("-{}", s.open().pattern())),
    }, |s, v| {
        s.negative = string(v);
        if s.positive.is_none() {
            s.positive = Some(s.open().pattern().split(';').next().unwrap_or_default().to_owned());
        }
    };
    nf_increment, nf_set_increment: Id, |s| number_or_nil(s.increment), |s, v| s.increment = double_of(v);
    nf_multiplier, nf_set_multiplier: Id, |s| number_or_nil(s.multiplier), |s, v| s.multiplier = double_of(v);
    nf_minimum, nf_set_minimum: Id, |s| number_or_nil(s.minimum), |s, v| s.minimum = double_of(v);
    nf_maximum, nf_set_maximum: Id, |s| number_or_nil(s.maximum), |s, v| s.maximum = double_of(v);
    nf_nil, nf_set_nil: Id, |s| s.nil_symbol.as_deref().map_or(NIL, text), |s, v| s.nil_symbol = string(v);
    nf_zero, nf_set_zero: Id, |s| s.zero_symbol.as_deref().map_or(NIL, text), |s, v| s.zero_symbol = string(v);
    nf_floats, nf_set_floats: bool, |s| !s.no_floats, |s, v| s.no_floats = !v;
    nf_decimals, nf_set_decimals: bool, |s| s.decimals, |s, v| s.decimals = v;
    nf_partial, nf_set_partial: bool, |s| s.partial_validation, |s, v| s.partial_validation = v;
}
extern "C-unwind" fn nf_set_plain_format(this: Id, _: Sel, v: Id) {
    let whole = string(v).unwrap_or_default();
    let mut parts = whole.split(';').map(str::to_owned);
    change::<Numbers>(this, |s| (s.positive, s.negative) = (parts.next(), parts.next()));
}

// ---------------------------------------------------------------- NSByteCountFormatter

#[derive(Clone)]
struct Sizes {
    /// File and decimal count in thousands, memory and binary in 1024s.
    style: isize,
    units: usize,
    no_unit: bool,
    no_count: bool,
    actual: bool,
    plain_zero: bool,
    not_adaptive: bool,
    pads: bool,
}
impl Default for Sizes {
    fn default() -> Sizes {
        Sizes { style: 0, units: 0, no_unit: false, no_count: false, actual: false, plain_zero: false, not_adaptive: false, pads: false }
    }
}
impl Sizes {
    fn format(&self, bytes: i64) -> String {
        const NAMES: [&str; 9] = ["bytes", "KB", "MB", "GB", "TB", "PB", "EB", "ZB", "YB"];
        let step: f64 = if matches!(self.style, 1 | 3) { 1024.0 } else { 1000.0 };
        let locale = crate::system::current_locale_identifier();
        let allowed = |i: usize| self.units == 0 || self.units == 0xffff || self.units >> i & 1 != 0;
        let size = bytes.unsigned_abs() as f64;
        let digits = |i: usize| if self.not_adaptive { 2 } else { [0, 0, 1][i.min(2)] + (i > 2) as i64 };
        let rounded = |i: usize| {
            let scale = 10f64.powi(digits(i) as i32);
            (size / step.powi(i as i32) * scale).round() / scale
        };
        // The largest unit there is at least one of; what rounds up to 1000 KB is 1 MB.
        let reaches = |i: usize| size >= step.powi(i as i32) || i > 0 && rounded(i - 1) >= step;
        let fits = (0..9).rev().find(|&i| allowed(i) && reaches(i));
        let i = fits.or_else(|| (0..9).find(|&i| allowed(i))).unwrap_or(0);
        let number = NumberFormat::new(1, &locale);
        let fraction = if i == 0 { 0 } else { digits(i) };
        number.set(number::MAX_FRACTION, fraction);
        number.set(number::MIN_FRACTION, if self.pads { fraction } else { 0 });
        let count = match (bytes, self.plain_zero) {
            (0, false) => "Zero".to_owned(),
            _ => number.format(size / step.powi(i as i32) * bytes.signum() as f64),
        };
        let unit = match (i, bytes) {
            (0, 0) if !self.plain_zero && self.units == 0 => "KB",
            (0, 1 | -1) => "byte",
            _ => NAMES[i],
        };
        let mut out = match (self.no_count, self.no_unit) {
            (false, false) => format!("{count} {unit}"),
            (true, _) => unit.to_owned(),
            (_, true) => count,
        };
        if self.actual && i > 0 {
            out += &format!(" ({} bytes)", NumberFormat::new(1, &locale).format_int(bytes));
        }
        out
    }
}
accessors! { Sizes;
    bc_style, bc_set_style: isize, |s| s.style, |s, v| s.style = v;
    bc_units, bc_set_units: usize, |s| s.units, |s, v| s.units = v;
    bc_unit, bc_set_unit: bool, |s| !s.no_unit, |s, v| s.no_unit = !v;
    bc_count, bc_set_count: bool, |s| !s.no_count, |s, v| s.no_count = !v;
    bc_actual, bc_set_actual: bool, |s| s.actual, |s, v| s.actual = v;
    bc_words, bc_set_words: bool, |s| !s.plain_zero, |s, v| s.plain_zero = !v;
    bc_adaptive, bc_set_adaptive: bool, |s| !s.not_adaptive, |s, v| s.not_adaptive = !v;
    bc_pads, bc_set_pads: bool, |s| s.pads, |s, v| s.pads = v;
}
extern "C-unwind" fn bc_string(this: Id, _: Sel, bytes: i64) -> Id {
    text(&read::<Sizes>(this).format(bytes))
}
extern "C-unwind" fn bc_class_string(_: Id, _: Sel, bytes: i64, style: isize) -> Id {
    text(&Sizes { style, ..Default::default() }.format(bytes))
}
extern "C-unwind" fn bc_object(this: Id, s: Sel, n: Id) -> Id {
    double_of(n).map_or(NIL, |v| bc_string(this, s, v as i64))
}

// ---------------------------------------------------------------- NSDateComponentsFormatter

#[derive(Clone, Default)]
struct Durations {
    style: isize,
    units: usize,
    zeros: usize,
    most: isize,
    collapses: bool,
    fraction: bool,
    approximates: bool,
    remains: bool,
    calendar: Held,
}
/// `(NSCalendarUnit, seconds, the unit's English names: full, short, abbreviated)`.
const SPANS: [(usize, f64, [&str; 3]); 7] = [
    (1 << 2, 31_557_600.0, ["year", "yr", "y"]),
    (1 << 3, 2_629_800.0, ["month", "mth", "mo"]),
    (1 << 13, 604_800.0, ["week", "wk", "w"]),
    (1 << 4, 86_400.0, ["day", "day", "d"]),
    (1 << 5, 3600.0, ["hour", "hr", "h"]),
    (1 << 6, 60.0, ["minute", "min", "m"]),
    (1 << 7, 1.0, ["second", "sec", "s"]),
];
impl Durations {
    fn format(&self, counts: &[(usize, i64)]) -> String {
        let positional = self.style == 0;
        let mut parts: Vec<(usize, i64)> = counts.to_vec();
        // `NSDateComponentsFormatterZeroFormattingBehavior`: default, leading, middle, trailing, pad.
        const LEADING: usize = 2;
        const MIDDLE: usize = 4;
        const TRAILING: usize = 8;
        const PAD: usize = 1 << 16;
        let drop = match self.zeros {
            0 | 1 if positional => LEADING,
            0 | 1 => LEADING | MIDDLE | TRAILING,
            z => z,
        };
        let least = if positional && self.zeros <= 1 { 2 } else { 1 };
        while drop & LEADING != 0 && parts.len() > least && parts[0].1 == 0 {
            parts.remove(0);
        }
        while drop & TRAILING != 0 && parts.len() > 1 && parts.last().is_some_and(|p| p.1 == 0) {
            parts.pop();
        }
        if drop & MIDDLE != 0 && parts.len() > 2 {
            let last = parts.len() - 1;
            parts = parts.iter().enumerate().filter(|(i, p)| *i == 0 || *i == last || p.1 != 0).map(|(_, p)| *p).collect();
        }
        if self.most > 0 {
            parts.truncate(self.most as usize);
        }
        let locale = crate::system::current_locale_identifier();
        let number = NumberFormat::new(1, &locale);
        if positional {
            let shown: Vec<String> = parts.iter().enumerate().map(|(i, p)| if i > 0 || self.zeros & PAD != 0 { format!("{:02}", p.1) } else { p.1.to_string() }).collect();
            return shown.join(":");
        }
        let words: Vec<String> = parts
            .iter()
            .map(|&(i, n)| {
                let n_text = if self.style == 4 { NumberFormat::new(5, &locale).format_int(n) } else { number.format_int(n) };
                let names = SPANS[i].2;
                let plural = if n == 1 { "" } else { "s" };
                match self.style {
                    1 => format!("{n_text}{}", names[2]),
                    5 => format!("{n_text}{}", names[1]),
                    2 if names[1] != "min" && names[1] != "sec" => format!("{n_text} {}{plural}", names[1]),
                    2 => format!("{n_text} {}", names[1]),
                    _ => format!("{n_text} {}{plural}", names[0]),
                }
            })
            .collect();
        let mut out = words.join(if matches!(self.style, 1 | 5) { " " } else { ", " });
        if self.approximates {
            out = format!("About {out}");
        }
        if self.remains {
            out += " remaining";
        }
        out
    }
    fn allowed(&self) -> Vec<usize> {
        let units = if self.units == 0 { 1 << 2 | 1 << 3 | 1 << 4 | 1 << 5 | 1 << 6 | 1 << 7 } else { self.units };
        (0..SPANS.len()).filter(|&i| units & SPANS[i].0 != 0).collect()
    }
    fn of_interval(&self, seconds: f64) -> String {
        let sign = if seconds < 0.0 { "-" } else { "" };
        // Months and years depend on the date, for which Foundation takes the start of 2001.
        let start = crate::url_date::nsdate_from_reference(0.0);
        let end = crate::url_date::nsdate_from_reference(seconds.abs().round());
        let r = self.between(start, end);
        obuntu_abi_objc::dispatch::objc_release(start);
        obuntu_abi_objc::dispatch::objc_release(end);
        format!("{sign}{r}")
    }
    fn between(&self, from: Id, to: Id) -> String {
        let allowed = self.allowed();
        let units = allowed.iter().fold(0, |u, &i| u | SPANS[i].0);
        let calendar = match self.calendar.get() {
            c if c.is_null() => objc_msgSend(get_class("NSCalendar") as Id, intern_sel("currentCalendar"), 0, 0, 0, 0),
            c => c,
        };
        let c = objc_msgSend(calendar, intern_sel("components:fromDate:toDate:options:"), units, from as usize, to as usize, 0);
        self.of_components(c, &allowed)
    }
    fn of_components(&self, c: Id, allowed: &[usize]) -> String {
        let value = |i: usize| objc_msgSend(c, intern_sel("valueForComponent:"), SPANS[i].0, 0, 0, 0) as i64;
        let counts: Vec<(usize, i64)> = allowed.iter().map(|&i| (i, value(i))).filter(|(_, v)| *v != i64::MAX).collect();
        self.format(&counts)
    }
}
accessors! { Durations;
    cf_style, cf_set_style: isize, |s| s.style, |s, v| s.style = v;
    cf_units, cf_set_units: usize, |s| s.units, |s, v| s.units = v;
    cf_zeros, cf_set_zeros: usize, |s| s.zeros, |s, v| s.zeros = v;
    cf_most, cf_set_most: isize, |s| s.most, |s, v| s.most = v;
    cf_collapses, cf_set_collapses: bool, |s| s.collapses, |s, v| s.collapses = v;
    cf_fraction, cf_set_fraction: bool, |s| s.fraction, |s, v| s.fraction = v;
    cf_about, cf_set_about: bool, |s| s.approximates, |s, v| s.approximates = v;
    cf_remains, cf_set_remains: bool, |s| s.remains, |s, v| s.remains = v;
    cf_calendar, cf_set_calendar: Id, |s| objc_autorelease(objc_retain(s.calendar.get())), |s, v| s.calendar = Held::new(v);
}
extern "C-unwind" fn cf_interval(this: Id, _: Sel, seconds: f64) -> Id {
    text(&read::<Durations>(this).of_interval(seconds))
}
extern "C-unwind" fn cf_between(this: Id, _: Sel, from: Id, to: Id) -> Id {
    text(&read::<Durations>(this).between(from, to))
}
extern "C-unwind" fn cf_components(this: Id, _: Sel, c: Id) -> Id {
    let f = read::<Durations>(this);
    text(&f.of_components(c, &f.allowed()))
}
extern "C-unwind" fn cf_class_string(_: Id, _: Sel, c: Id, style: isize) -> Id {
    let f = Durations { style, ..Default::default() };
    text(&f.of_components(c, &f.allowed()))
}

// ---------------------------------------------------------------- NSRelativeDateTimeFormatter

#[derive(Clone, Default)]
struct Relative {
    named: bool,
    style: isize,
    locale: Held,
    calendar: Held,
}
impl Relative {
    fn say(&self, amount: f64, span: usize) -> String {
        // Our spans as `URelativeDateTimeUnit`s.
        const UNITS: [i32; 7] = [0, 2, 3, 4, 5, 6, 7];
        // Full and spelled out, short, abbreviated.
        let width = match self.style {
            2 => 1,
            3 => 2,
            _ => 0,
        };
        icu::relative_time(amount, UNITS[span], self.named, width, &locale_id(self.locale.get()))
    }
    fn of(&self, seconds: f64) -> String {
        let size = seconds.abs();
        let i = (0..7).find(|&i| size >= SPANS[i].1 * if i == 6 { 0.0 } else { 1.0 }).unwrap_or(6);
        self.say((seconds / SPANS[i].1).trunc(), i)
    }
}
accessors! { Relative;
    rf_named, rf_set_named: isize, |s| s.named as isize, |s, v| s.named = v == 1;
    rf_style, rf_set_style: isize, |s| s.style, |s, v| s.style = v;
    rf_locale, rf_set_locale: Id, |s| objc_autorelease(objc_retain(s.locale.get())), |s, v| s.locale = Held::new(v);
    rf_calendar, rf_set_calendar: Id, |s| objc_autorelease(objc_retain(s.calendar.get())), |s, v| s.calendar = Held::new(v);
}
extern "C-unwind" fn rf_between(this: Id, _: Sel, date: Id, reference: Id) -> Id {
    let t = |d| nsdate_to_unix_secs(d).unwrap_or_default();
    text(&read::<Relative>(this).of(t(date) - t(reference)))
}
extern "C-unwind" fn rf_interval(this: Id, _: Sel, seconds: f64) -> Id {
    text(&read::<Relative>(this).of(seconds))
}
extern "C-unwind" fn rf_components(this: Id, _: Sel, c: Id) -> Id {
    let value = |i: usize| objc_msgSend(c, intern_sel("valueForComponent:"), SPANS[i].0, 0, 0, 0) as i64;
    let first = (0..7).map(|i| (i, value(i))).find(|(_, v)| *v != i64::MAX && *v != 0);
    let (i, v) = first.unwrap_or((6, 0));
    text(&read::<Relative>(this).say(v as f64, i))
}

// ---------------------------------------------------------------- NSListFormatter

#[derive(Clone, Default)]
struct Lists {
    locale: Held,
    item: Held,
}
accessors! { Lists;
    lf_locale, lf_set_locale: Id, |s| objc_autorelease(objc_retain(s.locale.get())), |s, v| s.locale = Held::new(v);
    lf_item, lf_set_item: Id, |s| objc_autorelease(objc_retain(s.item.get())), |s, v| s.item = Held::new(v);
}
fn list(f: &Lists, items: Id) -> Id {
    let say = |o: Id| match f.item.get() {
        i if i.is_null() => string(o).or_else(|| string(objc_msgSend(o, intern_sel("description"), 0, 0, 0, 0))),
        i => string(objc_msgSend(i, intern_sel("stringForObjectValue:"), o as usize, 0, 0, 0)),
    };
    let items: Vec<String> = crate::collections::nsarray_to_vec(items).unwrap_or_default().into_iter().map(|o| say(o).unwrap_or_default()).collect();
    text(&icu::list(&items, &locale_id(f.locale.get())))
}
extern "C-unwind" fn lf_string(this: Id, _: Sel, items: Id) -> Id {
    list(&read::<Lists>(this), items)
}
extern "C-unwind" fn lf_join(_: Id, _: Sel, items: Id) -> Id {
    list(&Lists::default(), items)
}

// ---------------------------------------------------------------- Registration

/// `-stringForObjectValue:` of `NSFormatter` itself, which only its kinds answer.
extern "C-unwind" fn editing_string(this: Id, _: Sel, object: Id) -> Id {
    objc_msgSend(this, intern_sel("stringForObjectValue:"), object as usize, 0, 0, 0)
}
extern "C-unwind" fn partial_is_valid(_: Id, _: Sel) -> bool {
    true
}

pub fn register() {
    let root = get_class("NSObject");
    let formatter = define_class::<()>("NSFormatter", root);
    add_method(formatter, "editingStringForObjectValue:", editing_string as P);
    add_method(formatter, "isPartialStringValid:newEditingString:errorDescription:", partial_is_valid as P);
    add_method(formatter, "isPartialStringValid:proposedSelectedRange:originalString:originalSelectedRange:errorDescription:", partial_is_valid as P);

    /// Defines a formatter with these settings, its methods and its properties.
    fn define<T: Default + Clone + 'static>(name: &str, methods: &[(&str, P)], properties: &[(&str, P, P)]) -> *mut ObjcClass {
        let c = define_class::<Mutex<T>>(name, get_class("NSFormatter"));
        add_method(c, "init", init::<T> as P);
        add_method(c, "copyWithZone:", copy::<T> as P);
        methods.iter().for_each(|&(s, f)| add_method(c, s, f));
        for &(name, get, set) in properties {
            let (first, rest) = name.split_at(1);
            add_method(c, name, get);
            add_method(c, &format!("is{}{rest}", first.to_uppercase()), get);
            add_method(c, &format!("set{}{rest}:", first.to_uppercase()), set);
        }
        c
    }

    let df = define::<Dates>(
        "NSDateFormatter",
        &[
            ("stringFromDate:", df_string as P), ("stringForObjectValue:", df_string as P), ("dateFromString:", df_date as P),
            ("getObjectValue:forString:range:error:", df_object as P), ("getObjectValue:forString:errorDescription:", df_object_described as P),
            ("setLocalizedDateFormatFromTemplate:", df_template as P),
            ("eraSymbols", df_symbols::<0> as P), ("monthSymbols", df_symbols::<1> as P), ("shortMonthSymbols", df_symbols::<2> as P),
            ("weekdaySymbols", df_symbols::<3> as P), ("shortWeekdaySymbols", df_symbols::<4> as P), ("veryShortMonthSymbols", df_symbols::<8> as P),
            ("veryShortWeekdaySymbols", df_symbols::<9> as P), ("standaloneMonthSymbols", df_symbols::<10> as P),
            ("shortStandaloneMonthSymbols", df_symbols::<11> as P), ("standaloneWeekdaySymbols", df_symbols::<13> as P),
            ("shortStandaloneWeekdaySymbols", df_symbols::<14> as P), ("veryShortStandaloneWeekdaySymbols", df_symbols::<15> as P),
        ],
        &[
            ("dateFormat", df_format as P, df_set_format as P), ("dateStyle", df_date_style as P, df_set_date_style as P),
            ("timeStyle", df_time_style as P, df_set_time_style as P), ("locale", df_locale as P, df_set_locale as P),
            ("timeZone", df_zone as P, df_set_zone as P), ("calendar", df_calendar as P, df_set_calendar as P),
            ("lenient", df_lenient as P, df_set_lenient as P), ("doesRelativeDateFormatting", df_relative as P, df_set_relative as P),
            ("defaultDate", df_default as P, df_set_default as P), ("twoDigitStartDate", df_two_digit as P, df_set_two_digit as P),
        ],
    );
    add_class_method(df, "localizedStringFromDate:dateStyle:timeStyle:", df_localized as P);
    add_class_method(df, "dateFormatFromTemplate:options:locale:", df_from_template as P);

    let iso = define::<Iso>(
        "NSISO8601DateFormatter",
        &[("stringFromDate:", iso_string as P), ("stringForObjectValue:", iso_string as P), ("dateFromString:", iso_date as P)],
        &[("formatOptions", iso_options as P, iso_set_options as P), ("timeZone", iso_zone as P, iso_set_zone as P)],
    );
    add_class_method(iso, "stringFromDate:timeZone:formatOptions:", iso_class_string as P);

    use number::*;
    let nf = define::<Numbers>(
        "NSNumberFormatter",
        &[
            ("stringFromNumber:", nf_string as P), ("stringForObjectValue:", nf_string as P), ("numberFromString:", nf_number as P),
            ("getObjectValue:forString:range:error:", nf_object as P), ("getObjectValue:forString:errorDescription:", nf_object_described as P),
            ("setFormat:", nf_set_plain_format as P),
        ],
        &[
            ("numberStyle", nf_style as P, nf_set_style as P), ("locale", nf_locale as P, nf_set_locale as P),
            ("positiveFormat", nf_positive as P, nf_set_positive as P), ("negativeFormat", nf_negative as P, nf_set_negative as P),
            ("minimumFractionDigits", nf_get::<MIN_FRACTION> as P, nf_set::<MIN_FRACTION> as P),
            ("maximumFractionDigits", nf_get::<MAX_FRACTION> as P, nf_set::<MAX_FRACTION> as P),
            ("minimumIntegerDigits", nf_get::<MIN_INTEGER> as P, nf_set::<MIN_INTEGER> as P),
            ("maximumIntegerDigits", nf_get::<MAX_INTEGER> as P, nf_set::<MAX_INTEGER> as P),
            ("minimumSignificantDigits", nf_get::<MIN_SIGNIFICANT> as P, nf_set::<MIN_SIGNIFICANT> as P),
            ("maximumSignificantDigits", nf_get::<MAX_SIGNIFICANT> as P, nf_set::<MAX_SIGNIFICANT> as P),
            ("usesSignificantDigits", nf_get_bool::<SIGNIFICANT_DIGITS> as P, nf_set_bool::<SIGNIFICANT_DIGITS> as P),
            ("usesGroupingSeparator", nf_get_bool::<GROUPING> as P, nf_set_bool::<GROUPING> as P),
            ("groupingSize", nf_get::<GROUPING_SIZE> as P, nf_set::<GROUPING_SIZE> as P),
            ("secondaryGroupingSize", nf_get::<SECONDARY_GROUPING_SIZE> as P, nf_set::<SECONDARY_GROUPING_SIZE> as P),
            ("roundingMode", nf_get::<ROUNDING_MODE> as P, nf_set::<ROUNDING_MODE> as P),
            ("formatWidth", nf_get::<FORMAT_WIDTH> as P, nf_set::<FORMAT_WIDTH> as P),
            ("lenient", nf_get_bool::<LENIENT_PARSE> as P, nf_set_bool::<LENIENT_PARSE> as P),
            ("roundingIncrement", nf_increment as P, nf_set_increment as P), ("multiplier", nf_multiplier as P, nf_set_multiplier as P),
            ("minimum", nf_minimum as P, nf_set_minimum as P), ("maximum", nf_maximum as P, nf_set_maximum as P),
            ("nilSymbol", nf_nil as P, nf_set_nil as P), ("zeroSymbol", nf_zero as P, nf_set_zero as P),
            ("allowsFloats", nf_floats as P, nf_set_floats as P), ("generatesDecimalNumbers", nf_decimals as P, nf_set_decimals as P),
            ("partialStringValidationEnabled", nf_partial as P, nf_set_partial as P),
            ("positivePrefix", nf_text::<POSITIVE_PREFIX> as P, nf_set_text::<POSITIVE_PREFIX> as P),
            ("positiveSuffix", nf_text::<POSITIVE_SUFFIX> as P, nf_set_text::<POSITIVE_SUFFIX> as P),
            ("negativePrefix", nf_text::<NEGATIVE_PREFIX> as P, nf_set_text::<NEGATIVE_PREFIX> as P),
            ("negativeSuffix", nf_text::<NEGATIVE_SUFFIX> as P, nf_set_text::<NEGATIVE_SUFFIX> as P),
            ("paddingCharacter", nf_text::<PADDING_CHARACTER> as P, nf_set_text::<PADDING_CHARACTER> as P),
            ("currencyCode", nf_text::<CURRENCY_CODE> as P, nf_set_text::<CURRENCY_CODE> as P),
            ("decimalSeparator", nf_symbol::<DECIMAL_SEPARATOR> as P, nf_set_symbol::<DECIMAL_SEPARATOR> as P),
            ("groupingSeparator", nf_symbol::<GROUPING_SEPARATOR> as P, nf_set_symbol::<GROUPING_SEPARATOR> as P),
            ("percentSymbol", nf_symbol::<PERCENT> as P, nf_set_symbol::<PERCENT> as P),
            ("minusSign", nf_symbol::<MINUS> as P, nf_set_symbol::<MINUS> as P), ("plusSign", nf_symbol::<PLUS> as P, nf_set_symbol::<PLUS> as P),
            ("currencySymbol", nf_symbol::<CURRENCY> as P, nf_set_symbol::<CURRENCY> as P),
            ("internationalCurrencySymbol", nf_symbol::<CURRENCY_NAME> as P, nf_set_symbol::<CURRENCY_NAME> as P),
            ("notANumberSymbol", nf_symbol::<NOT_A_NUMBER> as P, nf_set_symbol::<NOT_A_NUMBER> as P),
            ("positiveInfinitySymbol", nf_symbol::<INFINITY> as P, nf_set_symbol::<INFINITY> as P),
        ],
    );
    add_class_method(nf, "localizedStringFromNumber:numberStyle:", nf_localized as P);

    let bc = define::<Sizes>(
        "NSByteCountFormatter",
        &[("stringFromByteCount:", bc_string as P), ("stringForObjectValue:", bc_object as P)],
        &[
            ("countStyle", bc_style as P, bc_set_style as P), ("allowedUnits", bc_units as P, bc_set_units as P),
            ("includesUnit", bc_unit as P, bc_set_unit as P), ("includesCount", bc_count as P, bc_set_count as P),
            ("includesActualByteCount", bc_actual as P, bc_set_actual as P), ("allowsNonnumericFormatting", bc_words as P, bc_set_words as P),
            ("adaptive", bc_adaptive as P, bc_set_adaptive as P), ("zeroPadsFractionDigits", bc_pads as P, bc_set_pads as P),
        ],
    );
    add_class_method(bc, "stringFromByteCount:countStyle:", bc_class_string as P);

    let cf = define::<Durations>(
        "NSDateComponentsFormatter",
        &[
            ("stringFromTimeInterval:", cf_interval as P), ("stringFromDate:toDate:", cf_between as P), ("stringFromDateComponents:", cf_components as P),
            ("stringForObjectValue:", cf_components as P),
        ],
        &[
            ("unitsStyle", cf_style as P, cf_set_style as P), ("allowedUnits", cf_units as P, cf_set_units as P),
            ("zeroFormattingBehavior", cf_zeros as P, cf_set_zeros as P), ("maximumUnitCount", cf_most as P, cf_set_most as P),
            ("collapsesLargestUnit", cf_collapses as P, cf_set_collapses as P), ("allowsFractionalUnits", cf_fraction as P, cf_set_fraction as P),
            ("includesApproximationPhrase", cf_about as P, cf_set_about as P), ("includesTimeRemainingPhrase", cf_remains as P, cf_set_remains as P),
            ("calendar", cf_calendar as P, cf_set_calendar as P),
        ],
    );
    add_class_method(cf, "localizedStringFromDateComponents:unitsStyle:", cf_class_string as P);

    define::<Relative>(
        "NSRelativeDateTimeFormatter",
        &[
            ("localizedStringForDate:relativeToDate:", rf_between as P), ("localizedStringFromTimeInterval:", rf_interval as P),
            ("localizedStringFromDateComponents:", rf_components as P),
        ],
        &[
            ("dateTimeStyle", rf_named as P, rf_set_named as P), ("unitsStyle", rf_style as P, rf_set_style as P),
            ("locale", rf_locale as P, rf_set_locale as P), ("calendar", rf_calendar as P, rf_set_calendar as P),
        ],
    );
    let lf = define::<Lists>(
        "NSListFormatter",
        &[("stringFromItems:", lf_string as P), ("stringForObjectValue:", lf_string as P)],
        &[("locale", lf_locale as P, lf_set_locale as P), ("itemFormatter", lf_item as P, lf_set_item as P)],
    );
    add_class_method(lf, "localizedStringByJoiningStrings:", lf_join as P);

    register_units_and_measurements();
    define::<MeasurementFmt>(
        "NSMeasurementFormatter",
        &[
            ("stringFromMeasurement:", mf_string_from_measurement as P),
            ("stringFromUnit:", mf_string_from_unit as P),
            ("stringForObjectValue:", mf_string_from_measurement as P),
        ],
        &[
            ("unitOptions", mf_options as P, mf_set_options as P),
            ("unitStyle", mf_style as P, mf_set_style as P),
            ("locale", mf_locale as P, mf_set_locale as P),
            ("numberFormatter", mf_number_formatter as P, mf_set_number_formatter as P),
        ],
    );
}

// ---------------------------------------------------------------- NSUnit / NSDimension / NSMeasurement / NSMeasurementFormatter

#[derive(Clone)]
struct UnitInfo {
    symbol: String,
    coeff: f64,
    constant: f64,
}
impl Default for UnitInfo {
    fn default() -> Self {
        Self { symbol: String::new(), coeff: 1.0, constant: 0.0 }
    }
}

fn make_unit(class_name: &str, symbol: &str, coeff: f64, constant: f64) -> Id {
    let cls = get_class(class_name);
    crate::payload::alloc_with_payload(
        cls,
        Mutex::new(UnitInfo { symbol: symbol.to_string(), coeff, constant }),
    )
}

extern "C-unwind" fn unit_init_symbol(this: Id, _: Sel, sym: Id) -> Id {
    let s = string(sym).unwrap_or_default();
    change::<UnitInfo>(this, |u| u.symbol = s);
    this
}
extern "C-unwind" fn unit_symbol(this: Id, _: Sel) -> Id {
    text(&read::<UnitInfo>(this).symbol)
}
extern "C-unwind" fn unit_is_equal(this: Id, _: Sel, other: Id) -> bool {
    if this == other { return true; }
    if this.is_null() || other.is_null() { return false; }
    let a = read::<UnitInfo>(this);
    let b = read::<UnitInfo>(other);
    a.symbol == b.symbol && (a.coeff - b.coeff).abs() < 1e-12 && (a.constant - b.constant).abs() < 1e-12
}
extern "C-unwind" fn unit_temp_celsius(_: Id, _: Sel) -> Id {
    static U: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *U.get_or_init(|| make_unit("NSUnitTemperature", "°C", 1.0, 273.15) as usize) as Id
}
extern "C-unwind" fn unit_temp_fahrenheit(_: Id, _: Sel) -> Id {
    static U: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *U.get_or_init(|| make_unit("NSUnitTemperature", "°F", 5.0 / 9.0, 255.3722222222222) as usize) as Id
}
extern "C-unwind" fn unit_temp_kelvin(_: Id, _: Sel) -> Id {
    static U: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *U.get_or_init(|| make_unit("NSUnitTemperature", "K", 1.0, 0.0) as usize) as Id
}

/// Convert a numeric `value` from `from_unit` to `to_unit` using their linear converters.
pub fn nsunit_convert(value: f64, from_unit: *const c_void, to_unit: *const c_void) -> f64 {
    if from_unit.is_null() || to_unit.is_null() || from_unit == to_unit {
        return value;
    }
    let from = read::<UnitInfo>(from_unit as Id);
    let to = read::<UnitInfo>(to_unit as Id);
    if to.coeff == 0.0 {
        return value;
    }
    let base = value * from.coeff + from.constant;
    (base - to.constant) / to.coeff
}

#[derive(Clone, Default)]
struct MeasurementState {
    value: f64,
    unit: Held,
}
extern "C-unwind" fn meas_init_value_unit(this: Id, _: Sel, unit_ptr: Id) -> Id {
    let val = obuntu_abi_objc::dispatch::msg_f64(0, 0);
    change::<MeasurementState>(this, |m| {
        m.value = val;
        m.unit = Held::new(unit_ptr);
    });
    this
}
extern "C-unwind" fn meas_double_value(this: Id, _: Sel) -> f64 {
    read::<MeasurementState>(this).value
}
extern "C-unwind" fn meas_unit(this: Id, _: Sel) -> Id {
    read::<MeasurementState>(this).unit.get()
}
extern "C-unwind" fn meas_convert(this: Id, _: Sel, to_unit: Id) -> Id {
    let m = read::<MeasurementState>(this);
    let converted = nsunit_convert(m.value, m.unit.get(), to_unit);
    let cls = get_class("NSMeasurement");
    let state = MeasurementState { value: converted, unit: Held::new(to_unit) };
    objc_autorelease(crate::payload::alloc_with_payload(cls, Mutex::new(state)))
}

#[derive(Clone)]
struct MeasurementFmt {
    unit_options: usize,
    unit_style: isize,
    locale: Held,
    number_formatter: Held,
}
impl Default for MeasurementFmt {
    fn default() -> Self {
        Self { unit_options: 0, unit_style: 2, locale: Held::default(), number_formatter: Held::default() }
    }
}
accessors! { MeasurementFmt;
    mf_options, mf_set_options: usize, |s| s.unit_options, |s, v| s.unit_options = v;
    mf_style, mf_set_style: isize, |s| s.unit_style, |s, v| s.unit_style = v;
    mf_locale, mf_set_locale: Id, |s| s.locale.get(), |s, v| s.locale = Held::new(v);
}
extern "C-unwind" fn mf_number_formatter(this: Id, _: Sel) -> Id {
    let mut out = NIL;
    change::<MeasurementFmt>(this, |s| {
        if s.number_formatter.get().is_null() {
            let nf = objc_msgSend(get_class("NSNumberFormatter") as Id, intern_sel("new"), 0, 0, 0, 0);
            s.number_formatter = Held::owned(nf);
        }
        out = s.number_formatter.get();
    });
    out
}
extern "C-unwind" fn mf_set_number_formatter(this: Id, _: Sel, v: Id) {
    change::<MeasurementFmt>(this, |s| s.number_formatter = Held::new(v));
}

/// Format `(value, unit)` using an `NSMeasurementFormatter` instance.
pub fn nsmeasurement_format(formatter: *const c_void, value: f64, unit: *const c_void) -> String {
    let nf = if formatter.is_null() { NIL } else { mf_number_formatter(formatter as Id, intern_sel("numberFormatter")) };
    let num_str = if !nf.is_null() {
        let num = objc_autorelease(nsnumber_double(value));
        let formatted = objc_msgSend(nf, intern_sel("stringFromNumber:"), num as usize, 0, 0, 0);
        string(formatted).unwrap_or_else(|| format!("{value:.1}"))
    } else {
        format!("{value:.1}")
    };
    let sym = if unit.is_null() { String::new() } else { read::<UnitInfo>(unit as Id).symbol };
    if sym.is_empty() {
        num_str
    } else if sym.starts_with('°') {
        format!("{num_str}{sym}")
    } else {
        format!("{num_str} {sym}")
    }
}

extern "C-unwind" fn mf_string_from_measurement(this: Id, _: Sel, m: Id) -> Id {
    if m.is_null() {
        return text("");
    }
    let st = read::<MeasurementState>(m);
    text(&nsmeasurement_format(this, st.value, st.unit.get()))
}
extern "C-unwind" fn mf_string_from_unit(_: Id, _: Sel, u: Id) -> Id {
    if u.is_null() { text("") } else { text(&read::<UnitInfo>(u).symbol) }
}

fn register_units_and_measurements() {
    let ns_object = get_class("NSObject");
    let ns_unit = define_class::<Mutex<UnitInfo>>("NSUnit", ns_object);
    add_method(ns_unit, "initWithSymbol:", unit_init_symbol as P);
    add_method(ns_unit, "symbol", unit_symbol as P);
    add_method(ns_unit, "isEqual:", unit_is_equal as P);
    add_method(ns_unit, "copyWithZone:", copy::<UnitInfo> as P);

    let ns_dim = define_class::<Mutex<UnitInfo>>("NSDimension", ns_unit);
    add_class_method(ns_dim, "baseUnit", unit_temp_kelvin as P);

    let ns_temp = define_class::<Mutex<UnitInfo>>("NSUnitTemperature", ns_dim);
    add_class_method(ns_temp, "celsius", unit_temp_celsius as P);
    add_class_method(ns_temp, "fahrenheit", unit_temp_fahrenheit as P);
    add_class_method(ns_temp, "kelvin", unit_temp_kelvin as P);
    add_class_method(ns_temp, "baseUnit", unit_temp_kelvin as P);

    macro_rules! dim_unit {
        ($fn_name:ident, $cls:literal, $sym:literal, $coeff:expr) => {
            extern "C-unwind" fn $fn_name(_: Id, _: Sel) -> Id {
                static U: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
                *U.get_or_init(|| make_unit($cls, $sym, $coeff, 0.0) as usize) as Id
            }
        };
    }
    dim_unit!(u_dur_hr, "NSUnitDuration", "hr", 3600.0);
    dim_unit!(u_dur_min, "NSUnitDuration", "min", 60.0);
    dim_unit!(u_dur_sec, "NSUnitDuration", "s", 1.0);
    dim_unit!(u_dur_ms, "NSUnitDuration", "ms", 1e-3);
    dim_unit!(u_dur_us, "NSUnitDuration", "µs", 1e-6);
    dim_unit!(u_dur_ns, "NSUnitDuration", "ns", 1e-9);
    dim_unit!(u_dur_ps, "NSUnitDuration", "ps", 1e-12);

    let ns_dur = define_class::<Mutex<UnitInfo>>("NSUnitDuration", ns_dim);
    add_class_method(ns_dur, "hours", u_dur_hr as P);
    add_class_method(ns_dur, "minutes", u_dur_min as P);
    add_class_method(ns_dur, "seconds", u_dur_sec as P);
    add_class_method(ns_dur, "milliseconds", u_dur_ms as P);
    add_class_method(ns_dur, "microseconds", u_dur_us as P);
    add_class_method(ns_dur, "nanoseconds", u_dur_ns as P);
    add_class_method(ns_dur, "picoseconds", u_dur_ps as P);
    add_class_method(ns_dur, "baseUnit", u_dur_sec as P);

    dim_unit!(u_is_bits, "NSUnitInformationStorage", "bit", 1.0);
    dim_unit!(u_is_nibbles, "NSUnitInformationStorage", "nibble", 4.0);
    dim_unit!(u_is_bytes, "NSUnitInformationStorage", "B", 8.0);
    dim_unit!(u_is_kb, "NSUnitInformationStorage", "kB", 8e3);
    dim_unit!(u_is_mb, "NSUnitInformationStorage", "MB", 8e6);
    dim_unit!(u_is_gb, "NSUnitInformationStorage", "GB", 8e9);
    dim_unit!(u_is_tb, "NSUnitInformationStorage", "TB", 8e12);
    dim_unit!(u_is_pb, "NSUnitInformationStorage", "PB", 8e15);
    dim_unit!(u_is_kib, "NSUnitInformationStorage", "KiB", 8.0 * 1024.0);
    dim_unit!(u_is_mib, "NSUnitInformationStorage", "MiB", 8.0 * 1048576.0);
    dim_unit!(u_is_gib, "NSUnitInformationStorage", "GiB", 8.0 * 1073741824.0);
    dim_unit!(u_is_tib, "NSUnitInformationStorage", "TiB", 8.0 * 1099511627776.0);
    dim_unit!(u_is_kbit, "NSUnitInformationStorage", "kbit", 1e3);
    dim_unit!(u_is_mbit, "NSUnitInformationStorage", "Mbit", 1e6);
    dim_unit!(u_is_gbit, "NSUnitInformationStorage", "Gbit", 1e9);

    let ns_info = define_class::<Mutex<UnitInfo>>("NSUnitInformationStorage", ns_dim);
    add_class_method(ns_info, "bits", u_is_bits as P);
    add_class_method(ns_info, "nibbles", u_is_nibbles as P);
    add_class_method(ns_info, "bytes", u_is_bytes as P);
    add_class_method(ns_info, "kilobytes", u_is_kb as P);
    add_class_method(ns_info, "megabytes", u_is_mb as P);
    add_class_method(ns_info, "gigabytes", u_is_gb as P);
    add_class_method(ns_info, "terabytes", u_is_tb as P);
    add_class_method(ns_info, "petabytes", u_is_pb as P);
    add_class_method(ns_info, "kibibytes", u_is_kib as P);
    add_class_method(ns_info, "mebibytes", u_is_mib as P);
    add_class_method(ns_info, "gibibytes", u_is_gib as P);
    add_class_method(ns_info, "tebibytes", u_is_tib as P);
    add_class_method(ns_info, "kilobits", u_is_kbit as P);
    add_class_method(ns_info, "megabits", u_is_mbit as P);
    add_class_method(ns_info, "gigabits", u_is_gbit as P);
    add_class_method(ns_info, "baseUnit", u_is_bits as P);

    let ns_meas = define_class::<Mutex<MeasurementState>>("NSMeasurement", ns_object);
    add_method(ns_meas, "initWithDoubleValue:unit:", meas_init_value_unit as P);
    add_method(ns_meas, "doubleValue", meas_double_value as P);
    add_method(ns_meas, "unit", meas_unit as P);
    add_method(ns_meas, "measurementByConvertingToUnit:", meas_convert as P);
    add_method(ns_meas, "copyWithZone:", copy::<MeasurementState> as P);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn zone(name: &str) -> Held {
        Held::new(objc_msgSend(get_class("NSTimeZone") as Id, intern_sel("timeZoneWithName:"), text(name) as usize, 0, 0, 0))
    }
    fn locale(id: &str) -> Held {
        crate::init_foundation_classes();
        Held::new(objc_msgSend(get_class("NSLocale") as Id, intern_sel("localeWithLocaleIdentifier:"), text(id) as usize, 0, 0, 0))
    }
    // 10 July 2026, 15:30:05 in London
    const T: f64 = 1_783_693_805.0;

    #[test]
    fn dates_are_written_and_read_by_their_pattern() {
        let mut d = Dates { locale: locale("en_GB"), zone: zone("Europe/London"), pattern: Some("EEE d MMM yyyy, HH:mm:ss".into()), ..Default::default() };
        assert_eq!(d.format(T), "Fri 10 Jul 2026, 15:30:05");
        assert_eq!(d.parse("Fri 10 Jul 2026, 15:30:05"), Some((T, 25)));
        assert_eq!(d.parse("10/07/2026"), None);
        d.pattern = Some("dd/MM/yyyy".into());
        // Day before month, as the pattern says.
        assert_eq!(d.parse("02/01/2026").map(|(t, _)| d.format(t)).as_deref(), Some("02/01/2026"));
        assert_eq!(Dates { pattern: None, date_style: 3, ..d.clone() }.format(T), "10 July 2026");
        assert_eq!(Dates { pattern: None, date_style: 3, locale: locale("fr_FR"), ..d }.format(T), "10 juillet 2026");
    }

    #[test]
    fn internet_dates_have_their_options() {
        locale("en");
        let iso = Iso::default();
        assert_eq!(iso.dates().format(T), "2026-07-10T14:30:05Z");
        assert_eq!(iso.dates().parse("2026-07-10T16:30:05+02:00").map(|p| p.0), Some(T));
        assert_eq!(iso.dates().parse("2026-07-10T14:30:05.250Z"), None);
        let precise = Iso { options: INTERNET | 2048, ..Default::default() };
        assert_eq!(precise.dates().parse("2026-07-10T14:30:05.250Z").map(|p| p.0), Some(T + 0.25));
    }

    #[test]
    fn numbers_follow_style_locale_and_limits() {
        let decimal = Numbers { style: 1, locale: locale("en_GB"), ..Default::default() };
        assert_eq!(decimal.format(NumberVal::Double(1234567.891)), "1,234,567.891");
        let mut two = decimal.clone();
        two.attributes.extend([(number::MIN_FRACTION, 2), (number::MAX_FRACTION, 2)]);
        assert_eq!(two.format(NumberVal::Int(5)), "5.00");
        assert_eq!(Numbers { style: 2, ..decimal.clone() }.format(NumberVal::Double(3.5)), "£3.50");
        assert_eq!(Numbers { style: 3, ..decimal.clone() }.format(NumberVal::Double(0.25)), "25%");
        assert_eq!(Numbers::default().format(NumberVal::Double(2.5)), "2");
        assert_eq!(Numbers { positive: Some("0.0x".into()), locale: locale("en"), ..Default::default() }.format(NumberVal::Double(2.0)), "2.0x");
        assert_eq!(decimal.parse("1,234.5").map(|p| p.0), Some(1234.5));
        assert_eq!(Numbers { maximum: Some(10.0), ..decimal }.parse("11"), None);
    }

    #[test]
    fn sizes_durations_and_lists_read_naturally() {
        locale("en");
        let size = |n| Sizes::default().format(n);
        assert_eq!([size(0), size(1), size(999), size(1500), size(1_234_567), size(5_368_709_120)], ["Zero KB", "1 byte", "999 bytes", "2 KB", "1.2 MB", "5.37 GB"]);
        assert_eq!(Sizes { style: 3, ..Default::default() }.format(1 << 20), "1 MB");
        let clock = Durations { units: 1 << 5 | 1 << 6 | 1 << 7, ..Default::default() };
        assert_eq!([clock.of_interval(3725.0), clock.of_interval(65.0), clock.of_interval(5.0)], ["1:02:05", "1:05", "0:05"]);
        assert_eq!(Durations { style: 3, ..clock.clone() }.of_interval(3660.0), "1 hour, 1 minute");
        assert_eq!(Durations { style: 1, ..clock }.of_interval(7260.0), "2h 1m");
        let past = Relative { locale: locale("en"), ..Default::default() };
        assert_eq!([past.of(-7200.0), past.of(86_400.0)], ["2 hours ago", "in 1 day"]);
        assert_eq!(Relative { named: true, ..past }.of(-86_400.0), "yesterday");
    }

    #[test]
    fn temperature_units_convert_and_format() {
        crate::init_foundation_classes();
        let temp_cls = get_class("NSUnitTemperature") as Id;
        let c = objc_msgSend(temp_cls, intern_sel("celsius"), 0, 0, 0, 0);
        let f = objc_msgSend(temp_cls, intern_sel("fahrenheit"), 0, 0, 0, 0);
        let k = objc_msgSend(temp_cls, intern_sel("kelvin"), 0, 0, 0, 0);
        assert!((nsunit_convert(0.0, c, f) - 32.0).abs() < 1e-6);
        assert!((nsunit_convert(100.0, c, f) - 212.0).abs() < 1e-6);
        assert!((nsunit_convert(25.0, c, k) - 298.15).abs() < 1e-6);
        assert!((nsunit_convert(212.0, f, c) - 100.0).abs() < 1e-6);

        let fmt = objc_msgSend(get_class("NSMeasurementFormatter") as Id, intern_sel("new"), 0, 0, 0, 0);
        let s = nsmeasurement_format(fmt, 42.0, c);
        assert!(s.contains("42") && s.contains("°C"), "unexpected formatted measurement: {s}");
        obuntu_abi_objc::dispatch::objc_release(fmt);
    }
}
