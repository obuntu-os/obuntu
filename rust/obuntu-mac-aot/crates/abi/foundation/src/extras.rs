//! Additional Foundation classes: `NSError`, `NSException`, `NSAssertionHandler`,
//! `NSTimeZone`, `NSDateComponents`, `NSCalendar`, `NSCharacterSet`, `NSDateFormatter`,
//! `NSMethodSignature`, `NSInvocation`, and `NSAppleEventManager`.

use crate::collections::{nsdict_from_pairs, nsdict_to_pairs};
use crate::payload::{
    add_class_method, add_method, alloc_with_payload, define_class, payload_init_if_null,
    payload_ref, pin_immortal,
};
use crate::strings::{format_nsstring, nsstring_from_str, nsstring_to_string};
use crate::url_date::{nsdate_from_unix_secs, nsdate_to_unix_secs};
use obuntu_abi_objc::runtime::{objc_msgSend, objc_opt_isKindOfClass, objc_release, objc_retain, ObjcClass};
use obuntu_abi_objc::selector::sel_getName;
use obuntu_abi_objc::sync_eh::objc_exception_throw;
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr, CString};
use std::sync::{Mutex, OnceLock};

static NS_ERROR_CLS: OnceLock<usize> = OnceLock::new();
static NS_EXCEPTION_CLS: OnceLock<usize> = OnceLock::new();
static NS_ASSERTION_CLS: OnceLock<usize> = OnceLock::new();
static NS_TIMEZONE_CLS: OnceLock<usize> = OnceLock::new();
static NS_DATECOMP_CLS: OnceLock<usize> = OnceLock::new();
static NS_CALENDAR_CLS: OnceLock<usize> = OnceLock::new();
static NS_CHARSET_CLS: OnceLock<usize> = OnceLock::new();
static NS_DATEFMT_CLS: OnceLock<usize> = OnceLock::new();
static NS_METHSIG_CLS: OnceLock<usize> = OnceLock::new();
static NS_INVOCATION_CLS: OnceLock<usize> = OnceLock::new();
static NS_APPLEEVENT_CLS: OnceLock<usize> = OnceLock::new();

static CURRENT_ASSERTION_HANDLER: OnceLock<usize> = OnceLock::new();
static SYSTEM_TIMEZONE: OnceLock<usize> = OnceLock::new();
static CURRENT_CALENDAR: OnceLock<usize> = OnceLock::new();
static SHARED_APPLE_EVENT_MGR: OnceLock<usize> = OnceLock::new();

// --- NSError ---

#[derive(Default)]
struct ErrorData {
    domain: String,
    code: isize,
    user_info: usize,
}

impl Drop for ErrorData {
    fn drop(&mut self) {
        if self.user_info != 0 {
            objc_release(self.user_info as *mut c_void);
        }
    }
}

pub(crate) fn nserror_new(domain: &str, code: isize, desc: &str) -> *mut c_void {
    let k = nsstring_from_str("NSLocalizedDescription");
    let v = nsstring_from_str(desc);
    let info = nsdict_from_pairs(vec![(k, v)]);
    objc_release(k);
    objc_release(v);
    alloc_with_payload(
        *NS_ERROR_CLS.get().unwrap() as *const ObjcClass,
        Mutex::new(ErrorData {
            domain: domain.to_owned(),
            code,
            user_info: info as usize,
        }),
    )
}

extern "C" fn err_cls_create(
    cls: *const ObjcClass,
    _sel: *const c_char,
    domain: *const c_void,
    code: isize,
    user_info: *mut c_void,
) -> *mut c_void {
    let data = ErrorData {
        domain: nsstring_to_string(domain).unwrap_or_default(),
        code,
        user_info: if user_info.is_null() { 0 } else { objc_retain(user_info) as usize },
    };
    alloc_with_payload(cls, Mutex::new(data))
}

extern "C" fn err_init(
    obj: *mut c_void,
    _sel: *const c_char,
    domain: *const c_void,
    code: isize,
    user_info: *mut c_void,
) -> *mut c_void {
    if let Some(m) = unsafe { payload_init_if_null::<Mutex<ErrorData>>(obj) } {
        let mut g = m.lock().unwrap();
        if g.user_info != 0 {
            objc_release(g.user_info as *mut c_void);
        }
        g.domain = nsstring_to_string(domain).unwrap_or_default();
        g.code = code;
        g.user_info = if user_info.is_null() { 0 } else { objc_retain(user_info) as usize };
    }
    obj
}

extern "C" fn err_domain(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    let d = unsafe { payload_ref::<Mutex<ErrorData>>(obj) }
        .map(|m| m.lock().unwrap().domain.clone())
        .unwrap_or_default();
    nsstring_from_str(&d)
}

extern "C" fn err_code(obj: *const c_void, _sel: *const c_char) -> isize {
    unsafe { payload_ref::<Mutex<ErrorData>>(obj) }
        .map(|m| m.lock().unwrap().code)
        .unwrap_or(0)
}

extern "C" fn err_user_info(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    unsafe { payload_ref::<Mutex<ErrorData>>(obj) }
        .map(|m| m.lock().unwrap().user_info as *mut c_void)
        .unwrap_or(std::ptr::null_mut())
}

extern "C" fn err_localized_desc(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    let Some(m) = (unsafe { payload_ref::<Mutex<ErrorData>>(obj) }) else {
        return nsstring_from_str("The operation couldn't be completed.");
    };
    let (domain, code, info_ptr) = {
        let g = m.lock().unwrap();
        (g.domain.clone(), g.code, g.user_info as *const c_void)
    };
    if let Some(pairs) = nsdict_to_pairs(info_ptr) {
        for (k, v) in pairs {
            if nsstring_to_string(k).as_deref() == Some("NSLocalizedDescription") {
                if let Some(s) = nsstring_to_string(v) {
                    return nsstring_from_str(&s);
                }
            }
        }
    }
    nsstring_from_str(&format!(
        "The operation couldn't be completed. ({domain} error {code}.)"
    ))
}

// --- NSException ---

#[derive(Default)]
struct ExceptionData {
    name: String,
    reason: String,
    user_info: usize,
}

impl Drop for ExceptionData {
    fn drop(&mut self) {
        if self.user_info != 0 {
            objc_release(self.user_info as *mut c_void);
        }
    }
}

pub(crate) fn nsexception_new(name: &str, reason: &str, user_info: *mut c_void) -> *mut c_void {
    alloc_with_payload(
        *NS_EXCEPTION_CLS.get().unwrap() as *const ObjcClass,
        Mutex::new(ExceptionData {
            name: name.to_owned(),
            reason: reason.to_owned(),
            user_info: if user_info.is_null() { 0 } else { objc_retain(user_info) as usize },
        }),
    )
}

extern "C" fn exc_cls_create(
    cls: *const ObjcClass,
    _sel: *const c_char,
    name: *const c_void,
    reason: *const c_void,
    user_info: *mut c_void,
) -> *mut c_void {
    alloc_with_payload(
        cls,
        Mutex::new(ExceptionData {
            name: nsstring_to_string(name).unwrap_or_default(),
            reason: nsstring_to_string(reason).unwrap_or_default(),
            user_info: if user_info.is_null() { 0 } else { objc_retain(user_info) as usize },
        }),
    )
}

extern "C" fn exc_init(
    obj: *mut c_void,
    _sel: *const c_char,
    name: *const c_void,
    reason: *const c_void,
    user_info: *mut c_void,
) -> *mut c_void {
    if let Some(m) = unsafe { payload_init_if_null::<Mutex<ExceptionData>>(obj) } {
        let mut g = m.lock().unwrap();
        if g.user_info != 0 {
            objc_release(g.user_info as *mut c_void);
        }
        g.name = nsstring_to_string(name).unwrap_or_default();
        g.reason = nsstring_to_string(reason).unwrap_or_default();
        g.user_info = if user_info.is_null() { 0 } else { objc_retain(user_info) as usize };
    }
    obj
}

