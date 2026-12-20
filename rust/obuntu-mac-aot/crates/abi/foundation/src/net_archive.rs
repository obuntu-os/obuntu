//! Foundation `NSURLSession`, `NSURLSessionTask`, `NSURLResponse`, `NSHTTPURLResponse`,
//! `NSKeyedArchiver`, and `NSKeyedUnarchiver`.

use crate::collections::{
    nsdata_from_bytes, nsdata_to_vec, nsdict_from_pairs, nsdict_to_pairs, nsnumber_to_val,
    NumberVal,
};
use crate::payload::{
    add_class_method, add_method, alloc_with_payload, define_class, payload_init_if_null,
    payload_ref, pin_immortal,
};
use crate::strings::{nsstring_from_str, nsstring_to_string};
use obuntu_abi_objc::runtime::{objc_release, objc_retain, ObjcClass};
use std::collections::HashMap;
use std::ffi::{c_char, c_void};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

static NS_URLSESSION_CLS: OnceLock<usize> = OnceLock::new();
static NS_URLTASK_CLS: OnceLock<usize> = OnceLock::new();
static NS_URLRESP_CLS: OnceLock<usize> = OnceLock::new();
static NS_HTTPURLRESP_CLS: OnceLock<usize> = OnceLock::new();
static NS_ARCHIVER_CLS: OnceLock<usize> = OnceLock::new();
static NS_UNARCHIVER_CLS: OnceLock<usize> = OnceLock::new();
static SHARED_SESSION: OnceLock<usize> = OnceLock::new();
static NEXT_TASK_ID: AtomicUsize = AtomicUsize::new(1);

#[derive(Default)]
struct SessionData {
    configuration: usize,
    delegate: usize,
    delegate_queue: usize,
}

impl Drop for SessionData {
    fn drop(&mut self) {
        if self.configuration != 0 { objc_release(self.configuration as *mut c_void); }
        if self.delegate != 0 { objc_release(self.delegate as *mut c_void); }
        if self.delegate_queue != 0 { objc_release(self.delegate_queue as *mut c_void); }
    }
}

struct SessionTaskData {
    id: usize,
    state: AtomicUsize, // 0=Running, 1=Suspended, 2=Canceling, 3=Completed
}

extern "C" fn sess_shared(_cls: *const ObjcClass, _sel: *const c_char) -> *mut c_void {
    *SHARED_SESSION.get_or_init(|| {
        pin_immortal(alloc_with_payload(
            *NS_URLSESSION_CLS.get().unwrap() as *const ObjcClass,
            SessionData::default(),
        )) as usize
    }) as *mut c_void
}
extern "C" fn sess_with_config_delegate_queue(
    cls: *const ObjcClass,
    _sel: *const c_char,
    config: *mut c_void,
    delegate: *mut c_void,
    queue: *mut c_void,
) -> *mut c_void {
    let target_cls = if cls.is_null() {
        *NS_URLSESSION_CLS.get().unwrap() as *const ObjcClass
    } else {
        cls
    };
    alloc_with_payload(target_cls, SessionData {
        configuration: if config.is_null() { 0 } else { objc_retain(config) as usize },
        delegate: if delegate.is_null() { 0 } else { objc_retain(delegate) as usize },
        delegate_queue: if queue.is_null() { 0 } else { objc_retain(queue) as usize },
    })
}
extern "C" fn sess_with_config(
    cls: *const ObjcClass,
    sel: *const c_char,
    config: *mut c_void,
) -> *mut c_void {
    sess_with_config_delegate_queue(cls, sel, config, std::ptr::null_mut(), std::ptr::null_mut())
}
extern "C" fn sess_configuration(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    unsafe { payload_ref::<SessionData>(obj) }
        .map(|s| s.configuration as *mut c_void)
        .unwrap_or(std::ptr::null_mut())
}
extern "C" fn sess_delegate(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    unsafe { payload_ref::<SessionData>(obj) }
        .map(|s| s.delegate as *mut c_void)
        .unwrap_or(std::ptr::null_mut())
}
extern "C" fn sess_delegate_queue(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    unsafe { payload_ref::<SessionData>(obj) }
        .map(|s| s.delegate_queue as *mut c_void)
        .unwrap_or(std::ptr::null_mut())
}
extern "C" fn sess_noop(_obj: *mut c_void, _sel: *const c_char) {}
extern "C" fn sess_data_task(_obj: *const c_void, _sel: *const c_char, _url: *const c_void) -> *mut c_void {
    let id = NEXT_TASK_ID.fetch_add(1, Ordering::Relaxed);
    alloc_with_payload(*NS_URLTASK_CLS.get().unwrap() as *const ObjcClass, SessionTaskData {
        id,
        state: AtomicUsize::new(1),
    })
}
extern "C" fn sess_data_task_completion(
    obj: *const c_void,
    sel: *const c_char,
    req_or_url: *const c_void,
    _completion: *mut c_void,
) -> *mut c_void {
    sess_data_task(obj, sel, req_or_url)
}
extern "C" fn task_resume(obj: *mut c_void, _sel: *const c_char) {
    if let Some(t) = unsafe { payload_ref::<SessionTaskData>(obj) } { t.state.store(0, Ordering::Release); }
}
extern "C" fn task_suspend(obj: *mut c_void, _sel: *const c_char) {
    if let Some(t) = unsafe { payload_ref::<SessionTaskData>(obj) } { t.state.store(1, Ordering::Release); }
}
extern "C" fn task_cancel(obj: *mut c_void, _sel: *const c_char) {
    if let Some(t) = unsafe { payload_ref::<SessionTaskData>(obj) } { t.state.store(2, Ordering::Release); }
}
extern "C" fn task_state(obj: *const c_void, _sel: *const c_char) -> usize {
    unsafe { payload_ref::<SessionTaskData>(obj) }.map(|t| t.state.load(Ordering::Acquire)).unwrap_or(3)
}
extern "C" fn task_id(obj: *const c_void, _sel: *const c_char) -> usize {
    unsafe { payload_ref::<SessionTaskData>(obj) }.map(|t| t.id).unwrap_or(0)
}

