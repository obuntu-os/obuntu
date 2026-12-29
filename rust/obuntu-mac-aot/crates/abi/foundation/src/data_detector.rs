//! `NSDataDetector`: subclass of `NSRegularExpression` detecting links (URLs / emails),
//! phone numbers, and dates with UTF-16 ranges and typed `NSTextCheckingResult` values.

use crate::collections::nsarray_from_vec;
use crate::payload::{add_class_method, add_method, define_class, get_class};
use crate::regex::{make_checking_result_full, CheckingPayload};
use crate::strings::{nsstring_from_str, nsstring_to_string, NSRange, NS_NOT_FOUND};
use crate::support::{send, Held};
use obuntu_abi_objc::dispatch::objc_autorelease;
use obuntu_abi_objc::runtime::objc_alloc_init;
use std::collections::HashMap;
use std::ffi::{c_char, c_void};
use std::sync::{Mutex, OnceLock};

pub const CHECKING_TYPE_DATE: u64 = 1 << 3;
pub const CHECKING_TYPE_LINK: u64 = 1 << 5;
pub const CHECKING_TYPE_PHONE_NUMBER: u64 = 1 << 11;

fn detectors() -> &'static Mutex<HashMap<usize, u64>> {
    static M: OnceLock<Mutex<HashMap<usize, u64>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

fn detector_types(this: *mut c_void) -> u64 {
    detectors().lock().unwrap().get(&(this as usize)).copied().unwrap_or(0)
}

extern "C-unwind" fn init_with_types(this: *mut c_void, _: *const c_char, types: u64, err_out: *mut *mut c_void) -> *mut c_void {
    if !err_out.is_null() {
        unsafe { *err_out = std::ptr::null_mut() };
    }
    detectors().lock().unwrap().insert(this as usize, types);
    this
}

extern "C-unwind" fn detector_with_types(cls: *mut c_void, _: *const c_char, types: u64, err_out: *mut *mut c_void) -> *mut c_void {
    let obj = objc_alloc_init(cls as *const _);
    init_with_types(obj, std::ptr::null(), types, err_out);
    objc_autorelease(obj)
}

extern "C-unwind" fn checking_types(this: *mut c_void, _: *const c_char) -> u64 {
    detector_types(this)
}

/// Converts a UTF-8 byte range inside `s` to a UTF-16 `NSRange`.
fn utf8_to_utf16_range(s: &str, byte_start: usize, byte_end: usize) -> NSRange {
    let loc = s[..byte_start].encode_utf16().count();
    let len = s[byte_start..byte_end].encode_utf16().count();
    NSRange { location: loc, length: len }
}

fn utf16_offset_to_byte(s: &str, u16_off: usize) -> usize {
    let mut cur = 0usize;
    for (idx, ch) in s.char_indices() {
        if cur >= u16_off {
            return idx;
        }
        cur += ch.len_utf16();
    }
    s.len()
}

struct Hit {
    byte_start: usize,
    byte_end: usize,
    kind: u64,
    text: String,
    is_email: bool,
}

fn is_url_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"-._~:/?#[]@!$&'()*+,;=%".contains(&b)
}

fn trim_url_punct(s: &str) -> &str {
    s.trim_end_matches(|c: char| matches!(c, '.' | ',' | ';' | ':' | '!' | '?' | ')' | ']' | '}' | '"' | '\''))
}

fn scan_links(s: &str, start: usize, end: usize, hits: &mut Vec<Hit>) {
    let slice = &s[start..end];
    let bytes = slice.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        // Check URL schemes: http://, https://, ftp://, mailto:
        let rest = &slice[i..];
        let is_scheme = rest.starts_with("https://")
            || rest.starts_with("http://")
            || rest.starts_with("ftp://")
            || rest.starts_with("mailto:");
        if is_scheme {
            let mut j = i;
            while j < bytes.len() && is_url_char(bytes[j]) {
                j += 1;
            }
            let raw = trim_url_punct(&slice[i..j]);
            if raw.len() > 7 {
                hits.push(Hit {
                    byte_start: start + i,
                    byte_end: start + i + raw.len(),
                    kind: CHECKING_TYPE_LINK,
                    text: raw.to_owned(),
                    is_email: false,
                });
                i += raw.len();
                continue;
            }
        }
        // Check email addresses: local@domain.tld
        if bytes[i] == b'@' && i > 0 && i + 3 < bytes.len() {
            let mut l = i;
            while l > 0 && (bytes[l - 1].is_ascii_alphanumeric() || b"._%+-".contains(&bytes[l - 1])) {
                l -= 1;
            }
            let mut r = i + 1;
            while r < bytes.len() && (bytes[r].is_ascii_alphanumeric() || b".-".contains(&bytes[r])) {
                r += 1;
            }
            let cand = slice[l..r].trim_matches('.');
            let domain = &slice[i + 1..r].trim_end_matches('.');
            if l < i && domain.contains('.') && domain.len() >= 4 && !cand.contains("://") {
                let adj_l = l + (slice[l..r].len() - slice[l..r].trim_start_matches('.').len());
                let adj_r = adj_l + cand.len();
                let overlaps = hits.iter().any(|h| h.byte_start <= start + adj_l && h.byte_end >= start + adj_r);
                if !overlaps {
                    hits.push(Hit {
                        byte_start: start + adj_l,
                        byte_end: start + adj_r,
                        kind: CHECKING_TYPE_LINK,
                        text: cand.to_owned(),
                        is_email: true,
                    });
                }
                i = r;
                continue;
            }
        }
        i += 1;
    }
}