extern "C-unwind" fn exc_cls_raise_fmt(
    _cls: *const ObjcClass,
    _sel: *const c_char,
    name: *const c_void,
    fmt: *const c_void,
    a0: usize,
    a1: usize,
) {
    let n = nsstring_to_string(name).unwrap_or_else(|| "NSGenericException".into());
    let r = format_nsstring(fmt, &[a0, a1]);
    if std::env::var_os("OBUNTU_MAC_TRACE_CRASH").is_some() {
        eprintln!("[NSException] {n}: {r}");
    }
    let exc = nsexception_new(&n, &r, std::ptr::null_mut());
    objc_exception_throw(exc);
    objc_release(exc);
}

extern "C" fn exc_name(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    let s = unsafe { payload_ref::<Mutex<ExceptionData>>(obj) }
        .map(|m| m.lock().unwrap().name.clone())
        .unwrap_or_default();
    nsstring_from_str(&s)
}

extern "C" fn exc_reason(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    let s = unsafe { payload_ref::<Mutex<ExceptionData>>(obj) }
        .map(|m| m.lock().unwrap().reason.clone())
        .unwrap_or_default();
    nsstring_from_str(&s)
}

extern "C" fn exc_user_info(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    unsafe { payload_ref::<Mutex<ExceptionData>>(obj) }
        .map(|m| m.lock().unwrap().user_info as *mut c_void)
        .unwrap_or(std::ptr::null_mut())
}

extern "C-unwind" fn exc_raise(obj: *mut c_void, _sel: *const c_char) {
    objc_exception_throw(obj);
}

// --- NSAssertionHandler ---

#[derive(Default)]
struct AssertionHandlerData;

extern "C" fn assert_current(_cls: *const ObjcClass, _sel: *const c_char) -> *mut c_void {
    *CURRENT_ASSERTION_HANDLER.get_or_init(|| {
        pin_immortal(alloc_with_payload(
            *NS_ASSERTION_CLS.get().unwrap() as *const ObjcClass,
            AssertionHandlerData,
        )) as usize
    }) as *mut c_void
}

extern "C-unwind" fn assert_fail_method(
    _obj: *mut c_void,
    _sel: *const c_char,
    method_sel: *const c_char,
    _target: *const c_void,
    file: *const c_void,
    line: isize,
) {
    let mname = if method_sel.is_null() {
        "<unknown>".to_owned()
    } else {
        unsafe { CStr::from_ptr(sel_getName(method_sel)).to_string_lossy().into_owned() }
    };
    let fname = nsstring_to_string(file).unwrap_or_else(|| "<unknown>".into());
    let msg = format!("Assertion failure in {mname}, {fname}:{line}");
    let exc = nsexception_new("NSInternalInconsistencyException", &msg, std::ptr::null_mut());
    objc_exception_throw(exc);
    objc_release(exc);
}

extern "C-unwind" fn assert_fail_func(
    _obj: *mut c_void,
    _sel: *const c_char,
    func_name: *const c_void,
    file: *const c_void,
    line: isize,
    desc: *const c_void,
) {
    let func = nsstring_to_string(func_name).unwrap_or_else(|| "<unknown>".into());
    let fname = nsstring_to_string(file).unwrap_or_else(|| "<unknown>".into());
    let extra = nsstring_to_string(desc).unwrap_or_default();
    let msg = if extra.is_empty() {
        format!("Assertion failure in {func}(), {fname}:{line}")
    } else {
        format!("Assertion failure in {func}(), {fname}:{line}: {extra}")
    };
    let exc = nsexception_new("NSInternalInconsistencyException", &msg, std::ptr::null_mut());
    objc_exception_throw(exc);
    objc_release(exc);
}

// --- Gregorian Civil Date Math (Howard Hinnant) ---

fn civil_from_days(days_since_1970: i64) -> (i64, u32, u32) {
    let z = days_since_1970 + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    (y + i64::from(m <= 2), m, d)
}

fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = year - i64::from(month <= 2);
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let m_adj = if month > 2 { month - 3 } else { month + 9 } as u64;
    let doy = (153 * m_adj + 2) / 5 + day as u64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe as i64 - 719_468
}

#[derive(Clone, Copy, Default)]
struct BrokenDownTime {
    year: isize,
    month: isize,
    day: isize,
    hour: isize,
    minute: isize,
    second: isize,
    weekday: isize,
    nanosecond: isize,
}

fn breakdown_unix_secs(unix_secs: f64, tz_offset_secs: i64) -> BrokenDownTime {
    let total_secs = unix_secs.floor() as i64 + tz_offset_secs;
    let frac_ns = ((unix_secs - unix_secs.floor()) * 1_000_000_000.0).round() as isize;
    let days = total_secs.div_euclid(86_400);
    let rem = total_secs.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let hour = rem / 3600;
    let minute = (rem % 3600) / 60;
    let second = rem % 60;
    let weekday = (days + 4).rem_euclid(7) + 1; // 1=Sun .. 7=Sat
    BrokenDownTime {
        year: year as isize,
        month: month as isize,
        day: day as isize,
        hour: hour as isize,
        minute: minute as isize,
        second: second as isize,
        weekday: weekday as isize,
        nanosecond: frac_ns,
    }
}

// --- NSTimeZone ---

struct TimeZoneData {
    name: String,
    abbreviation: String,
    offset_secs: isize,
}

impl Default for TimeZoneData {
    fn default() -> Self {
        Self { name: "UTC".into(), abbreviation: "UTC".into(), offset_secs: 0 }
    }
}

fn format_gmt_offset(secs: isize) -> String {
    if secs == 0 {
        return "GMT".into();
    }
    let sign = if secs >= 0 { '+' } else { '-' };
    let abs = secs.unsigned_abs();
    format!("GMT{sign}{:02}{:02}", abs / 3600, (abs % 3600) / 60)
}

fn parse_tz_abbreviation(abbr: &str) -> Option<(&'static str, isize)> {
    let up = abbr.trim().to_ascii_uppercase();
    match up.as_str() {
        "UTC" => Some(("UTC", 0)),
        "GMT" | "Z" => Some(("GMT", 0)),
        "EST" => Some(("America/New_York", -5 * 3600)),
        "EDT" => Some(("America/New_York", -4 * 3600)),
        "CST" => Some(("America/Chicago", -6 * 3600)),
        "CDT" => Some(("America/Chicago", -5 * 3600)),
        "MST" => Some(("America/Denver", -7 * 3600)),
        "MDT" => Some(("America/Denver", -6 * 3600)),
        "PST" => Some(("America/Los_Angeles", -8 * 3600)),
        "PDT" => Some(("America/Los_Angeles", -7 * 3600)),
        "BST" => Some(("Europe/London", 3600)),
        "CET" => Some(("Europe/Paris", 3600)),
        "CEST" => Some(("Europe/Paris", 2 * 3600)),
        "EET" => Some(("Europe/Athens", 2 * 3600)),
        "EEST" => Some(("Europe/Athens", 3 * 3600)),
        "IST" => Some(("Asia/Kolkata", 5 * 3600 + 1800)),
        "JST" => Some(("Asia/Tokyo", 9 * 3600)),
        "KST" => Some(("Asia/Seoul", 9 * 3600)),
        "AEST" => Some(("Australia/Sydney", 10 * 3600)),
        "AEDT" => Some(("Australia/Sydney", 11 * 3600)),
        _ => {
            let rest = up.strip_prefix("GMT").or_else(|| up.strip_prefix("UTC"))?;
            let (sign, digits) = if let Some(r) = rest.strip_prefix('+') {
                (1isize, r)
            } else if let Some(r) = rest.strip_prefix('-') {
                (-1isize, r)
            } else {
                return None;
            };
            let clean: String = digits.chars().filter(|c| *c != ':').collect();
            let (h, m) = match clean.len() {
                1 | 2 => (clean.parse::<isize>().ok()?, 0),
                4 => (clean[..2].parse::<isize>().ok()?, clean[2..4].parse::<isize>().ok()?),
                _ => return None,
            };
            Some(("GMT", sign * (h * 3600 + m * 60)))
        }
    }
}

