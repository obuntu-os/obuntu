//! The URL loading system: `NSURLRequest`/`NSMutableURLRequest`,
//! `NSURLSessionConfiguration`, `NSURLSession` with data, upload and download tasks, and
//! `NSURLConnection`'s block and synchronous APIs.
//!
//! Transfers run on their own threads through `http_client` (libcurl). Results arrive the
//! way Foundation delivers them: completion handlers and delegate messages on the
//! session's delegate queue (a serial operation queue when none was given), the response
//! before any data, `-URLSession:dataTask:didReceiveResponse:completionHandler:` able to
//! cancel, download files handed over and removed after the callback returns.

use crate::collections::{nsdict_from_pairs, nsdict_to_pairs};
use crate::http_client::{self, CancelToken, Request, Response, TransferError};
use crate::payload::{get_class, override_class_method as add_class_method, override_method as add_method};
use crate::props::{self, load, properties, property, store, Kind};
use crate::strings::{nsstring_from_str, nsstring_to_string};
use crate::values::{nsdata_from_bytes, nsdata_to_vec};
use obuntu_abi_objc::blocks::{block_copy, block_release, host_block};
use obuntu_abi_objc::dispatch::{objc_autorelease, objc_msgSend, objc_release, objc_retain};
use obuntu_abi_objc::runtime::{class_respondsToSelector, object_getClass, ObjcClass};
use obuntu_abi_objc::selector::intern_sel;
use std::collections::HashMap;
use std::ffi::{c_char, c_void};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};

fn send(obj: *mut c_void, sel: &str, a: usize, b: usize) -> *mut c_void {
    objc_msgSend(obj, intern_sel(sel), a, b, 0, 0) as *mut c_void
}

fn responds(obj: *mut c_void, sel: &str) -> bool {
    if obj.is_null() {
        return false;
    }
    let cls = object_getClass(obj as *const c_void);
    !cls.is_null() && class_respondsToSelector(cls, intern_sel(sel))
}

fn new_obj(cls: &str) -> *mut c_void {
    obuntu_abi_objc::runtime::objc_alloc_init(get_class(cls))
}

fn str_of(obj: *mut c_void) -> String {
    nsstring_to_string(obj).unwrap_or_default()
}

// --- NSURLRequest ---

const DEFAULT_TIMEOUT: f64 = 60.0;

fn header_pairs(dict: *mut c_void) -> Vec<(String, String)> {
    nsdict_to_pairs(dict)
        .unwrap_or_default()
        .into_iter()
        .map(|(k, v)| (str_of(k), str_of(v)))
        .collect()
}

fn set_headers(req: *mut c_void, pairs: &[(String, String)]) {
    let objs: Vec<(*mut c_void, *mut c_void)> = pairs.iter().map(|(k, v)| (nsstring_from_str(k), nsstring_from_str(v))).collect();
    let dict = nsdict_from_pairs(objs.clone());
    for (k, v) in objs {
        objc_release(k);
        objc_release(v);
    }
    store(req, "allHTTPHeaderFields", Kind::Copy, dict as u64);
    objc_release(dict);
}

fn init_request(obj: *mut c_void, url: *mut c_void, policy: usize, timeout: f64) -> *mut c_void {
    store(obj, "URL", Kind::Copy, url as u64);
    store(obj, "cachePolicy", Kind::Int, policy as u64);
    store(obj, "timeoutInterval", Kind::Real, timeout.to_bits());
    obj
}

extern "C-unwind" fn req_init_url(obj: *mut c_void, _: *const c_char, url: *mut c_void) -> *mut c_void {
    init_request(obj, url, 0, DEFAULT_TIMEOUT)
}

extern "C-unwind" fn req_init_url_policy(obj: *mut c_void, _: *const c_char, url: *mut c_void, policy: usize, timeout: f64) -> *mut c_void {
    init_request(obj, url, policy, timeout)
}

extern "C-unwind" fn req_cls_url(cls: *mut c_void, _: *const c_char, url: *mut c_void) -> *mut c_void {
    let o = send(cls, "alloc", 0, 0);
    objc_autorelease(init_request(o, url, 0, DEFAULT_TIMEOUT))
}

extern "C-unwind" fn req_cls_url_policy(cls: *mut c_void, _: *const c_char, url: *mut c_void, policy: usize, timeout: f64) -> *mut c_void {
    let o = send(cls, "alloc", 0, 0);
    objc_autorelease(init_request(o, url, policy, timeout))
}

extern "C-unwind" fn req_method(obj: *mut c_void, _: *const c_char) -> *mut c_void {
    let m = load(obj, "HTTPMethod") as *mut c_void;
    if m.is_null() {
        objc_autorelease(nsstring_from_str("GET"))
    } else {
        m
    }
}

extern "C-unwind" fn req_value_for_header(obj: *mut c_void, _: *const c_char, field: *mut c_void) -> *mut c_void {
    let name = str_of(field);
    let headers = load(obj, "allHTTPHeaderFields") as *mut c_void;
    for (k, v) in nsdict_to_pairs(headers).unwrap_or_default() {
        if str_of(k).eq_ignore_ascii_case(&name) {
            return v;
        }
    }
    std::ptr::null_mut()
}

fn put_header(obj: *mut c_void, value: *mut c_void, field: *mut c_void, append: bool) {
    let name = str_of(field);
    let mut pairs = header_pairs(load(obj, "allHTTPHeaderFields") as *mut c_void);
    let existing = pairs.iter().position(|(k, _)| k.eq_ignore_ascii_case(&name));
    match (value.is_null(), existing) {
        (true, Some(i)) if !append => {
            pairs.remove(i);
        }
        (true, _) => {}
        (false, Some(i)) if append => {
            let joined = format!("{},{}", pairs[i].1, str_of(value));
            pairs[i].1 = joined;
        }
        (false, Some(i)) => pairs[i].1 = str_of(value),
        (false, None) => pairs.push((name, str_of(value))),
    }
    set_headers(obj, &pairs);
}

extern "C-unwind" fn req_set_value(obj: *mut c_void, _: *const c_char, value: *mut c_void, field: *mut c_void) {
    put_header(obj, value, field, false);
}

extern "C-unwind" fn req_add_value(obj: *mut c_void, _: *const c_char, value: *mut c_void, field: *mut c_void) {
    put_header(obj, value, field, true);
}

/// `-copy` / `-mutableCopy`: a request of the immutable or mutable class with the same fields.
fn copy_request(obj: *mut c_void, cls: &str) -> *mut c_void {
    let c = new_obj(cls);
    for key in ["URL", "HTTPMethod", "HTTPBody", "allHTTPHeaderFields", "mainDocumentURL", "HTTPBodyStream"] {
        store(c, key, Kind::Strong, load(obj, key));
    }
    for key in ["cachePolicy", "networkServiceType", "HTTPShouldUsePipelining", "attribution"] {
        store(c, key, Kind::Int, load(obj, key));
    }
    // These are so until an app says otherwise.
    for key in ["HTTPShouldHandleCookies", "allowsCellularAccess", "allowsExpensiveNetworkAccess", "allowsConstrainedNetworkAccess"] {
        store(c, key, Kind::Int, props::load_or(obj, key, 1));
    }
    let t = load(obj, "timeoutInterval");
    store(c, "timeoutInterval", Kind::Real, if t == 0 { DEFAULT_TIMEOUT.to_bits() } else { t });
    c
}

extern "C-unwind" fn req_copy(obj: *mut c_void, _: *const c_char) -> *mut c_void {
    copy_request(obj, "NSURLRequest")
}

extern "C-unwind" fn req_mutable_copy(obj: *mut c_void, _: *const c_char) -> *mut c_void {
    copy_request(obj, "NSMutableURLRequest")
}

/// The transfer a request describes, with session-wide headers merged in (the request's
/// own fields win).
fn request_from(req: *mut c_void, config: *mut c_void, body_override: Option<Vec<u8>>) -> Request {
    let url = send(req, "URL", 0, 0);
    let mut headers = if config.is_null() { Vec::new() } else { header_pairs(load(config, "HTTPAdditionalHeaders") as *mut c_void) };
    for (k, v) in header_pairs(load(req, "allHTTPHeaderFields") as *mut c_void) {
        headers.retain(|(hk, _)| !hk.eq_ignore_ascii_case(&k));
        headers.push((k, v));
    }
    let body = body_override.or_else(|| nsdata_to_vec(load(req, "HTTPBody") as *const c_void)).or_else(|| {
        let stream = load(req, "HTTPBodyStream") as *mut c_void;
        (!stream.is_null()).then(|| crate::streams::read_all(stream))
    });
    let mut timeout = f64::from_bits(load(req, "timeoutInterval"));
    if (timeout == 0.0 || timeout == DEFAULT_TIMEOUT) && !config.is_null() {
        let t = f64::from_bits(load(config, "timeoutIntervalForRequest"));
        if t > 0.0 {
            timeout = t;
        }
    }
    // A cookie that the app names itself is the one that goes, and one session's are not another's.
    let own = headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("cookie"));
    let wants = load_or_yes(req, "HTTPShouldHandleCookies") && (config.is_null() || load(config, "HTTPShouldSetCookies") != 0 && load(config, "HTTPCookieAcceptPolicy") != NO_COOKIES);
    let storage = if config.is_null() { crate::cookies::shared() } else { load(config, "HTTPCookieStorage") as *mut c_void };
    let jar = if wants && !own { crate::cookies::jar_of(storage) } else { None };
    Request { url: str_of(send(url, "absoluteString", 0, 0)), method: str_of(req_method(req, std::ptr::null())), headers, body, timeout, jar, ..Default::default() }
}
const NO_COOKIES: u64 = 1;
fn load_or_yes(o: *mut c_void, k: &'static str) -> bool {
    props::load_or(o, k, 1) != 0
}

