//! `FormatStyle` and `ParseStrategy`, and `Date.ISO8601FormatStyle`.
//!
//! Not provided: encoding and decoding styles themselves (`FormatStyle: Codable`).

use crate::codable::enums;
use crate::conformance;
use crate::metadata::{self, MetadataResponse, KIND_STRUCT};
use crate::protocol_table::*;
use crate::rt::*;
use crate::stdlib::SwiftString;
use crate::swiftcc::SwiftFrame;
use obuntu_abi_foundation::extras::nserror_new;
use obuntu_abi_foundation::url_date::nsdate_from_reference;
use obuntu_abi_objc::runtime::objc_msgSend;
use obuntu_abi_objc::selector::intern_sel;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::OnceLock;

// ---------------------------------------------------------------- Protocols

const STYLE_INPUT: &str = "_$s11FormatInput10Foundation0A5StylePTl";
const STYLE_OUTPUT: &str = "_$s12FormatOutput10Foundation0A5StylePTl";
const STYLE_HASHABLE: &str = "_$s10Foundation11FormatStylePSHTb";
const FORMAT: &str = "_$s10Foundation11FormatStyleP6formaty0B6OutputQz0B5InputQzFTq";
const LOCALE: &str = "_$s10Foundation11FormatStyleP6localeyxAA6LocaleVFTq";
const STRATEGY_INPUT: &str = "_$s10ParseInput10Foundation0A8StrategyPTl";
const STRATEGY_OUTPUT: &str = "_$s11ParseOutput10Foundation0A8StrategyPTl";
const STRATEGY_HASHABLE: &str = "_$s10Foundation13ParseStrategyPSHTb";
const PARSE: &str = "_$s10Foundation13ParseStrategyP5parsey0B6OutputQz0B5InputQzKFTq";
const PARSEABLE_STYLE: &str = "_$s10Foundation20ParseableFormatStylePAA0cD0Tb";
const STRATEGY: &str = "_$s8Strategy10Foundation20ParseableFormatStylePTl";
const STRATEGY_CONFORMS: &str = "_$s10Foundation20ParseableFormatStyleP8StrategyAC_AA05ParseE0Tn";
const STRATEGY_GETTER: &str = "_$s10Foundation20ParseableFormatStyleP13parseStrategy0F0QzvgTq";

static PROTOCOLS: &[Protocol] = &[
    Protocol {
        name: "FormatStyle",
        stem: "10Foundation11FormatStyle",
        key: "10Foundation11FormatStyleP",
        class_bound: false,
        associated: &["FormatInput", "FormatOutput"],
        requirements: &[
            ("_$s10Foundation11FormatStylePSeTb", BASE, -1),
            ("_$s10Foundation11FormatStylePSETb", BASE, -1),
            (STYLE_HASHABLE, BASE, -1),
            (STYLE_INPUT, TYPE, -1),
            (STYLE_OUTPUT, TYPE, -1),
            (FORMAT, METHOD, 2),
            (LOCALE, METHOD, 2),
        ],
    },
    Protocol {
        name: "ParseStrategy",
        stem: "10Foundation13ParseStrategy",
        key: "10Foundation13ParseStrategyP",
        class_bound: false,
        associated: &["ParseInput", "ParseOutput"],
        requirements: &[
            ("_$s10Foundation13ParseStrategyPSeTb", BASE, -1),
            ("_$s10Foundation13ParseStrategyPSETb", BASE, -1),
            (STRATEGY_HASHABLE, BASE, -1),
            (STRATEGY_INPUT, TYPE, -1),
            (STRATEGY_OUTPUT, TYPE, -1),
            (PARSE, METHOD, 2),
        ],
    },
    Protocol {
        name: "ParseableFormatStyle",
        stem: "10Foundation20ParseableFormatStyle",
        key: "10Foundation20ParseableFormatStyleP",
        class_bound: false,
        associated: &["Strategy"],
        requirements: &[
            (PARSEABLE_STYLE, BASE, -1),
            (STRATEGY, TYPE, -1),
            (STRATEGY_CONFORMS, CONFORMS, -1),
            (STRATEGY_GETTER, GETTER, 1),
        ],
    },
];