fn scan_phones(s: &str, start: usize, end: usize, hits: &mut Vec<Hit>) {
    let slice = &s[start..end];
    let bytes = slice.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let starts_phone = bytes[i].is_ascii_digit()
            || ((bytes[i] == b'+' || bytes[i] == b'(') && i + 1 < bytes.len() && bytes[i + 1].is_ascii_digit());
        if starts_phone && (i == 0 || !bytes[i - 1].is_ascii_alphanumeric()) {
            let mut j = i;
            let mut digits = 0usize;
            while j < bytes.len() {
                let b = bytes[j];
                if b.is_ascii_digit() {
                    digits += 1;
                    j += 1;
                } else if b" -().+".contains(&b) && (j + 1 < bytes.len() && (bytes[j + 1].is_ascii_digit() || b" (-".contains(&bytes[j + 1]))) {
                    j += 1;
                } else {
                    break;
                }
            }
            let cand = slice[i..j].trim();
            if (7..=15).contains(&digits) && (cand.contains('-') || cand.contains(' ') || cand.starts_with('+') || cand.starts_with('(')) {
                let overlaps = hits.iter().any(|h| h.byte_start < start + j && h.byte_end > start + i);
                if !overlaps {
                    hits.push(Hit {
                        byte_start: start + i,
                        byte_end: start + i + cand.len(),
                        kind: CHECKING_TYPE_PHONE_NUMBER,
                        text: cand.to_owned(),
                        is_email: false,
                    });
                }
                i = j;
                continue;
            }
        }
        i += 1;
    }
}

fn scan_iso_dates(s: &str, start: usize, end: usize, hits: &mut Vec<Hit>) {
    let slice = &s[start..end];
    let bytes = slice.as_bytes();
    let mut i = 0;
    while i + 10 <= bytes.len() {
        if bytes[i..i + 4].iter().all(u8::is_ascii_digit)
            && bytes[i + 4] == b'-'
            && bytes[i + 5..i + 7].iter().all(u8::is_ascii_digit)
            && bytes[i + 7] == b'-'
            && bytes[i + 8..i + 10].iter().all(u8::is_ascii_digit)
        {
            let month: u32 = slice[i + 5..i + 7].parse().unwrap_or(0);
            let day: u32 = slice[i + 8..i + 10].parse().unwrap_or(0);
            if (1..=12).contains(&month) && (1..=31).contains(&day) {
                hits.push(Hit {
                    byte_start: start + i,
                    byte_end: start + i + 10,
                    kind: CHECKING_TYPE_DATE,
                    text: slice[i..i + 10].to_owned(),
                    is_email: false,
                });
                i += 10;
                continue;
            }
        }
        i += 1;
    }
}

fn make_url(text: &str) -> *mut c_void {
    let ns = nsstring_from_str(text);
    let url_cls = get_class("NSURL") as *mut c_void;
    let url = send(url_cls, "URLWithString:", &[ns as usize]);
    obuntu_abi_objc::dispatch::objc_release(ns);
    url
}

fn detect(this: *mut c_void, text_id: usize, loc: usize, len: usize) -> Vec<*mut c_void> {
    let types = detector_types(this);
    let Some(s) = nsstring_to_string(text_id as *const c_void) else {
        return Vec::new();
    };
    let total_u16 = s.encode_utf16().count();
    let lo_u16 = loc.min(total_u16);
    let hi_u16 = loc.saturating_add(len).min(total_u16);
    let b_start = utf16_offset_to_byte(&s, lo_u16);
    let b_end = utf16_offset_to_byte(&s, hi_u16);
    let mut hits = Vec::new();
    if types & CHECKING_TYPE_LINK != 0 {
        scan_links(&s, b_start, b_end, &mut hits);
    }
    if types & CHECKING_TYPE_DATE != 0 {
        scan_iso_dates(&s, b_start, b_end, &mut hits);
    }
    if types & CHECKING_TYPE_PHONE_NUMBER != 0 {
        scan_phones(&s, b_start, b_end, &mut hits);
    }
    hits.sort_by_key(|h| h.byte_start);
    hits.into_iter()
        .map(|h| {
            let range = utf8_to_utf16_range(&s, h.byte_start, h.byte_end);
            let payload = match h.kind {
                CHECKING_TYPE_LINK => {
                    let url_str = if h.is_email { format!("mailto:{}", h.text) } else { h.text };
                    CheckingPayload { url: Held::new(make_url(&url_str)), ..Default::default() }
                }
                CHECKING_TYPE_PHONE_NUMBER => {
                    let ph = nsstring_from_str(&h.text);
                    CheckingPayload { phone: Held::owned(ph), ..Default::default() }
                }
                _ => CheckingPayload::default(),
            };
            make_checking_result_full(h.kind, range, payload)
        })
        .collect()
}