#[derive(Default)]
struct UnarchiverData {
    entries: Mutex<HashMap<String, String>>,
    finished: AtomicBool,
}

fn parse_simple_kv(bytes: &[u8]) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for line in String::from_utf8_lossy(bytes).lines() {
        if let Some((k, v)) = line.split_once('=') {
            map.insert(k.trim().to_owned(), v.trim().to_owned());
        }
    }
    map
}

extern "C" fn unarch_init_data(_obj: *mut c_void, _sel: *const c_char, data: *const c_void, _err: *mut *mut c_void) -> *mut c_void {
    let entries = nsdata_to_vec(data).map(|b| parse_simple_kv(&b)).unwrap_or_default();
    alloc_with_payload(*NS_UNARCHIVER_CLS.get().unwrap() as *const ObjcClass, UnarchiverData {
        entries: Mutex::new(entries),
        finished: AtomicBool::new(false),
    })
}
extern "C" fn unarch_contains(obj: *const c_void, _sel: *const c_char, key: *const c_void) -> bool {
    let (Some(u), Some(k)) = (unsafe { payload_ref::<UnarchiverData>(obj) }, nsstring_to_string(key)) else { return false };
    u.entries.lock().unwrap().contains_key(&k)
}
extern "C" fn unarch_decode_obj(obj: *const c_void, _sel: *const c_char, key: *const c_void) -> *mut c_void {
    let (Some(u), Some(k)) = (unsafe { payload_ref::<UnarchiverData>(obj) }, nsstring_to_string(key)) else { return std::ptr::null_mut() };
    u.entries.lock().unwrap().get(&k).map(|v| nsstring_from_str(v)).unwrap_or(std::ptr::null_mut())
}
extern "C" fn unarch_decode_int(obj: *const c_void, _sel: *const c_char, key: *const c_void) -> i64 {
    let (Some(u), Some(k)) = (unsafe { payload_ref::<UnarchiverData>(obj) }, nsstring_to_string(key)) else { return 0 };
    u.entries.lock().unwrap().get(&k).and_then(|v| v.parse::<i64>().ok()).unwrap_or(0)
}
extern "C" fn unarch_decode_bool(obj: *const c_void, _sel: *const c_char, key: *const c_void) -> bool {
    let (Some(u), Some(k)) = (unsafe { payload_ref::<UnarchiverData>(obj) }, nsstring_to_string(key)) else { return false };
    u.entries.lock().unwrap().get(&k).is_some_and(|v| v == "true" || v == "1" || v == "YES")
}
extern "C" fn unarch_finish(obj: *mut c_void, _sel: *const c_char) {
    if let Some(u) = unsafe { payload_ref::<UnarchiverData>(obj) } {
        u.finished.store(true, Ordering::Release);
    }
}

// --- NSKeyedArchiver ---

#[derive(Default)]
struct ArchiverData {
    entries: Mutex<Vec<(String, String)>>,
    finished: AtomicBool,
}