fn table() -> &'static Table {
    static T: OnceLock<Table> = OnceLock::new();
    T.get_or_init(|| {
        let t = Table::new(PROTOCOLS, |requirement| match requirement {
            LOCALE => crate::swift_entry_addr!(obuntu_aot_style_locale),
            _ => 0,
        });
        t.set_target(STRATEGY_CONFORMS, t.protocol("ParseStrategy"));
        t
    })
}

// FormatStyle.locale(_:), unless the style has its own: self = &style, arg0 = &locale, arg1 = Self
extern "C" fn b_locale(f: &mut SwiftFrame) {
    init_copy(f.arg(1), f.indirect, f.self_);
}
crate::swift_entry!(obuntu_aot_style_locale, b_locale);

/// `value.formatted(style)`: self = &value, arg0 = &style, arg1 = its type, arg2 = its table.
extern "C" fn b_formatted(f: &mut SwiftFrame) {
    let (style, ty, wt) = (f.arg(0), f.arg(1), f.arg(2));
    call(table().witness(wt, FORMAT), style, f.indirect, &[f.self_, ty, wt]);
}
crate::swift_entry!(obuntu_aot_style_formatted, b_formatted);

/// `T(value, strategy:)`: arg0 = &value (given away), arg1 = &strategy (the same), arg2 = its
/// type, arg3 = its table.
extern "C" fn b_parsed(f: &mut SwiftFrame) {
    let (value, strategy, ty, wt) = (f.arg(0), f.arg(1), f.arg(2), f.arg(3));
    let r = call(table().witness(wt, PARSE), strategy, f.indirect, &[value, ty, wt]);
    destroy(table().associated(ty, wt, STRATEGY_INPUT), value);
    destroy(ty, strategy);
    f.error = r.error;
}
crate::swift_entry!(obuntu_aot_strategy_parsed, b_parsed);

// ---------------------------------------------------------------- Date.ISO8601FormatStyle

const YEAR: u8 = 1;
const MONTH: u8 = 2;
const WEEK: u8 = 4;
const DAY: u8 = 8;
const TIME: u8 = 16;
const ZONE: u8 = 32;

#[derive(Clone, PartialEq, Hash)]
struct Iso {
    /// What to write; nothing chosen means a whole date and time.
    fields: u8,
    date_dash: bool,
    space_before_time: bool,
    time_colon: bool,
    zone_colon: bool,
    fraction: bool,
    /// An `NSTimeZone`, or 0 for GMT.
    zone: u64,
}
impl Default for Iso {
    fn default() -> Iso {
        Iso { fields: 0, date_dash: true, space_before_time: false, time_colon: true, zone_colon: false, fraction: false, zone: 0 }
    }
}

const REFERENCE: f64 = 978_307_200.0;

/// Year, month and day of a day counted from 1970.
fn civil(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let (era, doe) = (z.div_euclid(146_097), z.rem_euclid(146_097));
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + (m <= 2) as i64, m, doy - (153 * mp + 2) / 5 + 1)
}
fn day_number(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let (era, yoe) = (y.div_euclid(400), y.rem_euclid(400));
    era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + (153 * ((m + 9) % 12) + 2) / 5 + d - 1 - 719_468
}
/// Monday is 1.
fn weekday(days: i64) -> i64 {
    (days + 3).rem_euclid(7) + 1
}
/// The first day of the ISO year's week 1, which is the week with 4 January.
fn first_week(year: i64) -> i64 {
    let fourth = day_number(year, 1, 4);
    fourth - (weekday(fourth) - 1)
}

impl Iso {
    fn chosen(&self) -> u8 {
        if self.fields == 0 { YEAR | MONTH | DAY | TIME | ZONE } else { self.fields }
    }

    /// Seconds the style's zone is ahead of GMT at a time.
    fn offset(&self, since_reference: f64) -> i64 {
        if self.zone == 0 {
            return 0;
        }
        let date = nsdate_from_reference(since_reference);
        let r = objc_msgSend(self.zone as *mut c_void, intern_sel("secondsFromGMTForDate:"), date as usize, 0, 0, 0) as i64;
        obuntu_abi_objc::dispatch::objc_release(date);
        r
    }

