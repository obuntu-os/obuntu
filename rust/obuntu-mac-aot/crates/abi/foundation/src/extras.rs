//! Additional Foundation classes: `NSError`, `NSException`, `NSAssertionHandler`,
//! `NSTimeZone`, `NSDateComponents`, `NSCalendar`, `NSCharacterSet`, `NSDateFormatter`,
//! `NSMethodSignature`, `NSInvocation`, and `NSAppleEventManager`.

use crate::collections::nsdict_from_pairs;
use crate::payload::{
    add_class_method, add_method, alloc_with_payload, define_class, payload_init_if_null,
    payload_ref, pin_immortal,
};
use crate::strings::{nsstring_from_str, nsstring_to_string};
use obuntu_abi_objc::runtime::{objc_msgSend, objc_release, objc_retain, ObjcClass};
use obuntu_abi_objc::selector::sel_getName;
use obuntu_abi_objc::sync_eh::objc_exception_throw;
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr};
use std::sync::{Mutex, OnceLock};

static NS_ERROR_CLS: OnceLock<usize> = OnceLock::new();
static NS_EXCEPTION_CLS: OnceLock<usize> = OnceLock::new();
static NS_ASSERTION_CLS: OnceLock<usize> = OnceLock::new();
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

extern "C-unwind" fn err_cls_create(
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

extern "C-unwind" fn err_init(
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

extern "C-unwind" fn err_domain(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    let d = unsafe { payload_ref::<Mutex<ErrorData>>(obj) }
        .map(|m| m.lock().unwrap().domain.clone())
        .unwrap_or_default();
    crate::support::text(&d)
}

extern "C-unwind" fn err_code(obj: *const c_void, _sel: *const c_char) -> isize {
    unsafe { payload_ref::<Mutex<ErrorData>>(obj) }
        .map(|m| m.lock().unwrap().code)
        .unwrap_or(0)
}

extern "C-unwind" fn err_user_info(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    unsafe { payload_ref::<Mutex<ErrorData>>(obj) }
        .map(|m| m.lock().unwrap().user_info as *mut c_void)
        .unwrap_or(std::ptr::null_mut())
}

/// What an error without words of its own says.
pub fn plain_error_words(domain: &str, code: isize) -> String {
    format!("The operation couldn’t be completed. ({domain} error {code}.)")
}
/// What Cocoa says of its own errors, of a file with this name if there is one.
fn cocoa_words(code: isize, name: Option<&str>) -> Option<String> {
    let file = name.map_or("The file".to_owned(), |n| format!("The file “{n}”"));
    let (did, why) = match code {
        4 => ("doesn’t exist", ""),
        255 => ("couldn’t be locked", ""),
        256 => ("couldn’t be opened", ""),
        257 => ("couldn’t be opened", " because you don’t have permission to view it"),
        258 => ("couldn’t be opened", " because the file name is invalid"),
        259 => ("couldn’t be opened", " because it isn’t in the correct format"),
        260 => ("couldn’t be opened", " because there is no such file"),
        261 | 264 => ("couldn’t be opened", " using the text encoding it seems to have"),
        262 => ("couldn’t be opened", " because the specified URL type isn’t supported"),
        263 => ("couldn’t be opened", " because it is too large"),
        512 => ("couldn’t be saved", ""),
        513 => ("couldn’t be saved", " because you don’t have permission"),
        514 => ("couldn’t be saved", " because the file name is invalid"),
        516 => ("couldn’t be saved", " because a file with the same name already exists"),
        517 => ("couldn’t be saved", " using the chosen text encoding"),
        518 => ("couldn’t be saved", " because the specified URL type isn’t supported"),
        640 => ("couldn’t be saved", " because there isn’t enough space"),
        642 => ("couldn’t be saved", " because the volume is read only"),
        3072 => return Some("The operation was cancelled.".into()),
        3328 => return Some("The requested operation couldn’t be completed because the feature is not supported.".into()),
        3840..=3842 | 4864 => return Some("The data couldn’t be read because it isn’t in the correct format.".into()),
        3851 | 3852 | 4866 => return Some("The data couldn’t be written because it isn’t in the correct format.".into()),
        4865 => return Some("The data couldn’t be read because it is missing.".into()),
        _ => return None,
    };
    Some(format!("{file} {did}{why}."))
}
/// Asks the object for its domain and the rest: a class of its own may keep them elsewhere, as
/// Swift's errors do.
extern "C-unwind" fn err_localized_desc(obj: *mut c_void, _sel: *const c_char) -> *mut c_void {
    use crate::support::{send, string, text};
    let info = send(obj, "userInfo", &[]);
    let own = if info.is_null() { None } else { string(send(info, "objectForKey:", &[text("NSLocalizedDescription") as usize])) };
    let words = own.unwrap_or_else(|| {
        let (domain, code) = (string(send(obj, "domain", &[])).unwrap_or_default(), send(obj, "code", &[]) as isize);
        let path = if info.is_null() { None } else { string(send(info, "objectForKey:", &[text("NSFilePath") as usize])) };
        let name = path.as_deref().and_then(|p| p.trim_end_matches('/').rsplit('/').next());
        let known = if domain == "NSCocoaErrorDomain" { cocoa_words(code, name) } else { None };
        known.unwrap_or_else(|| plain_error_words(&domain, code))
    });
    text(&words)
}
/// Such as `Error Domain=NSCocoaErrorDomain Code=4 "…"`.
extern "C-unwind" fn err_description(obj: *mut c_void, _sel: *const c_char) -> *mut c_void {
    use crate::support::{send, string, text};
    let of = |m: &str| string(send(obj, m, &[])).unwrap_or_default();
    text(&format!("Error Domain={} Code={} \"{}\"", of("domain"), send(obj, "code", &[]) as isize, of("localizedDescription")))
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

extern "C-unwind" fn exc_cls_create(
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

extern "C-unwind" fn exc_init(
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
pub fn raise(name: &str, reason: &str) {
    if std::env::var_os("OBUNTU_MAC_TRACE_CRASH").is_some() {
        eprintln!("[NSException] {name}: {reason}");
    }
    let exc = nsexception_new(name, reason, std::ptr::null_mut());
    objc_exception_throw(exc);
    objc_release(exc);
}

extern "C-unwind" fn exc_name(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    let s = unsafe { payload_ref::<Mutex<ExceptionData>>(obj) }
        .map(|m| m.lock().unwrap().name.clone())
        .unwrap_or_default();
    nsstring_from_str(&s)
}

extern "C-unwind" fn exc_reason(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    let s = unsafe { payload_ref::<Mutex<ExceptionData>>(obj) }
        .map(|m| m.lock().unwrap().reason.clone())
        .unwrap_or_default();
    nsstring_from_str(&s)
}

extern "C-unwind" fn exc_user_info(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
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

extern "C-unwind" fn assert_current(_cls: *const ObjcClass, _sel: *const c_char) -> *mut c_void {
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

// --- NSAppleEventManager ---

#[derive(Default)]
struct AppleEventManagerData {
    handlers: Mutex<HashMap<(u32, u32), (usize, usize)>>,
    current_event: std::sync::atomic::AtomicUsize,
}

extern "C-unwind" fn aem_shared(_cls: *const ObjcClass, _sel: *const c_char) -> *mut c_void {
    *SHARED_APPLE_EVENT_MGR.get_or_init(|| {
        pin_immortal(alloc_with_payload(
            *NS_APPLEEVENT_CLS.get().unwrap() as *const ObjcClass,
            AppleEventManagerData::default(),
        )) as usize
    }) as *mut c_void
}

extern "C-unwind" fn aem_set_handler(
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

/// Gives an Apple event to whoever asked for its kind; whether anyone did.
pub fn deliver_apple_event(class: u32, id: u32, event: *mut c_void) -> bool {
    use crate::support::{class as class_named, send};
    let manager = send(class_named("NSAppleEventManager"), "sharedAppleEventManager", &[]);
    let found = unsafe { payload_ref::<AppleEventManagerData>(manager) }.and_then(|m| m.handlers.lock().unwrap().get(&(class, id)).copied());
    let Some((handler, sel)) = found else { return false };
    let answer = crate::apple_descriptor::event(u32::from_be_bytes(*b"aevt"), u32::from_be_bytes(*b"ansr"));
    objc_msgSend(handler as *mut c_void, sel as *const c_char, event as usize, answer as usize, 0, 0);
    true
}
extern "C-unwind" fn aem_remove_handler(
    obj: *mut c_void,
    _sel: *const c_char,
    event_class: u32,
    event_id: u32,
) {
    if let Some(m) = unsafe { payload_ref::<AppleEventManagerData>(obj) } {
        m.handlers.lock().unwrap().remove(&(event_class, event_id));
    }
}

extern "C-unwind" fn aem_current_apple_event(obj: *mut c_void, _sel: *const c_char) -> *mut c_void {
    unsafe { payload_ref::<AppleEventManagerData>(obj) }
        .map_or(std::ptr::null_mut(), |m| {
            m.current_event.load(std::sync::atomic::Ordering::Acquire) as *mut c_void
        })
}

pub fn register_extra_classes() {
    let err = define_class::<Mutex<ErrorData>>("NSError", std::ptr::null());
    add_class_method(err, "errorWithDomain:code:userInfo:", err_cls_create as *const c_void);
    add_method(err, "initWithDomain:code:userInfo:", err_init as *const c_void);
    add_method(err, "domain", err_domain as *const c_void);
    add_method(err, "code", err_code as *const c_void);
    add_method(err, "userInfo", err_user_info as *const c_void);
    add_method(err, "localizedDescription", err_localized_desc as *const c_void);
    add_method(err, "description", err_description as *const c_void);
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

    crate::invocation::register();

    let aem = define_class::<AppleEventManagerData>("NSAppleEventManager", std::ptr::null());
    add_class_method(aem, "sharedAppleEventManager", aem_shared as *const c_void);
    add_method(aem, "setEventHandler:andSelector:forEventClass:andEventID:", aem_set_handler as *const c_void);
    add_method(aem, "removeEventHandlerForEventClass:andEventID:", aem_remove_handler as *const c_void);
    add_method(aem, "currentAppleEvent", aem_current_apple_event as *const c_void);
    let _ = NS_APPLEEVENT_CLS.set(aem as usize);
}
