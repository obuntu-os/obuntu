//! Additional Foundation classes: `NSError`, `NSException`, `NSAssertionHandler`,
//! `NSTimeZone`, `NSDateComponents`, `NSCalendar`, `NSCharacterSet`, `NSDateFormatter`,
//! `NSMethodSignature`, `NSInvocation`, and `NSAppleEventManager`.

use crate::collections::{nsdict_from_pairs, nsdict_to_pairs};
use crate::payload::{
    add_class_method, add_method, alloc_with_payload, define_class, payload_init_if_null,
    payload_ref, pin_immortal,
};
use crate::strings::{nsstring_from_str, nsstring_to_string};
use obuntu_abi_objc::runtime::{objc_opt_isKindOfClass, objc_release, objc_retain, ObjcClass};
use obuntu_abi_objc::selector::sel_getName;
use obuntu_abi_objc::sync_eh::objc_exception_throw;
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr};
use std::sync::{Mutex, OnceLock};

static NS_ERROR_CLS: OnceLock<usize> = OnceLock::new();
static NS_EXCEPTION_CLS: OnceLock<usize> = OnceLock::new();
static NS_ASSERTION_CLS: OnceLock<usize> = OnceLock::new();
static NS_CHARSET_CLS: OnceLock<usize> = OnceLock::new();
static NS_APPLEEVENT_CLS: OnceLock<usize> = OnceLock::new();

static CURRENT_ASSERTION_HANDLER: OnceLock<usize> = OnceLock::new();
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

pub fn nserror_new(domain: &str, code: isize, desc: &str) -> *mut c_void {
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

/// Throws a new `NSException`.
pub(crate) fn raise(name: &str, reason: &str) {
    if std::env::var_os("OBUNTU_MAC_TRACE_CRASH").is_some() {
        eprintln!("[NSException] {name}: {reason}");
    }
    let exc = nsexception_new(name, reason, std::ptr::null_mut());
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

    crate::invocation::register();

    let aem = define_class::<AppleEventManagerData>("NSAppleEventManager", std::ptr::null());
    add_class_method(aem, "sharedAppleEventManager", aem_shared as *const c_void);
    add_method(aem, "setEventHandler:andSelector:forEventClass:andEventID:", aem_set_handler as *const c_void);
    add_method(aem, "removeEventHandlerForEventClass:andEventID:", aem_remove_handler as *const c_void);
    let _ = NS_APPLEEVENT_CLS.set(aem as usize);
}
