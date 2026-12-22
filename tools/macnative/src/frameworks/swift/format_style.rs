//! Apple Foundation `FormatStyle` & `ParseableFormatStyle` Swift 5 ABI implementation.
//!
//! Covers `FloatingPointFormatStyle` (+ `Percent`, `Currency`), `IntegerFormatStyle`,
//! `Decimal.FormatStyle`, `NumberFormatStyleConfiguration` (`Grouping`, `Notation`,
//! `Precision`), `ByteCountFormatStyle`, `Date.FormatStyle`, `Date.ISO8601FormatStyle`,
//! `Date.RelativeFormatStyle`, `Date.AnchoredRelativeFormatStyle`, `Duration.TimeFormatStyle`,
//! `Duration.UnitsFormatStyle`, `ListFormatStyle`, `PersonNameComponents.FormatStyle`,
//! and `.formatted(...)` entry points.

use super::abi::{self, rd32, rd64, rd8, wr64, wr8};
use super::{arena, desc, generic, metadata, stdlib};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex, OnceLock};

// ---------------------------------------------------------------- Style configuration store

#[derive(Clone, Debug)]
struct NumConfig {
    grouping: bool,
    compact: bool,
    min_frac: Option<usize>,
    max_frac: Option<usize>,
    is_percent: bool,
    currency: Option<String>,
}

impl Default for NumConfig {
    fn default() -> Self {
        Self {
            grouping: true,
            compact: false,
            min_frac: None,
            max_frac: None,
            is_percent: false,
            currency: None,
        }
    }
}

#[derive(Clone, Debug)]
enum StyleKind {
    Number(NumConfig),
    ByteCount { binary: bool, spells_out_zero: bool, include_actual: bool },
    Date { date_style: u8, time_style: u8, fields: Vec<&'static str>, tz_offset_sec: i64 },
    Iso8601 { frac_sec: bool, date_sep: char, dt_sep: char, time_sep: char },
    Relative { anchor: Option<f64>, named: bool },
    DurationTime { include_hours: bool, pad_first: usize, frac_len: usize },
    DurationUnits { narrow: bool },
    List { short: bool },
    PersonName { abbreviated: bool },
}

static NEXT_ID: AtomicU64 = AtomicU64::new(1);
static STYLES: LazyLock<Mutex<HashMap<u64, StyleKind>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

fn alloc_style(k: StyleKind) -> u64 {
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    STYLES.lock().unwrap_or_else(|e| e.into_inner()).insert(id, k);
    id
}

fn get_style(id: u64) -> Option<StyleKind> {
    STYLES.lock().unwrap_or_else(|e| e.into_inner()).get(&id).cloned()
}

fn clone_with(id: u64, default: StyleKind, f: impl FnOnce(&mut StyleKind)) -> u64 {
    let mut st = get_style(id).unwrap_or(default);
    f(&mut st);
    alloc_style(st)
}

#[inline]
fn read_id(ptr_or_val: u64) -> u64 {
    if ptr_or_val >= 0x1000 && ptr_or_val < 0x0000_8000_0000_0000 {
        rd64(ptr_or_val)
    } else {
        ptr_or_val
    }
}

#[inline]
fn return_style(f: &mut abi::Frame, id: u64) {
    if f.indirect != 0 {
        wr64(f.indirect, id);
    }
    f.ret1(id);
}

// ---------------------------------------------------------------- Formatting engines

fn insert_grouping(int_part: &str) -> String {
    let (neg, digits) = match int_part.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, int_part),
    };
    if digits.len() <= 3 {
        return int_part.to_string();
    }
    let mut out = String::with_capacity(int_part.len() + digits.len() / 3);
    if neg {
        out.push('-');
    }
    let first = digits.len() % 3;
    if first > 0 {
        out.push_str(&digits[..first]);
    }
    for (idx, chunk) in digits.as_bytes()[first..].chunks(3).enumerate() {
        if first > 0 || idx > 0 {
            out.push(',');
        }
        out.push_str(std::str::from_utf8(chunk).unwrap_or(""));
    }
    out
}

fn format_float_with(val: f64, cfg: &NumConfig) -> String {
    if !val.is_finite() {
        return if val.is_nan() { "NaN".into() } else if val.is_sign_negative() { "-∞".into() } else { "∞".into() };
    }
    let mut v = if cfg.is_percent { val * 100.0 } else { val };
    let mut suffix = if cfg.is_percent { "%" } else { "" };
    if cfg.compact {
        let av = v.abs();
        if av >= 1_000_000_000.0 {
            v /= 1_000_000_000.0;
            suffix = "B";
        } else if av >= 1_000_000.0 {
            v /= 1_000_000.0;
            suffix = "M";
        } else if av >= 1_000.0 {
            v /= 1_000.0;
            suffix = "K";
        }
    }
    let max_f = cfg.max_frac.unwrap_or(if cfg.currency.is_some() { 2 } else if cfg.is_percent { 0 } else { 6 });
    let min_f = cfg.min_frac.unwrap_or(if cfg.currency.is_some() { 2 } else { 0 }).min(max_f);
    let raw = format!("{v:.max_f$}");
    let (int_p, frac_p) = match raw.split_once('.') {
        Some((i, f)) => {
            let mut trimmed = f.trim_end_matches('0');
            if trimmed.len() < min_f {
                trimmed = &f[..min_f.min(f.len())];
            }
            (i, trimmed)
        }
        None => (raw.as_str(), ""),
    };
    let grouped = if cfg.grouping { insert_grouping(int_p) } else { int_p.to_string() };
    let num = if frac_p.is_empty() { grouped } else { format!("{grouped}.{frac_p}") };
    if let Some(code) = &cfg.currency {
        let sym = match code.as_str() {
            "USD" => "$",
            "GBP" => "£",
            "EUR" => "€",
            "JPY" => "¥",
            other => other,
        };
        format!("{sym}{num}")
    } else {
        format!("{num}{suffix}")
    }
}

fn format_bytes(bytes: i64, binary: bool, spells_out_zero: bool, include_actual: bool) -> String {
    if bytes == 0 && spells_out_zero {
        return "Zero KB".into();
    }
    let base = if binary { 1024.0 } else { 1000.0 };
    let units = ["bytes", "KB", "MB", "GB", "TB", "PB"];
    let mut v = (bytes.unsigned_abs()) as f64;
    let mut u = 0usize;
    while v >= base && u + 1 < units.len() {
        v /= base;
        u += 1;
    }
    let sign = if bytes < 0 { "-" } else { "" };
    let main = if u == 0 {
        format!("{sign}{} bytes", bytes.unsigned_abs())
    } else if v >= 100.0 {
        format!("{sign}{v:.0} {}", units[u])
    } else if v >= 10.0 {
        format!("{sign}{v:.1} {}", units[u])
    } else {
        format!("{sign}{v:.2} {}", units[u])
    };
    if include_actual && u > 0 {
        format!("{main} ({} bytes)", insert_grouping(&bytes.to_string()))
    } else {
        main
    }
}

/// Convert Apple `Date` (seconds since 2001-01-01 00:00:00 UTC) to UTC civil date/time.
fn apple_time_to_civil(apple_sec: f64, tz_offset: i64) -> (i32, u32, u32, u32, u32, u32, u32, u32) {
    const UNIX_APPLE_EPOCH: i64 = 978_307_200;
    let total = apple_sec.floor() as i64 + UNIX_APPLE_EPOCH + tz_offset;
    let frac_ms = ((apple_sec - apple_sec.floor()) * 1000.0).clamp(0.0, 999.0) as u32;
    let days = total.div_euclid(86_400);
    let secs_of_day = total.rem_euclid(86_400) as u32;
    let hour = secs_of_day / 3600;
    let min = (secs_of_day % 3600) / 60;
    let sec = secs_of_day % 60;
    let wday = (days + 4).rem_euclid(7) as u32; // 0 = Sun .. 6 = Sat
    // Howard Hinnant civil_from_days
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u32;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = (y + i64::from(m <= 2)) as i32;
    (year, m, d, hour, min, sec, frac_ms, wday)
}