// --- Responses and errors ---

fn response_object(r: &Response) -> *mut c_void {
    let url_str = nsstring_from_str(&r.url);
    let url = send(get_class("NSURL") as *mut c_void, "URLWithString:", url_str as usize, 0);
    objc_release(url_str);
    let headers: Vec<(*mut c_void, *mut c_void)> = r.headers.iter().map(|(k, v)| (nsstring_from_str(k), nsstring_from_str(v))).collect();
    let dict = nsdict_from_pairs(headers.clone());
    for (k, v) in headers {
        objc_release(k);
        objc_release(v);
    }
    let ctype = r.header("content-type").unwrap_or("");
    let mut parts = ctype.split(';');
    let mime = parts.next().unwrap_or("").trim().to_ascii_lowercase();
    let charset = parts.find_map(|p| p.trim().strip_prefix("charset=")).unwrap_or("").trim_matches('"').to_string();
    let len = r.header("content-length").and_then(|v| v.parse::<i64>().ok()).unwrap_or(-1);
    let status = if r.status == 0 && r.url.starts_with("file:") { 200 } else { r.status as isize };
    let resp = crate::net_archive::make_http_response(url, status, dict, &mime, &charset, len);
    objc_release(dict);
    resp
}

/// `NSError(NSURLErrorDomain)` with the failing URL in `userInfo` (+1).
pub fn url_error(code: i64, message: &str, url: &str) -> *mut c_void {
    let pairs = vec![
        (nsstring_from_str("NSLocalizedDescription"), nsstring_from_str(message)),
        (nsstring_from_str("NSErrorFailingURLStringKey"), nsstring_from_str(url)),
    ];
    let info = nsdict_from_pairs(pairs.clone());
    for (k, v) in pairs {
        objc_release(k);
        objc_release(v);
    }
    let dom = nsstring_from_str("NSURLErrorDomain");
    let err = objc_msgSend(get_class("NSError") as *mut c_void, intern_sel("errorWithDomain:code:userInfo:"), dom as usize, code as usize, info as usize, 0)
        as *mut c_void;
    objc_release(dom);
    objc_release(info);
    objc_retain(err)
}

fn error_from(e: &TransferError, url: &str) -> *mut c_void {
    let msg = match e.code {
        http_client::NSURL_ERROR_CANCELLED => "cancelled".to_string(),
        http_client::NSURL_ERROR_TIMED_OUT => "The request timed out.".to_string(),
        http_client::NSURL_ERROR_CANNOT_FIND_HOST => "A server with the specified hostname could not be found.".to_string(),
        http_client::NSURL_ERROR_CANNOT_CONNECT_TO_HOST => "Could not connect to the server.".to_string(),
        http_client::NSURL_ERROR_NOT_CONNECTED => "The Internet connection appears to be offline.".to_string(),
        _ => e.message.clone(),
    };
    url_error(e.code, &msg, url)
}

// --- Delivery on the delegate queue ---

/// Runs `f` as an operation on `queue` (an `NSOperationQueue`); waits for it when `wait`.
fn on_queue(queue: *mut c_void, wait: bool, f: impl FnOnce() + Send + 'static) {
    let slot = Arc::new((Mutex::new(Some(Box::new(f) as Box<dyn FnOnce() + Send>)), Condvar::new(), Mutex::new(false)));
    let s2 = Arc::clone(&slot);
    let blk = host_block(0, move |_| {
        if let Some(f) = s2.0.lock().unwrap().take() {
            f();
        }
        *s2.2.lock().unwrap() = true;
        s2.1.notify_all();
    });
    send(queue, "addOperationWithBlock:", blk as usize, 0);
    block_release(blk);
    if wait {
        let mut done = slot.2.lock().unwrap();
        while !*done {
            done = slot.1.wait(done).unwrap();
        }
    }
}

fn invoke_block(block: usize, args: &[u64]) {
    if block < 0x1000 {
        return;
    }
    let f = unsafe { *((block as *const usize).add(2)) };
    let mut all = vec![block as u64];
    all.extend_from_slice(args);
    obuntu_abi_darwin::guest_call::call_c(f, &all);
}

// --- Tasks ---

const STATE_RUNNING: u64 = 0;
const STATE_SUSPENDED: u64 = 1;
const STATE_CANCELING: u64 = 2;
const STATE_COMPLETED: u64 = 3;

#[derive(Clone, Copy, PartialEq)]
enum TaskKind {
    Data,
    Upload,
    Download,
}

struct TaskCore {
    kind: TaskKind,
    cancel: CancelToken,
    completion: usize,
    session: usize,
    upload_body: Option<Vec<u8>>,
    started: bool,
}

fn tasks() -> &'static Mutex<HashMap<usize, TaskCore>> {
    static T: OnceLock<Mutex<HashMap<usize, TaskCore>>> = OnceLock::new();
    T.get_or_init(|| Mutex::new(HashMap::new()))
}

static NEXT_TASK_ID: AtomicUsize = AtomicUsize::new(1);

fn session_tasks(session: usize) -> Vec<usize> {
    tasks().lock().unwrap().iter().filter(|(_, c)| c.session == session).map(|(&t, _)| t).collect()
}

fn make_task(session: *mut c_void, kind: TaskKind, req: *mut c_void, completion: *mut c_void, upload: Option<Vec<u8>>) -> *mut c_void {
    let cls = match kind {
        TaskKind::Data => "NSURLSessionDataTask",
        TaskKind::Upload => "NSURLSessionUploadTask",
        TaskKind::Download => "NSURLSessionDownloadTask",
    };
    let task = new_obj(cls);
    store(task, "originalRequest", Kind::Copy, req as u64);
    store(task, "currentRequest", Kind::Copy, req as u64);
    store(task, "taskIdentifier", Kind::Int, NEXT_TASK_ID.fetch_add(1, Ordering::Relaxed) as u64);
    store(task, "state", Kind::Int, STATE_SUSPENDED);
    store(task, "countOfBytesExpectedToReceive", Kind::Int, u64::MAX);
    let upload_len = upload.as_ref().map(|b| b.len()).unwrap_or(0);
    store(task, "countOfBytesExpectedToSend", Kind::Int, upload_len as u64);
    let completion = if completion.is_null() { 0 } else { block_copy(completion) as usize };
    tasks().lock().unwrap().insert(
        task as usize,
        TaskCore { kind, cancel: CancelToken::default(), completion, session: session as usize, upload_body: upload, started: false },
    );
    objc_autorelease(task)
}

fn request_arg(obj: *mut c_void) -> *mut c_void {
    // Methods taking a URL wrap it in a default request.
    let req_cls = get_class("NSURLRequest");
    if obuntu_abi_objc::dispatch::objc_opt_isKindOfClass(obj, req_cls) {
        obj
    } else {
        objc_autorelease(init_request(new_obj("NSURLRequest"), obj, 0, DEFAULT_TIMEOUT))
    }
}