fn value_to_archive_string(val: *const c_void) -> String {
    if let Some(s) = nsstring_to_string(val) {
        return s;
    }
    if let Some(n) = nsnumber_to_val(val) {
        return match n {
            NumberVal::Int(v) => v.to_string(),
            NumberVal::UInt(v) => v.to_string(),
            NumberVal::Double(v) => v.to_string(),
            NumberVal::Bool(v) => if v { "true".into() } else { "false".into() },
        };
    }
    String::new()
}

fn archive_root_to_bytes(root: *const c_void) -> Option<Vec<u8>> {
    if root.is_null() {
        return None;
    }
    if let Some(bytes) = nsdata_to_vec(root) {
        return Some(bytes);
    }
    if let Some(s) = nsstring_to_string(root) {
        return Some(s.into_bytes());
    }
    if let Some(pairs) = nsdict_to_pairs(root) {
        let mut out = String::new();
        for (k, v) in pairs {
            if let Some(ks) = nsstring_to_string(k) {
                out.push_str(&ks);
                out.push('=');
                out.push_str(&value_to_archive_string(v));
                out.push('\n');
            }
        }
        return Some(out.into_bytes());
    }
    if let Some(json_bytes) = crate::json::serialize_objc_to_json_bytes(root, false) {
        return Some(json_bytes);
    }
    if let Some(n) = nsnumber_to_val(root) {
        return Some(
            match n {
                NumberVal::Int(v) => v.to_string(),
                NumberVal::UInt(v) => v.to_string(),
                NumberVal::Double(v) => v.to_string(),
                NumberVal::Bool(v) => if v { "true".into() } else { "false".into() },
            }
            .into_bytes(),
        );
    }
    Some(Vec::new())
}

extern "C" fn arch_cls_archived_secure(
    _cls: *const ObjcClass,
    _sel: *const c_char,
    root: *const c_void,
    _req_secure: bool,
    err_out: *mut *mut c_void,
) -> *mut c_void {
    if !err_out.is_null() {
        unsafe { *err_out = std::ptr::null_mut(); }
    }
    match archive_root_to_bytes(root) {
        Some(bytes) => nsdata_from_bytes(&bytes),
        None => {
            if !err_out.is_null() {
                unsafe {
                    *err_out = crate::extras::nserror_new("NSCocoaErrorDomain", 4866, "Cannot archive nil root object");
                }
            }
            std::ptr::null_mut()
        }
    }
}

extern "C" fn arch_cls_archived(
    cls: *const ObjcClass,
    sel: *const c_char,
    root: *const c_void,
) -> *mut c_void {
    arch_cls_archived_secure(cls, sel, root, false, std::ptr::null_mut())
}

extern "C" fn arch_init_secure(obj: *mut c_void, _sel: *const c_char, _req_secure: bool) -> *mut c_void {
    let _ = unsafe { payload_init_if_null::<ArchiverData>(obj) };
    obj
}
extern "C" fn arch_encode_obj(obj: *mut c_void, _sel: *const c_char, val: *const c_void, key: *const c_void) {
    let (Some(a), Some(k)) = (unsafe { payload_ref::<ArchiverData>(obj) }, nsstring_to_string(key)) else { return };
    a.entries.lock().unwrap().push((k, value_to_archive_string(val)));
}
extern "C" fn arch_encode_int(obj: *mut c_void, _sel: *const c_char, val: i64, key: *const c_void) {
    let (Some(a), Some(k)) = (unsafe { payload_ref::<ArchiverData>(obj) }, nsstring_to_string(key)) else { return };
    a.entries.lock().unwrap().push((k, val.to_string()));
}
extern "C" fn arch_encode_bool(obj: *mut c_void, _sel: *const c_char, val: bool, key: *const c_void) {
    let (Some(a), Some(k)) = (unsafe { payload_ref::<ArchiverData>(obj) }, nsstring_to_string(key)) else { return };
    a.entries.lock().unwrap().push((k, if val { "true".into() } else { "false".into() }));
}
extern "C" fn arch_finish(obj: *mut c_void, _sel: *const c_char) {
    if let Some(a) = unsafe { payload_ref::<ArchiverData>(obj) } {
        a.finished.store(true, Ordering::Release);
    }
}
extern "C" fn arch_encoded_data(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    let Some(a) = (unsafe { payload_ref::<ArchiverData>(obj) }) else { return nsdata_from_bytes(&[]) };
    let mut out = String::new();
    for (k, v) in a.entries.lock().unwrap().iter() {
        out.push_str(k);
        out.push('=');
        out.push_str(v);
        out.push('\n');
    }
    nsdata_from_bytes(out.as_bytes())
}

// --- NSURLResponse & NSHTTPURLResponse ---