fn timezone_offset_secs(tz_obj: *const c_void) -> i64 {
    let tz_cls = NS_TIMEZONE_CLS.get().copied().unwrap_or(0) as *const ObjcClass;
    if tz_cls.is_null() || !objc_opt_isKindOfClass(tz_obj, tz_cls) {
        return 0;
    }
    unsafe { payload_ref::<TimeZoneData>(tz_obj) }
        .map(|tz| tz.offset_secs as i64)
        .unwrap_or(0)
}

extern "C" fn tz_system(_cls: *const ObjcClass, _sel: *const c_char) -> *mut c_void {
    *SYSTEM_TIMEZONE.get_or_init(|| {
        pin_immortal(alloc_with_payload(
            *NS_TIMEZONE_CLS.get().unwrap() as *const ObjcClass,
            TimeZoneData { name: "UTC".into(), abbreviation: "UTC".into(), offset_secs: 0 },
        )) as usize
    }) as *mut c_void
}

extern "C" fn tz_with_name(cls: *const ObjcClass, _sel: *const c_char, name: *const c_void) -> *mut c_void {
    let n = nsstring_to_string(name).unwrap_or_else(|| "UTC".into());
    let (abbr, offset_secs) = if let Some((_, off)) = parse_tz_abbreviation(&n) {
        (n.to_ascii_uppercase(), off)
    } else {
        ("UTC".into(), 0)
    };
    alloc_with_payload(cls, TimeZoneData { name: n, abbreviation: abbr, offset_secs })
}

extern "C" fn tz_with_abbr(cls: *const ObjcClass, _sel: *const c_char, abbr: *const c_void) -> *mut c_void {
    let Some(raw) = nsstring_to_string(abbr) else { return std::ptr::null_mut() };
    let Some((name, offset_secs)) = parse_tz_abbreviation(&raw) else {
        return std::ptr::null_mut();
    };
    alloc_with_payload(cls, TimeZoneData {
        name: name.to_owned(),
        abbreviation: raw.trim().to_ascii_uppercase(),
        offset_secs,
    })
}

extern "C" fn tz_for_secs(cls: *const ObjcClass, _sel: *const c_char, secs: isize) -> *mut c_void {
    let name = format_gmt_offset(secs);
    alloc_with_payload(cls, TimeZoneData { abbreviation: name.clone(), name, offset_secs: secs })
}

extern "C" fn tz_name(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    let n = unsafe { payload_ref::<TimeZoneData>(obj) }
        .map(|t| t.name.clone())
        .unwrap_or_else(|| "UTC".into());
    nsstring_from_str(&n)
}

extern "C" fn tz_abbreviation(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    let a = unsafe { payload_ref::<TimeZoneData>(obj) }
        .map(|t| t.abbreviation.clone())
        .unwrap_or_else(|| "UTC".into());
    nsstring_from_str(&a)
}

extern "C" fn tz_secs_from_gmt(obj: *const c_void, _sel: *const c_char) -> isize {
    unsafe { payload_ref::<TimeZoneData>(obj) }.map(|t| t.offset_secs).unwrap_or(0)
}

// --- NSDateComponents ---

extern "C" fn dc_year(obj: *const c_void, _sel: *const c_char) -> isize {
    unsafe { payload_ref::<Mutex<BrokenDownTime>>(obj) }.map(|m| m.lock().unwrap().year).unwrap_or(0)
}
extern "C" fn dc_month(obj: *const c_void, _sel: *const c_char) -> isize {
    unsafe { payload_ref::<Mutex<BrokenDownTime>>(obj) }.map(|m| m.lock().unwrap().month).unwrap_or(0)
}
extern "C" fn dc_day(obj: *const c_void, _sel: *const c_char) -> isize {
    unsafe { payload_ref::<Mutex<BrokenDownTime>>(obj) }.map(|m| m.lock().unwrap().day).unwrap_or(0)
}
extern "C" fn dc_hour(obj: *const c_void, _sel: *const c_char) -> isize {
    unsafe { payload_ref::<Mutex<BrokenDownTime>>(obj) }.map(|m| m.lock().unwrap().hour).unwrap_or(0)
}
extern "C" fn dc_minute(obj: *const c_void, _sel: *const c_char) -> isize {
    unsafe { payload_ref::<Mutex<BrokenDownTime>>(obj) }.map(|m| m.lock().unwrap().minute).unwrap_or(0)
}
extern "C" fn dc_second(obj: *const c_void, _sel: *const c_char) -> isize {
    unsafe { payload_ref::<Mutex<BrokenDownTime>>(obj) }.map(|m| m.lock().unwrap().second).unwrap_or(0)
}
extern "C" fn dc_weekday(obj: *const c_void, _sel: *const c_char) -> isize {
    unsafe { payload_ref::<Mutex<BrokenDownTime>>(obj) }.map(|m| m.lock().unwrap().weekday).unwrap_or(0)
}
extern "C" fn dc_nanosecond(obj: *const c_void, _sel: *const c_char) -> isize {
    unsafe { payload_ref::<Mutex<BrokenDownTime>>(obj) }.map(|m| m.lock().unwrap().nanosecond).unwrap_or(0)
}
extern "C" fn dc_set_year(obj: *mut c_void, _sel: *const c_char, v: isize) {
    if let Some(m) = unsafe { payload_init_if_null::<Mutex<BrokenDownTime>>(obj) } { m.lock().unwrap().year = v; }
}
extern "C" fn dc_set_month(obj: *mut c_void, _sel: *const c_char, v: isize) {
    if let Some(m) = unsafe { payload_init_if_null::<Mutex<BrokenDownTime>>(obj) } { m.lock().unwrap().month = v; }
}
extern "C" fn dc_set_day(obj: *mut c_void, _sel: *const c_char, v: isize) {
    if let Some(m) = unsafe { payload_init_if_null::<Mutex<BrokenDownTime>>(obj) } { m.lock().unwrap().day = v; }
}
extern "C" fn dc_set_hour(obj: *mut c_void, _sel: *const c_char, v: isize) {
    if let Some(m) = unsafe { payload_init_if_null::<Mutex<BrokenDownTime>>(obj) } { m.lock().unwrap().hour = v; }
}
extern "C" fn dc_set_minute(obj: *mut c_void, _sel: *const c_char, v: isize) {
    if let Some(m) = unsafe { payload_init_if_null::<Mutex<BrokenDownTime>>(obj) } { m.lock().unwrap().minute = v; }
}
extern "C" fn dc_set_second(obj: *mut c_void, _sel: *const c_char, v: isize) {
    if let Some(m) = unsafe { payload_init_if_null::<Mutex<BrokenDownTime>>(obj) } { m.lock().unwrap().second = v; }
}

// --- NSCalendar ---

struct CalendarData {
    identifier: String,
    time_zone: usize,
}

impl Default for CalendarData {
    fn default() -> Self {
        Self { identifier: "gregorian".into(), time_zone: 0 }
    }
}

