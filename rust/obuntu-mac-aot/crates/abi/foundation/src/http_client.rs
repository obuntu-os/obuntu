//! HTTP(S)/FTP/file transfers for the URL loading system, performed by the system's
//! libcurl (loaded at runtime, like the other host libraries the runtime uses).
//!
//! One `Transfer` runs one request to completion on the calling thread: it follows
//! redirects as NSURLSession does by default, shares cookies across the process, streams
//! the body to a callback, honours timeouts and can be cancelled from another thread.
//! Failures map onto `NSURLErrorDomain` codes.

use std::ffi::{c_char, c_int, c_long, c_void, CStr, CString};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

extern "C" {
    fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}

type Easy = *mut c_void;

#[allow(clippy::type_complexity)]
struct Curl {
    easy_init: extern "C" fn() -> Easy,
    easy_setopt: unsafe extern "C" fn(Easy, c_int, ...) -> c_int,
    easy_perform: extern "C" fn(Easy) -> c_int,
    easy_getinfo: unsafe extern "C" fn(Easy, c_int, ...) -> c_int,
    easy_cleanup: extern "C" fn(Easy),
    easy_strerror: extern "C" fn(c_int) -> *const c_char,
    slist_append: extern "C-unwind" fn(*mut c_void, *const c_char) -> *mut c_void,
    slist_free_all: extern "C" fn(*mut c_void),
    share_init: extern "C" fn() -> *mut c_void,
    share_setopt: unsafe extern "C" fn(*mut c_void, c_int, ...) -> c_int,
    share_cleanup: extern "C" fn(*mut c_void) -> c_int,
    getdate: extern "C" fn(*const c_char, *const c_void) -> i64,
    easy_send: extern "C" fn(Easy, *const u8, usize, *mut usize) -> c_int,
    easy_recv: extern "C" fn(Easy, *mut u8, usize, *mut usize) -> c_int,
}

unsafe impl Send for Curl {}
unsafe impl Sync for Curl {}

const CURLOPT_WRITEDATA: c_int = 10001;
const CURLOPT_URL: c_int = 10002;
const CURLOPT_PROXY: c_int = 10004;
const CURLOPT_POSTFIELDS: c_int = 10015;
const CURLOPT_USERAGENT: c_int = 10018;
const CURLOPT_HTTPHEADER: c_int = 10023;
const CURLOPT_HEADERDATA: c_int = 10029;
const CURLOPT_COOKIEFILE: c_int = 10031;
const CURLOPT_CUSTOMREQUEST: c_int = 10036;
const CURLOPT_XFERINFODATA: c_int = 10057;
const CURLOPT_SHARE: c_int = 10100;
const CURLOPT_ACCEPT_ENCODING: c_int = 10102;
const CURLOPT_WRITEFUNCTION: c_int = 20011;
const CURLOPT_HEADERFUNCTION: c_int = 20079;
const CURLOPT_XFERINFOFUNCTION: c_int = 20219;
const CURLOPT_POSTFIELDSIZE_LARGE: c_int = 30120;
const CURLOPT_NOPROGRESS: c_int = 43;
const CURLOPT_NOBODY: c_int = 44;
const CURLOPT_FOLLOWLOCATION: c_int = 52;
const CURLOPT_MAXREDIRS: c_int = 68;
const CURLOPT_NOSIGNAL: c_int = 99;
const CURLOPT_LOW_SPEED_LIMIT: c_int = 19;
const CURLOPT_LOW_SPEED_TIME: c_int = 20;
const CURLOPT_CONNECTTIMEOUT_MS: c_int = 156;
const CURLINFO_EFFECTIVE_URL: c_int = 0x100000 + 1;
const CURLINFO_RESPONSE_CODE: c_int = 0x200000 + 2;
const CURLSHOPT_SHARE: c_int = 1;
const CURL_LOCK_DATA_COOKIE: c_int = 2;
const CURL_LOCK_DATA_DNS: c_int = 3;
const CURL_LOCK_DATA_SSL_SESSION: c_int = 4;

