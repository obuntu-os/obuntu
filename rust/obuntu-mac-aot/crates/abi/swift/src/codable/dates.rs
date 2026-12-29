//! Dates as text: ISO 8601, and an app's `DateFormatter`.

use obuntu_abi_foundation::strings::{nsstring_from_str, nsstring_to_string};
use obuntu_abi_objc::dispatch::objc_release;
use obuntu_abi_objc::runtime::{class_getMethodImplementation, objc_msgSend, object_getClass};
use obuntu_abi_objc::selector::intern_sel;
use std::ffi::{c_char, c_void};

/// Days from 1970 to a day of the Gregorian calendar.
fn days(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
}

/// Seconds since 1970 of `yyyy-MM-ddTHH:mm:ss` with `Z` or an offset, as `.iso8601` reads it.
pub fn parse(s: &str) -> Option<f64> {
    let b = s.as_bytes();
    let digits = |r: std::ops::Range<usize>| -> Option<i64> {
        let t = b.get(r)?;
        t.iter().all(u8::is_ascii_digit).then(|| t.iter().fold(0, |n, c| n * 10 + (c - b'0') as i64))
    };
    let marks = [(4, b'-'), (7, b'-'), (10, b'T'), (13, b':'), (16, b':')];
    if marks.iter().any(|&(i, c)| b.get(i) != Some(&c)) {
        return None;
    }
    let (y, mo, d) = (digits(0..4)?, digits(5..7)?, digits(8..10)?);
    let (h, mi, sec) = (digits(11..13)?, digits(14..16)?, digits(17..19)?);
    let leap = y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
    let month_days = [31, 28 + leap as i64, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    if !(1..=12).contains(&mo) || !(1..=month_days[mo as usize - 1]).contains(&d) || h > 24 || mi > 59 || sec > 60 {
        return None;
    }
    let offset = match &b[19..] {
        b"Z" => 0,
        [sign @ (b'+' | b'-'), rest @ ..] => {
            let t: Vec<u8> = rest.iter().copied().filter(|&c| c != b':').collect();
            if t.len() != 4 || !t.iter().all(u8::is_ascii_digit) {
                return None;
            }
            let n = |i: usize| (t[i] - b'0') as i64;
            let secs = (n(0) * 10 + n(1)) * 3600 + (n(2) * 10 + n(3)) * 60;
            if *sign == b'-' { -secs } else { secs }
        }
        _ => return None,
    };
    Some((days(y, mo, d) * 86_400 + h * 3600 + mi * 60 + sec - offset) as f64)
}

pub fn format(since_1970: f64) -> String {
    let t = since_1970.floor() as i64;
    let (day, s) = (t.div_euclid(86_400), t.rem_euclid(86_400));
    // The inverse of `days`.
    let z = day + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + (m <= 2) as i64;
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", s / 3600, s / 60 % 60, s % 60)
}

/// Seconds since 2001 of the date the formatter finds in `s`.
pub fn from_formatter(formatter: u64, s: &str) -> Option<f64> {
    let text = nsstring_from_str(s);
    let date = objc_msgSend(formatter as *mut c_void, intern_sel("dateFromString:"), text as usize, 0, 0, 0);
    objc_release(text);
    if date.is_null() {
        return None;
    }
    let sel = intern_sel("timeIntervalSinceReferenceDate");
    let imp = class_getMethodImplementation(object_getClass(date), sel);
    let f: extern "C-unwind" fn(*mut c_void, *const c_char) -> f64 = unsafe { std::mem::transmute(imp) };
    Some(f(date, sel))
}

pub fn with_formatter(formatter: u64, since_2001: f64) -> String {
    let date = crate::foundation_overlay::swift_date_bridge_to_objc(crate::foundation_overlay::SwiftDate { ref_secs: since_2001 });
    let s = objc_msgSend(formatter as *mut c_void, intern_sel("stringFromDate:"), date as usize, 0, 0, 0);
    nsstring_to_string(s).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso_8601_dates_go_both_ways() {
        for (text, seconds) in [("1970-01-01T00:00:00Z", 0.0), ("2001-01-01T00:00:00Z", 978_307_200.0), ("2024-02-29T23:59:59Z", 1_709_251_199.0), ("1969-12-31T23:59:58Z", -2.0)] {
            assert_eq!(parse(text), Some(seconds));
            assert_eq!(format(seconds), text);
        }
        assert_eq!(parse("2001-01-01T01:30:00+01:30"), Some(978_307_200.0));
        for bad in ["2023-02-29T00:00:00Z", "2023-01-01", "2023-01-01T00:00:00", "2023-13-01T00:00:00Z", "2023-01-01T00:00:00.5Z"] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }
}