extern "C-unwind" fn sess_data_task(s: *mut c_void, _: *const c_char, req: *mut c_void) -> *mut c_void {
    make_task(s, TaskKind::Data, request_arg(req), std::ptr::null_mut(), None)
}
extern "C-unwind" fn sess_data_task_handler(s: *mut c_void, _: *const c_char, req: *mut c_void, h: *mut c_void) -> *mut c_void {
    make_task(s, TaskKind::Data, request_arg(req), h, None)
}
extern "C-unwind" fn sess_upload_data(s: *mut c_void, _: *const c_char, req: *mut c_void, data: *mut c_void) -> *mut c_void {
    make_task(s, TaskKind::Upload, req, std::ptr::null_mut(), Some(nsdata_to_vec(data).unwrap_or_default()))
}
extern "C-unwind" fn sess_upload_data_handler(s: *mut c_void, _: *const c_char, req: *mut c_void, data: *mut c_void, h: *mut c_void) -> *mut c_void {
    make_task(s, TaskKind::Upload, req, h, Some(nsdata_to_vec(data).unwrap_or_default()))
}
fn file_bytes(url: *mut c_void) -> Vec<u8> {
    crate::url_date::nsurl_to_path(url).and_then(|p| std::fs::read(p).ok()).unwrap_or_default()
}
extern "C-unwind" fn sess_upload_file(s: *mut c_void, _: *const c_char, req: *mut c_void, file: *mut c_void) -> *mut c_void {
    make_task(s, TaskKind::Upload, req, std::ptr::null_mut(), Some(file_bytes(file)))
}
extern "C-unwind" fn sess_upload_file_handler(s: *mut c_void, _: *const c_char, req: *mut c_void, file: *mut c_void, h: *mut c_void) -> *mut c_void {
    make_task(s, TaskKind::Upload, req, h, Some(file_bytes(file)))
}
extern "C-unwind" fn sess_download(s: *mut c_void, _: *const c_char, req: *mut c_void) -> *mut c_void {
    make_task(s, TaskKind::Download, request_arg(req), std::ptr::null_mut(), None)
}
extern "C-unwind" fn sess_download_handler(s: *mut c_void, _: *const c_char, req: *mut c_void, h: *mut c_void) -> *mut c_void {
    make_task(s, TaskKind::Download, request_arg(req), h, None)
}

extern "C-unwind" fn task_resume(task: *mut c_void, _: *const c_char) {
    let (session, kind, cancel, body) = {
        let mut t = tasks().lock().unwrap();
        let Some(core) = t.get_mut(&(task as usize)) else { return };
        if core.started {
            return;
        }
        core.started = true;
        (core.session, core.kind, core.cancel.clone(), core.upload_body.take())
    };
    store(task, "state", Kind::Int, STATE_RUNNING);
    objc_retain(task);
    objc_retain(session as *mut c_void);
    let task_u = task as usize;
    std::thread::Builder::new()
        .name("NSURLSession".into())
        .spawn(move || run_task(task_u, session, kind, cancel, body))
        .ok();
}

extern "C-unwind" fn task_cancel(task: *mut c_void, _: *const c_char) {
    let t = tasks().lock().unwrap();
    if let Some(core) = t.get(&(task as usize)) {
        core.cancel.cancel();
        if core.started {
            store(task, "state", Kind::Int, STATE_CANCELING);
        }
    }
    let not_started = t.get(&(task as usize)).is_some_and(|c| !c.started);
    drop(t);
    if not_started {
        // A task cancelled before it ran completes with NSURLErrorCancelled.
        task_resume(task, std::ptr::null());
    }
}

extern "C-unwind" fn task_suspend(task: *mut c_void, _: *const c_char) {
    if load(task, "state") == STATE_RUNNING && tasks().lock().unwrap().get(&(task as usize)).is_some_and(|c| !c.started) {
        store(task, "state", Kind::Int, STATE_SUSPENDED);
    }
}

fn session_parts(session: *mut c_void) -> (*mut c_void, *mut c_void, *mut c_void) {
    (load(session, "delegate") as *mut c_void, load(session, "delegateQueue") as *mut c_void, load(session, "configuration") as *mut c_void)
}

fn temp_download_path() -> std::path::PathBuf {
    let dir = std::env::temp_dir();
    let n = NEXT_TASK_ID.fetch_add(1, Ordering::Relaxed);
    dir.join(format!("CFNetworkDownload_{}_{n}.tmp", std::process::id()))
}

struct Ptr(usize);
unsafe impl Send for Ptr {}

fn run_task(task_u: usize, session_u: usize, kind: TaskKind, cancel: CancelToken, body: Option<Vec<u8>>) {
    let task = task_u as *mut c_void;
    let session = session_u as *mut c_void;
    let (delegate, queue, config) = session_parts(session);
    let req_obj = load(task, "currentRequest") as *mut c_void;
    let mut req = request_from(req_obj, config, body);
    let completion = tasks().lock().unwrap().get(&task_u).map(|c| c.completion).unwrap_or(0);
    let delegate_u = delegate as usize;
    let queue_u = queue as usize;

    let collected: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));
    let download_path = (kind == TaskKind::Download).then(temp_download_path);
    let mut file = download_path.as_ref().and_then(|p| std::fs::File::create(p).ok());
    let wants_response = delegate_u != 0 && kind != TaskKind::Download && responds(delegate, "URLSession:dataTask:didReceiveResponse:completionHandler:");
    let streams = completion == 0 && delegate_u != 0 && kind != TaskKind::Download && responds(delegate, "URLSession:dataTask:didReceiveData:");
    let received = Arc::new(AtomicUsize::new(0));

    let config = config as usize;
    let mut asks = Asks::new(task_u, session_u, delegate, queue, config as *mut c_void);
    req.stays = asks.is_asked(MAY_GO);
    let next = std::cell::Cell::new(None);
    let mut on_response = |r: &Response| -> bool {
        let resp = response_object(r);
        match crate::support::pooled(|| asks.about(r, resp, &cancel)) {
            Then::Goes => {}
            other => {
                next.set(Some(other));
                objc_release(resp);
                return false;
            }
        }
        store(task, "response", Kind::Strong, resp as u64);
        let expected = r.header("content-length").and_then(|v| v.parse::<u64>().ok()).unwrap_or(u64::MAX);
        store(task, "countOfBytesExpectedToReceive", Kind::Int, expected);
        show_progress(task);
        let allow = if wants_response && !queue.is_null() {
            // The delegate decides whether to continue (NSURLSessionResponseAllow = 1).
            let decision = Arc::new((Mutex::new(None::<u64>), Condvar::new()));
            let d2 = Arc::clone(&decision);
            let handler = host_block(1, move |a| {
                *d2.0.lock().unwrap() = Some(a[0]);
                d2.1.notify_all();
            });
            let (s, t, rp, h) = (Ptr(session_u), Ptr(task_u), Ptr(resp as usize), Ptr(handler as usize));
            on_queue(queue, false, move || {
                let (s, t, rp, h) = (s, t, rp, h);
                objc_msgSend(
                    delegate_u as *mut c_void,
                    intern_sel("URLSession:dataTask:didReceiveResponse:completionHandler:"),
                    s.0,
                    t.0,
                    rp.0,
                    h.0,
                );
            });
            let mut g = decision.0.lock().unwrap();
            while g.is_none() && !cancel.is_cancelled() {
                g = decision.1.wait_timeout(g, std::time::Duration::from_millis(200)).unwrap().0;
            }
            block_release(handler);
            g.unwrap_or(0) != 0
        } else {
            true
        };
        objc_release(resp);
        allow
    };
    let col = Arc::clone(&collected);
    let rec = Arc::clone(&received);
    let mut on_data = |d: &[u8]| -> bool {
        rec.fetch_add(d.len(), Ordering::Relaxed);
        store(task, "countOfBytesReceived", Kind::Int, rec.load(Ordering::Relaxed) as u64);
        show_progress(task);
        if let Some(f) = file.as_mut() {
            use std::io::Write;
            return f.write_all(d).is_ok();
        }
        if streams && !queue.is_null() {
            let data = Ptr(nsdata_from_bytes(d) as usize);
            let (s, t) = (Ptr(session_u), Ptr(task_u));
            on_queue(queue, false, move || {
                let (s, t, data) = (s, t, data);
                objc_msgSend(delegate_u as *mut c_void, intern_sel("URLSession:dataTask:didReceiveData:"), s.0, t.0, data.0, 0);
                objc_release(data.0 as *mut c_void);
            });
        } else {
            col.lock().unwrap().extend_from_slice(d);
        }
        true
    };
    if cancel.is_cancelled() {
        finish(task_u, session_u, kind, completion, Err(TransferError { code: http_client::NSURL_ERROR_CANCELLED, message: "cancelled".into() }), Vec::new(), None, &req.url, queue_u, delegate_u);
        return;
    }
    let result = loop {
        let result = http_client::perform(&req, &cancel, &mut on_response, &mut on_data);
        match next.take() {
            Some(Then::Again(login)) => req.login = Some(login),
            Some(Then::Elsewhere(new)) => {
                let new = new.0 as *mut c_void;
                store(task, "currentRequest", Kind::Copy, new as u64);
                let (login, before) = (req.login.take(), std::mem::take(&mut req.url));
                req = request_from(new, config as *mut c_void, None);
                req.stays = true;
                // Who the app is, is for the server that asked.
                req.login = login.filter(|_| origin(&before) == origin(&req.url));
                objc_release(new);
            }
            Some(Then::Ends) => break Err(TransferError { code: http_client::NSURL_ERROR_CANCELLED, message: "cancelled".into() }),
            _ => break result,
        }
        if cancel.is_cancelled() {
            break Err(TransferError { code: http_client::NSURL_ERROR_CANCELLED, message: "cancelled".into() });
        }
    };
    drop(file);
    let data = std::mem::take(&mut *collected.lock().unwrap());
    if let Some(b) = req.body.as_ref() {
        store(task, "countOfBytesSent", Kind::Int, b.len() as u64);
    }
    finish(task_u, session_u, kind, completion, result.map(|_| ()), data, download_path, &req.url, queue_u, delegate_u);
}