fn curl() -> Option<&'static Curl> {
    static C: OnceLock<Option<Curl>> = OnceLock::new();
    C.get_or_init(|| unsafe {
        let mut h = dlopen(c"libcurl.so.4".as_ptr(), 2);
        if h.is_null() {
            h = dlopen(c"libcurl-gnutls.so.4".as_ptr(), 2);
        }
        if h.is_null() {
            return None;
        }
        macro_rules! sym {
            ($n:literal) => {{
                let p = dlsym(h, concat!($n, "\0").as_ptr() as *const c_char);
                if p.is_null() {
                    return None;
                }
                std::mem::transmute::<*mut c_void, _>(p)
            }};
        }
        let global_init: extern "C" fn(c_long) -> c_int = sym!("curl_global_init");
        global_init(3); // CURL_GLOBAL_ALL
        Some(Curl {
            easy_init: sym!("curl_easy_init"),
            easy_setopt: sym!("curl_easy_setopt"),
            easy_perform: sym!("curl_easy_perform"),
            easy_getinfo: sym!("curl_easy_getinfo"),
            easy_cleanup: sym!("curl_easy_cleanup"),
            easy_strerror: sym!("curl_easy_strerror"),
            slist_append: sym!("curl_slist_append"),
            slist_free_all: sym!("curl_slist_free_all"),
            easy_send: sym!("curl_easy_send"),
            easy_recv: sym!("curl_easy_recv"),
            share_init: sym!("curl_share_init"),
            share_setopt: sym!("curl_share_setopt"),
            share_cleanup: sym!("curl_share_cleanup"),
            getdate: sym!("curl_getdate"),
        })
    })
    .as_ref()
}

/// The cookies that some transfers have in common, with the names and the secure sessions of the
/// servers they went to.
pub struct Jar(usize);
impl Jar {
    pub fn new() -> Jar {
        let Some(c) = curl() else { return Jar(0) };
        let share = (c.share_init)();
        if !share.is_null() {
            const LOCK: c_int = 3;
            const UNLOCK: c_int = 4;
            let lock: extern "C" fn(*mut c_void, c_int, c_int, *mut c_void) = share_lock;
            let unlock: extern "C" fn(*mut c_void, c_int, *mut c_void) = share_unlock;
            unsafe {
                (c.share_setopt)(share, LOCK, lock);
                (c.share_setopt)(share, UNLOCK, unlock);
                for d in [CURL_LOCK_DATA_COOKIE, CURL_LOCK_DATA_DNS, CURL_LOCK_DATA_SSL_SESSION] {
                    (c.share_setopt)(share, CURLSHOPT_SHARE, d);
                }
            }
        }
        Jar(share as usize)
    }
    fn with<R>(&self, f: impl FnOnce(&Curl, Easy) -> R) -> Option<R> {
        let c = curl().filter(|_| self.0 != 0)?;
        let easy = (c.easy_init)();
        if easy.is_null() {
            return None;
        }
        unsafe {
            (c.easy_setopt)(easy, CURLOPT_COOKIEFILE, c"".as_ptr());
            (c.easy_setopt)(easy, CURLOPT_SHARE, self.0 as *mut c_void);
        }
        let r = f(c, easy);
        (c.easy_cleanup)(easy);
        Some(r)
    }
    /// The cookies in it, each a line of a file of cookies.
    pub fn lines(&self) -> Vec<String> {
        const COOKIELIST: c_int = 0x400000 + 28;
        #[repr(C)]
        struct Entry {
            data: *const c_char,
            next: *const Entry,
        }
        self.with(|c, easy| {
            let mut first: *mut c_void = std::ptr::null_mut();
            unsafe { (c.easy_getinfo)(easy, COOKIELIST, &mut first as *mut *mut c_void) };
            let (mut at, mut all) = (first as *const Entry, Vec::new());
            while let Some(e) = unsafe { at.as_ref() } {
                all.push(unsafe { CStr::from_ptr(e.data) }.to_string_lossy().into_owned());
                at = e.next;
            }
            (c.slist_free_all)(first);
            all
        })
        .unwrap_or_default()
    }
    /// Puts one in; one that is out of date takes the one like it out.
    pub fn put(&self, line: &str) {
        const COOKIELIST: c_int = 10135;
        let Ok(line) = CString::new(line) else { return };
        self.with(|c, easy| unsafe { (c.easy_setopt)(easy, COOKIELIST, line.as_ptr()) });
    }
}
impl Default for Jar {
    fn default() -> Jar {
        Jar::new()
    }
}
impl Drop for Jar {
    fn drop(&mut self) {
        if let Some(c) = curl().filter(|_| self.0 != 0) {
            (c.share_cleanup)(self.0 as *mut c_void);
        }
    }
}
/// The seconds since 1970 of a date in any of the ways that servers write one.
pub fn date_of(words: &str) -> Option<i64> {
    let words = CString::new(words).ok()?;
    Some((curl()?.getdate)(words.as_ptr(), std::ptr::null())).filter(|t| *t > 0)
}