fn format_date_with(apple_sec: f64, style: &StyleKind) -> String {
    match style {
        StyleKind::Iso8601 { frac_sec, date_sep, dt_sep, time_sep } => {
            let (y, m, d, h, mi, s, ms, _) = apple_time_to_civil(apple_sec, 0);
            if *frac_sec {
                format!("{y:04}{date_sep}{m:02}{date_sep}{d:02}{dt_sep}{h:02}{time_sep}{mi:02}{time_sep}{s:02}.{ms:03}Z")
            } else {
                format!("{y:04}{date_sep}{m:02}{date_sep}{d:02}{dt_sep}{h:02}{time_sep}{mi:02}{time_sep}{s:02}Z")
            }
        }
        StyleKind::Relative { anchor, named } => {
            let now = anchor.unwrap_or_else(|| {
                let unix = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs_f64())
                    .unwrap_or(0.0);
                unix - 978_307_200.0
            });
            let diff = apple_sec - now;
            let abs = diff.abs();
            if abs < 60.0 {
                return if *named { "now".into() } else { format!("{} seconds ago", abs.round() as i64) };
            }
            let (val, unit) = if abs < 3600.0 {
                ((abs / 60.0).round() as i64, "minute")
            } else if abs < 86_400.0 {
                ((abs / 3600.0).round() as i64, "hour")
            } else if abs < 86_400.0 * 30.0 {
                let days = (abs / 86_400.0).round() as i64;
                if *named && days == 1 {
                    return if diff < 0.0 { "yesterday".into() } else { "tomorrow".into() };
                }
                (days, "day")
            } else {
                ((abs / (86_400.0 * 30.0)).round() as i64, "month")
            };
            let plural = if val == 1 { "" } else { "s" };
            if diff < 0.0 {
                format!("{val} {unit}{plural} ago")
            } else {
                format!("in {val} {unit}{plural}")
            }
        }
        StyleKind::Date { date_style, time_style, tz_offset_sec, .. } => {
            let (y, m, d, h, mi, _, _, _) = apple_time_to_civil(apple_sec, *tz_offset_sec);
            let mon_short = ["", "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
            let mon_long = ["", "January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
            let dp = match *date_style {
                0 => String::new(),
                1 => format!("{m}/{d}/{y}"),
                2 => format!("{} {d}, {y}", mon_short.get(m as usize).unwrap_or(&"Jan")),
                _ => format!("{} {d}, {y}", mon_long.get(m as usize).unwrap_or(&"January")),
            };
            let tp = match *time_style {
                0 => String::new(),
                _ => {
                    let ampm = if h < 12 { "AM" } else { "PM" };
                    let h12 = match h % 12 { 0 => 12, x => x };
                    format!("{h12}:{mi:02} {ampm}")
                }
            };
            match (dp.is_empty(), tp.is_empty()) {
                (false, false) => format!("{dp}, {tp}"),
                (false, true) => dp,
                (true, false) => tp,
                (true, true) => format!("{m}/{d}/{y}"),
            }
        }
        _ => {
            let (y, m, d, h, mi, _, _, _) = apple_time_to_civil(apple_sec, 0);
            format!("{m}/{d}/{y}, {h:02}:{mi:02}")
        }
    }
}

fn format_duration_with(sec_f: f64, style: &StyleKind) -> String {
    let total = sec_f.max(0.0);
    match style {
        StyleKind::DurationTime { include_hours, pad_first, frac_len } => {
            let secs_i = total.floor() as u64;
            let hrs = secs_i / 3600;
            let mins = if *include_hours { (secs_i % 3600) / 60 } else { secs_i / 60 };
            let secs = secs_i % 60;
            let base = if *include_hours {
                format!("{hrs:0w$}:{mins:02}:{secs:02}", w = (*pad_first).max(1))
            } else {
                format!("{mins:0w$}:{secs:02}", w = (*pad_first).max(1))
            };
            if *frac_len > 0 {
                let frac = ((total - total.floor()) * 10f64.powi(*frac_len as i32)).round() as u64;
                format!("{base}.{frac:0w$}", w = *frac_len)
            } else {
                base
            }
        }
        StyleKind::DurationUnits { narrow } => {
            let secs_i = total.round() as u64;
            let mut parts = Vec::new();
            let h = secs_i / 3600;
            let m = (secs_i % 3600) / 60;
            let s = secs_i % 60;
            if h > 0 { parts.push(if *narrow { format!("{h}h") } else { format!("{h} hr") }); }
            if m > 0 { parts.push(if *narrow { format!("{m}m") } else { format!("{m} min") }); }
            if s > 0 || parts.is_empty() { parts.push(if *narrow { format!("{s}s") } else { format!("{s} sec") }); }
            parts.join(if *narrow { " " } else { ", " })
        }
        _ => format!("{total:.2} s"),
    }
}

fn parse_iso8601(s: &str) -> Option<f64> {
    // Parse YYYY-MM-DD[T| ]HH:MM:SS[.fff][Z|+HH:MM|-HH:MM]
    let s = s.trim();
    if s.len() < 10 {
        return None;
    }
    let y: i64 = s.get(0..4)?.parse().ok()?;
    let m: i64 = s.get(5..7)?.parse().ok()?;
    let d: i64 = s.get(8..10)?.parse().ok()?;
    let (h, mi, sec, frac) = if s.len() >= 19 {
        let h: i64 = s.get(11..13)?.parse().ok()?;
        let mi: i64 = s.get(14..16)?.parse().ok()?;
        let sc: i64 = s.get(17..19)?.parse().ok()?;
        let mut fr = 0.0f64;
        if let Some(rest) = s.get(19..) {
            if let Some(after_dot) = rest.strip_prefix('.') {
                let digits: String = after_dot.chars().take_while(|c| c.is_ascii_digit()).collect();
                if !digits.is_empty() {
                    let denom = 10f64.powi(digits.len() as i32);
                    fr = digits.parse::<f64>().unwrap_or(0.0) / denom;
                }
            }
        }
        (h, mi, sc, fr)
    } else {
        (0, 0, 0, 0.0)
    };
    // Howard Hinnant days_from_civil
    let y_adj = y - i64::from(m <= 2);
    let era = if y_adj >= 0 { y_adj } else { y_adj - 399 } / 400;
    let yoe = (y_adj - era * 400) as u64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) as u64 + 2) / 5 + d as u64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let unix_days = era * 146_097 + doe as i64 - 719_468;
    let unix_sec = unix_days * 86_400 + h * 3600 + mi * 60 + sec;
    Some((unix_sec - 978_307_200) as f64 + frac)
}

// ---------------------------------------------------------------- Metadata & Protocol

fn enum_vwt_1b() -> u64 {
    static V: OnceLock<u64> = OnceLock::new();
    extern "C" fn get_tag(src: u64, _md: u64) -> u32 { rd8(src) as u32 }
    extern "C" fn proj(_src: u64, _md: u64) {}
    extern "C" fn inject(dst: u64, tag: u32, _md: u64) { wr8(dst, tag as u8); }
    *V.get_or_init(|| {
        let v = arena::alloc(metadata::ENUM_VWT_SIZE, 16);
        let mut spec = metadata::pod_spec(1, 0);
        spec.flags_extra = metadata::F_HAS_ENUM_WITNESSES;
        metadata::write_vwt(v, spec);
        wr64(v + metadata::VW_GET_ENUM_TAG, get_tag as usize as u64);
        wr64(v + metadata::VW_PROJECT_ENUM, proj as usize as u64);
        wr64(v + metadata::VW_INJECT_ENUM, inject as usize as u64);
        v
    })
}

pub fn proto_format_style() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| stdlib::make_protocol("Foundation", "FormatStyle", 4, false, 0))
}

pub fn proto_parseable_format_style() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| stdlib::make_protocol("Foundation", "ParseableFormatStyle", 4, false, 0))
}

pub fn proto_parse_strategy() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| stdlib::make_protocol("Foundation", "ParseStrategy", 2, false, 0))
}

fn generic_pod8_desc(name: &str, arity: u16) -> u64 {
    stdlib::make_generic_value_desc("Foundation", name, false, arity, metadata::builtins().i64, 0)
}

fn simple_type(name: &str, is_enum: bool) -> (u64, u64) {
    let vwt = if is_enum { enum_vwt_1b() } else { metadata::builtins().i64 };
    stdlib::make_value_type("Foundation", name, is_enum, vwt)
}

fn desc_float_fs() -> u64 { static D: OnceLock<u64> = OnceLock::new(); *D.get_or_init(|| generic_pod8_desc("FloatingPointFormatStyle", 1)) }
fn desc_float_pct_fs() -> u64 { static D: OnceLock<u64> = OnceLock::new(); *D.get_or_init(|| generic_pod8_desc("FloatingPointFormatStyle.Percent", 1)) }
fn desc_float_cur_fs() -> u64 { static D: OnceLock<u64> = OnceLock::new(); *D.get_or_init(|| generic_pod8_desc("FloatingPointFormatStyle.Currency", 1)) }
fn desc_int_fs() -> u64 { static D: OnceLock<u64> = OnceLock::new(); *D.get_or_init(|| generic_pod8_desc("IntegerFormatStyle", 1)) }
fn desc_list_fs() -> u64 { static D: OnceLock<u64> = OnceLock::new(); *D.get_or_init(|| generic_pod8_desc("ListFormatStyle", 2)) }
fn desc_list_type() -> u64 { static D: OnceLock<u64> = OnceLock::new(); *D.get_or_init(|| generic_pod8_desc("ListFormatStyle.FormatType", 2)) }
fn desc_list_width() -> u64 { static D: OnceLock<u64> = OnceLock::new(); *D.get_or_init(|| generic_pod8_desc("ListFormatStyle.Width", 2)) }