impl Drop for CalendarData {
    fn drop(&mut self) {
        if self.time_zone != 0 {
            objc_release(self.time_zone as *mut c_void);
        }
    }
}

extern "C" fn cal_current(_cls: *const ObjcClass, _sel: *const c_char) -> *mut c_void {
    *CURRENT_CALENDAR.get_or_init(|| {
        let tz = tz_system(std::ptr::null(), std::ptr::null());
        pin_immortal(alloc_with_payload(
            *NS_CALENDAR_CLS.get().unwrap() as *const ObjcClass,
            Mutex::new(CalendarData {
                identifier: "gregorian".into(),
                time_zone: objc_retain(tz) as usize,
            }),
        )) as usize
    }) as *mut c_void
}

extern "C" fn cal_with_id(cls: *const ObjcClass, _sel: *const c_char, ident: *const c_void) -> *mut c_void {
    let id = nsstring_to_string(ident).unwrap_or_else(|| "gregorian".into());
    let tz = tz_system(std::ptr::null(), std::ptr::null());
    alloc_with_payload(
        cls,
        Mutex::new(CalendarData { identifier: id, time_zone: objc_retain(tz) as usize }),
    )
}

extern "C" fn cal_init_with_id(obj: *mut c_void, _sel: *const c_char, ident: *const c_void) -> *mut c_void {
    if let Some(m) = unsafe { payload_init_if_null::<Mutex<CalendarData>>(obj) } {
        let mut g = m.lock().unwrap();
        g.identifier = nsstring_to_string(ident).unwrap_or_else(|| "gregorian".into());
        if g.time_zone == 0 {
            g.time_zone = objc_retain(tz_system(std::ptr::null(), std::ptr::null())) as usize;
        }
    }
    obj
}

extern "C" fn cal_identifier(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    let id = unsafe { payload_ref::<Mutex<CalendarData>>(obj) }
        .map(|m| m.lock().unwrap().identifier.clone())
        .unwrap_or_else(|| "gregorian".into());
    nsstring_from_str(&id)
}

extern "C" fn cal_timezone(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    let tz = unsafe { payload_ref::<Mutex<CalendarData>>(obj) }
        .map(|m| m.lock().unwrap().time_zone as *mut c_void)
        .unwrap_or(std::ptr::null_mut());
    if tz.is_null() { tz_system(std::ptr::null(), std::ptr::null()) } else { tz }
}

extern "C" fn cal_set_timezone(obj: *mut c_void, _sel: *const c_char, tz: *mut c_void) {
    if let Some(m) = unsafe { payload_init_if_null::<Mutex<CalendarData>>(obj) } {
        let mut g = m.lock().unwrap();
        if g.time_zone != 0 {
            objc_release(g.time_zone as *mut c_void);
        }
        g.time_zone = if tz.is_null() { 0 } else { objc_retain(tz) as usize };
    }
}

extern "C" fn cal_components_from_date(
    obj: *const c_void,
    _sel: *const c_char,
    _unit_flags: usize,
    date: *const c_void,
) -> *mut c_void {
    let unix_secs = nsdate_to_unix_secs(date).unwrap_or(0.0);
    let tz = cal_timezone(obj, std::ptr::null());
    let bd = breakdown_unix_secs(unix_secs, timezone_offset_secs(tz));
    alloc_with_payload(*NS_DATECOMP_CLS.get().unwrap() as *const ObjcClass, Mutex::new(bd))
}

// --- NSCharacterSet ---

#[derive(Clone)]
enum CharSetKind {
    Whitespace,
    WhitespaceAndNewline,
    Alphanumeric,
    DecimalDigit,
    UrlQueryAllowed,
    UrlPathAllowed,
    Custom(Vec<char>),
}

#[derive(Clone)]
struct CharSetData {
    kind: CharSetKind,
    inverted: bool,
}

impl Default for CharSetData {
    fn default() -> Self {
        Self { kind: CharSetKind::Custom(Vec::new()), inverted: false }
    }
}

impl CharSetData {
    fn contains(&self, ch: char) -> bool {
        let raw = match &self.kind {
            CharSetKind::Whitespace => matches!(ch, ' ' | '\t'),
            CharSetKind::WhitespaceAndNewline => {
                matches!(ch, ' ' | '\t' | '\n' | '\r' | '\u{000B}' | '\u{000C}' | '\u{0085}')
            }
            CharSetKind::Alphanumeric => ch.is_alphanumeric(),
            CharSetKind::DecimalDigit => ch.is_ascii_digit(),
            CharSetKind::UrlQueryAllowed => {
                ch.is_ascii_alphanumeric()
                    || matches!(
                        ch,
                        '-' | '.' | '_' | '~' | '!' | '$' | '&' | '\'' | '(' | ')' | '*' | '+'
                            | ',' | ';' | '=' | ':' | '@' | '/' | '?'
                    )
            }
            CharSetKind::UrlPathAllowed => {
                ch.is_ascii_alphanumeric()
                    || matches!(
                        ch,
                        '-' | '.' | '_' | '~' | '!' | '$' | '&' | '\'' | '(' | ')' | '*' | '+'
                            | ',' | '=' | ':' | '@' | '/'
                    )
            }
            CharSetKind::Custom(chars) => chars.contains(&ch),
        };
        if self.inverted { !raw } else { raw }
    }
}

fn alloc_charset(kind: CharSetKind) -> *mut c_void {
    alloc_with_payload(
        *NS_CHARSET_CLS.get().unwrap() as *const ObjcClass,
        CharSetData { kind, inverted: false },
    )
}

extern "C" fn cs_whitespace(_cls: *const ObjcClass, _sel: *const c_char) -> *mut c_void {
    alloc_charset(CharSetKind::Whitespace)
}
extern "C" fn cs_ws_nl(_cls: *const ObjcClass, _sel: *const c_char) -> *mut c_void {
    alloc_charset(CharSetKind::WhitespaceAndNewline)
}
extern "C" fn cs_alnum(_cls: *const ObjcClass, _sel: *const c_char) -> *mut c_void {
    alloc_charset(CharSetKind::Alphanumeric)
}
extern "C" fn cs_digit(_cls: *const ObjcClass, _sel: *const c_char) -> *mut c_void {
    alloc_charset(CharSetKind::DecimalDigit)
}
extern "C" fn cs_url_query(_cls: *const ObjcClass, _sel: *const c_char) -> *mut c_void {
    alloc_charset(CharSetKind::UrlQueryAllowed)
}
extern "C" fn cs_url_path(_cls: *const ObjcClass, _sel: *const c_char) -> *mut c_void {
    alloc_charset(CharSetKind::UrlPathAllowed)
}
extern "C" fn cs_with_string(_cls: *const ObjcClass, _sel: *const c_char, s: *const c_void) -> *mut c_void {
    let chars: Vec<char> = nsstring_to_string(s).unwrap_or_default().chars().collect();
    alloc_charset(CharSetKind::Custom(chars))
}
extern "C" fn cs_inverted(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    let mut data = unsafe { payload_ref::<CharSetData>(obj) }.cloned().unwrap_or_default();
    data.inverted = !data.inverted;
    alloc_with_payload(*NS_CHARSET_CLS.get().unwrap() as *const ObjcClass, data)
}
pub(crate) fn charset_contains(obj: *const c_void, ch: char) -> bool {
    let cs_cls = NS_CHARSET_CLS.get().copied().unwrap_or(0) as *const ObjcClass;
    if cs_cls.is_null() || !objc_opt_isKindOfClass(obj, cs_cls) {
        return false;
    }
    unsafe { payload_ref::<CharSetData>(obj) }.is_some_and(|cs| cs.contains(ch))
}