/// One lock per shared data kind, as libcurl's share interface requires.
fn share_locks() -> &'static [parking::RawLock; 8] {
    static L: OnceLock<[parking::RawLock; 8]> = OnceLock::new();
    L.get_or_init(Default::default)
}

mod parking {
    use std::sync::{Condvar, Mutex};

    /// A lock that can be released from a different call than the one that took it.
    #[derive(Default)]
    pub struct RawLock {
        held: Mutex<bool>,
        cv: Condvar,
    }

    impl RawLock {
        pub fn lock(&self) {
            let mut g = self.held.lock().unwrap();
            while *g {
                g = self.cv.wait(g).unwrap();
            }
            *g = true;
        }
        pub fn unlock(&self) {
            *self.held.lock().unwrap() = false;
            self.cv.notify_one();
        }
    }
}

extern "C" fn share_lock(_h: *mut c_void, data: c_int, _access: c_int, _u: *mut c_void) {
    share_locks()[(data as usize) & 7].lock();
}

extern "C" fn share_unlock(_h: *mut c_void, data: c_int, _u: *mut c_void) {
    share_locks()[(data as usize) & 7].unlock();
}

pub fn available() -> bool {
    curl().is_some()
}

/// What to send.
#[derive(Clone, Debug, Default)]
pub struct Request {
    pub url: String,
    pub method: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
    /// Seconds without progress before the request fails (`timeoutInterval`).
    pub timeout: f64,
    /// Where its cookies come from and go to; without one it has none.
    pub jar: Option<Arc<Jar>>,
    /// Who the app is, its password, and the ways to say so that the server knows.
    pub login: Option<Login>,
    /// The app is asked before another address is gone to.
    pub stays: bool,
}
#[derive(Clone)]
pub struct Login {
    pub user: String,
    pub password: String,
    pub way: i64,
    pub proxy: bool,
}
impl std::fmt::Debug for Login {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        // Not what is secret.
        write!(f, "Login by {}", self.way)
    }
}
impl std::fmt::Debug for Jar {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("Jar")
    }
}

/// The final response after redirects.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Response {
    pub url: String,
    pub status: i64,
    pub headers: Vec<(String, String)>,
}

impl Response {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().rev().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
}

/// A failed transfer as an `NSURLErrorDomain` code and description.
#[derive(Clone, Debug, PartialEq)]
pub struct TransferError {
    pub code: i64,
    pub message: String,
}

pub const NSURL_ERROR_CANCELLED: i64 = -999;
pub const NSURL_ERROR_BAD_URL: i64 = -1000;
pub const NSURL_ERROR_TIMED_OUT: i64 = -1001;
pub const NSURL_ERROR_UNSUPPORTED_URL: i64 = -1002;
pub const NSURL_ERROR_CANNOT_FIND_HOST: i64 = -1003;
pub const NSURL_ERROR_CANNOT_CONNECT_TO_HOST: i64 = -1004;
pub const NSURL_ERROR_NETWORK_CONNECTION_LOST: i64 = -1005;
pub const NSURL_ERROR_TOO_MANY_REDIRECTS: i64 = -1007;
pub const NSURL_ERROR_NOT_CONNECTED: i64 = -1009;
pub const NSURL_ERROR_BAD_SERVER_RESPONSE: i64 = -1011;
pub const NSURL_ERROR_FILE_DOES_NOT_EXIST: i64 = -1100;
pub const NSURL_ERROR_SECURE_CONNECTION_FAILED: i64 = -1200;
pub const NSURL_ERROR_SERVER_CERTIFICATE_UNTRUSTED: i64 = -1202;
pub const NSURL_ERROR_UNKNOWN: i64 = -1;