struct UrlResponseData {
    url: usize,
    mime_type: String,
    expected_len: i64,
    text_encoding: String,
    status_code: isize,
    headers: usize,
}

impl Default for UrlResponseData {
    fn default() -> Self {
        Self {
            url: 0,
            mime_type: String::new(),
            expected_len: -1,
            text_encoding: String::new(),
            status_code: 200,
            headers: 0,
        }
    }
}

impl Drop for UrlResponseData {
    fn drop(&mut self) {
        if self.url != 0 { objc_release(self.url as *mut c_void); }
        if self.headers != 0 { objc_release(self.headers as *mut c_void); }
    }
}

extern "C" fn urlresp_init(
    obj: *mut c_void,
    _sel: *const c_char,
    url: *mut c_void,
    mime: *const c_void,
    expected_len: i64,
    enc: *const c_void,
) -> *mut c_void {
    if let Some(m) = unsafe { payload_init_if_null::<Mutex<UrlResponseData>>(obj) } {
        let mut g = m.lock().unwrap();
        if g.url != 0 { objc_release(g.url as *mut c_void); }
        g.url = if url.is_null() { 0 } else { objc_retain(url) as usize };
        g.mime_type = nsstring_to_string(mime).unwrap_or_default();
        g.expected_len = expected_len;
        g.text_encoding = nsstring_to_string(enc).unwrap_or_default();
    }
    obj
}
extern "C" fn urlresp_url(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    unsafe { payload_ref::<Mutex<UrlResponseData>>(obj) }
        .map(|m| m.lock().unwrap().url as *mut c_void)
        .unwrap_or(std::ptr::null_mut())
}
extern "C" fn urlresp_mime(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    let s = unsafe { payload_ref::<Mutex<UrlResponseData>>(obj) }
        .map(|m| m.lock().unwrap().mime_type.clone())
        .unwrap_or_default();
    if s.is_empty() { std::ptr::null_mut() } else { nsstring_from_str(&s) }
}
extern "C" fn urlresp_expected_len(obj: *const c_void, _sel: *const c_char) -> i64 {
    unsafe { payload_ref::<Mutex<UrlResponseData>>(obj) }
        .map(|m| m.lock().unwrap().expected_len)
        .unwrap_or(-1)
}
extern "C" fn urlresp_text_enc(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    let s = unsafe { payload_ref::<Mutex<UrlResponseData>>(obj) }
        .map(|m| m.lock().unwrap().text_encoding.clone())
        .unwrap_or_default();
    if s.is_empty() { std::ptr::null_mut() } else { nsstring_from_str(&s) }
}

extern "C" fn httpresp_init(
    obj: *mut c_void,
    _sel: *const c_char,
    url: *mut c_void,
    status_code: isize,
    _http_ver: *const c_void,
    headers: *mut c_void,
) -> *mut c_void {
    if let Some(m) = unsafe { payload_init_if_null::<Mutex<UrlResponseData>>(obj) } {
        let mut g = m.lock().unwrap();
        if g.url != 0 { objc_release(g.url as *mut c_void); }
        if g.headers != 0 { objc_release(g.headers as *mut c_void); }
        g.url = if url.is_null() { 0 } else { objc_retain(url) as usize };
        g.status_code = status_code;
        g.headers = if headers.is_null() { 0 } else { objc_retain(headers) as usize };
    }
    obj
}
extern "C" fn httpresp_status_code(obj: *const c_void, _sel: *const c_char) -> isize {
    unsafe { payload_ref::<Mutex<UrlResponseData>>(obj) }
        .map(|m| m.lock().unwrap().status_code)
        .unwrap_or(200)
}
extern "C" fn httpresp_all_headers(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    let h = unsafe { payload_ref::<Mutex<UrlResponseData>>(obj) }
        .map(|m| m.lock().unwrap().headers as *mut c_void)
        .unwrap_or(std::ptr::null_mut());
    if h.is_null() { nsdict_from_pairs(Vec::new()) } else { h }
}
extern "C" fn httpresp_localized_status(_cls: *const ObjcClass, _sel: *const c_char, code: isize) -> *mut c_void {
    let msg = match code {
        200 => "no error",
        201 => "created",
        204 => "no content",
        301 => "moved permanently",
        302 => "found",
        304 => "not modified",
        400 => "bad request",
        401 => "unauthorized",
        403 => "forbidden",
        404 => "not found",
        500 => "internal server error",
        502 => "bad gateway",
        503 => "service unavailable",
        _ => "unknown status",
    };
    nsstring_from_str(msg)
}