    fn format(&self, since_reference: f64) -> String {
        let fields = self.chosen();
        let offset = self.offset(since_reference);
        let mut t = since_reference + REFERENCE;
        let mut millis = 0;
        if self.fraction {
            let all = (t * 1000.0).floor();
            millis = all.rem_euclid(1000.0) as i64;
            t = (all / 1000.0).floor();
        }
        let local = t.floor() as i64 + offset;
        let (days, s) = (local.div_euclid(86_400), local.rem_euclid(86_400));
        let (year, month, day) = civil(days);
        let dash = if self.date_dash { "-" } else { "" };
        let mut date = Vec::new();
        let week_year = (year - 1..=year + 1).rev().find(|&y| first_week(y) <= days).unwrap_or(year);
        if fields & YEAR != 0 {
            date.push(format!("{:04}", if fields & WEEK != 0 { week_year } else { year }));
        }
        if fields & MONTH != 0 {
            date.push(format!("{month:02}"));
        }
        if fields & WEEK != 0 {
            date.push(format!("W{:02}", (days - first_week(week_year)) / 7 + 1));
        }
        if fields & DAY != 0 {
            date.push(match (fields & WEEK != 0, fields & MONTH != 0) {
                (true, _) => format!("{:02}", weekday(days)),
                (_, true) => format!("{day:02}"),
                _ => format!("{:03}", days - day_number(year, 1, 1) + 1),
            });
        }
        let mut out = date.join(dash);
        if fields & TIME != 0 {
            if !out.is_empty() {
                out.push(if self.space_before_time { ' ' } else { 'T' });
            }
            let colon = if self.time_colon { ":" } else { "" };
            out += &format!("{:02}{colon}{:02}{colon}{:02}", s / 3600, s / 60 % 60, s % 60);
            if self.fraction {
                out += &format!(".{millis:03}");
            }
        }
        if fields & ZONE != 0 {
            if offset == 0 {
                out.push('Z');
            } else {
                let (sign, o) = (if offset < 0 { '-' } else { '+' }, offset.abs());
                let colon = if self.zone_colon { ":" } else { "" };
                out += &format!("{sign}{:02}{colon}{:02}", o / 3600, o / 60 % 60);
                if o % 60 != 0 {
                    out += &format!("{colon}{:02}", o % 60);
                }
            }
        }
        out
    }

    /// Seconds since the start of 2001 of the time `text` gives.
    fn parse(&self, text: &str) -> Option<f64> {
        let fields = self.chosen();
        let mut p = Cursor { text: text.trim().as_bytes(), at: 0 };
        let mut separated = false;
        let mut separate = |p: &mut Cursor| -> Option<()> {
            let needed = std::mem::replace(&mut separated, true) && self.date_dash;
            if needed { p.take(b'-') } else { Some(()) }
        };
        let (mut year, mut month, mut day, mut week) = (1970, 1, 1, None);
        if fields & YEAR != 0 {
            separate(&mut p)?;
            year = p.digits(4)?;
        }
        if fields & MONTH != 0 {
            separate(&mut p)?;
            month = p.digits(2)?;
        }
        if fields & WEEK != 0 {
            separate(&mut p)?;
            p.take(b'W')?;
            week = Some(p.digits(2)?);
        }
        if fields & DAY != 0 {
            separate(&mut p)?;
            day = match (week, fields & MONTH != 0) {
                (None, false) => p.digits(3)?,
                (Some(_), _) => p.digits(if p.peek() == Some(b'0') { 2 } else { 1 })?,
                _ => p.digits(2)?,
            };
        }
        let days = match week {
            Some(w) if (1..=53).contains(&w) && (1..=7).contains(&day) => first_week(year) + 7 * (w - 1) + day - 1,
            None if fields & MONTH == 0 && (1..=366).contains(&day) => day_number(year, 1, 1) + day - 1,
            None if (1..=12).contains(&month) && (1..=31).contains(&day) => {
                let n = day_number(year, month, day);
                (civil(n) == (year, month, day)).then_some(n)?
            }
            _ => return None,
        };
        let (mut seconds, mut fraction) = (0, 0.0);
        if fields & TIME != 0 {
            if fields & !(TIME | ZONE) != 0 {
                p.take(if self.space_before_time { b' ' } else { b'T' })?;
            }
            let colon = |p: &mut Cursor| if self.time_colon { p.take(b':') } else { Some(()) };
            let h = p.digits(2)?;
            colon(&mut p)?;
            let m = p.digits(2)?;
            colon(&mut p)?;
            let s = p.digits(2)?;
            if h > 24 || m > 59 || s > 60 {
                return None;
            }
            seconds = h * 3600 + m * 60 + s;
            if self.fraction || p.peek() == Some(b'.') {
                p.take(b'.')?;
                fraction = p.fraction()?;
            }
        }
        let offset = match fields & ZONE != 0 {
            true => p.zone()?,
            // The text says nothing, so it is the style's own zone's time.
            false => self.offset((days * 86_400 + seconds) as f64 - REFERENCE),
        };
        (p.at == p.text.len()).then(|| (days * 86_400 + seconds - offset) as f64 - REFERENCE + fraction)
    }
}