/// libcurl result code -> NSURLError code.
pub fn nsurl_error_for_curl(code: c_int) -> i64 {
    match code {
        1 => NSURL_ERROR_UNSUPPORTED_URL,
        3 => NSURL_ERROR_BAD_URL,
        5 | 6 => NSURL_ERROR_CANNOT_FIND_HOST,
        7 => NSURL_ERROR_CANNOT_CONNECT_TO_HOST,
        28 => NSURL_ERROR_TIMED_OUT,
        37 => NSURL_ERROR_FILE_DOES_NOT_EXIST,
        42 => NSURL_ERROR_CANCELLED,
        47 => NSURL_ERROR_TOO_MANY_REDIRECTS,
        52 => NSURL_ERROR_BAD_SERVER_RESPONSE,
        55 | 56 => NSURL_ERROR_NETWORK_CONNECTION_LOST,
        60 | 77 | 83 => NSURL_ERROR_SERVER_CERTIFICATE_UNTRUSTED,
        35 | 53 | 54 | 58 | 59 | 64 | 66 | 80 | 90 | 91 => NSURL_ERROR_SECURE_CONNECTION_FAILED,
        _ => NSURL_ERROR_UNKNOWN,
    }
}

/// Cancellation flag shared with whoever may cancel the transfer.
#[derive(Clone, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

struct Ctx<'a> {
    on_response: &'a mut dyn FnMut(&Response) -> bool,
    on_data: &'a mut dyn FnMut(&[u8]) -> bool,
    headers: Vec<(String, String)>,
    status_line_seen: bool,
    response_delivered: bool,
    stopped_by_caller: bool,
    /// One came, with this answer or on the way to it.
    got_cookies: bool,
    cancel: CancelToken,
    easy: Easy,
    url: String,
}

/// The response as received so far (status, effective URL and the final header block).
fn current_response(ctx: &Ctx) -> Response {
    let mut status: c_long = 0;
    let mut eff: *const c_char = std::ptr::null();
    if let Some(c) = curl() {
        unsafe {
            (c.easy_getinfo)(ctx.easy, CURLINFO_RESPONSE_CODE, &mut status as *mut c_long);
            (c.easy_getinfo)(ctx.easy, CURLINFO_EFFECTIVE_URL, &mut eff as *mut *const c_char);
        }
    }
    let url = if eff.is_null() { ctx.url.clone() } else { unsafe { CStr::from_ptr(eff) }.to_string_lossy().into_owned() };
    Response { url, status: status as i64, headers: ctx.headers.clone() }
}

/// Delivers the response once, before any body; false stops the transfer.
fn deliver_response(ctx: &mut Ctx) -> bool {
    if ctx.response_delivered {
        return true;
    }
    ctx.response_delivered = true;
    let r = current_response(ctx);
    let go = (ctx.on_response)(&r);
    if !go {
        ctx.stopped_by_caller = true;
    }
    go
}

extern "C" fn write_cb(ptr: *const u8, size: usize, n: usize, ud: *mut c_void) -> usize {
    let ctx = unsafe { &mut *(ud as *mut Ctx) };
    let len = size * n;
    if ctx.cancel.is_cancelled() {
        return 0;
    }
    if !deliver_response(ctx) {
        return 0;
    }
    let data = if len == 0 { &[][..] } else { unsafe { std::slice::from_raw_parts(ptr, len) } };
    if (ctx.on_data)(data) {
        len
    } else {
        ctx.stopped_by_caller = true;
        0
    }
}

extern "C" fn header_cb(ptr: *const u8, size: usize, n: usize, ud: *mut c_void) -> usize {
    let ctx = unsafe { &mut *(ud as *mut Ctx) };
    let len = size * n;
    let line = String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(ptr, len) });
    let line = line.trim_end_matches(['\r', '\n']);
    if line.starts_with("HTTP/") {
        // A new response (after a redirect or a 100 Continue) replaces the previous headers.
        ctx.headers.clear();
        ctx.status_line_seen = true;
    } else if let Some((k, v)) = line.split_once(':') {
        ctx.got_cookies |= k.trim().eq_ignore_ascii_case("set-cookie");
        ctx.headers.push((k.trim().to_string(), v.trim().to_string()));
    }
    len
}

extern "C" fn progress_cb(ud: *mut c_void, _dt: i64, _dn: i64, _ut: i64, _un: i64) -> c_int {
    let ctx = unsafe { &*(ud as *const Ctx) };
    ctx.cancel.is_cancelled() as c_int
}

/// The User-Agent CFNetwork sends: `<app>/<version> CFNetwork Darwin`.
fn default_user_agent() -> String {
    static UA: OnceLock<String> = OnceLock::new();
    UA.get_or_init(|| {
        let exe = std::env::args().next().unwrap_or_default();
        let name = std::path::Path::new(&exe).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "App".into());
        format!("{name} CFNetwork/1568 Darwin/24.0.0")
    })
    .clone()
}

/// `OBUNTU_MAC_TRACE_HTTP=1` lists the requests apps make and how each ended.
fn trace() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("OBUNTU_MAC_TRACE_HTTP").is_some())
}