pub fn register_net_archive_classes() {
    let task = define_class::<SessionTaskData>("NSURLSessionTask", std::ptr::null());
    add_method(task, "resume", task_resume as *const c_void);
    add_method(task, "suspend", task_suspend as *const c_void);
    add_method(task, "cancel", task_cancel as *const c_void);
    add_method(task, "state", task_state as *const c_void);
    add_method(task, "taskIdentifier", task_id as *const c_void);
    let _ = NS_URLTASK_CLS.set(task as usize);

    let sess = define_class::<SessionData>("NSURLSession", std::ptr::null());
    add_class_method(sess, "sharedSession", sess_shared as *const c_void);
    add_class_method(sess, "sessionWithConfiguration:", sess_with_config as *const c_void);
    add_class_method(sess, "sessionWithConfiguration:delegate:delegateQueue:", sess_with_config_delegate_queue as *const c_void);
    add_method(sess, "configuration", sess_configuration as *const c_void);
    add_method(sess, "delegate", sess_delegate as *const c_void);
    add_method(sess, "delegateQueue", sess_delegate_queue as *const c_void);
    add_method(sess, "dataTaskWithURL:", sess_data_task as *const c_void);
    add_method(sess, "dataTaskWithURL:completionHandler:", sess_data_task_completion as *const c_void);
    add_method(sess, "dataTaskWithRequest:", sess_data_task as *const c_void);
    add_method(sess, "dataTaskWithRequest:completionHandler:", sess_data_task_completion as *const c_void);
    add_method(sess, "invalidateAndCancel", sess_noop as *const c_void);
    add_method(sess, "finishTasksAndInvalidate", sess_noop as *const c_void);
    let _ = NS_URLSESSION_CLS.set(sess as usize);

    let resp = define_class::<Mutex<UrlResponseData>>("NSURLResponse", std::ptr::null());
    add_method(resp, "initWithURL:MIMEType:expectedContentLength:textEncodingName:", urlresp_init as *const c_void);
    add_method(resp, "URL", urlresp_url as *const c_void);
    add_method(resp, "MIMEType", urlresp_mime as *const c_void);
    add_method(resp, "expectedContentLength", urlresp_expected_len as *const c_void);
    add_method(resp, "textEncodingName", urlresp_text_enc as *const c_void);
    let _ = NS_URLRESP_CLS.set(resp as usize);

    let http_resp = define_class::<Mutex<UrlResponseData>>("NSHTTPURLResponse", resp);
    add_class_method(http_resp, "localizedStringForStatusCode:", httpresp_localized_status as *const c_void);
    add_method(http_resp, "initWithURL:statusCode:HTTPVersion:headerFields:", httpresp_init as *const c_void);
    add_method(http_resp, "statusCode", httpresp_status_code as *const c_void);
    add_method(http_resp, "allHeaderFields", httpresp_all_headers as *const c_void);
    add_method(http_resp, "URL", urlresp_url as *const c_void);
    let _ = NS_HTTPURLRESP_CLS.set(http_resp as usize);

    let arch = define_class::<ArchiverData>("NSKeyedArchiver", std::ptr::null());
    add_class_method(arch, "archivedDataWithRootObject:requiringSecureCoding:error:", arch_cls_archived_secure as *const c_void);
    add_class_method(arch, "archivedDataWithRootObject:", arch_cls_archived as *const c_void);
    add_method(arch, "initRequiringSecureCoding:", arch_init_secure as *const c_void);
    add_method(arch, "encodeObject:forKey:", arch_encode_obj as *const c_void);
    add_method(arch, "encodeInteger:forKey:", arch_encode_int as *const c_void);
    add_method(arch, "encodeBool:forKey:", arch_encode_bool as *const c_void);
    add_method(arch, "finishEncoding", arch_finish as *const c_void);
    add_method(arch, "encodedData", arch_encoded_data as *const c_void);
    let _ = NS_ARCHIVER_CLS.set(arch as usize);

    let unarch = define_class::<UnarchiverData>("NSKeyedUnarchiver", std::ptr::null());
    add_method(unarch, "initForReadingFromData:error:", unarch_init_data as *const c_void);
    add_method(unarch, "containsValueForKey:", unarch_contains as *const c_void);
    add_method(unarch, "decodeObjectForKey:", unarch_decode_obj as *const c_void);
    add_method(unarch, "decodeIntegerForKey:", unarch_decode_int as *const c_void);
    add_method(unarch, "decodeBoolForKey:", unarch_decode_bool as *const c_void);
    add_method(unarch, "finishDecoding", unarch_finish as *const c_void);
    let _ = NS_UNARCHIVER_CLS.set(unarch as usize);
}