extern "C" fn cs_char_is_member(obj: *const c_void, _sel: *const c_char, code_unit: u32) -> bool {
    char::from_u32(code_unit).is_some_and(|ch| charset_contains(obj, ch))
}

// --- NSDateFormatter ---

struct DateFormatterData {
    format: String,
    has_custom_format: bool,
    date_style: usize,
    time_style: usize,
    locale: usize,
    time_zone: usize,
}

impl Default for DateFormatterData {
    fn default() -> Self {
        Self {
            format: "yyyy-MM-dd HH:mm:ss".into(),
            has_custom_format: false,
            date_style: 0,
            time_style: 0,
            locale: 0,
            time_zone: 0,
        }
    }
}

impl Drop for DateFormatterData {
    fn drop(&mut self) {
        if self.locale != 0 { objc_release(self.locale as *mut c_void); }
        if self.time_zone != 0 { objc_release(self.time_zone as *mut c_void); }
    }
}

fn format_date_with_pattern(bd: BrokenDownTime, offset_secs: i64, pattern: &str) -> String {
    let mut out = String::new();
    let bytes = pattern.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\'' {
            i += 1;
            if i < bytes.len() && bytes[i] == b'\'' {
                out.push('\'');
                i += 1;
                continue;
            }
            while i < bytes.len() && bytes[i] != b'\'' {
                out.push(bytes[i] as char);
                i += 1;
            }
            if i < bytes.len() { i += 1; }
            continue;
        }
        let b = bytes[i];
        let start = i;
        while i < bytes.len() && bytes[i] == b {
            i += 1;
        }
        let len = i - start;
        match b {
            b'y' => {
                if len == 2 {
                    out.push_str(&format!("{:02}", bd.year.rem_euclid(100)));
                } else {
                    out.push_str(&format!("{:04}", bd.year));
                }
            }
            b'M' => {
                if len >= 2 {
                    out.push_str(&format!("{:02}", bd.month));
                } else {
                    out.push_str(&bd.month.to_string());
                }
            }
            b'd' => {
                if len >= 2 {
                    out.push_str(&format!("{:02}", bd.day));
                } else {
                    out.push_str(&bd.day.to_string());
                }
            }
            b'H' => {
                if len >= 2 {
                    out.push_str(&format!("{:02}", bd.hour));
                } else {
                    out.push_str(&bd.hour.to_string());
                }
            }
            b'h' => {
                let h12 = match bd.hour % 12 { 0 => 12, v => v };
                if len >= 2 {
                    out.push_str(&format!("{h12:02}"));
                } else {
                    out.push_str(&h12.to_string());
                }
            }
            b'm' => {
                if len >= 2 {
                    out.push_str(&format!("{:02}", bd.minute));
                } else {
                    out.push_str(&bd.minute.to_string());
                }
            }
            b's' => {
                if len >= 2 {
                    out.push_str(&format!("{:02}", bd.second));
                } else {
                    out.push_str(&bd.second.to_string());
                }
            }
            b'S' => {
                let ms = (bd.nanosecond / 1_000_000).clamp(0, 999);
                out.push_str(&format!("{ms:03}"));
            }
            b'a' => out.push_str(if bd.hour < 12 { "AM" } else { "PM" }),
            b'Z' | b'X' => {
                if offset_secs == 0 && b == b'X' {
                    out.push('Z');
                } else {
                    let sign = if offset_secs >= 0 { '+' } else { '-' };
                    let abs = offset_secs.unsigned_abs();
                    if len >= 3 && b == b'X' {
                        out.push_str(&format!("{sign}{:02}:{:02}", abs / 3600, (abs % 3600) / 60));
                    } else {
                        out.push_str(&format!("{sign}{:02}{:02}", abs / 3600, (abs % 3600) / 60));
                    }
                }
            }
            _ => {
                for _ in 0..len {
                    out.push(b as char);
                }
            }
        }
    }
    out
}

fn parse_date_string(input: &str, tz_offset_secs: i64) -> Option<f64> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }
    // Extract numeric groups (handles yyyy-MM-dd, yyyy/MM/dd, ISO8601 yyyy-MM-ddTHH:mm:ssZ, etc.)
    let mut nums: Vec<i64> = Vec::new();
    let mut cur: Option<i64> = None;
    let mut in_tz_sign: Option<i64> = None;
    let bytes = trimmed.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_digit() {
            let d = (b - b'0') as i64;
            cur = Some(cur.unwrap_or(0) * 10 + d);
        } else {
            if let Some(n) = cur.take() {
                nums.push(n);
            }
            if nums.len() >= 6 && (b == b'+' || b == b'-') {
                in_tz_sign = Some(if b == b'+' { 1 } else { -1 });
            } else if nums.len() >= 6 && (b == b'Z' || b == b'z') {
                in_tz_sign = Some(0);
            }
        }
        i += 1;
    }
    if let Some(n) = cur.take() {
        nums.push(n);
    }
    if nums.len() < 3 {
        return None;
    }
    let year = nums[0];
    let month = u32::try_from(nums[1]).ok()?;
    let day = u32::try_from(nums[2]).ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let hour = nums.get(3).copied().unwrap_or(0);
    let minute = nums.get(4).copied().unwrap_or(0);
    let second = nums.get(5).copied().unwrap_or(0);
    let days = days_from_civil(year, month, day);
    let eff_offset = match in_tz_sign {
        Some(0) => 0,
        Some(sign) => {
            let tz_h = nums.get(6).copied().unwrap_or(0);
            let tz_m = nums.get(7).copied().unwrap_or(0);
            if tz_h >= 100 && nums.len() == 7 {
                sign * ((tz_h / 100) * 3600 + (tz_h % 100) * 60)
            } else {
                sign * (tz_h * 3600 + tz_m * 60)
            }
        }
        None => tz_offset_secs,
    };
    let unix_secs = days * 86_400 + hour * 3600 + minute * 60 + second - eff_offset;
    Some(unix_secs as f64)
}

fn style_date_pattern(date_style: usize, time_style: usize) -> &'static str {
    match (date_style, time_style) {
        (0, 0) => "",
        (1, 0) => "MM/dd/yy",
        (_, 0) => "yyyy-MM-dd",
        (0, 1) => "HH:mm",
        (0, _) => "HH:mm:ss",
        (1, 1) => "MM/dd/yy HH:mm",
        _ => "yyyy-MM-dd HH:mm:ss",
    }
}