const MAY_GO: &str = "URLSession:task:willPerformHTTPRedirection:newRequest:completionHandler:";
const WHO: &str = "URLSession:task:didReceiveChallenge:completionHandler:";
const WHO_OF_ALL: &str = "URLSession:didReceiveChallenge:completionHandler:";
/// What is to be done with an answer that a server gave.
enum Then {
    /// It is the one that was wanted.
    Goes,
    /// The same is asked again, with who the app is.
    Again(http_client::Login),
    /// Another request goes out, which is ours to release.
    Elsewhere(Ptr),
    Ends,
}
/// The server of an address.
fn origin(url: &str) -> String {
    url.splitn(4, '/').take(3).collect::<Vec<_>>().join("/").to_ascii_lowercase()
}
/// What a session's delegate is asked on the way to an answer.
struct Asks {
    task: usize,
    session: usize,
    delegate: usize,
    queue: usize,
    storage: usize,
    failures: usize,
    redirects: usize,
}
impl Asks {
    fn new(task: usize, session: usize, delegate: *mut c_void, queue: *mut c_void, config: *mut c_void) -> Asks {
        let storage = if config.is_null() { 0 } else { load(config, "URLCredentialStorage") as usize };
        Asks { task, session, delegate: delegate as usize, queue: queue as usize, storage, failures: 0, redirects: 0 }
    }
    fn is_asked(&self, what: &str) -> bool {
        self.delegate != 0 && self.queue != 0 && responds(self.delegate as *mut c_void, what)
    }
    /// Asks the delegate, and waits for what it says; none if the task was ended meanwhile. An
    /// object that it gives is ours to release.
    fn ask(&self, what: &'static str, args: Vec<usize>, says: usize, object: usize, cancel: &CancelToken) -> Option<Vec<u64>> {
        let said = Arc::new((Mutex::new(None::<Vec<u64>>), Condvar::new()));
        let theirs = Arc::clone(&said);
        let handler = host_block(says, move |a| {
            let mut g = theirs.0.lock().unwrap();
            if g.is_none() {
                objc_retain(a[object] as *mut c_void);
                *g = Some(a[..says].to_vec());
                theirs.1.notify_all();
            }
        });
        let (delegate, session, h) = (Ptr(self.delegate), Ptr(self.session), Ptr(handler as usize));
        for a in &args {
            objc_retain(*a as *mut c_void);
        }
        on_queue(self.queue as *mut c_void, false, move || {
            let (delegate, session, h) = (delegate, session, h);
            let all: Vec<u64> = [delegate.0, intern_sel(what) as usize, session.0].into_iter().chain(args.iter().copied()).chain([h.0]).map(|a| a as u64).collect();
            let imp = obuntu_abi_objc::runtime::class_getMethodImplementation(obuntu_abi_objc::runtime::object_getClass(delegate.0 as *mut c_void), intern_sel(what));
            obuntu_abi_darwin::guest_call::call_c(imp as usize, &all);
            args.iter().for_each(|a| objc_release(*a as *mut c_void));
        });
        let mut g = said.0.lock().unwrap();
        while g.is_none() && !cancel.is_cancelled() {
            g = said.1.wait_timeout(g, std::time::Duration::from_millis(200)).unwrap().0;
        }
        block_release(handler);
        g.take()
    }
    fn about(&mut self, r: &Response, resp: *mut c_void, cancel: &CancelToken) -> Then {
        match r.status {
            301 | 302 | 303 | 307 | 308 if self.is_asked(MAY_GO) => self.may_go(r, resp, cancel),
            401 => self.who(r, resp, false, cancel),
            407 => self.who(r, resp, true, cancel),
            _ => Then::Goes,
        }
    }
    fn may_go(&mut self, r: &Response, resp: *mut c_void, cancel: &CancelToken) -> Then {
        use crate::support as o;
        const MOST: usize = 16;
        let Some(to) = r.header("location") else { return Then::Goes };
        self.redirects += 1;
        if self.redirects > MOST {
            return Then::Goes;
        }
        let from = o::send(o::class("NSURL"), "URLWithString:", &[o::text(&r.url) as usize]);
        let to = o::send(o::send(o::class("NSURL"), "URLWithString:relativeToURL:", &[o::text(to) as usize, from as usize]), "absoluteURL", &[]);
        if to.is_null() {
            return Then::Goes;
        }
        let old = load(self.task as *mut c_void, "currentRequest") as *mut c_void;
        let new = objc_autorelease(copy_request(old, "NSMutableURLRequest"));
        o::send(new, "setURL:", &[to as usize]);
        let method = str_of(req_method(old, std::ptr::null()));
        // What was sent once is not sent again, unless the server says so.
        if r.status == 303 && method != "HEAD" || matches!(r.status, 301 | 302) && method == "POST" {
            o::send(new, "setHTTPMethod:", &[o::text("GET") as usize]);
            o::send(new, "setHTTPBody:", &[0]);
            o::send(new, "setHTTPBodyStream:", &[0]);
            for k in ["Content-Type", "Content-Length"] {
                o::send(new, "setValue:forHTTPHeaderField:", &[0, o::text(k) as usize]);
            }
        }
        if origin(&r.url) != origin(&str_of(o::send(to, "absoluteString", &[]))) {
            o::send(new, "setValue:forHTTPHeaderField:", &[0, o::text("Authorization") as usize]);
        }
        match self.ask(MAY_GO, vec![self.task, resp as usize, new as usize], 1, 0, cancel) {
            None => Then::Ends,
            // The answer that says where to go is the one the app gets.
            Some(a) if a[0] == 0 => Then::Goes,
            Some(a) => Then::Elsewhere(Ptr(a[0] as usize)),
        }
    }
    fn who(&mut self, r: &Response, resp: *mut c_void, proxy: bool, cancel: &CancelToken) -> Then {
        use crate::{credentials, support as o};
        let Some(q) = credentials::question(&r.headers, proxy) else { return Then::Goes };
        let url = o::send(o::class("NSURL"), "URLWithString:", &[o::text(&r.url) as usize]);
        let space = credentials::space(url, &q);
        let storage = self.storage as *mut c_void;
        let known = if storage.is_null() { o::NIL } else { o::send(storage, "defaultCredentialForProtectionSpace:", &[space as usize]) };
        let failures = self.failures;
        self.failures += 1;
        let login = |c: *mut c_void| credentials::words(c).map(|(user, password)| http_client::Login { user, password, way: q.way, proxy });
        let usual = || if failures == 0 { login(known).map_or(Then::Goes, Then::Again) } else { Then::Goes };
        let Some(what) = [WHO, WHO_OF_ALL].into_iter().find(|w| self.is_asked(w)) else { return usual() };
        let question = credentials::challenge(space, known, failures, resp);
        let args = if what == WHO { vec![self.task, question as usize] } else { vec![question as usize] };
        const USE: u64 = 0;
        const END: u64 = 2;
        let Some(a) = self.ask(what, args, 2, 1, cancel) else { return Then::Ends };
        let given = a[1] as *mut c_void;
        let then = match a[0] {
            USE => match login(given) {
                Some(l) => {
                    if !storage.is_null() {
                        o::send(storage, "setCredential:forProtectionSpace:", &[given as usize, space as usize]);
                    }
                    Then::Again(l)
                }
                None => Then::Goes,
            },
            END => Then::Ends,
            _ => usual(),
        };
        objc_release(given);
        then
    }
}