extern "C-unwind" fn matches_in(this: *mut c_void, _: *const c_char, s: usize, _opts: usize, loc: usize, len: usize) -> *mut c_void {
    objc_autorelease(nsarray_from_vec(detect(this, s, loc, len)))
}

extern "C-unwind" fn number_of_matches(this: *mut c_void, _: *const c_char, s: usize, _opts: usize, loc: usize, len: usize) -> usize {
    detect(this, s, loc, len).len()
}

extern "C-unwind" fn first_match(this: *mut c_void, _: *const c_char, s: usize, _opts: usize, loc: usize, len: usize) -> *mut c_void {
    detect(this, s, loc, len).into_iter().next().unwrap_or(std::ptr::null_mut())
}

extern "C-unwind" fn range_of_first_match(this: *mut c_void, _: *const c_char, s: usize, _opts: usize, loc: usize, len: usize) -> NSRange {
    let Some(first) = detect(this, s, loc, len).into_iter().next() else {
        return NSRange { location: NS_NOT_FOUND, length: 0 };
    };
    let r = crate::regex::result_first_range(first);
    r
}

extern "C-unwind" fn enumerate_matches(this: *mut c_void, _: *const c_char, s: usize, _opts: usize, loc: usize, len: usize, block: usize) {
    if block < 0x1000 {
        return;
    }
    let invoke = unsafe { *((block as *const usize).add(2)) };
    if invoke < 0x1000 {
        return;
    }
    let mut stop: u8 = 0;
    for res in detect(this, s, loc, len) {
        obuntu_abi_darwin::guest_call::call_c(invoke, &[block as u64, res as u64, 0, &mut stop as *mut u8 as u64]);
        if stop != 0 {
            break;
        }
    }
}

pub fn register() {
    let regex = get_class("NSRegularExpression");
    let cls = define_class::<u8>("NSDataDetector", regex);
    add_class_method(cls, "dataDetectorWithTypes:error:", detector_with_types as *const c_void);
    add_method(cls, "initWithTypes:error:", init_with_types as *const c_void);
    add_method(cls, "checkingTypes", checking_types as *const c_void);
    add_method(cls, "matchesInString:options:range:", matches_in as *const c_void);
    add_method(cls, "numberOfMatchesInString:options:range:", number_of_matches as *const c_void);
    add_method(cls, "firstMatchInString:options:range:", first_match as *const c_void);
    add_method(cls, "rangeOfFirstMatchInString:options:range:", range_of_first_match as *const c_void);
    add_method(cls, "enumerateMatchesInString:options:range:usingBlock:", enumerate_matches as *const c_void);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_urls_emails_and_phones() {
        crate::init_foundation_classes();
        let det_cls = get_class("NSDataDetector") as *mut c_void;
        let types = (CHECKING_TYPE_LINK | CHECKING_TYPE_PHONE_NUMBER) as usize;
        let det = send(det_cls, "dataDetectorWithTypes:error:", &[types, 0]);
        assert!(!det.is_null());
        let txt = nsstring_from_str("Visit https://obuntu.dev or mail hi@obuntu.dev or call +1-555-010-9999.");
        let len = nsstring_to_string(txt).unwrap().encode_utf16().count();
        let arr = matches_in(det, std::ptr::null(), txt as usize, 0, 0, len);
        assert_eq!(send(arr, "count", &[]) as usize, 3);
        let r0 = send(arr, "objectAtIndex:", &[0]);
        let u0 = send(r0, "URL", &[]);
        let u0s = send(u0, "absoluteString", &[]);
        assert_eq!(nsstring_to_string(u0s).as_deref(), Some("https://obuntu.dev"));
        let r1 = send(arr, "objectAtIndex:", &[1]);
        let u1 = send(r1, "URL", &[]);
        let u1s = send(u1, "absoluteString", &[]);
        assert_eq!(nsstring_to_string(u1s).as_deref(), Some("mailto:hi@obuntu.dev"));
        let r2 = send(arr, "objectAtIndex:", &[2]);
        let p2 = send(r2, "phoneNumber", &[]);
        assert_eq!(nsstring_to_string(p2).as_deref(), Some("+1-555-010-9999"));
    }
}