struct Cursor<'a> {
    text: &'a [u8],
    at: usize,
}
impl Cursor<'_> {
    fn peek(&self) -> Option<u8> {
        self.text.get(self.at).copied()
    }
    fn take(&mut self, c: u8) -> Option<()> {
        (self.peek()?.eq_ignore_ascii_case(&c)).then(|| self.at += 1)
    }
    fn digits(&mut self, count: usize) -> Option<i64> {
        let d = self.text.get(self.at..self.at + count)?;
        self.at += count;
        d.iter().all(u8::is_ascii_digit).then(|| d.iter().fold(0, |n, c| n * 10 + (c - b'0') as i64))
    }
    fn fraction(&mut self) -> Option<f64> {
        let start = self.at;
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.at += 1;
        }
        let digits = std::str::from_utf8(&self.text[start..self.at]).ok()?;
        format!("0.{digits}").parse().ok().filter(|_| !digits.is_empty())
    }
    /// `Z` or an offset such as `+0100`, `-05:30`.
    fn zone(&mut self) -> Option<i64> {
        if self.take(b'Z').is_some() {
            return Some(0);
        }
        let sign = match self.peek()? {
            b'+' => 1,
            b'-' => -1,
            _ => return None,
        };
        self.at += 1;
        let mut offset = self.digits(2)? * 3600;
        for unit in [60, 1] {
            let start = self.at;
            let _ = self.take(b':');
            if self.peek().is_none_or(|c| !c.is_ascii_digit()) {
                self.at = start;
                break;
            }
            offset += self.digits(2)? * unit;
        }
        Some(sign * offset)
    }
}

/// A style is a reference to its settings, which never change: a changed style is a new one.
fn settings_class() -> &'static BoxClass<Iso> {
    static C: OnceLock<BoxClass<Iso>> = OnceLock::new();
    C.get_or_init(|| BoxClass::new("ISO8601FormatStyle.Storage"))
}
fn iso(p: u64) -> &'static Iso {
    settings_class().get(rd64(p)).unwrap_or_else(|| fatal("not an ISO 8601 format style"))
}
fn store(out: u64, style: Iso) {
    wr64(out, settings_class().make(style));
}

struct Types {
    style: u64,
    date_separator: u64,
    date_time_separator: u64,
    time_separator: u64,
    zone_separator: u64,
}
fn types() -> &'static Types {
    static T: OnceLock<Types> = OnceLock::new();
    T.get_or_init(|| {
        let parent = crate::gtype::module_descriptor("Foundation");
        let d = crate::gtype::plain_descriptor(parent, "ISO8601FormatStyle", false);
        let style = metadata::alloc_type_metadata_with_vwt_args(metadata::make_class_existential_vwt(8), KIND_STRUCT, d as *const c_void, [0; 4]);
        const KEY: &str = "10Foundation4DateV18ISO8601FormatStyleV";
        metadata::register_mangled_type(KEY, style);
        let choice = |name: &str| enums::define(d, name, &format!("{KEY}{}{name}O", name.len()), &[], 2);
        Types {
            style: style as u64,
            date_separator: choice("DateSeparator"),
            date_time_separator: choice("DateTimeSeparator"),
            time_separator: choice("TimeSeparator"),
            zone_separator: choice("TimeZoneSeparator"),
        }
    })
}
/// The cases of every separator, in the order they are declared.
static FIRST: u32 = 0;
static SECOND: u32 = 1;