extern "C" fn df_init(obj: *mut c_void, _sel: *const c_char) -> *mut c_void {
    let _ = unsafe { payload_init_if_null::<Mutex<DateFormatterData>>(obj) };
    obj
}
extern "C" fn df_set_format(obj: *mut c_void, _sel: *const c_char, fmt: *const c_void) {
    if let Some(m) = unsafe { payload_init_if_null::<Mutex<DateFormatterData>>(obj) } {
        let mut g = m.lock().unwrap();
        g.format = nsstring_to_string(fmt).unwrap_or_default();
        g.has_custom_format = !g.format.is_empty();
    }
}
extern "C" fn df_get_format(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    let s = unsafe { payload_ref::<Mutex<DateFormatterData>>(obj) }
        .map(|m| {
            let g = m.lock().unwrap();
            if g.has_custom_format || (g.date_style == 0 && g.time_style == 0) {
                g.format.clone()
            } else {
                style_date_pattern(g.date_style, g.time_style).to_owned()
            }
        })
        .unwrap_or_else(|| "yyyy-MM-dd HH:mm:ss".into());
    nsstring_from_str(&s)
}
extern "C" fn df_set_date_style(obj: *mut c_void, _sel: *const c_char, style: usize) {
    if let Some(m) = unsafe { payload_init_if_null::<Mutex<DateFormatterData>>(obj) } {
        m.lock().unwrap().date_style = style;
    }
}
extern "C" fn df_date_style(obj: *const c_void, _sel: *const c_char) -> usize {
    unsafe { payload_ref::<Mutex<DateFormatterData>>(obj) }
        .map(|m| m.lock().unwrap().date_style)
        .unwrap_or(0)
}
extern "C" fn df_set_time_style(obj: *mut c_void, _sel: *const c_char, style: usize) {
    if let Some(m) = unsafe { payload_init_if_null::<Mutex<DateFormatterData>>(obj) } {
        m.lock().unwrap().time_style = style;
    }
}
extern "C" fn df_time_style(obj: *const c_void, _sel: *const c_char) -> usize {
    unsafe { payload_ref::<Mutex<DateFormatterData>>(obj) }
        .map(|m| m.lock().unwrap().time_style)
        .unwrap_or(0)
}
extern "C" fn df_set_locale(obj: *mut c_void, _sel: *const c_char, loc: *mut c_void) {
    if let Some(m) = unsafe { payload_init_if_null::<Mutex<DateFormatterData>>(obj) } {
        let mut g = m.lock().unwrap();
        if g.locale != 0 { objc_release(g.locale as *mut c_void); }
        g.locale = if loc.is_null() { 0 } else { objc_retain(loc) as usize };
    }
}
extern "C" fn df_get_locale(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    unsafe { payload_ref::<Mutex<DateFormatterData>>(obj) }
        .map(|m| m.lock().unwrap().locale as *mut c_void)
        .unwrap_or(std::ptr::null_mut())
}
extern "C" fn df_set_tz(obj: *mut c_void, _sel: *const c_char, tz: *mut c_void) {
    if let Some(m) = unsafe { payload_init_if_null::<Mutex<DateFormatterData>>(obj) } {
        let mut g = m.lock().unwrap();
        if g.time_zone != 0 { objc_release(g.time_zone as *mut c_void); }
        g.time_zone = if tz.is_null() { 0 } else { objc_retain(tz) as usize };
    }
}
extern "C" fn df_get_tz(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    let tz = unsafe { payload_ref::<Mutex<DateFormatterData>>(obj) }
        .map(|m| m.lock().unwrap().time_zone as *mut c_void)
        .unwrap_or(std::ptr::null_mut());
    if tz.is_null() { tz_system(std::ptr::null(), std::ptr::null()) } else { tz }
}
extern "C" fn df_string_from_date(obj: *const c_void, _sel: *const c_char, date: *const c_void) -> *mut c_void {
    let Some(unix_secs) = nsdate_to_unix_secs(date) else { return std::ptr::null_mut() };
    let (fmt, has_custom, ds, ts, tz_ptr) = unsafe { payload_ref::<Mutex<DateFormatterData>>(obj) }
        .map(|m| {
            let g = m.lock().unwrap();
            (g.format.clone(), g.has_custom_format, g.date_style, g.time_style, g.time_zone as *const c_void)
        })
        .unwrap_or_else(|| ("yyyy-MM-dd HH:mm:ss".into(), false, 0, 0, std::ptr::null()));
    let offset = timezone_offset_secs(tz_ptr);
    let bd = breakdown_unix_secs(unix_secs, offset);
    let pattern = if has_custom {
        fmt.as_str()
    } else if ds != 0 || ts != 0 {
        style_date_pattern(ds, ts)
    } else if !fmt.is_empty() {
        fmt.as_str()
    } else {
        "yyyy-MM-dd HH:mm:ss"
    };
    nsstring_from_str(&format_date_with_pattern(bd, offset, pattern))
}
extern "C" fn df_date_from_string(obj: *const c_void, _sel: *const c_char, s: *const c_void) -> *mut c_void {
    let Some(text) = nsstring_to_string(s) else { return std::ptr::null_mut() };
    let tz_ptr = unsafe { payload_ref::<Mutex<DateFormatterData>>(obj) }
        .map(|m| m.lock().unwrap().time_zone as *const c_void)
        .unwrap_or(std::ptr::null());
    let offset = timezone_offset_secs(tz_ptr);
    match parse_date_string(&text, offset) {
        Some(secs) => nsdate_from_unix_secs(secs),
        None => std::ptr::null_mut(),
    }
}

// --- NSMethodSignature & NSInvocation ---

struct MethodSigData {
    arg_types: Vec<CString>,
    ret_type: CString,
}

fn parse_objc_type_encodings(types: &str) -> (CString, Vec<CString>) {
    let mut parts: Vec<String> = Vec::new();
    let bytes = types.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let start = i;
        match bytes[i] {
            b'^' => {
                i += 1;
                if i < bytes.len() { i += 1; }
            }
            b'{' | b'[' | b'(' => {
                let open = bytes[i];
                let close = match open { b'{' => b'}', b'[' => b']', _ => b')' };
                let mut depth = 1usize;
                i += 1;
                while i < bytes.len() && depth > 0 {
                    if bytes[i] == open { depth += 1; }
                    else if bytes[i] == close { depth -= 1; }
                    i += 1;
                }
            }
            _ => i += 1,
        }
        parts.push(types[start..i].to_owned());
    }
    let ret = parts.first().cloned().unwrap_or_else(|| "v".into());
    let args: Vec<CString> = parts
        .into_iter()
        .skip(1)
        .map(|p| CString::new(p).unwrap_or_else(|_| CString::new("@").unwrap()))
        .collect();
    let ret_c = CString::new(ret).unwrap_or_else(|_| CString::new("v").unwrap());
    (ret_c, args)
}

extern "C" fn sig_with_types(cls: *const ObjcClass, _sel: *const c_char, types: *const c_char) -> *mut c_void {
    let raw = if types.is_null() {
        "v@:".to_owned()
    } else {
        unsafe { CStr::from_ptr(types).to_string_lossy().into_owned() }
    };
    let (ret_type, arg_types) = parse_objc_type_encodings(&raw);
    alloc_with_payload(cls, MethodSigData { arg_types, ret_type })
}
extern "C" fn sig_num_args(obj: *const c_void, _sel: *const c_char) -> usize {
    unsafe { payload_ref::<MethodSigData>(obj) }.map(|s| s.arg_types.len()).unwrap_or(2)
}
extern "C" fn sig_ret_len(obj: *const c_void, _sel: *const c_char) -> usize {
    unsafe { payload_ref::<MethodSigData>(obj) }
        .map(|s| if s.ret_type.as_bytes() == b"v" { 0 } else { std::mem::size_of::<usize>() })
        .unwrap_or(0)
}
extern "C" fn sig_ret_type(obj: *const c_void, _sel: *const c_char) -> *const c_char {
    unsafe { payload_ref::<MethodSigData>(obj) }
        .map(|s| s.ret_type.as_ptr())
        .unwrap_or(b"v\0".as_ptr() as *const c_char)
}
extern "C" fn sig_arg_type(obj: *const c_void, _sel: *const c_char, idx: usize) -> *const c_char {
    unsafe { payload_ref::<MethodSigData>(obj) }
        .and_then(|s| s.arg_types.get(idx))
        .map(|c| c.as_ptr())
        .unwrap_or(b"@\0".as_ptr() as *const c_char)
}

#[derive(Default)]
struct InvocationData {
    signature: usize,
    target: usize,
    selector: usize,
    args: [usize; 6],
    ret_val: usize,
    retained: bool,
}

impl Drop for InvocationData {
    fn drop(&mut self) {
        if self.signature != 0 {
            objc_release(self.signature as *mut c_void);
        }
    }
}