/// Performs `req`: `on_response` sees the final response before any body bytes (return
/// false to stop), then `on_data` receives the body as it arrives (return false to stop).
/// A transfer the caller stopped completes as `NSURLErrorCancelled`.
pub fn perform(
    req: &Request,
    cancel: &CancelToken,
    on_response: &mut dyn FnMut(&Response) -> bool,
    on_data: &mut dyn FnMut(&[u8]) -> bool,
) -> Result<Response, TransferError> {
    let Some(c) = curl() else {
        return Err(TransferError { code: NSURL_ERROR_NOT_CONNECTED, message: "The network library (libcurl) is not installed.".into() });
    };
    let Ok(url) = CString::new(req.url.clone()) else {
        return Err(TransferError { code: NSURL_ERROR_BAD_URL, message: "unsupported URL".into() });
    };
    let proxy = CString::new(crate::proxies::for_transfer(&req.url)).unwrap_or_default();
    let easy = (c.easy_init)();
    if easy.is_null() {
        return Err(TransferError { code: NSURL_ERROR_UNKNOWN, message: "could not start a transfer".into() });
    }
    let mut ctx = Ctx {
        on_response,
        on_data,
        headers: Vec::new(),
        status_line_seen: false,
        response_delivered: false,
        stopped_by_caller: false,
        got_cookies: false,
        cancel: cancel.clone(),
        easy,
        url: req.url.clone(),
    };
    let ctx_ptr = &mut ctx as *mut Ctx as *mut c_void;
    let method = if req.method.is_empty() { "GET".to_string() } else { req.method.to_ascii_uppercase() };
    let method_c = CString::new(method.clone()).unwrap_or_default();
    let ua = CString::new(default_user_agent()).unwrap_or_default();
    let mut slist: *mut c_void = std::ptr::null_mut();
    let mut have_ua = false;
    for (k, v) in &req.headers {
        if k.eq_ignore_ascii_case("user-agent") {
            have_ua = true;
        }
        if let Ok(line) = CString::new(format!("{k}: {v}")) {
            slist = (c.slist_append)(slist, line.as_ptr());
        }
    }
    // A request with a body but no Content-Type is sent as a form, as CFNetwork does.
    if req.body.is_some() && !req.headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("content-type")) {
        slist = (c.slist_append)(slist, c"Content-Type: application/x-www-form-urlencoded".as_ptr());
    }
    slist = (c.slist_append)(slist, c"Expect:".as_ptr());
    let timeout_ms = if req.timeout > 0.0 { (req.timeout * 1000.0) as c_long } else { 60_000 };
    unsafe {
        (c.easy_setopt)(easy, CURLOPT_URL, url.as_ptr());
        (c.easy_setopt)(easy, CURLOPT_PROXY, proxy.as_ptr());
        (c.easy_setopt)(easy, CURLOPT_NOSIGNAL, 1 as c_long);
        (c.easy_setopt)(easy, CURLOPT_FOLLOWLOCATION, c_long::from(!req.stays));
        (c.easy_setopt)(easy, CURLOPT_MAXREDIRS, 16 as c_long);
        (c.easy_setopt)(easy, CURLOPT_ACCEPT_ENCODING, c"".as_ptr());
        if let Some(jar) = req.jar.as_ref().filter(|j| j.0 != 0) {
            (c.easy_setopt)(easy, CURLOPT_COOKIEFILE, c"".as_ptr());
            (c.easy_setopt)(easy, CURLOPT_SHARE, jar.0 as *mut c_void);
        }
        if let Some(l) = &req.login {
            const USER: c_int = 10173;
            const PASSWORD: c_int = 10174;
            const WAY: c_int = 107;
            const PROXY_USER: c_int = 10175;
            const PROXY_PASSWORD: c_int = 10176;
            const PROXY_WAY: c_int = 111;
            let (user, password, way) = if l.proxy { (PROXY_USER, PROXY_PASSWORD, PROXY_WAY) } else { (USER, PASSWORD, WAY) };
            for (what, words) in [(user, &l.user), (password, &l.password)] {
                // libcurl has its own copy of both.
                let words = CString::new(words.as_str()).unwrap_or_default();
                (c.easy_setopt)(easy, what, words.as_ptr());
            }
            (c.easy_setopt)(easy, way, l.way as c_long);
        }
        (c.easy_setopt)(easy, CURLOPT_CONNECTTIMEOUT_MS, timeout_ms);
        // NSURLSession's timeoutInterval is an idle timeout: fail when nothing arrives for
        // that long (less than one byte a second over the interval).
        (c.easy_setopt)(easy, CURLOPT_LOW_SPEED_LIMIT, 1 as c_long);
        (c.easy_setopt)(easy, CURLOPT_LOW_SPEED_TIME, (timeout_ms / 1000).max(1));
        if !have_ua {
            (c.easy_setopt)(easy, CURLOPT_USERAGENT, ua.as_ptr());
        }
        (c.easy_setopt)(easy, CURLOPT_HTTPHEADER, slist);
        (c.easy_setopt)(easy, CURLOPT_WRITEFUNCTION, write_cb as extern "C" fn(*const u8, usize, usize, *mut c_void) -> usize);
        (c.easy_setopt)(easy, CURLOPT_WRITEDATA, ctx_ptr);
        (c.easy_setopt)(easy, CURLOPT_HEADERFUNCTION, header_cb as extern "C" fn(*const u8, usize, usize, *mut c_void) -> usize);
        (c.easy_setopt)(easy, CURLOPT_HEADERDATA, ctx_ptr);
        (c.easy_setopt)(easy, CURLOPT_XFERINFOFUNCTION, progress_cb as extern "C" fn(*mut c_void, i64, i64, i64, i64) -> c_int);
        (c.easy_setopt)(easy, CURLOPT_XFERINFODATA, ctx_ptr);
        (c.easy_setopt)(easy, CURLOPT_NOPROGRESS, 0 as c_long);
        if method == "HEAD" {
            (c.easy_setopt)(easy, CURLOPT_NOBODY, 1 as c_long);
        } else if method != "GET" || req.body.is_some() {
            (c.easy_setopt)(easy, CURLOPT_CUSTOMREQUEST, method_c.as_ptr());
        }
        if let Some(body) = &req.body {
            (c.easy_setopt)(easy, CURLOPT_POSTFIELDSIZE_LARGE, body.len() as i64);
            (c.easy_setopt)(easy, CURLOPT_POSTFIELDS, body.as_ptr());
        }
    }
    let rc = (c.easy_perform)(easy);
    if rc == 0 && !deliver_response(&mut ctx) {
        ctx.stopped_by_caller = true;
    }
    let result = if rc == 0 && !ctx.stopped_by_caller {
        Ok(current_response(&ctx))
    } else {
        let code = if cancel.is_cancelled() || ctx.stopped_by_caller { NSURL_ERROR_CANCELLED } else { nsurl_error_for_curl(rc) };
        let message = unsafe { CStr::from_ptr((c.easy_strerror)(rc)) }.to_string_lossy().into_owned();
        Err(TransferError { code, message })
    };
    (c.slist_free_all)(slist);
    (c.easy_cleanup)(easy);
    if let Some(jar) = req.jar.as_ref().filter(|_| ctx.got_cookies) {
        crate::cookies::save(jar);
    }
    if trace() {
        let outcome = match &result {
            Ok(r) => r.status.to_string(),
            Err(e) => format!("error {}: {}", e.code, e.message),
        };
        // Without the query, which may hold secrets.
        eprintln!("[http] {method} {} -> {outcome}", req.url.split('?').next().unwrap_or_default());
    }
    result
}