fn is_first(ty: u64, p: u64) -> bool {
    enum_case(ty, p) == FIRST
}
fn string(f: &SwiftFrame, i: usize) -> String {
    SwiftString { count_and_flags: f.arg(i), object: f.arg(i + 1) }.to_utf8_string()
}

fn parse_into(f: &mut SwiftFrame, style: &Iso, text: &str) {
    match style.parse(text) {
        Some(t) => wr64(f.indirect, t.to_bits()),
        None => {
            let message = format!("Cannot parse {text}. String should adhere to the preferred format of the style, such as {}.", style.format(0.0));
            // NSFormattingError
            f.error = nserror_new("NSCocoaErrorDomain", 2048, &message) as u64;
        }
    }
}

macro_rules! functions {
    ($($entry:ident, $body:ident, [$($symbol:literal),*], |$f:ident| $e:expr;)*) => {
        $(
            extern "C" fn $body($f: &mut SwiftFrame) {
                $e
            }
            crate::swift_entry!($entry, $body);
        )*
        fn register_functions(syms: &mut HashMap<&'static str, usize>) {
            $($(syms.insert($symbol, crate::swift_entry_addr!($entry));)*)*
        }
    };
}
functions! {
    obuntu_aot_iso_default, b_default, [
        "_$s10Foundation11FormatStylePA2A4DateV07ISO8601bC0VRszrlE7iso8601AGvgZ",
        "_$s10Foundation13ParseStrategyPA2A4DateV18ISO8601FormatStyleVRszrlE7iso8601AGvgZ",
        "_$s10Foundation20ParseableFormatStylePA2A4DateV07ISO8601cD0VRszrlE7iso8601AGvgZ"
    ], |f| store(f.indirect, Iso::default());
    obuntu_aot_iso_year, b_year, ["_$s10Foundation4DateV18ISO8601FormatStyleV4yearAEyF"], |f| add(f, YEAR);
    obuntu_aot_iso_month, b_month, ["_$s10Foundation4DateV18ISO8601FormatStyleV5monthAEyF"], |f| add(f, MONTH);
    obuntu_aot_iso_week, b_week, ["_$s10Foundation4DateV18ISO8601FormatStyleV10weekOfYearAEyF"], |f| add(f, WEEK);
    obuntu_aot_iso_day, b_day, ["_$s10Foundation4DateV18ISO8601FormatStyleV3dayAEyF"], |f| add(f, DAY);
    obuntu_aot_iso_time, b_time, ["_$s10Foundation4DateV18ISO8601FormatStyleV4time26includingFractionalSecondsAESb_tF"], |f| {
        let s = iso(f.self_);
        store(f.indirect, Iso { fields: s.fields | TIME, fraction: f.arg(0) & 1 != 0, ..s.clone() });
    };
    obuntu_aot_iso_zone, b_zone, ["_$s10Foundation4DateV18ISO8601FormatStyleV8timeZone9separatorA2E04TimeG9SeparatorO_tF"], |f| {
        let s = iso(f.self_);
        store(f.indirect, Iso { fields: s.fields | ZONE, zone_colon: is_first(types().zone_separator, f.arg(0)), ..s.clone() });
    };
    obuntu_aot_iso_date_separator, b_date_separator, ["_$s10Foundation4DateV18ISO8601FormatStyleV13dateSeparatoryA2E0bG0OF"], |f|
        store(f.indirect, Iso { date_dash: is_first(types().date_separator, f.arg(0)), ..iso(f.self_).clone() });
    obuntu_aot_iso_date_time_separator, b_date_time_separator, ["_$s10Foundation4DateV18ISO8601FormatStyleV17dateTimeSeparatoryA2E0bgH0OF"], |f|
        store(f.indirect, Iso { space_before_time: is_first(types().date_time_separator, f.arg(0)), ..iso(f.self_).clone() });
    obuntu_aot_iso_time_separator, b_time_separator, ["_$s10Foundation4DateV18ISO8601FormatStyleV13timeSeparatoryA2E04TimeG0OF"], |f|
        store(f.indirect, Iso { time_colon: is_first(types().time_separator, f.arg(0)), ..iso(f.self_).clone() });
    // arg0-3 = &separators (date, date and time, time, zone), arg4 = fraction, arg5 = &zone
    obuntu_aot_iso_init, b_init, ["_$s10Foundation4DateV18ISO8601FormatStyleV13dateSeparator0f4TimeG004timeG00i4ZoneG026includingFractionalSeconds0iJ0A2E0bG0O_AE0bhG0OAE0hG0OAE0hjG0OSbAA0hJ0VtcfC"], |f| {
        let t = types();
        store(f.indirect, Iso {
            fields: 0,
            date_dash: is_first(t.date_separator, f.arg(0)),
            space_before_time: is_first(t.date_time_separator, f.arg(1)),
            time_colon: is_first(t.time_separator, f.arg(2)),
            zone_colon: is_first(t.zone_separator, f.arg(3)),
            fraction: f.arg(4) & 1 != 0,
            // Styles are few and a zone is small: it is never given back.
            zone: rd64(f.arg(5)),
        });
    };
    // self = &style, arg0-1 = the text
    obuntu_aot_iso_parse, b_parse, ["_$s10Foundation4DateV18ISO8601FormatStyleV5parseyACSSKF"], |f| {
        let text = string(f, 0);
        parse_into(f, iso(f.self_), &text);
    };
    // self = &style, arg0 = &date
    obuntu_aot_iso_format, b_format, ["_$s10Foundation4DateV18ISO8601FormatStyleV6formatySSACF"], |f| {
        let s = SwiftString::from_bytes(iso(f.self_).format(f64::from_bits(rd64(f.arg(0)))).as_bytes());
        f.ret2(s.count_and_flags, s.object);
    };
    // Witnesses: everything by address
    obuntu_aot_iso_format_w, w_format, [], |f| {
        let s = SwiftString::from_bytes(iso(f.self_).format(f64::from_bits(rd64(f.arg(0)))).as_bytes());
        wr64(f.indirect, s.count_and_flags);
        wr64(f.indirect + 8, s.object);
    };
    obuntu_aot_iso_parse_w, w_parse, [], |f| {
        let p = f.arg(0);
        let text = SwiftString { count_and_flags: rd64(p), object: rd64(p + 8) }.to_utf8_string();
        parse_into(f, iso(f.self_), &text);
    };
    obuntu_aot_iso_strategy_w, w_strategy, [], |f| init_copy(types().style, f.indirect, f.self_);
    obuntu_aot_iso_eq_w, w_eq, [], |f| f.ret1((iso(f.arg(0)) == iso(f.arg(1))) as u64);
    obuntu_aot_iso_hash_value_w, w_hash_value, [], |f| f.ret1(hash(iso(f.self_)));
    obuntu_aot_iso_hash_into_w, w_hash_into, [], |f| crate::hasher::SwiftHasher::at(f.arg(0)).u64(hash(iso(f.self_)));
    obuntu_aot_iso_raw_hash_w, w_raw_hash, [], |f| f.ret1(crate::hasher::hash_u64(f.arg(0), hash(iso(f.self_))));
}
fn add(f: &mut SwiftFrame, field: u8) {
    let s = iso(f.self_);
    store(f.indirect, Iso { fields: s.fields | field, ..s.clone() });
}
fn hash(style: &Iso) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut h = DefaultHasher::new();
    style.hash(&mut h);
    h.finish()
}