extern "C" fn inv_with_sig(cls: *const ObjcClass, _sel: *const c_char, sig: *mut c_void) -> *mut c_void {
    alloc_with_payload(
        cls,
        Mutex::new(InvocationData {
            signature: if sig.is_null() { 0 } else { objc_retain(sig) as usize },
            ..InvocationData::default()
        }),
    )
}
extern "C" fn inv_sig(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    unsafe { payload_ref::<Mutex<InvocationData>>(obj) }
        .map(|m| m.lock().unwrap().signature as *mut c_void)
        .unwrap_or(std::ptr::null_mut())
}
extern "C" fn inv_get_sel(obj: *const c_void, _sel: *const c_char) -> *const c_char {
    unsafe { payload_ref::<Mutex<InvocationData>>(obj) }
        .map(|m| m.lock().unwrap().selector as *const c_char)
        .unwrap_or(std::ptr::null())
}
extern "C" fn inv_set_sel(obj: *mut c_void, _sel: *const c_char, new_sel: *const c_char) {
    if let Some(m) = unsafe { payload_init_if_null::<Mutex<InvocationData>>(obj) } {
        let mut g = m.lock().unwrap();
        g.selector = new_sel as usize;
        g.args[1] = new_sel as usize;
    }
}
extern "C" fn inv_get_target(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    unsafe { payload_ref::<Mutex<InvocationData>>(obj) }
        .map(|m| m.lock().unwrap().target as *mut c_void)
        .unwrap_or(std::ptr::null_mut())
}
extern "C" fn inv_set_target(obj: *mut c_void, _sel: *const c_char, target: *mut c_void) {
    if let Some(m) = unsafe { payload_init_if_null::<Mutex<InvocationData>>(obj) } {
        let mut g = m.lock().unwrap();
        g.target = target as usize;
        g.args[0] = target as usize;
    }
}
extern "C" fn inv_set_arg(obj: *mut c_void, _sel: *const c_char, arg_loc: *const c_void, idx: usize) {
    if arg_loc.is_null() || idx >= 6 { return; }
    let val = unsafe { *(arg_loc as *const usize) };
    if let Some(m) = unsafe { payload_init_if_null::<Mutex<InvocationData>>(obj) } {
        let mut g = m.lock().unwrap();
        g.args[idx] = val;
        if idx == 0 { g.target = val; }
        else if idx == 1 { g.selector = val; }
    }
}
extern "C" fn inv_get_arg(obj: *const c_void, _sel: *const c_char, arg_loc: *mut c_void, idx: usize) {
    if arg_loc.is_null() || idx >= 6 { return; }
    if let Some(m) = unsafe { payload_ref::<Mutex<InvocationData>>(obj) } {
        let val = m.lock().unwrap().args[idx];
        unsafe { *(arg_loc as *mut usize) = val; }
    }
}
extern "C" fn inv_get_ret(obj: *const c_void, _sel: *const c_char, ret_loc: *mut c_void) {
    if ret_loc.is_null() { return; }
    if let Some(m) = unsafe { payload_ref::<Mutex<InvocationData>>(obj) } {
        let val = m.lock().unwrap().ret_val;
        unsafe { *(ret_loc as *mut usize) = val; }
    }
}
extern "C" fn inv_set_ret(obj: *mut c_void, _sel: *const c_char, ret_loc: *const c_void) {
    if ret_loc.is_null() { return; }
    let val = unsafe { *(ret_loc as *const usize) };
    if let Some(m) = unsafe { payload_init_if_null::<Mutex<InvocationData>>(obj) } {
        m.lock().unwrap().ret_val = val;
    }
}
extern "C" fn inv_retain_args(obj: *mut c_void, _sel: *const c_char) {
    if let Some(m) = unsafe { payload_init_if_null::<Mutex<InvocationData>>(obj) } {
        m.lock().unwrap().retained = true;
    }
}
extern "C" fn inv_args_retained(obj: *const c_void, _sel: *const c_char) -> bool {
    unsafe { payload_ref::<Mutex<InvocationData>>(obj) }.is_some_and(|m| m.lock().unwrap().retained)
}
extern "C" fn inv_invoke(obj: *mut c_void, _sel: *const c_char) {
    let Some(m) = (unsafe { payload_ref::<Mutex<InvocationData>>(obj) }) else { return };
    let (target, sel, a0, a1, a2, a3) = {
        let g = m.lock().unwrap();
        (g.target, g.selector, g.args[2], g.args[3], g.args[4], g.args[5])
    };
    if target != 0 && sel != 0 {
        let ret = objc_msgSend(target as *mut c_void, sel as *const c_char, a0, a1, a2, a3);
        m.lock().unwrap().ret_val = ret as usize;
    }
}
extern "C" fn inv_invoke_with_target(obj: *mut c_void, sel: *const c_char, target: *mut c_void) {
    inv_set_target(obj, sel, target);
    inv_invoke(obj, sel);
}

// --- NSAppleEventManager ---

#[derive(Default)]
struct AppleEventManagerData {
    handlers: Mutex<HashMap<(u32, u32), (usize, usize)>>,
}

extern "C" fn aem_shared(_cls: *const ObjcClass, _sel: *const c_char) -> *mut c_void {
    *SHARED_APPLE_EVENT_MGR.get_or_init(|| {
        pin_immortal(alloc_with_payload(
            *NS_APPLEEVENT_CLS.get().unwrap() as *const ObjcClass,
            AppleEventManagerData::default(),
        )) as usize
    }) as *mut c_void
}

extern "C" fn aem_set_handler(
    obj: *mut c_void,
    _sel: *const c_char,
    handler: *mut c_void,
    handle_sel: *const c_char,
    event_class: u32,
    event_id: u32,
) {
    if let Some(m) = unsafe { payload_ref::<AppleEventManagerData>(obj) } {
        m.handlers
            .lock()
            .unwrap()
            .insert((event_class, event_id), (handler as usize, handle_sel as usize));
    }
}

extern "C" fn aem_remove_handler(
    obj: *mut c_void,
    _sel: *const c_char,
    event_class: u32,
    event_id: u32,
) {
    if let Some(m) = unsafe { payload_ref::<AppleEventManagerData>(obj) } {
        m.handlers.lock().unwrap().remove(&(event_class, event_id));
    }
}