/// Collects a whole response body.
pub fn fetch(req: &Request, cancel: &CancelToken) -> Result<(Response, Vec<u8>), TransferError> {
    let body = Mutex::new(Vec::new());
    let mut sink = |d: &[u8]| {
        body.lock().unwrap().extend_from_slice(d);
        true
    };
    let resp = perform(req, cancel, &mut |_| true, &mut sink)?;
    Ok((resp, body.into_inner().unwrap()))
}

/// A connection to a host, for streams.
pub struct Dial<'a> {
    pub host: &'a str,
    pub port: u16,
    pub secure: bool,
    /// Who the other side has to show that it is, if not the host.
    pub name: Option<&'a str>,
    /// Whether it has to show that at all.
    pub checks: bool,
}
/// An open connection, or a socket an app has one with.
pub struct Line {
    /// libcurl's, or 0. It may be used by one thread at a time.
    easy: Mutex<usize>,
    fd: c_int,
}
type LineError = (c_int, String);
#[allow(clashing_extern_declarations)]
extern "C" {
    fn recv(fd: c_int, to: *mut u8, n: usize, flags: c_int) -> isize;
    #[link_name = "send"]
    fn send_to(fd: c_int, from: *const u8, n: usize, flags: c_int) -> isize;
    fn poll(fds: *mut PollFd, n: u64, ms: c_int) -> c_int;
    fn close(fd: c_int) -> c_int;
}
#[repr(C)]
struct PollFd {
    fd: c_int,
    events: i16,
    revents: i16,
}
const AGAIN: c_int = 81;
const LOST: c_int = 56;
impl Line {
    pub fn of_socket(fd: c_int) -> Line {
        Line { easy: Mutex::new(0), fd }
    }
    pub fn dial(d: &Dial) -> Result<Line, LineError> {
        const CONNECT_ONLY: c_int = 141;
        const CONNECT_TO: c_int = 10243;
        const VERIFY_PEER: c_int = 64;
        const VERIFY_HOST: c_int = 81;
        const ENABLE_ALPN: c_int = 226;
        const TUNNEL: c_int = 61;
        const ACTIVE_SOCKET: c_int = 0x500000 + 44;
        let c = curl().ok_or((7, "The network library (libcurl) is not installed.".to_owned()))?;
        let bracketed = |h: &str| if h.contains(':') { format!("[{h}]") } else { h.to_owned() };
        let shown = d.name.filter(|_| d.secure).unwrap_or(d.host);
        let url = format!("{}://{}:{}", if d.secure { "https" } else { "http" }, bracketed(shown), d.port);
        let through = format!("::{}:{}", bracketed(d.host), d.port);
        let bad = |_| (6, "The host's name is not one.".to_owned());
        let (url, through) = (CString::new(url).map_err(bad)?, CString::new(through).map_err(bad)?);
        let easy = (c.easy_init)();
        if easy.is_null() {
            return Err((7, "could not start a connection".into()));
        }
        let mut fd: c_int = -1;
        let to = (c.slist_append)(std::ptr::null_mut(), through.as_ptr());
        let code = unsafe {
            (c.easy_setopt)(easy, CURLOPT_URL, url.as_ptr());
            (c.easy_setopt)(easy, CURLOPT_NOSIGNAL, 1 as c_long);
            (c.easy_setopt)(easy, CONNECT_ONLY, 1 as c_long);
            (c.easy_setopt)(easy, TUNNEL, 1 as c_long);
            (c.easy_setopt)(easy, ENABLE_ALPN, 0 as c_long);
            (c.easy_setopt)(easy, CONNECT_TO, to);
            (c.easy_setopt)(easy, CURLOPT_CONNECTTIMEOUT_MS, 60_000 as c_long);
            if !d.checks {
                (c.easy_setopt)(easy, VERIFY_PEER, 0 as c_long);
                (c.easy_setopt)(easy, VERIFY_HOST, 0 as c_long);
            }
            let code = (c.easy_perform)(easy);
            (c.easy_getinfo)(easy, ACTIVE_SOCKET, &mut fd as *mut c_int);
            code
        };
        let line = Line { easy: Mutex::new(easy as usize), fd };
        (c.slist_free_all)(to);
        if code != 0 || fd < 0 {
            return Err((if code == 0 { 7 } else { code }, unsafe { CStr::from_ptr((c.easy_strerror)(code)) }.to_string_lossy().into_owned()));
        }
        Ok(line)
    }
    pub fn fd(&self) -> c_int {
        self.fd
    }
    fn failed(&self, code: c_int) -> LineError {
        let text = curl().map_or(String::new(), |c| unsafe { CStr::from_ptr((c.easy_strerror)(code)) }.to_string_lossy().into_owned());
        (code, text)
    }
    /// The bytes that came: `Some(0)` at the end, `None` when there are none now.
    pub fn receive(&self, to: &mut [u8]) -> Result<Option<usize>, LineError> {
        let easy = self.easy.lock().unwrap_or_else(|e| e.into_inner());
        if *easy == 0 {
            const DONT_WAIT: c_int = 0x40;
            let n = unsafe { recv(self.fd, to.as_mut_ptr(), to.len(), DONT_WAIT) };
            return self.moved(n);
        }
        let c = curl().ok_or((LOST, String::new()))?;
        let mut n = 0;
        match (c.easy_recv)(*easy as Easy, to.as_mut_ptr(), to.len(), &mut n) {
            0 => Ok(Some(n)),
            AGAIN => Ok(None),
            e => Err(self.failed(e)),
        }
    }
    fn moved(&self, n: isize) -> Result<Option<usize>, LineError> {
        if n >= 0 {
            return Ok(Some(n as usize));
        }
        let e = std::io::Error::last_os_error();
        match e.kind() {
            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted => Ok(None),
            _ => Err((LOST, e.to_string())),
        }
    }
    /// How many bytes went, or `None` when none can now.
    pub fn send(&self, from: &[u8]) -> Result<Option<usize>, LineError> {
        let easy = self.easy.lock().unwrap_or_else(|e| e.into_inner());
        if *easy == 0 {
            const DONT_WAIT_OR_SIGNAL: c_int = 0x4040;
            let n = unsafe { send_to(self.fd, from.as_ptr(), from.len(), DONT_WAIT_OR_SIGNAL) };
            return self.moved(n);
        }
        let c = curl().ok_or((LOST, String::new()))?;
        let mut n = 0;
        match (c.easy_send)(*easy as Easy, from.as_ptr(), from.len(), &mut n) {
            0 => Ok(Some(n)),
            AGAIN => Ok(None),
            e => Err(self.failed(e)),
        }
    }
    /// Waits until it can be read from or written to.
    pub fn wait(&self, read: bool, write: bool, ms: c_int) -> (bool, bool) {
        const IN: i16 = 1;
        const OUT: i16 = 4;
        let mut p = PollFd { fd: self.fd, events: read as i16 * IN | write as i16 * OUT, revents: 0 };
        let n = unsafe { poll(&mut p, 1, ms) };
        let wrong = p.revents & !(IN | OUT) != 0;
        (n > 0 && read && (p.revents & IN != 0 || wrong), n > 0 && write && (p.revents & OUT != 0 || wrong))
    }
    /// Ends it; an app's own socket only if that is wanted.
    pub fn end(&self, closes: bool) {
        let easy = std::mem::take(&mut *self.easy.lock().unwrap_or_else(|e| e.into_inner()));
        if easy != 0 {
            if let Some(c) = curl() {
                (c.easy_cleanup)(easy as Easy);
            }
        } else if closes {
            unsafe { close(self.fd) };
        }
    }
}
impl Drop for Line {
    fn drop(&mut self) {
        self.end(false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    /// Serves one canned HTTP response on a local port and returns what the client sent.
    fn one_shot_server(response: &'static [u8]) -> (u16, std::thread::JoinHandle<Vec<u8>>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let h = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            s.set_read_timeout(Some(std::time::Duration::from_millis(500))).unwrap();
            let mut got = Vec::new();
            let mut buf = [0u8; 4096];
            while let Ok(n) = s.read(&mut buf) {
                if n == 0 {
                    break;
                }
                got.extend_from_slice(&buf[..n]);
                if got.windows(4).any(|w| w == b"\r\n\r\n") && (!got.starts_with(b"POST") || got.ends_with(b"hello")) {
                    break;
                }
            }
            s.write_all(response).unwrap();
            got
        });
        (port, h)
    }