macro_rules! accessors {
    ($($name:ident => $field:ident),*) => {
        $(extern "C" fn $name(_request: usize) -> MetadataResponse {
            MetadataResponse { value: types().$field as *const c_void, state: 0 }
        })*
    };
}
accessors! { m_style => style, m_date => date_separator, m_date_time => date_time_separator, m_time => time_separator, m_zone => zone_separator }

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    use crate::swift_entry_addr as addr;
    table().register_symbols(syms);
    register_functions(syms);
    let (t, protocols) = (types(), table());
    let d = descriptor_of(t.style);
    conformance::define(d, known_protocol("SQ"), None, |_| vec![(1, addr!(obuntu_aot_iso_eq_w) as u64)]);
    conformance::define(d, known_protocol("SH"), None, |ty| {
        vec![
            (1, conforms(ty, known_protocol("SQ"))),
            (2, addr!(obuntu_aot_iso_hash_value_w) as u64),
            (3, addr!(obuntu_aot_iso_hash_into_w) as u64),
            (4, addr!(obuntu_aot_iso_raw_hash_w) as u64),
        ]
    });
    let style = conformance::define(d, protocols.protocol("FormatStyle"), None, |ty| {
        let s = |r| table().slot(r);
        vec![
            (s(STYLE_HASHABLE), conforms(ty, known_protocol("SH"))),
            (s(STYLE_INPUT), known_type("10Foundation4DateV")),
            (s(STYLE_OUTPUT), known_type("SS")),
            (s(FORMAT), addr!(obuntu_aot_iso_format_w) as u64),
            (s(LOCALE), addr!(obuntu_aot_style_locale) as u64),
        ]
    });
    let strategy = conformance::define(d, protocols.protocol("ParseStrategy"), None, |ty| {
        let s = |r| table().slot(r);
        vec![
            (s(STRATEGY_HASHABLE), conforms(ty, known_protocol("SH"))),
            (s(STRATEGY_INPUT), known_type("SS")),
            (s(STRATEGY_OUTPUT), known_type("10Foundation4DateV")),
            (s(PARSE), addr!(obuntu_aot_iso_parse_w) as u64),
        ]
    });
    let parseable = conformance::define(d, protocols.protocol("ParseableFormatStyle"), None, |ty| {
        let s = |r| table().slot(r);
        vec![
            (s(PARSEABLE_STYLE), conforms(ty, table().protocol("FormatStyle"))),
            (s(STRATEGY), ty),
            (s(STRATEGY_CONFORMS), conforms(ty, table().protocol("ParseStrategy"))),
            (s(STRATEGY_GETTER), addr!(obuntu_aot_iso_strategy_w) as u64),
        ]
    });
    const STYLE: &str = "_$s10Foundation4DateV18ISO8601FormatStyleV";
    let mut put = |name: String, value: u64| {
        syms.insert(name.leak(), value as usize);
    };
    for (name, value) in [("AA0dE0AAMc", style), ("AA13ParseStrategyAAMc", strategy), ("AA09ParseabledE0AAMc", parseable), ("Mn", d), ("N", t.style)] {
        put(format!("{STYLE}{name}"), value);
    }
    put(format!("{STYLE}Ma"), m_style as *const () as u64);
    // The types' names as their symbols spell them, with their two cases.
    for (name, ty, accessor, cases) in [
        ("0B9SeparatorO", t.date_separator, m_date as *const () as u64, ["4dash", "7omitted"]),
        ("0B13TimeSeparatorO", t.date_time_separator, m_date_time as *const () as u64, ["5space", "8standard"]),
        ("13TimeSeparatorO", t.time_separator, m_time as *const () as u64, ["5colon", "7omitted"]),
        ("17TimeZoneSeparatorO", t.zone_separator, m_zone as *const () as u64, ["5colon", "7omitted"]),
    ] {
        put(format!("{STYLE}{name}Ma"), accessor);
        put(format!("{STYLE}{name}Mn"), descriptor_of(ty));
        put(format!("{STYLE}{name}N"), ty);
        for (case, tag) in cases.into_iter().zip([&FIRST, &SECOND]) {
            put(format!("{STYLE}{name}{case}yA2GmFWC"), tag as *const u32 as u64);
        }
    }
    let (formatted, parsed) = (addr!(obuntu_aot_style_formatted), addr!(obuntu_aot_strategy_parsed));
    syms.extend([
        ("_$s10Foundation11FormatStylePAAE6localeyxAA6LocaleVF", addr!(obuntu_aot_style_locale)),
        ("_$s10Foundation4DateV9formattedy12FormatOutputQzxAA0D5StyleRzAC0D5InputRtzlF", formatted),
        ("_$s10Foundation20PersonNameComponentsV9formattedy12FormatOutputQzxAA0F5StyleRzAC0F5InputRtzlF", formatted),
        ("_$ss8DurationV10FoundationE9formattedy12FormatOutputQzxAC0D5StyleRzAB0D5InputRtzlF", formatted),
        ("_$sSo9NSDecimala10FoundationE9formattedy12FormatOutputQzxAC0D5StyleRzAB0D5InputRtzlF", formatted),
        ("_$s10Foundation4DateV_8strategyAC10ParseInputQz_xtKcAA0D8StrategyRzAC0D6OutputRtzlufC", parsed),
        ("_$s10Foundation3URLV_8strategyAC10ParseInputQz_xtKcAA0D8StrategyRzAC0D6OutputRtzlufC", parsed),
    ]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso_dates_are_written_and_read() {
        let s = Iso::default();
        let t = s.parse("2026-10-27T11:34:32Z").unwrap();
        assert_eq!(t + REFERENCE, 1_793_100_872.0);
        assert_eq!(s.format(t), "2026-10-27T11:34:32Z");
        assert_eq!(s.parse("2026-10-27T13:04:32+0130"), Some(t));
        assert_eq!(s.parse("2026-10-27T06:34:32-05:00"), Some(t));
        assert_eq!(s.parse("2022-06-08T07:54:53.578760Z").map(|t| ((t.fract() + 1.0).fract() * 1000.0).round()), Some(579.0));
        for wrong in ["2026-13-01T00:00:00Z", "2026-02-30T00:00:00Z", "2026-10-27", "2026-10-27T11:34:32", "2026-10-27T11:34:32Zx", ""] {
            assert_eq!(s.parse(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn chosen_fields_and_separators_apply() {
        let t = Iso::default().parse("2027-01-02T03:04:05Z").unwrap();
        let date = Iso { fields: YEAR | MONTH | DAY, date_dash: false, ..Default::default() };
        assert_eq!((date.format(t), date.parse("20270102")), ("20270102".into(), Some(t - 11_045.0)));
        // 2 January 2027 is the Saturday of the last week of 2026.
        let week = Iso { fields: YEAR | WEEK | DAY, ..Default::default() };
        assert_eq!((week.format(t), week.parse("2026-W53-06")), ("2026-W53-06".into(), Some(t - 11_045.0)));
        assert_eq!(Iso { fields: YEAR | DAY, ..Default::default() }.format(t), "2027-002");
        let time = Iso { fields: TIME, fraction: true, ..Default::default() };
        assert_eq!(time.format(t + 0.25), "03:04:05.250");
    }

    #[test]
    fn apps_reach_the_style_through_its_protocols() {
        let mut syms = HashMap::new();
        crate::register_symbols(&mut syms);
        let f = |name: &str| syms[name] as u64;
        let (mut style, mut dated) = ([0u64], [0u64]);
        let (s, d) = (style.as_mut_ptr() as u64, dated.as_mut_ptr() as u64);
        call(f("_$s10Foundation13ParseStrategyPA2A4DateV18ISO8601FormatStyleVRszrlE7iso8601AGvgZ"), 0, s, &[]);
        call(f("_$s10Foundation4DateV18ISO8601FormatStyleV4time26includingFractionalSecondsAESb_tF"), s, d, &[1]);
        let ty = types().style;
        let text = |t: &str| {
            let s = SwiftString::from_bytes(t.as_bytes());
            [s.count_and_flags, s.object]
        };
        let (wt, mut date) = (conforms(ty, table().protocol("ParseStrategy")), [0u64]);
        let init = f("_$s10Foundation4DateV_8strategyAC10ParseInputQz_xtKcAA0D8StrategyRzAC0D6OutputRtzlufC");
        let given = text("2001-01-01T00:00:10Z");
        assert_eq!(call(init, 0, date.as_mut_ptr() as u64, &[given.as_ptr() as u64, s, ty, wt]).error, 0);
        assert_eq!(f64::from_bits(date[0]), 10.0);
        let (wt, mut out) = (conforms(ty, table().protocol("FormatStyle")), [0u64; 2]);
        let formatted = f("_$s10Foundation4DateV9formattedy12FormatOutputQzxAA0D5StyleRzAC0D5InputRtzlF");
        call(formatted, date.as_ptr() as u64, out.as_mut_ptr() as u64, &[d, ty, wt]);
        assert_eq!(SwiftString { count_and_flags: out[0], object: out[1] }.to_utf8_string(), "00:00:10.000");
        let (bad, mut again) = (text("soon"), [0u64]);
        call(f("_$s10Foundation13ParseStrategyPA2A4DateV18ISO8601FormatStyleVRszrlE7iso8601AGvgZ"), 0, again.as_mut_ptr() as u64, &[]);
        let wt = conforms(ty, table().protocol("ParseStrategy"));
        assert_ne!(call(init, 0, date.as_mut_ptr() as u64, &[bad.as_ptr() as u64, again.as_ptr() as u64, ty, wt]).error, 0);
    }
}
