//! Foundation `NSURLResponse` and `NSHTTPURLResponse`.

use crate::collections::nsdict_from_pairs;
use crate::payload::{
    add_class_method, add_method, alloc_with_payload, define_class, payload_init_if_null,
    payload_ref,
};
use crate::strings::{nsstring_from_str, nsstring_to_string};
use obuntu_abi_objc::runtime::{objc_release, objc_retain, ObjcClass};
use std::ffi::{c_char, c_void};
use std::sync::{Mutex, OnceLock};

static NS_URLRESP_CLS: OnceLock<usize> = OnceLock::new();
static NS_HTTPURLRESP_CLS: OnceLock<usize> = OnceLock::new();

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

extern "C-unwind" fn urlresp_init(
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
extern "C-unwind" fn urlresp_url(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    unsafe { payload_ref::<Mutex<UrlResponseData>>(obj) }
        .map(|m| m.lock().unwrap().url as *mut c_void)
        .unwrap_or(std::ptr::null_mut())
}
extern "C-unwind" fn urlresp_mime(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    let s = unsafe { payload_ref::<Mutex<UrlResponseData>>(obj) }
        .map(|m| m.lock().unwrap().mime_type.clone())
        .unwrap_or_default();
    if s.is_empty() { std::ptr::null_mut() } else { nsstring_from_str(&s) }
}
extern "C-unwind" fn urlresp_expected_len(obj: *const c_void, _sel: *const c_char) -> i64 {
    unsafe { payload_ref::<Mutex<UrlResponseData>>(obj) }
        .map(|m| m.lock().unwrap().expected_len)
        .unwrap_or(-1)
}
extern "C-unwind" fn urlresp_text_enc(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    let s = unsafe { payload_ref::<Mutex<UrlResponseData>>(obj) }
        .map(|m| m.lock().unwrap().text_encoding.clone())
        .unwrap_or_default();
    if s.is_empty() { std::ptr::null_mut() } else { nsstring_from_str(&s) }
}

extern "C-unwind" fn httpresp_init(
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
extern "C-unwind" fn httpresp_status_code(obj: *const c_void, _sel: *const c_char) -> isize {
    unsafe { payload_ref::<Mutex<UrlResponseData>>(obj) }
        .map(|m| m.lock().unwrap().status_code)
        .unwrap_or(200)
}
extern "C-unwind" fn httpresp_all_headers(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    let h = unsafe { payload_ref::<Mutex<UrlResponseData>>(obj) }
        .map(|m| m.lock().unwrap().headers as *mut c_void)
        .unwrap_or(std::ptr::null_mut());
    if h.is_null() { nsdict_from_pairs(Vec::new()) } else { h }
}
extern "C-unwind" fn httpresp_localized_status(_cls: *const ObjcClass, _sel: *const c_char, code: isize) -> *mut c_void {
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

/// A `NSHTTPURLResponse` for a completed transfer (+1).
pub fn make_http_response(url: *mut c_void, status: isize, headers: *mut c_void, mime: &str, encoding: &str, expected_len: i64) -> *mut c_void {
    let cls = *NS_HTTPURLRESP_CLS.get().unwrap() as *const ObjcClass;
    let obj = alloc_with_payload(cls, Mutex::new(UrlResponseData::default()));
    if let Some(m) = unsafe { payload_ref::<Mutex<UrlResponseData>>(obj) } {
        let mut g = m.lock().unwrap();
        g.url = if url.is_null() { 0 } else { objc_retain(url) as usize };
        g.status_code = status;
        g.headers = if headers.is_null() { 0 } else { objc_retain(headers) as usize };
        g.mime_type = mime.to_string();
        g.text_encoding = encoding.to_string();
        g.expected_len = expected_len;
    }
    obj
}

pub fn register_net_archive_classes() {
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
}