extern "C" fn ma_float_fs(req: u64, t: u64) -> metadata::MetadataResponse {
    let args = [t];
    generic::swift_getGenericMetadata(req, args.as_ptr() as u64, desc_float_fs())
}

fn make_pod8_cached(name: &'static str, is_enum: bool) -> u64 {
    static MAP: LazyLock<Mutex<HashMap<&'static str, (u64, u64)>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
    let mut g = MAP.lock().unwrap_or_else(|e| e.into_inner());
    g.entry(name).or_insert_with(|| simple_type(name, is_enum)).1
}
fn make_pod8_desc(name: &'static str, is_enum: bool) -> u64 {
    static MAP: LazyLock<Mutex<HashMap<&'static str, (u64, u64)>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
    let mut g = MAP.lock().unwrap_or_else(|e| e.into_inner());
    g.entry(name).or_insert_with(|| simple_type(name, is_enum)).0
}

extern "C" fn ma_fs<const N: u8>(_req: u64) -> metadata::MetadataResponse {
    let (name, is_enum) = match N {
        0 => ("ByteCountFormatStyle", false),
        1 => ("ByteCountFormatStyle.Style", true),
        2 => ("ByteCountFormatStyle.Units", false),
        3 => ("ByteCountFormatStyle.Attributed", false),
        4 => ("NumberFormatStyleConfiguration.Grouping", false),
        5 => ("NumberFormatStyleConfiguration.Notation", false),
        6 => ("NumberFormatStyleConfiguration.Precision", false),
        7 => ("FormatStyleCapitalizationContext", false),
        8 => ("Date.FormatStyle", false),
        9 => ("Date.FormatStyle.DateStyle", false),
        10 => ("Date.FormatStyle.TimeStyle", false),
        11 => ("Date.FormatStyle.Symbol", false),
        12 => ("Date.ISO8601FormatStyle", false),
        13 => ("Date.ISO8601FormatStyle.Separator", true),
        14 => ("Date.RelativeFormatStyle", false),
        15 => ("Date.RelativeFormatStyle.UnitsStyle", false),
        16 => ("Date.RelativeFormatStyle.Presentation", false),
        17 => ("Date.AnchoredRelativeFormatStyle", false),
        18 => ("Decimal.FormatStyle", false),
        19 => ("Duration.TimeFormatStyle", false),
        20 => ("Duration.TimeFormatStyle.Pattern", false),
        21 => ("Duration.UnitsFormatStyle", false),
        22 => ("Duration.UnitsFormatStyle.Unit", false),
        23 => ("Duration.UnitsFormatStyle.UnitWidth", false),
        24 => ("Duration.UnitsFormatStyle.Strategy", false),
        25 => ("PersonNameComponents.FormatStyle", false),
        26 => ("PersonNameComponents.FormatStyle.Style", true),
        _ => ("FormatStyle", false),
    };
    metadata::MetadataResponse { value: make_pod8_cached(name, is_enum), state: metadata::STATE_COMPLETE }
}

// ---------------------------------------------------------------- Swift entry points

extern "C" fn body_fs_float_init(f: &mut abi::Frame) {
    let id = alloc_style(StyleKind::Number(NumConfig::default()));
    return_style(f, id);
}
crate::swift_entry!(obuntu_fs_float_init, body_fs_float_init);

extern "C" fn body_fs_float_percent_init(f: &mut abi::Frame) {
    let id = alloc_style(StyleKind::Number(NumConfig { is_percent: true, ..Default::default() }));
    return_style(f, id);
}
crate::swift_entry!(obuntu_fs_float_percent_init, body_fs_float_percent_init);

extern "C" fn body_fs_float_currency_init(f: &mut abi::Frame) {
    let code = stdlib::string_to_rust(f.arg(0), f.arg(1));
    let id = alloc_style(StyleKind::Number(NumConfig { currency: Some(code), ..Default::default() }));
    return_style(f, id);
}
crate::swift_entry!(obuntu_fs_float_currency_init, body_fs_float_currency_init);

extern "C" fn body_fs_num_grouping(f: &mut abi::Frame) {
    let id = read_id(f.self_);
    let g_val = if f.arg(0) >= 0x1000 { rd64(f.arg(0)) } else { f.arg(0) };
    let grouping = g_val != 1; // 1 = .never, 0 = .automatic
    let out = clone_with(id, StyleKind::Number(NumConfig::default()), |st| {
        if let StyleKind::Number(c) = st { c.grouping = grouping; }
    });
    return_style(f, out);
}
crate::swift_entry!(obuntu_fs_num_grouping, body_fs_num_grouping);

extern "C" fn body_fs_num_notation(f: &mut abi::Frame) {
    let id = read_id(f.self_);
    let n_val = if f.arg(0) >= 0x1000 { rd64(f.arg(0)) } else { f.arg(0) };
    let compact = n_val == 1;
    let out = clone_with(id, StyleKind::Number(NumConfig::default()), |st| {
        if let StyleKind::Number(c) = st { c.compact = compact; }
    });
    return_style(f, out);
}
crate::swift_entry!(obuntu_fs_num_notation, body_fs_num_notation);

extern "C" fn body_fs_num_precision(f: &mut abi::Frame) {
    let id = read_id(f.self_);
    let packed = if f.arg(0) >= 0x1000 { rd64(f.arg(0)) } else { f.arg(0) };
    let min_f = (packed & 0xffff) as usize;
    let max_f = ((packed >> 16) & 0xffff) as usize;
    let out = clone_with(id, StyleKind::Number(NumConfig::default()), |st| {
        if let StyleKind::Number(c) = st {
            c.min_frac = Some(min_f);
            c.max_frac = Some(max_f.max(min_f));
        }
    });
    return_style(f, out);
}
crate::swift_entry!(obuntu_fs_num_precision, body_fs_num_precision);

extern "C" fn body_fs_locale(f: &mut abi::Frame) {
    let id = read_id(f.self_);
    return_style(f, id);
}
crate::swift_entry!(obuntu_fs_locale, body_fs_locale);

extern "C" fn body_fs_const<const V: u64>(f: &mut abi::Frame) {
    return_style(f, V);
}
crate::swift_entry!(obuntu_fs_const0, body_fs_const::<0>);
crate::swift_entry!(obuntu_fs_const1, body_fs_const::<1>);
crate::swift_entry!(obuntu_fs_const2, body_fs_const::<2>);
crate::swift_entry!(obuntu_fs_const3, body_fs_const::<3>);

extern "C" fn body_fs_prec_exact(f: &mut abi::Frame) {
    let n = (f.arg(0) as usize).min(20);
    let packed = (n as u64) | ((n as u64) << 16);
    return_style(f, packed);
}
crate::swift_entry!(obuntu_fs_prec_exact, body_fs_prec_exact);

extern "C" fn body_fs_prec_range(f: &mut abi::Frame) {
    let (lo, hi) = if f.arg(0) >= 0x1000 {
        (rd64(f.arg(0)) as usize, rd64(f.arg(0) + 8) as usize)
    } else {
        (f.arg(0) as usize, f.arg(1) as usize)
    };
    let lo = lo.min(20);
    let hi = hi.max(lo).min(20);
    return_style(f, (lo as u64) | ((hi as u64) << 16));
}
crate::swift_entry!(obuntu_fs_prec_range, body_fs_prec_range);

extern "C" fn body_fs_float_format(f: &mut abi::Frame) {
    let id = read_id(f.self_);
    let val_ptr = f.arg(0);
    let md = f.arg(1);
    let v = if val_ptr >= 0x1000 {
        if md == metadata::builtins().f32 {
            f32::from_bits(rd32(val_ptr)) as f64
        } else {
            f64::from_bits(rd64(val_ptr))
        }
    } else {
        f64::from_bits(f.xmm[0])
    };
    let s = match get_style(id) {
        Some(StyleKind::Number(cfg)) => format_float_with(v, &cfg),
        _ => format_float_with(v, &NumConfig::default()),
    };
    let (w0, w1) = stdlib::rust_to_string(&s);
    f.ret2(w0, w1);
}
crate::swift_entry!(obuntu_fs_float_format, body_fs_float_format);