    #[test]
    fn get_and_post_round_trip_through_libcurl() {
        if !available() {
            eprintln!("libcurl not installed; skipping");
            return;
        }
        let (port, srv) = one_shot_server(b"HTTP/1.1 201 Created\r\nContent-Type: text/plain\r\nX-Test: yes\r\nContent-Length: 2\r\n\r\nok");
        let req = Request {
            url: format!("http://127.0.0.1:{port}/p?q=1"),
            method: "POST".into(),
            headers: vec![("X-Req".into(), "1".into())],
            body: Some(b"hello".to_vec()),
            timeout: 5.0,
            ..Default::default()
        };
        let (resp, body) = fetch(&req, &CancelToken::default()).unwrap();
        assert_eq!(resp.status, 201);
        assert_eq!(resp.header("x-test"), Some("yes"));
        assert_eq!(body, b"ok");
        let sent = String::from_utf8_lossy(&srv.join().unwrap()).into_owned();
        assert!(sent.starts_with("POST /p?q=1 HTTP/1.1"), "{sent}");
        assert!(sent.contains("X-Req: 1") && sent.ends_with("hello"), "{sent}");

        let refused = Request { url: "http://127.0.0.1:1/".into(), method: "GET".into(), timeout: 2.0, ..Default::default() };
        let err = fetch(&refused, &CancelToken::default()).unwrap_err();
        assert_eq!(err.code, NSURL_ERROR_CANNOT_CONNECT_TO_HOST);
    }
}