pub fn register_extra_classes() {
    let err = define_class::<Mutex<ErrorData>>("NSError", std::ptr::null());
    add_class_method(err, "errorWithDomain:code:userInfo:", err_cls_create as *const c_void);
    add_method(err, "initWithDomain:code:userInfo:", err_init as *const c_void);
    add_method(err, "domain", err_domain as *const c_void);
    add_method(err, "code", err_code as *const c_void);
    add_method(err, "userInfo", err_user_info as *const c_void);
    add_method(err, "localizedDescription", err_localized_desc as *const c_void);
    add_method(err, "description", err_localized_desc as *const c_void);
    let _ = NS_ERROR_CLS.set(err as usize);

    let exc = define_class::<Mutex<ExceptionData>>("NSException", std::ptr::null());
    add_class_method(exc, "exceptionWithName:reason:userInfo:", exc_cls_create as *const c_void);
    add_class_method(exc, "raise:format:", exc_cls_raise_fmt as *const c_void);
    add_method(exc, "initWithName:reason:userInfo:", exc_init as *const c_void);
    add_method(exc, "name", exc_name as *const c_void);
    add_method(exc, "reason", exc_reason as *const c_void);
    add_method(exc, "userInfo", exc_user_info as *const c_void);
    add_method(exc, "raise", exc_raise as *const c_void);
    add_method(exc, "description", exc_reason as *const c_void);
    let _ = NS_EXCEPTION_CLS.set(exc as usize);

    let ah = define_class::<AssertionHandlerData>("NSAssertionHandler", std::ptr::null());
    add_class_method(ah, "currentHandler", assert_current as *const c_void);
    add_method(ah, "handleFailureInMethod:object:file:lineNumber:description:", assert_fail_method as *const c_void);
    add_method(ah, "handleFailureInFunction:file:lineNumber:description:", assert_fail_func as *const c_void);
    let _ = NS_ASSERTION_CLS.set(ah as usize);

    let tz = define_class::<TimeZoneData>("NSTimeZone", std::ptr::null());
    add_class_method(tz, "systemTimeZone", tz_system as *const c_void);
    add_class_method(tz, "localTimeZone", tz_system as *const c_void);
    add_class_method(tz, "defaultTimeZone", tz_system as *const c_void);
    add_class_method(tz, "timeZoneWithName:", tz_with_name as *const c_void);
    add_class_method(tz, "timeZoneWithAbbreviation:", tz_with_abbr as *const c_void);
    add_class_method(tz, "timeZoneForSecondsFromGMT:", tz_for_secs as *const c_void);
    add_method(tz, "name", tz_name as *const c_void);
    add_method(tz, "abbreviation", tz_abbreviation as *const c_void);
    add_method(tz, "secondsFromGMT", tz_secs_from_gmt as *const c_void);
    let _ = NS_TIMEZONE_CLS.set(tz as usize);

    let dc = define_class::<Mutex<BrokenDownTime>>("NSDateComponents", std::ptr::null());
    add_method(dc, "year", dc_year as *const c_void);
    add_method(dc, "month", dc_month as *const c_void);
    add_method(dc, "day", dc_day as *const c_void);
    add_method(dc, "hour", dc_hour as *const c_void);
    add_method(dc, "minute", dc_minute as *const c_void);
    add_method(dc, "second", dc_second as *const c_void);
    add_method(dc, "weekday", dc_weekday as *const c_void);
    add_method(dc, "nanosecond", dc_nanosecond as *const c_void);
    add_method(dc, "setYear:", dc_set_year as *const c_void);
    add_method(dc, "setMonth:", dc_set_month as *const c_void);
    add_method(dc, "setDay:", dc_set_day as *const c_void);
    add_method(dc, "setHour:", dc_set_hour as *const c_void);
    add_method(dc, "setMinute:", dc_set_minute as *const c_void);
    add_method(dc, "setSecond:", dc_set_second as *const c_void);
    let _ = NS_DATECOMP_CLS.set(dc as usize);

    let cal = define_class::<Mutex<CalendarData>>("NSCalendar", std::ptr::null());
    add_class_method(cal, "currentCalendar", cal_current as *const c_void);
    add_class_method(cal, "autoupdatingCurrentCalendar", cal_current as *const c_void);
    add_class_method(cal, "calendarWithIdentifier:", cal_with_id as *const c_void);
    add_method(cal, "initWithCalendarIdentifier:", cal_init_with_id as *const c_void);
    add_method(cal, "calendarIdentifier", cal_identifier as *const c_void);
    add_method(cal, "timeZone", cal_timezone as *const c_void);
    add_method(cal, "setTimeZone:", cal_set_timezone as *const c_void);
    add_method(cal, "components:fromDate:", cal_components_from_date as *const c_void);
    let _ = NS_CALENDAR_CLS.set(cal as usize);

    let cs = define_class::<CharSetData>("NSCharacterSet", std::ptr::null());
    add_class_method(cs, "whitespaceCharacterSet", cs_whitespace as *const c_void);
    add_class_method(cs, "whitespaceAndNewlineCharacterSet", cs_ws_nl as *const c_void);
    add_class_method(cs, "alphanumericCharacterSet", cs_alnum as *const c_void);
    add_class_method(cs, "decimalDigitCharacterSet", cs_digit as *const c_void);
    add_class_method(cs, "URLQueryAllowedCharacterSet", cs_url_query as *const c_void);
    add_class_method(cs, "URLPathAllowedCharacterSet", cs_url_path as *const c_void);
    add_class_method(cs, "characterSetWithCharactersInString:", cs_with_string as *const c_void);
    add_method(cs, "invertedSet", cs_inverted as *const c_void);
    add_method(cs, "characterIsMember:", cs_char_is_member as *const c_void);
    add_method(cs, "longCharacterIsMember:", cs_char_is_member as *const c_void);
    let _ = NS_CHARSET_CLS.set(cs as usize);

    let df = define_class::<Mutex<DateFormatterData>>("NSDateFormatter", std::ptr::null());
    add_method(df, "init", df_init as *const c_void);
    add_method(df, "setDateFormat:", df_set_format as *const c_void);
    add_method(df, "dateFormat", df_get_format as *const c_void);
    add_method(df, "setDateStyle:", df_set_date_style as *const c_void);
    add_method(df, "dateStyle", df_date_style as *const c_void);
    add_method(df, "setTimeStyle:", df_set_time_style as *const c_void);
    add_method(df, "timeStyle", df_time_style as *const c_void);
    add_method(df, "setLocale:", df_set_locale as *const c_void);
    add_method(df, "locale", df_get_locale as *const c_void);
    add_method(df, "setTimeZone:", df_set_tz as *const c_void);
    add_method(df, "timeZone", df_get_tz as *const c_void);
    add_method(df, "stringFromDate:", df_string_from_date as *const c_void);
    add_method(df, "dateFromString:", df_date_from_string as *const c_void);
    let _ = NS_DATEFMT_CLS.set(df as usize);

    let sig = define_class::<MethodSigData>("NSMethodSignature", std::ptr::null());
    add_class_method(sig, "signatureWithObjCTypes:", sig_with_types as *const c_void);
    add_method(sig, "numberOfArguments", sig_num_args as *const c_void);
    add_method(sig, "methodReturnLength", sig_ret_len as *const c_void);
    add_method(sig, "methodReturnType", sig_ret_type as *const c_void);
    add_method(sig, "getArgumentTypeAtIndex:", sig_arg_type as *const c_void);
    let _ = NS_METHSIG_CLS.set(sig as usize);

    let inv = define_class::<Mutex<InvocationData>>("NSInvocation", std::ptr::null());
    add_class_method(inv, "invocationWithMethodSignature:", inv_with_sig as *const c_void);
    add_method(inv, "methodSignature", inv_sig as *const c_void);
    add_method(inv, "selector", inv_get_sel as *const c_void);
    add_method(inv, "setSelector:", inv_set_sel as *const c_void);
    add_method(inv, "target", inv_get_target as *const c_void);
    add_method(inv, "setTarget:", inv_set_target as *const c_void);
    add_method(inv, "setArgument:atIndex:", inv_set_arg as *const c_void);
    add_method(inv, "getArgument:atIndex:", inv_get_arg as *const c_void);
    add_method(inv, "getReturnValue:", inv_get_ret as *const c_void);
    add_method(inv, "setReturnValue:", inv_set_ret as *const c_void);
    add_method(inv, "retainArguments", inv_retain_args as *const c_void);
    add_method(inv, "argumentsRetained", inv_args_retained as *const c_void);
    add_method(inv, "invoke", inv_invoke as *const c_void);
    add_method(inv, "invokeWithTarget:", inv_invoke_with_target as *const c_void);
    let _ = NS_INVOCATION_CLS.set(inv as usize);

    let aem = define_class::<AppleEventManagerData>("NSAppleEventManager", std::ptr::null());
    add_class_method(aem, "sharedAppleEventManager", aem_shared as *const c_void);
    add_method(aem, "setEventHandler:andSelector:forEventClass:andEventID:", aem_set_handler as *const c_void);
    add_method(aem, "removeEventHandlerForEventClass:andEventID:", aem_remove_handler as *const c_void);
    let _ = NS_APPLEEVENT_CLS.set(aem as usize);
}