extern "C" fn body_fs_bytecount_init(f: &mut abi::Frame) {
    let style_tag = if f.arg(0) >= 0x1000 { rd8(f.arg(0)) } else { f.arg(0) as u8 };
    let spells = f.arg(2) & 1 != 0;
    let actual = f.arg(3) & 1 != 0;
    let id = alloc_style(StyleKind::ByteCount { binary: style_tag == 1, spells_out_zero: spells, include_actual: actual });
    return_style(f, id);
}
crate::swift_entry!(obuntu_fs_bytecount_init, body_fs_bytecount_init);

extern "C" fn body_fs_date_init(f: &mut abi::Frame) {
    let id = alloc_style(StyleKind::Date { date_style: 2, time_style: 1, fields: Vec::new(), tz_offset_sec: 0 });
    return_style(f, id);
}
crate::swift_entry!(obuntu_fs_date_init, body_fs_date_init);

extern "C" fn body_fs_iso8601_init(f: &mut abi::Frame) {
    let id = alloc_style(StyleKind::Iso8601 { frac_sec: false, date_sep: '-', dt_sep: 'T', time_sep: ':' });
    return_style(f, id);
}
crate::swift_entry!(obuntu_fs_iso8601_init, body_fs_iso8601_init);

extern "C" fn body_fs_iso8601_time(f: &mut abi::Frame) {
    let id = read_id(f.self_);
    let frac = f.arg(0) & 1 != 0;
    let out = clone_with(id, StyleKind::Iso8601 { frac_sec: frac, date_sep: '-', dt_sep: 'T', time_sep: ':' }, |st| {
        if let StyleKind::Iso8601 { frac_sec, .. } = st { *frac_sec = frac; }
    });
    return_style(f, out);
}
crate::swift_entry!(obuntu_fs_iso8601_time, body_fs_iso8601_time);

extern "C" fn body_fs_iso8601_parse(f: &mut abi::Frame) {
    let s = stdlib::string_to_rust(f.arg(0), f.arg(1));
    if let Some(sec) = parse_iso8601(&s) {
        if f.indirect != 0 {
            wr64(f.indirect, sec.to_bits());
        }
        f.xmm[0] = sec.to_bits();
        f.ret1(sec.to_bits());
    } else {
        let dom = crate::frameworks::corefoundation::cf::bridge::str_new("NSCocoaErrorDomain", false) as u64;
        let cls = crate::frameworks::objc::class_by_name("NSError");
        let err = unsafe { crate::frameworks::objc::msg_send(cls, "errorWithDomain:code:userInfo:", &[dom, 4864, 0]) };
        super::interop::objc_release(dom);
        f.error = super::interop::objc_retain(err);
    }
}
crate::swift_entry!(obuntu_fs_iso8601_parse, body_fs_iso8601_parse);

extern "C" fn body_fs_relative_init(f: &mut abi::Frame) {
    let id = alloc_style(StyleKind::Relative { anchor: None, named: true });
    return_style(f, id);
}
crate::swift_entry!(obuntu_fs_relative_init, body_fs_relative_init);

extern "C" fn body_fs_anchored_rel_init(f: &mut abi::Frame) {
    let anchor = if f.arg(0) >= 0x1000 { f64::from_bits(rd64(f.arg(0))) } else { f64::from_bits(f.xmm[0]) };
    let id = alloc_style(StyleKind::Relative { anchor: Some(anchor), named: true });
    return_style(f, id);
}
crate::swift_entry!(obuntu_fs_anchored_rel_init, body_fs_anchored_rel_init);

extern "C" fn body_fs_dur_time_init(f: &mut abi::Frame) {
    let pat = if f.arg(0) >= 0x1000 { rd64(f.arg(0)) } else { f.arg(0) };
    let include_hours = (pat & 1) != 0;
    let pad_first = ((pat >> 8) & 0xff).max(1) as usize;
    let frac_len = ((pat >> 16) & 0xff) as usize;
    let id = alloc_style(StyleKind::DurationTime { include_hours, pad_first, frac_len });
    return_style(f, id);
}
crate::swift_entry!(obuntu_fs_dur_time_init, body_fs_dur_time_init);

extern "C" fn body_fs_dur_pattern_hms(f: &mut abi::Frame) {
    let pad = (f.arg(0) as u64).min(4);
    let frac = (f.arg(1) as u64).min(6);
    return_style(f, 1 | (pad << 8) | (frac << 16));
}
crate::swift_entry!(obuntu_fs_dur_pattern_hms, body_fs_dur_pattern_hms);

extern "C" fn body_fs_dur_pattern_ms(f: &mut abi::Frame) {
    let pad = (f.arg(0) as u64).min(4);
    let frac = (f.arg(1) as u64).min(6);
    return_style(f, (pad << 8) | (frac << 16));
}
crate::swift_entry!(obuntu_fs_dur_pattern_ms, body_fs_dur_pattern_ms);

extern "C" fn body_fs_dur_units_init(f: &mut abi::Frame) {
    let w = if f.arg(1) >= 0x1000 { rd64(f.arg(1)) } else { f.arg(1) };
    let id = alloc_style(StyleKind::DurationUnits { narrow: w == 1 });
    return_style(f, id);
}
crate::swift_entry!(obuntu_fs_dur_units_init, body_fs_dur_units_init);

extern "C" fn body_fs_list_init(f: &mut abi::Frame) {
    let id = alloc_style(StyleKind::List { short: false });
    return_style(f, id);
}
crate::swift_entry!(obuntu_fs_list_init, body_fs_list_init);

extern "C" fn body_fs_person_init(f: &mut abi::Frame) {
    let id = alloc_style(StyleKind::PersonName { abbreviated: true });
    return_style(f, id);
}
crate::swift_entry!(obuntu_fs_person_init, body_fs_person_init);

extern "C" fn body_fs_identity(f: &mut abi::Frame) {
    let id = read_id(f.self_);
    return_style(f, id);
}
crate::swift_entry!(obuntu_fs_identity, body_fs_identity);

extern "C" fn body_fs_noop(_f: &mut abi::Frame) {}
crate::swift_entry!(obuntu_fs_noop, body_fs_noop);

fn write_string_out(f: &mut abi::Frame, s: &str) {
    let (w0, w1) = stdlib::rust_to_string(s);
    if f.indirect != 0 {
        wr64(f.indirect, w0);
        wr64(f.indirect + 8, w1);
    }
    f.ret2(w0, w1);
}

extern "C" fn body_formatted_int_style(f: &mut abi::Frame) {
    let v = if f.self_ >= 0x1000 { rd64(f.self_) as i64 } else { f.self_ as i64 };
    let style_id = read_id(f.arg(0));
    let s = match get_style(style_id) {
        Some(StyleKind::ByteCount { binary, spells_out_zero, include_actual }) => {
            format_bytes(v, binary, spells_out_zero, include_actual)
        }
        Some(StyleKind::Number(cfg)) => format_float_with(v as f64, &cfg),
        _ => v.to_string(),
    };
    write_string_out(f, &s);
}
crate::swift_entry!(obuntu_formatted_int_style, body_formatted_int_style);

extern "C" fn body_formatted_float_style(f: &mut abi::Frame) {
    let md = f.arg(1);
    let v = if f.self_ >= 0x1000 {
        if md == metadata::builtins().f32 { f32::from_bits(rd32(f.self_)) as f64 } else { f64::from_bits(rd64(f.self_)) }
    } else {
        f64::from_bits(f.xmm[0])
    };
    let style_id = read_id(f.arg(0));
    let s = match get_style(style_id) {
        Some(StyleKind::Number(cfg)) => format_float_with(v, &cfg),
        _ => format_float_with(v, &NumConfig::default()),
    };
    write_string_out(f, &s);
}
crate::swift_entry!(obuntu_formatted_float_style, body_formatted_float_style);

extern "C" fn body_formatted_date_default(f: &mut abi::Frame) {
    let sec = if f.self_ >= 0x1000 { f64::from_bits(rd64(f.self_)) } else { f64::from_bits(f.xmm[0]) };
    let s = format_date_with(sec, &StyleKind::Date { date_style: 1, time_style: 1, fields: Vec::new(), tz_offset_sec: 0 });
    write_string_out(f, &s);
}
crate::swift_entry!(obuntu_formatted_date_default, body_formatted_date_default);

extern "C" fn body_formatted_date_dt(f: &mut abi::Frame) {
    let sec = if f.self_ >= 0x1000 { f64::from_bits(rd64(f.self_)) } else { f64::from_bits(f.xmm[0]) };
    let ds = if f.arg(0) >= 0x1000 { rd64(f.arg(0)) as u8 } else { f.arg(0) as u8 };
    let ts = if f.arg(1) >= 0x1000 { rd64(f.arg(1)) as u8 } else { f.arg(1) as u8 };
    let s = format_date_with(sec, &StyleKind::Date { date_style: ds, time_style: ts, fields: Vec::new(), tz_offset_sec: 0 });
    write_string_out(f, &s);
}
crate::swift_entry!(obuntu_formatted_date_dt, body_formatted_date_dt);