#[allow(clippy::too_many_arguments)]
/// Tells the progress of a task, if anyone asked for it, how far it is.
fn show_progress(task: *mut c_void) {
    let p = load(task, "progress") as *mut c_void;
    if p.is_null() {
        return;
    }
    let n = |key| load(task, key) as i64;
    crate::support::pooled(|| {
        crate::support::send(p, "setTotalUnitCount:", &[n("countOfBytesExpectedToReceive").max(-1) as usize]);
        crate::support::send(p, "setCompletedUnitCount:", &[n("countOfBytesReceived") as usize]);
    });
}
/// `-progress`: made when it is first asked for; cancelling it cancels the task.
extern "C-unwind" fn task_progress(task: *mut c_void, _: *const c_char) -> *mut c_void {
    use crate::support::{class, send, Weak};
    static MAKING: Mutex<()> = Mutex::new(());
    let _one = MAKING.lock().unwrap_or_else(|e| e.into_inner());
    if load(task, "progress") == 0 {
        let p = send(class("NSProgress"), "discreteProgressWithTotalUnitCount:", &[usize::MAX]);
        let of = Weak::new(task);
        let stop = obuntu_abi_objc::blocks::host_block(0, move |_| {
            send(of.get(), "cancel", &[]);
        });
        send(p, "setCancellationHandler:", &[stop as usize]);
        block_release(stop);
        store(task, "progress", Kind::Strong, p as u64);
        show_progress(task);
    }
    load(task, "progress") as *mut c_void
}
fn finish(
    task_u: usize,
    session_u: usize,
    kind: TaskKind,
    completion: usize,
    result: Result<(), TransferError>,
    data: Vec<u8>,
    download_path: Option<std::path::PathBuf>,
    url: &str,
    queue_u: usize,
    delegate_u: usize,
) {
    let task = task_u as *mut c_void;
    let err = match &result {
        Ok(()) => std::ptr::null_mut(),
        Err(e) => error_from(e, url),
    };
    if !err.is_null() {
        store(task, "error", Kind::Strong, err as u64);
    }
    store(task, "state", Kind::Int, STATE_COMPLETED);
    let resp = load(task, "response") as usize;
    let data_obj = if result.is_ok() && kind != TaskKind::Download { nsdata_from_bytes(&data) as usize } else { 0 };
    let file_url = download_path.as_ref().filter(|_| result.is_ok()).map(|p| crate::url_date::nsurl_file_path(&p.to_string_lossy()) as usize).unwrap_or(0);
    let (err_u, path) = (err as usize, download_path.clone());
    let work = move || {
        let task = task_u as *mut c_void;
        if completion != 0 {
            match kind {
                TaskKind::Download => invoke_block(completion, &[file_url as u64, resp as u64, err_u as u64]),
                _ => invoke_block(completion, &[data_obj as u64, resp as u64, err_u as u64]),
            }
        } else if delegate_u != 0 {
            let delegate = delegate_u as *mut c_void;
            if kind == TaskKind::Download && file_url != 0 && responds(delegate, "URLSession:downloadTask:didFinishDownloadingToURL:") {
                objc_msgSend(delegate, intern_sel("URLSession:downloadTask:didFinishDownloadingToURL:"), session_u, task_u, file_url, 0);
            }
            if responds(delegate, "URLSession:task:didCompleteWithError:") {
                objc_msgSend(delegate, intern_sel("URLSession:task:didCompleteWithError:"), session_u, task_u, err_u, 0);
            }
        }
        // The temporary download file is only valid during the callback.
        if let Some(p) = path {
            let _ = std::fs::remove_file(p);
        }
        for o in [data_obj, file_url, err_u] {
            if o != 0 {
                objc_release(o as *mut c_void);
            }
        }
        if completion != 0 {
            block_release(completion as *mut c_void);
        }
        tasks().lock().unwrap().remove(&task_u);
        objc_release(task);
        objc_release(session_u as *mut c_void);
    };
    if queue_u != 0 {
        on_queue(queue_u as *mut c_void, false, work);
    } else {
        work();
    }
}

// --- NSURLSession ---

fn serial_queue() -> *mut c_void {
    let q = new_obj("NSOperationQueue");
    send(q, "setMaxConcurrentOperationCount:", 1, 0);
    q
}

fn make_session(cls: *mut c_void, config: *mut c_void, delegate: *mut c_void, queue: *mut c_void) -> *mut c_void {
    let s = send(send(cls, "alloc", 0, 0), "init", 0, 0);
    let cfg = if config.is_null() { cfg_default(get_class("NSURLSessionConfiguration") as *mut c_void, std::ptr::null()) } else { config };
    store(s, "configuration", Kind::Copy, cfg as u64);
    // The session keeps its delegate until it is invalidated.
    store(s, "delegate", Kind::Strong, delegate as u64);
    if queue.is_null() {
        let q = serial_queue();
        store(s, "delegateQueue", Kind::Strong, q as u64);
        objc_release(q);
    } else {
        store(s, "delegateQueue", Kind::Strong, queue as u64);
    }
    s
}

extern "C-unwind" fn sess_shared(cls: *mut c_void, _: *const c_char) -> *mut c_void {
    static S: OnceLock<usize> = OnceLock::new();
    *S.get_or_init(|| make_session(cls, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut()) as usize) as *mut c_void
}

extern "C-unwind" fn sess_with_config(cls: *mut c_void, _: *const c_char, config: *mut c_void) -> *mut c_void {
    objc_autorelease(make_session(cls, config, std::ptr::null_mut(), std::ptr::null_mut()))
}

extern "C-unwind" fn sess_with_config_delegate(cls: *mut c_void, _: *const c_char, config: *mut c_void, delegate: *mut c_void, queue: *mut c_void) -> *mut c_void {
    objc_autorelease(make_session(cls, config, delegate, queue))
}

fn invalidate(session: *mut c_void, cancel: bool) {
    if load(session, "invalidated") != 0 {
        return;
    }
    store(session, "invalidated", Kind::Int, 1);
    if cancel {
        for t in session_tasks(session as usize) {
            task_cancel(t as *mut c_void, std::ptr::null());
        }
    }
    let (delegate, queue, _) = session_parts(session);
    let (s, d) = (Ptr(session as usize), Ptr(delegate as usize));
    objc_retain(session);
    let notify = move || {
        let (s, d) = (s, d);
        // Waits for the session's tasks, then tells the delegate and lets it go.
        while !session_tasks(s.0).is_empty() {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let (s2, d2) = (Ptr(s.0), Ptr(d.0));
        let q = load(s.0 as *mut c_void, "delegateQueue") as *mut c_void;
        let tell = move || {
            let (s2, d2) = (s2, d2);
            if d2.0 != 0 && responds(d2.0 as *mut c_void, "URLSession:didBecomeInvalidWithError:") {
                objc_msgSend(d2.0 as *mut c_void, intern_sel("URLSession:didBecomeInvalidWithError:"), s2.0, 0, 0, 0);
            }
            store(s2.0 as *mut c_void, "delegate", Kind::Strong, 0);
            objc_release(s2.0 as *mut c_void);
        };
        if q.is_null() {
            tell();
        } else {
            on_queue(q, false, tell);
        }
    };
    let _ = queue;
    std::thread::spawn(notify);
}

extern "C-unwind" fn sess_invalidate_cancel(s: *mut c_void, _: *const c_char) {
    invalidate(s, true);
}
extern "C-unwind" fn sess_finish_invalidate(s: *mut c_void, _: *const c_char) {
    invalidate(s, false);
}

fn tasks_array(session: *mut c_void, kind: Option<TaskKind>) -> *mut c_void {
    let list: Vec<*mut c_void> = {
        let t = tasks().lock().unwrap();
        t.iter()
            .filter(|(_, c)| c.session == session as usize && c.started && kind.is_none_or(|k| k == c.kind))
            .map(|(&p, _)| p as *mut c_void)
            .collect()
    };
    crate::collections::nsarray_from_vec(list)
}

extern "C-unwind" fn sess_get_all_tasks(s: *mut c_void, _: *const c_char, handler: *mut c_void) {
    let arr = tasks_array(s, None);
    let h = block_copy(handler) as usize;
    let q = load(s, "delegateQueue") as *mut c_void;
    let a = Ptr(arr as usize);
    on_queue(q, false, move || {
        let a = a;
        invoke_block(h, &[a.0 as u64]);
        objc_release(a.0 as *mut c_void);
        block_release(h as *mut c_void);
    });
}

extern "C-unwind" fn sess_get_tasks(s: *mut c_void, _: *const c_char, handler: *mut c_void) {
    let (d, u, l) = (tasks_array(s, Some(TaskKind::Data)), tasks_array(s, Some(TaskKind::Upload)), tasks_array(s, Some(TaskKind::Download)));
    let h = block_copy(handler) as usize;
    let q = load(s, "delegateQueue") as *mut c_void;
    let arrs = [Ptr(d as usize), Ptr(u as usize), Ptr(l as usize)];
    on_queue(q, false, move || {
        let arrs = arrs;
        invoke_block(h, &[arrs[0].0 as u64, arrs[1].0 as u64, arrs[2].0 as u64]);
        for a in &arrs {
            objc_release(a.0 as *mut c_void);
        }
        block_release(h as *mut c_void);
    });
}

/// `-resetWithCompletionHandler:` / `-flushWithCompletionHandler:`: nothing is cached on
/// disk between transfers, so there is nothing to clear or write out before the handler.
extern "C-unwind" fn sess_reset(s: *mut c_void, _: *const c_char, handler: *mut c_void) {
    let h = block_copy(handler) as usize;
    let q = load(s, "delegateQueue") as *mut c_void;
    on_queue(q, false, move || {
        invoke_block(h, &[]);
        block_release(h as *mut c_void);
    });
}

// --- NSURLSessionConfiguration ---

fn configure_defaults(c: *mut c_void) {
    store(c, "HTTPCookieStorage", Kind::Strong, crate::cookies::shared() as u64);
    store(c, "URLCredentialStorage", Kind::Strong, crate::support::send(crate::support::class("NSURLCredentialStorage"), "sharedCredentialStorage", &[]) as u64);
    store(c, "timeoutIntervalForRequest", Kind::Real, 60.0f64.to_bits());
    store(c, "timeoutIntervalForResource", Kind::Real, 604_800.0f64.to_bits());
    store(c, "HTTPMaximumConnectionsPerHost", Kind::Int, 6);
    store(c, "HTTPShouldSetCookies", Kind::Int, 1);
    store(c, "HTTPCookieAcceptPolicy", Kind::Int, 2);
    store(c, "allowsCellularAccess", Kind::Int, 1);
    store(c, "allowsExpensiveNetworkAccess", Kind::Int, 1);
    store(c, "allowsConstrainedNetworkAccess", Kind::Int, 1);
}

extern "C-unwind" fn cfg_default(cls: *mut c_void, _: *const c_char) -> *mut c_void {
    let c = send(send(cls, "alloc", 0, 0), "init", 0, 0);
    configure_defaults(c);
    objc_autorelease(c)
}

/// What a session of this kind gets is gone with it.
extern "C-unwind" fn cfg_passing(cls: *mut c_void, sel: *const c_char) -> *mut c_void {
    let c = cfg_default(cls, sel);
    store(c, "HTTPCookieStorage", Kind::Strong, crate::cookies::passing() as u64);
    let own = new_obj("NSURLCredentialStorage");
    store(c, "URLCredentialStorage", Kind::Strong, own as u64);
    objc_release(own);
    c
}

extern "C-unwind" fn cfg_background(cls: *mut c_void, sel: *const c_char, ident: *mut c_void) -> *mut c_void {
    let c = cfg_default(cls, sel);
    store(c, "identifier", Kind::Copy, ident as u64);
    c
}

const CONFIG_OBJ_KEYS: &[&str] = &["HTTPAdditionalHeaders", "identifier", "sharedContainerIdentifier", "connectionProxyDictionary", "protocolClasses", "HTTPCookieStorage", "URLCache", "URLCredentialStorage"];
const CONFIG_INT_KEYS: &[&str] = &[
    "HTTPMaximumConnectionsPerHost", "HTTPShouldSetCookies", "HTTPCookieAcceptPolicy", "allowsCellularAccess", "allowsExpensiveNetworkAccess",
    "allowsConstrainedNetworkAccess", "requestCachePolicy", "networkServiceType", "waitsForConnectivity", "HTTPShouldUsePipelining",
    "discretionary", "sessionSendsLaunchEvents", "multipathServiceType", "TLSMinimumSupportedProtocolVersion", "TLSMaximumSupportedProtocolVersion",
];
const CONFIG_REAL_KEYS: &[&str] = &["timeoutIntervalForRequest", "timeoutIntervalForResource"];

extern "C-unwind" fn cfg_copy(obj: *mut c_void, _: *const c_char) -> *mut c_void {
    let c = new_obj("NSURLSessionConfiguration");
    for &k in CONFIG_OBJ_KEYS {
        store(c, k, Kind::Strong, load(obj, k));
    }
    for &k in CONFIG_INT_KEYS {
        store(c, k, Kind::Int, load(obj, k));
    }
    for &k in CONFIG_REAL_KEYS {
        store(c, k, Kind::Real, load(obj, k));
    }
    c
}

// --- NSURLConnection ---

extern "C-unwind" fn conn_send_sync(_: *mut c_void, _: *const c_char, req: *mut c_void, resp_out: *mut *mut c_void, err_out: *mut *mut c_void) -> *mut c_void {
    let r = request_from(req, std::ptr::null_mut(), None);
    match http_client::fetch(&r, &CancelToken::default()) {
        Ok((resp, body)) => {
            if !resp_out.is_null() {
                unsafe { *resp_out = objc_autorelease(response_object(&resp)) };
            }
            objc_autorelease(nsdata_from_bytes(&body))
        }
        Err(e) => {
            if !err_out.is_null() {
                unsafe { *err_out = objc_autorelease(error_from(&e, &r.url)) };
            }
            std::ptr::null_mut()
        }
    }
}

extern "C-unwind" fn conn_send_async(_: *mut c_void, _: *const c_char, req: *mut c_void, queue: *mut c_void, handler: *mut c_void) {
    let r = request_from(req, std::ptr::null_mut(), None);
    let h = block_copy(handler) as usize;
    objc_retain(queue);
    let q = queue as usize;
    std::thread::spawn(move || {
        let (resp, data, err) = match http_client::fetch(&r, &CancelToken::default()) {
            Ok((resp, body)) => (response_object(&resp) as usize, nsdata_from_bytes(&body) as usize, 0usize),
            Err(e) => (0, 0, error_from(&e, &r.url) as usize),
        };
        on_queue(q as *mut c_void, false, move || {
            invoke_block(h, &[resp as u64, data as u64, err as u64]);
            for o in [resp, data, err, q] {
                if o != 0 {
                    objc_release(o as *mut c_void);
                }
            }
            block_release(h as *mut c_void);
        });
    });
}

// --- NSHTTPURLResponse additions ---

extern "C-unwind" fn resp_value_for_header(obj: *mut c_void, _: *const c_char, field: *mut c_void) -> *mut c_void {
    let name = str_of(field);
    let headers = send(obj, "allHeaderFields", 0, 0);
    nsdict_to_pairs(headers).unwrap_or_default().into_iter().find(|(k, _)| str_of(*k).eq_ignore_ascii_case(&name)).map(|(_, v)| v).unwrap_or(std::ptr::null_mut())
}

extern "C-unwind" fn resp_suggested_filename(obj: *mut c_void, _: *const c_char) -> *mut c_void {
    let disp = str_of(resp_value_for_header(obj, std::ptr::null(), nsstring_from_str("Content-Disposition")));
    let from_header = disp.split(';').find_map(|p| p.trim().strip_prefix("filename=")).map(|f| f.trim_matches('"').to_string());
    let name = from_header.unwrap_or_else(|| {
        let url = str_of(send(send(obj, "URL", 0, 0), "lastPathComponent", 0, 0));
        if url.is_empty() || url == "/" { "Unknown".into() } else { url }
    });
    objc_autorelease(nsstring_from_str(&name))
}

pub fn register() {
    let ns_obj = get_class("NSObject");
    let req = props::define_class("NSURLRequest", ns_obj);
    add_class_method(req, "requestWithURL:", req_cls_url as *const c_void);
    add_class_method(req, "requestWithURL:cachePolicy:timeoutInterval:", req_cls_url_policy as *const c_void);
    add_method(req, "initWithURL:", req_init_url as *const c_void);
    add_method(req, "initWithURL:cachePolicy:timeoutInterval:", req_init_url_policy as *const c_void);
    add_method(req, "HTTPMethod", req_method as *const c_void);
    add_method(req, "valueForHTTPHeaderField:", req_value_for_header as *const c_void);
    add_method(req, "copyWithZone:", req_copy as *const c_void);
    add_method(req, "mutableCopyWithZone:", req_mutable_copy as *const c_void);
    properties(req, Kind::Copy, &["URL", "HTTPBody", "allHTTPHeaderFields", "mainDocumentURL"]);
    properties(req, Kind::Strong, &["HTTPBodyStream"]);
    property(req, "HTTPMethod", Kind::Copy, Some("_HTTPMethodStorage"), 0);
    add_method(req, "HTTPMethod", req_method as *const c_void);
    property(req, "timeoutInterval", Kind::Real, None, DEFAULT_TIMEOUT.to_bits());
    properties(req, Kind::Int, &["cachePolicy", "networkServiceType", "attribution"]);
    for k in ["HTTPShouldHandleCookies", "allowsCellularAccess", "allowsExpensiveNetworkAccess", "allowsConstrainedNetworkAccess"] {
        property(req, k, Kind::Int, None, 1);
    }
    property(req, "HTTPShouldUsePipelining", Kind::Int, None, 0);

    let mreq = props::define_class("NSMutableURLRequest", req);
    add_method(mreq, "setValue:forHTTPHeaderField:", req_set_value as *const c_void);
    add_method(mreq, "addValue:forHTTPHeaderField:", req_add_value as *const c_void);

    let cfg = props::define_class("NSURLSessionConfiguration", ns_obj);
    add_class_method(cfg, "defaultSessionConfiguration", cfg_default as *const c_void);
    add_class_method(cfg, "ephemeralSessionConfiguration", cfg_passing as *const c_void);
    add_class_method(cfg, "backgroundSessionConfigurationWithIdentifier:", cfg_background as *const c_void);
    add_class_method(cfg, "backgroundSessionConfiguration:", cfg_background as *const c_void);
    add_method(cfg, "copyWithZone:", cfg_copy as *const c_void);
    for &k in CONFIG_OBJ_KEYS {
        // The places things are kept at are one, however many sessions have them.
        let kind = if matches!(k, "HTTPCookieStorage" | "URLCache" | "URLCredentialStorage") { Kind::Strong } else { Kind::Copy };
        property(cfg, k, kind, None, 0);
    }
    for &k in CONFIG_INT_KEYS {
        property(cfg, k, Kind::Int, None, 0);
    }
    for &k in CONFIG_REAL_KEYS {
        property(cfg, k, Kind::Real, None, 0);
    }

    let sess = props::define_class("NSURLSession", ns_obj);
    add_class_method(sess, "sharedSession", sess_shared as *const c_void);
    add_class_method(sess, "sessionWithConfiguration:", sess_with_config as *const c_void);
    add_class_method(sess, "sessionWithConfiguration:delegate:delegateQueue:", sess_with_config_delegate as *const c_void);
    for (sel, imp) in [
        ("dataTaskWithURL:", sess_data_task as *const c_void),
        ("dataTaskWithRequest:", sess_data_task as *const c_void),
        ("dataTaskWithURL:completionHandler:", sess_data_task_handler as *const c_void),
        ("dataTaskWithRequest:completionHandler:", sess_data_task_handler as *const c_void),
        ("uploadTaskWithRequest:fromData:", sess_upload_data as *const c_void),
        ("uploadTaskWithRequest:fromData:completionHandler:", sess_upload_data_handler as *const c_void),
        ("uploadTaskWithRequest:fromFile:", sess_upload_file as *const c_void),
        ("uploadTaskWithRequest:fromFile:completionHandler:", sess_upload_file_handler as *const c_void),
        ("downloadTaskWithURL:", sess_download as *const c_void),
        ("downloadTaskWithRequest:", sess_download as *const c_void),
        ("downloadTaskWithURL:completionHandler:", sess_download_handler as *const c_void),
        ("downloadTaskWithRequest:completionHandler:", sess_download_handler as *const c_void),
        ("invalidateAndCancel", sess_invalidate_cancel as *const c_void),
        ("finishTasksAndInvalidate", sess_finish_invalidate as *const c_void),
        ("getAllTasksWithCompletionHandler:", sess_get_all_tasks as *const c_void),
        ("getTasksWithCompletionHandler:", sess_get_tasks as *const c_void),
        ("resetWithCompletionHandler:", sess_reset as *const c_void),
        ("flushWithCompletionHandler:", sess_reset as *const c_void),
    ] {
        add_method(sess, sel, imp);
    }
    properties(sess, Kind::Copy, &["configuration", "sessionDescription"]);
    properties(sess, Kind::Strong, &["delegate", "delegateQueue"]);

    let task = props::define_class("NSURLSessionTask", ns_obj);
    add_method(task, "resume", task_resume as *const c_void);
    add_method(task, "cancel", task_cancel as *const c_void);
    add_method(task, "suspend", task_suspend as *const c_void);
    add_method(task, "progress", task_progress as *const c_void);
    properties(task, Kind::Copy, &["originalRequest", "currentRequest", "taskDescription"]);
    properties(task, Kind::Strong, &["response", "error", "earliestBeginDate", "delegate"]);
    properties(
        task,
        Kind::Int,
        &["taskIdentifier", "state", "countOfBytesReceived", "countOfBytesSent", "countOfBytesExpectedToSend", "countOfBytesExpectedToReceive", "countOfBytesClientExpectsToSend", "countOfBytesClientExpectsToReceive", "prefersIncrementalDelivery"],
    );
    property(task, "priority", Kind::Real, None, 0.5f32.to_bits() as u64);
    let data_task = props::define_class("NSURLSessionDataTask", task);
    let upload = props::define_class("NSURLSessionUploadTask", data_task);
    let download = props::define_class("NSURLSessionDownloadTask", task);
    let _ = (upload, download);

    let conn = props::define_class("NSURLConnection", ns_obj);
    add_class_method(conn, "sendSynchronousRequest:returningResponse:error:", conn_send_sync as *const c_void);
    add_class_method(conn, "sendAsynchronousRequest:queue:completionHandler:", conn_send_async as *const c_void);
    add_class_method(conn, "canHandleRequest:", conn_can_handle as *const c_void);

    let http = get_class("NSHTTPURLResponse") as *mut ObjcClass;
    add_method(http, "valueForHTTPHeaderField:", resp_value_for_header as *const c_void);
    add_method(get_class("NSURLResponse") as *mut ObjcClass, "suggestedFilename", resp_suggested_filename as *const c_void);

    let proto = props::define_class("NSURLProtocol", ns_obj);
    add_class_method(proto, "registerClass:", url_proto_register as *const c_void);
    add_class_method(proto, "unregisterClass:", url_proto_unregister as *const c_void);
    add_class_method(proto, "canInitWithRequest:", url_proto_can_init as *const c_void);
    add_class_method(proto, "canonicalRequestForRequest:", url_proto_canonical as *const c_void);
    add_class_method(proto, "requestIsCacheEquivalent:toRequest:", url_proto_cache_eq as *const c_void);
    add_class_method(proto, "propertyForKey:inRequest:", url_proto_get_prop as *const c_void);
    add_class_method(proto, "setProperty:forKey:inRequest:", url_proto_set_prop as *const c_void);
    add_class_method(proto, "removePropertyForKey:inRequest:", url_proto_remove_prop as *const c_void);
    properties(proto, Kind::Strong, &["request", "cachedResponse", "client"]);

    let metrics = props::define_class("NSURLSessionTaskMetrics", ns_obj);
    properties(metrics, Kind::Strong, &["transactionMetrics", "taskInterval"]);
    properties(metrics, Kind::Assign, &["redirectCount"]);

    let tx_metrics = props::define_class("NSURLSessionTaskTransactionMetrics", ns_obj);
    properties(
        tx_metrics,
        Kind::Strong,
        &[
            "request", "response", "fetchStartDate", "domainLookupStartDate", "domainLookupEndDate",
            "connectStartDate", "secureConnectionStartDate", "secureConnectionEndDate", "connectEndDate",
            "requestStartDate", "requestEndDate", "responseStartDate", "responseEndDate",
            "networkProtocolName", "localAddress", "remoteAddress", "localPort", "remotePort",
            "negotiatedTLSProtocolVersion", "negotiatedTLSCipherSuite",
        ],
    );
    properties(
        tx_metrics,
        Kind::Assign,
        &[
            "isProxyConnection", "isReusedConnection", "resourceFetchType",
            "countOfRequestHeaderBytesSent", "countOfRequestBodyBytesSent",
            "countOfRequestBodyBytesBeforeEncoding", "countOfResponseHeaderBytesReceived",
            "countOfResponseBodyBytesReceived", "countOfResponseBodyBytesAfterDecoding",
            "isCellular", "isExpensive", "isConstrained", "isMultipath", "domainResolutionProtocol",
        ],
    );
}

fn registered_url_protocols() -> &'static Mutex<Vec<usize>> {
    static CLASSES: OnceLock<Mutex<Vec<usize>>> = OnceLock::new();
    CLASSES.get_or_init(|| Mutex::new(Vec::new()))
}
extern "C-unwind" fn url_proto_register(_: *mut c_void, _: *const c_char, cls: *mut c_void) -> bool {
    if cls.is_null() {
        return false;
    }
    let mut list = registered_url_protocols().lock().unwrap_or_else(|e| e.into_inner());
    let id = cls as usize;
    if !list.contains(&id) {
        list.push(id);
    }
    true
}
extern "C-unwind" fn url_proto_unregister(_: *mut c_void, _: *const c_char, cls: *mut c_void) {
    let mut list = registered_url_protocols().lock().unwrap_or_else(|e| e.into_inner());
    list.retain(|&c| c != cls as usize);
}
extern "C-unwind" fn url_proto_can_init(_: *mut c_void, _: *const c_char, _: *mut c_void) -> bool {
    false
}
extern "C-unwind" fn url_proto_canonical(_: *mut c_void, _: *const c_char, req: *mut c_void) -> *mut c_void {
    req
}
extern "C-unwind" fn url_proto_cache_eq(_: *mut c_void, _: *const c_char, a: *mut c_void, b: *mut c_void) -> bool {
    a == b
}
fn req_props() -> &'static Mutex<HashMap<(usize, String), usize>> {
    static PROPS: OnceLock<Mutex<HashMap<(usize, String), usize>>> = OnceLock::new();
    PROPS.get_or_init(|| Mutex::new(HashMap::new()))
}
extern "C-unwind" fn url_proto_get_prop(_: *mut c_void, _: *const c_char, key: *mut c_void, req: *mut c_void) -> *mut c_void {
    let k = str_of(key);
    req_props().lock().unwrap_or_else(|e| e.into_inner()).get(&(req as usize, k)).copied().unwrap_or(0) as *mut c_void
}
extern "C-unwind" fn url_proto_set_prop(_: *mut c_void, _: *const c_char, val: *mut c_void, key: *mut c_void, req: *mut c_void) {
    let k = str_of(key);
    if !val.is_null() {
        objc_retain(val);
    }
    let prev = req_props().lock().unwrap_or_else(|e| e.into_inner()).insert((req as usize, k), val as usize);
    if let Some(p) = prev.filter(|&p| p != 0) {
        objc_release(p as *mut c_void);
    }
}
extern "C-unwind" fn url_proto_remove_prop(_: *mut c_void, _: *const c_char, key: *mut c_void, req: *mut c_void) {
    let k = str_of(key);
    if let Some(p) = req_props().lock().unwrap_or_else(|e| e.into_inner()).remove(&(req as usize, k)).filter(|&p| p != 0) {
        objc_release(p as *mut c_void);
    }
}