extern "C" fn body_formatted_date_style(f: &mut abi::Frame) {
    let sec = if f.self_ >= 0x1000 { f64::from_bits(rd64(f.self_)) } else { f64::from_bits(f.xmm[0]) };
    let style_id = read_id(f.arg(0));
    let style = get_style(style_id).unwrap_or(StyleKind::Date { date_style: 2, time_style: 1, fields: Vec::new(), tz_offset_sec: 0 });
    let s = format_date_with(sec, &style);
    write_string_out(f, &s);
}
crate::swift_entry!(obuntu_formatted_date_style, body_formatted_date_style);

extern "C" fn body_formatted_duration_style(f: &mut abi::Frame) {
    let (secs, atto) = if f.self_ >= 0x1000 {
        (rd64(f.self_) as i64, rd64(f.self_ + 8) as i64)
    } else {
        (f.arg(0) as i64, 0)
    };
    let total = secs as f64 + (atto as f64) * 1e-18;
    let style_id = read_id(f.arg(0));
    let style = get_style(style_id).unwrap_or(StyleKind::DurationTime { include_hours: false, pad_first: 1, frac_len: 0 });
    let s = format_duration_with(total, &style);
    write_string_out(f, &s);
}
crate::swift_entry!(obuntu_formatted_duration_style, body_formatted_duration_style);

extern "C" fn body_formatted_seq_style(f: &mut abi::Frame) {
    // Sequence.formatted(_ style:) -> join elements with ", " / ", and "
    let mut items: Vec<String> = Vec::new();
    let storage = if f.self_ >= 0x1000 { rd64(f.self_) } else { 0 };
    if storage >= 0x1000 {
        let count = rd64(storage + 16) as usize;
        let n = count.min(256);
        let base = storage + 32;
        for i in 0..n {
            let w0 = rd64(base + (i as u64) * 16);
            let w1 = rd64(base + (i as u64) * 16 + 8);
            items.push(stdlib::string_to_rust(w0, w1));
        }
    }
    let s = match items.len() {
        0 => String::new(),
        1 => items[0].clone(),
        2 => format!("{} and {}", items[0], items[1]),
        n => format!("{}, and {}", items[..n - 1].join(", "), items[n - 1]),
    };
    write_string_out(f, &s);
}
crate::swift_entry!(obuntu_formatted_seq_style, body_formatted_seq_style);

extern "C" fn body_formatted_decimal_style(f: &mut abi::Frame) {
    let s = "0".to_string();
    write_string_out(f, &s);
}
crate::swift_entry!(obuntu_formatted_decimal_style, body_formatted_decimal_style);

extern "C" fn body_formatted_person_style(f: &mut abi::Frame) {
    write_string_out(f, "");
}
crate::swift_entry!(obuntu_formatted_person_style, body_formatted_person_style);

extern "C" fn body_format_style_dispatch(f: &mut abi::Frame) {
    // FormatStyle.format(_:) witness thunk
    body_fs_float_format(f);
}
crate::swift_entry!(obuntu_fs_dispatch_format, body_format_style_dispatch);

static TAG_0: u32 = 0;
static TAG_1: u32 = 1;