extern "C-unwind" fn conn_can_handle(_: *mut c_void, _: *const c_char, req: *mut c_void) -> bool {
    let url = str_of(send(send(req, "URL", 0, 0), "scheme", 0, 0)).to_ascii_lowercase();
    matches!(url.as_str(), "http" | "https" | "ftp" | "file")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    #[test]
    fn data_task_delivers_response_and_body_to_its_completion_handler() {
        crate::init_foundation_classes();
        if !http_client::available() {
            return;
        }
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut buf = [0u8; 2048];
            let _ = s.read(&mut buf);
            s.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: 7\r\n\r\n{\"a\":1}").unwrap();
        });
        let url_s = nsstring_from_str(&format!("http://127.0.0.1:{port}/x"));
        let url = send(get_class("NSURL") as *mut c_void, "URLWithString:", url_s as usize, 0);
        let req = send(get_class("NSMutableURLRequest") as *mut c_void, "requestWithURL:", url as usize, 0);
        let (k, v) = (nsstring_from_str("Accept"), nsstring_from_str("application/json"));
        send(req, "setValue:forHTTPHeaderField:", v as usize, k as usize);
        assert_eq!(str_of(send(req, "valueForHTTPHeaderField:", nsstring_from_str("accept") as usize, 0)), "application/json");
        let got = Arc::new((Mutex::new(None::<(i64, Vec<u8>, String, bool)>), Condvar::new()));
        let g2 = Arc::clone(&got);
        let handler = host_block(3, move |a| {
            let (data, resp, err) = (a[0] as *mut c_void, a[1] as *mut c_void, a[2] as *mut c_void);
            let status = objc_msgSend(resp, intern_sel("statusCode"), 0, 0, 0, 0) as i64;
            let mime = str_of(send(resp, "MIMEType", 0, 0));
            *g2.0.lock().unwrap() = Some((status, nsdata_to_vec(data).unwrap_or_default(), mime, err.is_null()));
            g2.1.notify_all();
        });
        let session = send(get_class("NSURLSession") as *mut c_void, "sharedSession", 0, 0);
        let task = send(session, "dataTaskWithRequest:completionHandler:", req as usize, handler as usize);
        block_release(handler);
        assert_eq!(load(task, "state"), STATE_SUSPENDED);
        send(task, "resume", 0, 0);
        let mut g = got.0.lock().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while g.is_none() && std::time::Instant::now() < deadline {
            g = got.1.wait_timeout(g, std::time::Duration::from_millis(100)).unwrap().0;
        }
        let (status, body, mime, ok) = g.take().expect("completion handler ran");
        assert_eq!((status, body.as_slice(), mime.as_str(), ok), (200, &b"{\"a\":1}"[..], "application/json", true));
    }
}

#[cfg(test)]
mod asked_tests {
    use super::*;
    use crate::support::{class, methods, pooled, string, text, P};
    use std::io::{BufRead, Write};
    type Id = *mut c_void;

    /// Answers each request by its path, and keeps what was asked.
    fn server() -> (u16, Arc<Mutex<Vec<String>>>) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let (port, seen) = (l.local_addr().unwrap().port(), Arc::new(Mutex::new(Vec::new())));
        let heard = seen.clone();
        std::thread::spawn(move || {
            for s in l.incoming().map_while(Result::ok) {
                let heard = heard.clone();
                std::thread::spawn(move || {
                    let mut lines = std::io::BufReader::new(s.try_clone().unwrap()).lines().map_while(Result::ok);
                    while let Some(first) = lines.next() {
                        let head: Vec<String> = lines.by_ref().take_while(|l| !l.is_empty()).collect();
                        let has = |w: &str| head.iter().any(|h| h.starts_with(w));
                        heard.lock().unwrap().push(format!("{} cookie={} login={}", first.split(' ').nth(1).unwrap_or_default(), has("Cookie: k=v"), has("Authorization: Basic bWU6cHc=")));
                        let answer = match first.split(' ').nth(1).unwrap_or_default() {
                            "/go" => "302 Found\r\nLocation: /there\r\nSet-Cookie: k=v; Path=/\r\nContent-Length: 0",
                            "/shut" if !has("Authorization: Basic bWU6cHc=") => "401 No\r\nWWW-Authenticate: Basic realm=\"x\"\r\nContent-Length: 0",
                            _ => "200 OK\r\nContent-Length: 0",
                        };
                        let _ = (&s).write_all(format!("HTTP/1.1 {answer}\r\n\r\n").as_bytes());
                    }
                });
            }
        });
        (port, seen)
    }
    extern "C-unwind" fn may_go(_: Id, _: *const c_char, _s: Id, _t: Id, r: Id, new: Id, block: Id) {
        assert_eq!(send(r, "statusCode", 0, 0) as usize, 302);
        let stays = str_of(send(send(new, "URL", 0, 0), "path", 0, 0)) != "/there";
        crate::support::call(block, &[if stays { 0 } else { new as u64 }]);
    }
    extern "C-unwind" fn who(_: Id, _: *const c_char, _s: Id, _t: Id, q: Id, block: Id) {
        assert_eq!(string(send(send(q, "protectionSpace", 0, 0), "realm", 0, 0)).as_deref(), Some("x"));
        let failed = send(q, "previousFailureCount", 0, 0) as usize;
        // It is wrong the first time.
        let password = text(if failed == 0 { "no" } else { "pw" });
        let c = crate::support::send(class("NSURLCredential"), "credentialWithUser:password:persistence:", &[text("me") as usize, password as usize, 1]);
        crate::support::call(block, &[0, c as u64]);
    }
    #[test]
    fn a_delegate_is_asked_on_the_way() {
        if !http_client::available() {
            return;
        }
        crate::init_foundation_classes();
        let (port, seen) = server();
        let c = crate::payload::subclass("TestSessionDelegate", "NSObject") as Id;
        methods(c, &[(MAY_GO, may_go as P), (WHO, who as P)]);
        pooled(|| {
            let config = send(class("NSURLSessionConfiguration"), "ephemeralSessionConfiguration", 0, 0);
            let s = crate::support::send(class("NSURLSession"), "sessionWithConfiguration:delegate:delegateQueue:", &[config as usize, send(c, "new", 0, 0) as usize, 0]);
            let get = |path: &str| {
                let url = send(class("NSURL"), "URLWithString:", text(&format!("http://127.0.0.1:{port}{path}")) as usize, 0);
                let (tell, hear) = std::sync::mpsc::channel();
                let tell = Mutex::new(tell);
                let done = host_block(3, move |a| {
                    let _ = tell.lock().unwrap().send(if a[1] == 0 { 0 } else { send(a[1] as Id, "statusCode", 0, 0) as usize });
                });
                send(send(s, "dataTaskWithURL:completionHandler:", url as usize, done as usize), "resume", 0, 0);
                block_release(done);
                hear.recv_timeout(std::time::Duration::from_secs(20)).unwrap()
            };
            assert_eq!((get("/go"), get("/shut")), (200, 200));
            let jar = send(send(s, "configuration", 0, 0), "HTTPCookieStorage", 0, 0);
            assert_eq!(crate::support::list(send(jar, "cookies", 0, 0)).len(), 1);
            assert!(crate::support::list(send(crate::cookies::shared(), "cookies", 0, 0)).is_empty(), "a private session's cookies are its own");
        });
        let seen = seen.lock().unwrap().clone();
        assert_eq!(seen, ["/go cookie=false login=false", "/there cookie=true login=false", "/shut cookie=true login=false", "/shut cookie=true login=false", "/shut cookie=true login=true"]);
    }
}