pub fn resolve(name: &str) -> Option<u64> {
    let a = match name {
        // Protocols
        "_$s10Foundation11FormatStyleMp" => proto_format_style(),
        "_$s10Foundation11FormatStylePSETb" => desc::protocol_requirements_start(proto_format_style()),
        "_$s10Foundation11FormatStylePSHTb" => desc::protocol_requirements_start(proto_format_style()),
        "_$s10Foundation11FormatStylePSeTb" => desc::protocol_requirements_start(proto_format_style()),
        "_$s10Foundation11FormatStyleP6formaty0B6OutputQz0B5InputQzFTj"
        | "_$s10Foundation11FormatStyleP6formaty0B6OutputQz0B5InputQzFTq" => crate::entry_addr!(obuntu_fs_dispatch_format),
        "_$s10Foundation11FormatStyleP6localeyxAA6LocaleVFTj"
        | "_$s10Foundation11FormatStyleP6localeyxAA6LocaleVFTq"
        | "_$s10Foundation11FormatStylePAAE6localeyxAA6LocaleVF" => crate::entry_addr!(obuntu_fs_locale),

        // FloatingPointFormatStyle (+ Percent, Currency)
        "_$s10Foundation24FloatingPointFormatStyleVMa" => ma_float_fs as *const () as u64,
        "_$s10Foundation24FloatingPointFormatStyleVMn" => desc_float_fs(),
        "_$s10Foundation24FloatingPointFormatStyleV7PercentVMn" => desc_float_pct_fs(),
        "_$s10Foundation24FloatingPointFormatStyleV8CurrencyVMn" => desc_float_cur_fs(),
        "_$s10Foundation24FloatingPointFormatStyleVyxGAA0dE0AAMc" => {
            stdlib::make_conformance_desc(proto_format_style(), desc_float_fs(), &[crate::entry_addr!(obuntu_fs_float_format)])
        }
        "_$s10Foundation24FloatingPointFormatStyleV7PercentVyx_GAA0dE0AAMc" => {
            stdlib::make_conformance_desc(proto_format_style(), desc_float_pct_fs(), &[crate::entry_addr!(obuntu_fs_float_format)])
        }
        "_$s10Foundation24FloatingPointFormatStyleV8CurrencyVyx_GAA0dE0AAMc" => {
            stdlib::make_conformance_desc(proto_format_style(), desc_float_cur_fs(), &[crate::entry_addr!(obuntu_fs_float_format)])
        }
        "_$s10Foundation24FloatingPointFormatStyleV6localeACyxGAA6LocaleV_tcfC" => crate::entry_addr!(obuntu_fs_float_init),
        "_$s10Foundation24FloatingPointFormatStyleV7PercentV6localeAEyx_GAA6LocaleV_tcfC" => crate::entry_addr!(obuntu_fs_float_percent_init),
        "_$s10Foundation24FloatingPointFormatStyleV8CurrencyV4code6localeAEyx_GSS_AA6LocaleVtcfC" => crate::entry_addr!(obuntu_fs_float_currency_init),
        "_$s10Foundation24FloatingPointFormatStyleV6formatySSxF" => crate::entry_addr!(obuntu_fs_float_format),
        "_$s10Foundation24FloatingPointFormatStyleV6localeyACyxGAA6LocaleVF" => crate::entry_addr!(obuntu_fs_locale),
        "_$s10Foundation24FloatingPointFormatStyleV8groupingyACyxGAA06NumberdE13ConfigurationO8GroupingVF" => crate::entry_addr!(obuntu_fs_num_grouping),
        "_$s10Foundation24FloatingPointFormatStyleV8notationyACyxGAA06NumberdE13ConfigurationO8NotationVF" => crate::entry_addr!(obuntu_fs_num_notation),
        "_$s10Foundation24FloatingPointFormatStyleV9precisionyACyxGAA06NumberdE13ConfigurationO9PrecisionVF"
        | "_$s10Foundation24FloatingPointFormatStyleV7PercentV9precisionyAEyx_GAA06NumberdE13ConfigurationO9PrecisionVF" => {
            crate::entry_addr!(obuntu_fs_num_precision)
        }

        // IntegerFormatStyle
        "_$s10Foundation18IntegerFormatStyleVMn" => desc_int_fs(),
        "_$s10Foundation18IntegerFormatStyleVyxGAA0cD0AAMc" => {
            stdlib::make_conformance_desc(proto_format_style(), desc_int_fs(), &[crate::entry_addr!(obuntu_formatted_int_style)])
        }
        "_$s10Foundation18IntegerFormatStyleVyxGAA09ParseablecD0AAMc" => {
            stdlib::make_conformance_desc(proto_parseable_format_style(), desc_int_fs(), &[])
        }
        "_$s10Foundation18IntegerFormatStyleV6localeACyxGAA6LocaleV_tcfC" => crate::entry_addr!(obuntu_fs_float_init),
        "_$s10Foundation18IntegerFormatStyleV6localeyACyxGAA6LocaleVF" => crate::entry_addr!(obuntu_fs_locale),
        "_$s10Foundation18IntegerFormatStyleV8groupingyACyxGAA06NumbercD13ConfigurationO8GroupingVF" => crate::entry_addr!(obuntu_fs_num_grouping),
        "_$s10Foundation18IntegerFormatStyleV8notationyACyxGAA06NumbercD13ConfigurationO8NotationVF" => crate::entry_addr!(obuntu_fs_num_notation),
        "_$s10Foundation18IntegerFormatStyleV9precisionyACyxGAA06NumbercD13ConfigurationO9PrecisionVF" => crate::entry_addr!(obuntu_fs_num_precision),

        // NumberFormatStyleConfiguration
        "_$s10Foundation30NumberFormatStyleConfigurationO8GroupingVMa" => ma_fs::<4> as *const () as u64,
        "_$s10Foundation30NumberFormatStyleConfigurationO8GroupingV9automaticAEvgZ" => crate::entry_addr!(obuntu_fs_const0),
        "_$s10Foundation30NumberFormatStyleConfigurationO8GroupingV5neverAEvgZ" => crate::entry_addr!(obuntu_fs_const1),
        "_$s10Foundation30NumberFormatStyleConfigurationO8NotationVMa" => ma_fs::<5> as *const () as u64,
        "_$s10Foundation30NumberFormatStyleConfigurationO8NotationV11compactNameAEvgZ" => crate::entry_addr!(obuntu_fs_const1),
        "_$s10Foundation30NumberFormatStyleConfigurationO9PrecisionVMa" => ma_fs::<6> as *const () as u64,
        "_$s10Foundation30NumberFormatStyleConfigurationO9PrecisionV14fractionLengthyAESiFZ" => crate::entry_addr!(obuntu_fs_prec_exact),
        "_$s10Foundation30NumberFormatStyleConfigurationO9PrecisionV14fractionLengthyAExSXRzSi5BoundRtzlFZ" => crate::entry_addr!(obuntu_fs_prec_range),

        // ByteCountFormatStyle
        "_$s10Foundation20ByteCountFormatStyleVMa" => ma_fs::<0> as *const () as u64,
        "_$s10Foundation20ByteCountFormatStyleV0E0OMa" => ma_fs::<1> as *const () as u64,
        "_$s10Foundation20ByteCountFormatStyleV0E0O4fileyA2EmFWC" => &TAG_0 as *const u32 as u64,
        "_$s10Foundation20ByteCountFormatStyleV0E0O6memoryyA2EmFWC" => &TAG_1 as *const u32 as u64,
        "_$s10Foundation20ByteCountFormatStyleV5UnitsVMa" => ma_fs::<2> as *const () as u64,
        "_$s10Foundation20ByteCountFormatStyleV5UnitsV3allAEvgZ" => crate::entry_addr!(obuntu_fs_const0),
        "_$s10Foundation20ByteCountFormatStyleV5UnitsV8rawValueAESu_tcfC" => crate::entry_addr!(obuntu_fs_const0),
        "_$s10Foundation20ByteCountFormatStyleV10AttributedVMa" => ma_fs::<3> as *const () as u64,
        "_$s10Foundation20ByteCountFormatStyleV10attributedAC10AttributedVvg" => crate::entry_addr!(obuntu_fs_identity),
        "_$s10Foundation20ByteCountFormatStyleVAA0dE0AAMc" => {
            stdlib::make_conformance_desc(proto_format_style(), make_pod8_desc("ByteCountFormatStyle", false), &[])
        }
        "_$s10Foundation20ByteCountFormatStyleV10AttributedVAA0dE0AAMc" => {
            stdlib::make_conformance_desc(proto_format_style(), make_pod8_desc("ByteCountFormatStyle.Attributed", false), &[])
        }
        "_$s10Foundation20ByteCountFormatStyleV5style12allowedUnits13spellsOutZero014includesActualbC06localeA2C0E0O_AC0H0VS2bAA6LocaleVtcfC"
        | "_$s10Foundation11FormatStylePA2A09ByteCountbC0VRszrlE04byteE05style12allowedUnits13spellsOutZero014includesActualdE0A2E0C0O_AE0I0VS2btFZ" => {
            crate::entry_addr!(obuntu_fs_bytecount_init)
        }

        // FormatStyleCapitalizationContext
        "_$s10Foundation32FormatStyleCapitalizationContextVMa" => ma_fs::<7> as *const () as u64,
        "_$s10Foundation32FormatStyleCapitalizationContextV7unknownACvgZ" => crate::entry_addr!(obuntu_fs_const0),

        // Date.FormatStyle
        "_$s10Foundation4DateV11FormatStyleVMa" => ma_fs::<8> as *const () as u64,
        "_$s10Foundation4DateV11FormatStyleVMn" => make_pod8_desc("Date.FormatStyle", false),
        "_$s10Foundation4DateV11FormatStyleVAadAMc" => {
            stdlib::make_conformance_desc(proto_format_style(), make_pod8_desc("Date.FormatStyle", false), &[])
        }
        "_$s10Foundation4DateV11FormatStyleV0bD0VMa" => ma_fs::<9> as *const () as u64,
        "_$s10Foundation4DateV11FormatStyleV0bD0VMn" => make_pod8_desc("Date.FormatStyle.DateStyle", false),
        "_$s10Foundation4DateV11FormatStyleV0bD0V7omittedAGvgZ" => crate::entry_addr!(obuntu_fs_const0),
        "_$s10Foundation4DateV11FormatStyleV0bD0V7numericAGvgZ" => crate::entry_addr!(obuntu_fs_const1),
        "_$s10Foundation4DateV11FormatStyleV0bD0V11abbreviatedAGvgZ" => crate::entry_addr!(obuntu_fs_const2),
        "_$s10Foundation4DateV11FormatStyleV0bD0V4longAGvgZ" => crate::entry_addr!(obuntu_fs_const3),
        "_$s10Foundation4DateV11FormatStyleV04TimeD0VMa" => ma_fs::<10> as *const () as u64,
        "_$s10Foundation4DateV11FormatStyleV04TimeD0VMn" => make_pod8_desc("Date.FormatStyle.TimeStyle", false),
        "_$s10Foundation4DateV11FormatStyleV04TimeD0V7omittedAGvgZ" => crate::entry_addr!(obuntu_fs_const0),
        "_$s10Foundation4DateV11FormatStyleV04TimeD0V9shortenedAGvgZ" => crate::entry_addr!(obuntu_fs_const1),
        "_$s10Foundation4DateV11FormatStyleV4date4time6locale8calendar0F4Zone21capitalizationContextA2E0bD0VSg_AE04TimeD0VSgAA6LocaleVAA8CalendarVAA0lI0VAA0cd14CapitalizationK0VtcfC"
        | "_$s10Foundation11FormatStylePA2A4DateVABVRszrlE8dateTimeAFvgZ"
        | "_$s10Foundation20ParseableFormatStylePA2A4DateV0cD0VRszrlE8dateTimeAGvgZ" => {
            crate::entry_addr!(obuntu_fs_date_init)
        }
        "_$s10Foundation4DateV11FormatStyleV3dayyA2E6SymbolV3DayVF"
        | "_$s10Foundation4DateV11FormatStyleV4houryA2E6SymbolV4HourVF"
        | "_$s10Foundation4DateV11FormatStyleV4yearyA2E6SymbolV4YearVF"
        | "_$s10Foundation4DateV11FormatStyleV5monthyA2E6SymbolV5MonthVF"
        | "_$s10Foundation4DateV11FormatStyleV6localeyAeA6LocaleVF"
        | "_$s10Foundation4DateV11FormatStyleV6minuteyA2E6SymbolV6MinuteVF"
        | "_$s10Foundation4DateV11FormatStyleV7weekdayyA2E6SymbolV7WeekdayVF" => crate::entry_addr!(obuntu_fs_identity),
        "_$s10Foundation4DateV11FormatStyleV8timeZoneAA04TimeF0Vvs" => crate::entry_addr!(obuntu_fs_noop),

        // Date.FormatStyle.Symbol.* metadata and static accessors
        s if s.starts_with("_$s10Foundation4DateV11FormatStyleV6SymbolV") && s.ends_with("Ma") => {
            ma_fs::<11> as *const () as u64
        }
        s if s.starts_with("_$s10Foundation4DateV11FormatStyleV6SymbolV") => {
            crate::entry_addr!(obuntu_fs_const1)
        }

        // Date.ISO8601FormatStyle
        "_$s10Foundation4DateV18ISO8601FormatStyleVMa" => ma_fs::<12> as *const () as u64,
        "_$s10Foundation4DateV18ISO8601FormatStyleVMn" => make_pod8_desc("Date.ISO8601FormatStyle", false),
        "_$s10Foundation4DateV18ISO8601FormatStyleVAA0dE0AAMc" => {
            stdlib::make_conformance_desc(proto_format_style(), make_pod8_desc("Date.ISO8601FormatStyle", false), &[])
        }
        "_$s10Foundation4DateV18ISO8601FormatStyleVAA13ParseStrategyAAMc" => {
            stdlib::make_conformance_desc(proto_parse_strategy(), make_pod8_desc("Date.ISO8601FormatStyle", false), &[])
        }
        "_$s10Foundation11FormatStylePA2A4DateV07ISO8601bC0VRszrlE7iso8601AGvgZ"
        | "_$s10Foundation20ParseableFormatStylePA2A4DateV07ISO8601cD0VRszrlE7iso8601AGvgZ"
        | "_$s10Foundation4DateV18ISO8601FormatStyleV13dateSeparator0f4TimeG004timeG00i4ZoneG026includingFractionalSeconds0iJ0A2E0bG0O_AE0bhG0OAE0hG0OAE0hjG0OSbAA0hJ0VtcfC" => {
            crate::entry_addr!(obuntu_fs_iso8601_init)
        }
        "_$s10Foundation4DateV18ISO8601FormatStyleV4time26includingFractionalSecondsAESb_tF" => {
            crate::entry_addr!(obuntu_fs_iso8601_time)
        }
        "_$s10Foundation4DateV18ISO8601FormatStyleV5parseyACSSKF" => crate::entry_addr!(obuntu_fs_iso8601_parse),
        "_$s10Foundation4DateV18ISO8601FormatStyleV3dayAEyF"
        | "_$s10Foundation4DateV18ISO8601FormatStyleV4yearAEyF"
        | "_$s10Foundation4DateV18ISO8601FormatStyleV5monthAEyF"
        | "_$s10Foundation4DateV18ISO8601FormatStyleV13dateSeparatoryA2E0bG0OF"
        | "_$s10Foundation4DateV18ISO8601FormatStyleV8timeZone9separatorA2E04TimeG9SeparatorO_tF" => {
            crate::entry_addr!(obuntu_fs_identity)
        }
        "_$s10Foundation4DateV18ISO8601FormatStyleV0B13TimeSeparatorOMa"
        | "_$s10Foundation4DateV18ISO8601FormatStyleV0B9SeparatorOMa"
        | "_$s10Foundation4DateV18ISO8601FormatStyleV13TimeSeparatorOMa"
        | "_$s10Foundation4DateV18ISO8601FormatStyleV17TimeZoneSeparatorOMa" => ma_fs::<13> as *const () as u64,
        "_$s10Foundation4DateV18ISO8601FormatStyleV0B13TimeSeparatorO8standardyA2GmFWC"
        | "_$s10Foundation4DateV18ISO8601FormatStyleV0B9SeparatorO4dashyA2GmFWC"
        | "_$s10Foundation4DateV18ISO8601FormatStyleV13TimeSeparatorO5colonyA2GmFWC"
        | "_$s10Foundation4DateV18ISO8601FormatStyleV17TimeZoneSeparatorO7omittedyA2GmFWC" => &TAG_0 as *const u32 as u64,

        // Date.RelativeFormatStyle & AnchoredRelativeFormatStyle
        "_$s10Foundation4DateV19RelativeFormatStyleVMa" => ma_fs::<14> as *const () as u64,
        "_$s10Foundation4DateV19RelativeFormatStyleV05UnitsE0VMa" => ma_fs::<15> as *const () as u64,
        "_$s10Foundation4DateV19RelativeFormatStyleV05UnitsE0V4wideAGvgZ" => crate::entry_addr!(obuntu_fs_const0),
        "_$s10Foundation4DateV19RelativeFormatStyleV12PresentationVMa" => ma_fs::<16> as *const () as u64,
        "_$s10Foundation4DateV19RelativeFormatStyleV12PresentationV5namedAGvgZ" => crate::entry_addr!(obuntu_fs_const0),
        "_$s10Foundation4DateV19RelativeFormatStyleV12PresentationV7numericAGvgZ" => crate::entry_addr!(obuntu_fs_const1),
        "_$s10Foundation4DateV19RelativeFormatStyleVAA0dE0AAMc" => {
            stdlib::make_conformance_desc(proto_format_style(), make_pod8_desc("Date.RelativeFormatStyle", false), &[])
        }
        "_$s10Foundation11FormatStylePA2A4DateV08RelativebC0VRszrlE8relative12presentation05unitsC0A2G12PresentationV_AG05UnitsC0VtFZ" => {
            crate::entry_addr!(obuntu_fs_relative_init)
        }
        "_$s10Foundation4DateV27AnchoredRelativeFormatStyleVMa" => ma_fs::<17> as *const () as u64,
        "_$s10Foundation4DateV27AnchoredRelativeFormatStyleVAA0eF0AAMc" => {
            stdlib::make_conformance_desc(proto_format_style(), make_pod8_desc("Date.AnchoredRelativeFormatStyle", false), &[])
        }
        "_$s10Foundation4DateV27AnchoredRelativeFormatStyleV6anchor12presentation05unitsF06locale8calendar21capitalizationContextAeC_AC0deF0V12PresentationVAM05UnitsF0VAA6LocaleVAA8CalendarVAA0ef14CapitalizationM0VtcfC" => {
            crate::entry_addr!(obuntu_fs_anchored_rel_init)
        }

        // Decimal.FormatStyle
        "_$sSo9NSDecimala10FoundationE11FormatStyleVMa" => ma_fs::<18> as *const () as u64,
        "_$sSo9NSDecimala10FoundationE11FormatStyleVMn" => make_pod8_desc("Decimal.FormatStyle", false),
        "_$sSo9NSDecimala10FoundationE11FormatStyleVAcdCMc" => {
            stdlib::make_conformance_desc(proto_format_style(), make_pod8_desc("Decimal.FormatStyle", false), &[])
        }
        "_$s10Foundation11FormatStylePAASo9NSDecimalaAAEABVRszrlE6numberAFvgZ"
        | "_$s10Foundation20ParseableFormatStylePAASo9NSDecimalaAAE0cD0VRszrlE6numberAGvgZ" => {
            crate::entry_addr!(obuntu_fs_float_init)
        }
        "_$sSo9NSDecimala10FoundationE11FormatStyleV8groupingyAeC06NumbercD13ConfigurationO8GroupingVF" => crate::entry_addr!(obuntu_fs_num_grouping),
        "_$sSo9NSDecimala10FoundationE11FormatStyleV9precisionyAeC06NumbercD13ConfigurationO9PrecisionVF" => crate::entry_addr!(obuntu_fs_num_precision),

        // Duration.TimeFormatStyle & UnitsFormatStyle
        "_$ss8DurationV10FoundationE15TimeFormatStyleVMa" => ma_fs::<19> as *const () as u64,
        "_$ss8DurationV10FoundationE15TimeFormatStyleVAC0dE0ACMc" => {
            stdlib::make_conformance_desc(proto_format_style(), make_pod8_desc("Duration.TimeFormatStyle", false), &[])
        }
        "_$ss8DurationV10FoundationE15TimeFormatStyleV6localeAC6LocaleVvs" => crate::entry_addr!(obuntu_fs_noop),
        "_$ss8DurationV10FoundationE15TimeFormatStyleV7PatternVMa" => ma_fs::<20> as *const () as u64,
        "_$ss8DurationV10FoundationE15TimeFormatStyleV7PatternV12minuteSecondAGvgZ" => crate::entry_addr!(obuntu_fs_const0),
        "_$ss8DurationV10FoundationE15TimeFormatStyleV7PatternV12minuteSecond17padMinuteToLength017fractionalSecondsL0015roundFractionalN0AGSi_Sis25FloatingPointRoundingRuleOtFZ" => {
            crate::entry_addr!(obuntu_fs_dur_pattern_ms)
        }
        "_$ss8DurationV10FoundationE15TimeFormatStyleV7PatternV16hourMinuteSecond15padHourToLength017fractionalSecondsM0015roundFractionalO0AGSi_Sis25FloatingPointRoundingRuleOtFZ" => {
            crate::entry_addr!(obuntu_fs_dur_pattern_hms)
        }
        "_$s10Foundation11FormatStylePAAs8DurationVAAE04TimebC0VRszrlE4time7patternA2G7PatternV_tFZ" => {
            crate::entry_addr!(obuntu_fs_dur_time_init)
        }
        "_$ss8DurationV10FoundationE16UnitsFormatStyleVMa" => ma_fs::<21> as *const () as u64,
        "_$ss8DurationV10FoundationE16UnitsFormatStyleVAC0dE0ACMc" => {
            stdlib::make_conformance_desc(proto_format_style(), make_pod8_desc("Duration.UnitsFormatStyle", false), &[])
        }
        "_$ss8DurationV10FoundationE16UnitsFormatStyleV4UnitVMa" => ma_fs::<22> as *const () as u64,
        "_$ss8DurationV10FoundationE16UnitsFormatStyleV4UnitVMn" => make_pod8_desc("Duration.UnitsFormatStyle.Unit", false),
        "_$ss8DurationV10FoundationE16UnitsFormatStyleV4UnitVSHACMc" => {
            stdlib::make_conformance_desc(stdlib::proto_hashable(), make_pod8_desc("Duration.UnitsFormatStyle.Unit", false), &[])
        }
        "_$ss8DurationV10FoundationE16UnitsFormatStyleV4UnitVSQACMc" => {
            stdlib::make_conformance_desc(stdlib::proto_equatable(), make_pod8_desc("Duration.UnitsFormatStyle.Unit", false), &[])
        }
        "_$ss8DurationV10FoundationE16UnitsFormatStyleV4UnitV12millisecondsAGvgZ" => crate::entry_addr!(obuntu_fs_const0),
        "_$ss8DurationV10FoundationE16UnitsFormatStyleV4UnitV7secondsAGvgZ" => crate::entry_addr!(obuntu_fs_const1),
        "_$ss8DurationV10FoundationE16UnitsFormatStyleV4UnitV7minutesAGvgZ" => crate::entry_addr!(obuntu_fs_const2),
        "_$ss8DurationV10FoundationE16UnitsFormatStyleV4UnitV5hoursAGvgZ"
        | "_$ss8DurationV10FoundationE16UnitsFormatStyleV4UnitV4daysAGvgZ"
        | "_$ss8DurationV10FoundationE16UnitsFormatStyleV4UnitV5weeksAGvgZ" => crate::entry_addr!(obuntu_fs_const3),
        "_$ss8DurationV10FoundationE16UnitsFormatStyleV9UnitWidthVMa" => ma_fs::<23> as *const () as u64,
        "_$ss8DurationV10FoundationE16UnitsFormatStyleV9UnitWidthV4wideAGvgZ" => crate::entry_addr!(obuntu_fs_const0),
        "_$ss8DurationV10FoundationE16UnitsFormatStyleV9UnitWidthV6narrowAGvgZ" => crate::entry_addr!(obuntu_fs_const1),
        "_$ss8DurationV10FoundationE16UnitsFormatStyleV09ZeroValueC15DisplayStrategyVMa"
        | "_$ss8DurationV10FoundationE16UnitsFormatStyleV29FractionalPartDisplayStrategyVMa" => ma_fs::<24> as *const () as u64,
        "_$ss8DurationV10FoundationE16UnitsFormatStyleV09ZeroValueC15DisplayStrategyV4hideAGvgZ"
        | "_$ss8DurationV10FoundationE16UnitsFormatStyleV29FractionalPartDisplayStrategyV4hideAGvgZ" => {
            crate::entry_addr!(obuntu_fs_const0)
        }
        "_$s10Foundation11FormatStylePAAs8DurationVAAE05UnitsbC0VRszrlE5units7allowed5width16maximumUnitCount09zeroValueE011valueLength14fractionalPartAGShyAG0J0VG_AG0J5WidthVSiSgAG04ZeromE15DisplayStrategyVAtG010FractionalqtU0VtFZ" => {
            crate::entry_addr!(obuntu_fs_dur_units_init)
        }

        // ListFormatStyle
        "_$s10Foundation15ListFormatStyleVMn" => desc_list_fs(),
        "_$s10Foundation15ListFormatStyleV0B4TypeOMn" => desc_list_type(),
        "_$s10Foundation15ListFormatStyleV5WidthOMn" => desc_list_width(),
        "_$s10Foundation15ListFormatStyleV0B4TypeO3andyAEyxq__GAGmAA0cD0RzSTR_7ElementQy_0C5InputRtzSS0C6OutputRtzr0_lFWC"
        | "_$s10Foundation15ListFormatStyleV5WidthO5shortyAEyxq__GAGmAA0cD0RzSTR_7ElementQy_0C5InputRtzSS0C6OutputRtzr0_lFWC"
        | "_$s10Foundation15ListFormatStyleV5WidthO8standardyAEyxq__GAGmAA0cD0RzSTR_7ElementQy_0C5InputRtzSS0C6OutputRtzr0_lFWC" => {
            &TAG_0 as *const u32 as u64
        }
        "_$s10Foundation15ListFormatStyleVyxq_GAA0cD0AAMc" => {
            stdlib::make_conformance_desc(proto_format_style(), desc_list_fs(), &[])
        }
        "_$s10Foundation11FormatStylePAAE4list4type5widthAA04ListbC0VyAA06StringC0Vqd__GAH0G4TypeOyAJqd___G_AH5WidthOyAJqd___GtAKRszSTRd__SS7ElementRtd__lFZ" => {
            crate::entry_addr!(obuntu_fs_list_init)
        }

        // PersonNameComponents.FormatStyle
        "_$s10Foundation20PersonNameComponentsV11FormatStyleVMa" => ma_fs::<25> as *const () as u64,
        "_$s10Foundation20PersonNameComponentsV11FormatStyleVAadAMc" => {
            stdlib::make_conformance_desc(proto_format_style(), make_pod8_desc("PersonNameComponents.FormatStyle", false), &[])
        }
        "_$s10Foundation20PersonNameComponentsV11FormatStyleV0F0OMa" => ma_fs::<26> as *const () as u64,
        "_$s10Foundation20PersonNameComponentsV11FormatStyleV0F0O11abbreviatedyA2GmFWC" => &TAG_0 as *const u32 as u64,
        "_$s10Foundation11FormatStylePA2A20PersonNameComponentsVABVRszrlE4name5styleA2F0C0O_tFZ" => {
            crate::entry_addr!(obuntu_fs_person_init)
        }

        // .formatted(...) methods
        "_$sSz10FoundationE9formattedy12FormatOutputQyd__qd__0C5InputQyd__RszAA0C5StyleRd__lF" => {
            crate::entry_addr!(obuntu_formatted_int_style)
        }
        "_$sSB10FoundationE9formattedy12FormatOutputQyd__qd__0C5InputQyd__RszAA0C5StyleRd__lF" => {
            crate::entry_addr!(obuntu_formatted_float_style)
        }
        "_$s10Foundation4DateV9formattedSSyF" => crate::entry_addr!(obuntu_formatted_date_default),
        "_$s10Foundation4DateV9formatted4date4timeSSAC11FormatStyleV0bG0V_AH04TimeG0VtF" => {
            crate::entry_addr!(obuntu_formatted_date_dt)
        }
        "_$s10Foundation4DateV9formattedy12FormatOutputQzxAA0D5StyleRzAC0D5InputRtzlF" => {
            crate::entry_addr!(obuntu_formatted_date_style)
        }
        "_$ss8DurationV10FoundationE9formattedy12FormatOutputQzxAC0D5StyleRzAB0D5InputRtzlF" => {
            crate::entry_addr!(obuntu_formatted_duration_style)
        }
        "_$sST10FoundationE9formattedy12FormatOutputQyd__qd__0C5InputQyd__RszAA0C5StyleRd__lF" => {
            crate::entry_addr!(obuntu_formatted_seq_style)
        }
        "_$sSo9NSDecimala10FoundationE9formattedy12FormatOutputQzxAC0D5StyleRzAB0D5InputRtzlF" => {
            crate::entry_addr!(obuntu_formatted_decimal_style)
        }
        "_$s10Foundation20PersonNameComponentsV9formattedy12FormatOutputQzxAA0F5StyleRzAC0F5InputRtzlF" => {
            crate::entry_addr!(obuntu_formatted_person_style)
        }
        _ => return None,
    };
    Some(a)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn number_and_bytecount_formatting() {
        let mut cfg = NumConfig::default();
        cfg.min_frac = Some(2);
        cfg.max_frac = Some(2);
        assert_eq!(format_float_with(12345.6, &cfg), "12,345.60");
        cfg.currency = Some("USD".into());
        assert_eq!(format_float_with(19.5, &cfg), "$19.50");
        assert_eq!(format_bytes(1_500_000, false, false, false), "1.50 MB");
        assert_eq!(format_bytes(1024 * 1024, true, false, false), "1.00 MB");
    }

    #[test]
    fn iso8601_roundtrip_and_duration() {
        let t = parse_iso8601("2026-12-18T00:15:30.250Z").unwrap();
        let s = format_date_with(t, &StyleKind::Iso8601 { frac_sec: true, date_sep: '-', dt_sep: 'T', time_sep: ':' });
        assert_eq!(s, "2026-12-18T00:15:30.250Z");
        assert_eq!(
            format_duration_with(125.0, &StyleKind::DurationTime { include_hours: false, pad_first: 2, frac_len: 0 }),
            "02:05"
        );
    }
}
