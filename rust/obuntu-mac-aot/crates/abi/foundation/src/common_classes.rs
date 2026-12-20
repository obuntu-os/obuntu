//! High-frequency Foundation classes shared across macOS apps: `NSURLRequest`,
//! `NSMutableURLRequest`, `NSURLSessionConfiguration`, `NSURLCache`, `NSNumberFormatter`,
//! `NSPipe`, `NSFileHandle`, `NSPredicate`, `NSProgress`, `NSPropertyListSerialization`,
//! `NSRegularExpression`, `NSScanner`, and `NSTask`.

use crate::collections::{nsarray_from_vec, nsdict_from_pairs};
use crate::payload::{add_class_method, add_method, define_class, get_class};
use crate::strings::{nsstring_from_str, nsstring_to_string};
use crate::values::{nsdata_from_bytes, nsdata_to_vec, nsnumber_double, nsnumber_to_val, NumberVal};
use obuntu_abi_objc::runtime::{objc_alloc_init, objc_msgSend, ObjcClass};

fn alloc_of(name: &str) -> *mut c_void {
    let cls = get_class(name);
    if cls.is_null() { std::ptr::null_mut() } else { objc_alloc_init(cls) }
}

fn register_class(name: &str, sup: *const ObjcClass) -> *mut ObjcClass {
    define_class::<u8>(name, sup)
}
use obuntu_abi_objc::selector::intern_sel;
use std::collections::HashMap;
use std::ffi::{c_char, c_void};
use std::sync::{Mutex, OnceLock};

#[derive(Default)]
struct CommonStore {
    req_url: HashMap<usize, usize>,
    req_method: HashMap<usize, String>,
    req_body: HashMap<usize, usize>,
    req_headers: HashMap<usize, HashMap<String, String>>,
    pipe_fds: HashMap<usize, (i32, i32)>,
    fh_fd: HashMap<usize, i32>,
    progress: HashMap<usize, (i64, i64)>,
    scanner_str: HashMap<usize, (String, usize)>,
    regex_pat: HashMap<usize, String>,
    task_exec: HashMap<usize, String>,
    task_args: HashMap<usize, Vec<String>>,
    task_status: HashMap<usize, i32>,
}

static COMMON: OnceLock<Mutex<CommonStore>> = OnceLock::new();
static SHARED_URL_CACHE: OnceLock<usize> = OnceLock::new();

fn common() -> &'static Mutex<CommonStore> {
    COMMON.get_or_init(|| Mutex::new(CommonStore::default()))
}

// --- NSURLRequest / NSMutableURLRequest ---

extern "C" fn req_with_url(cls: *mut c_void, _: *const c_char, url: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let obj = objc_alloc_init(cls as *const _);
    if !obj.is_null() {
        let mut st = common().lock().unwrap();
        st.req_url.insert(obj as usize, url);
        st.req_method.insert(obj as usize, "GET".into());
    }
    obj
}

extern "C" fn req_init_url(obj: *mut c_void, _: *const c_char, url: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let mut st = common().lock().unwrap();
    st.req_url.insert(obj as usize, url);
    st.req_method.entry(obj as usize).or_insert_with(|| "GET".into());
    obj
}

extern "C" fn req_url(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    common().lock().unwrap().req_url.get(&(obj as usize)).copied().unwrap_or(0) as *mut c_void
}

extern "C" fn req_set_url(obj: *mut c_void, _: *const c_char, url: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    common().lock().unwrap().req_url.insert(obj as usize, url);
    std::ptr::null_mut()
}

extern "C" fn req_method(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let m = common().lock().unwrap().req_method.get(&(obj as usize)).cloned().unwrap_or_else(|| "GET".into());
    nsstring_from_str(&m)
}

extern "C" fn req_set_method(obj: *mut c_void, _: *const c_char, m: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if let Some(s) = nsstring_to_string(m as *const c_void) {
        common().lock().unwrap().req_method.insert(obj as usize, s);
    }
    std::ptr::null_mut()
}

extern "C" fn req_body(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    common().lock().unwrap().req_body.get(&(obj as usize)).copied().unwrap_or(0) as *mut c_void
}

extern "C" fn req_set_body(obj: *mut c_void, _: *const c_char, b: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    common().lock().unwrap().req_body.insert(obj as usize, b);
    std::ptr::null_mut()
}

extern "C" fn req_set_header(obj: *mut c_void, _: *const c_char, val: usize, field: usize, _: usize, _: usize) -> *mut c_void {
    if let (Some(k), Some(v)) = (nsstring_to_string(field as *const c_void), nsstring_to_string(val as *const c_void)) {
        common().lock().unwrap().req_headers.entry(obj as usize).or_default().insert(k, v);
    }
    std::ptr::null_mut()
}

extern "C" fn req_all_headers(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let pairs: Vec<(*mut c_void, *mut c_void)> = common()
        .lock()
        .unwrap()
        .req_headers
        .get(&(obj as usize))
        .map(|h| h.iter().map(|(k, v)| (nsstring_from_str(k), nsstring_from_str(v))).collect())
        .unwrap_or_default();
    nsdict_from_pairs(pairs)
}

// --- NSURLSessionConfiguration / NSURLCache ---

extern "C" fn session_cfg_new(cls: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    objc_alloc_init(cls as *const _)
}

extern "C" fn url_cache_shared(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    *SHARED_URL_CACHE.get_or_init(|| alloc_of("NSURLCache") as usize) as *mut c_void
}

// --- NSNumberFormatter ---

extern "C" fn numfmt_string_from_num(_: *mut c_void, _: *const c_char, num: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let s = match nsnumber_to_val(num as *const c_void) {
        Some(NumberVal::Int(v)) => format!("{v}"),
        Some(NumberVal::UInt(v)) => format!("{v}"),
        Some(NumberVal::Double(v)) => if v.fract() == 0.0 { format!("{}", v as i64) } else { format!("{v}") },
        Some(NumberVal::Bool(b)) => if b { "1".into() } else { "0".into() },
        None => "0".into(),
    };
    nsstring_from_str(&s)
}

extern "C" fn numfmt_num_from_str(_: *mut c_void, _: *const c_char, s: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let Some(txt) = nsstring_to_string(s as *const c_void) else { return std::ptr::null_mut(); };
    match txt.trim().parse::<f64>() {
        Ok(v) => nsnumber_double(v),
        Err(_) => std::ptr::null_mut(),
    }
}

// --- NSPipe / NSFileHandle ---

extern "C" fn pipe_new(cls: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let obj = objc_alloc_init(cls as *const _);
    let mut fds = [-1i32; 2];
    unsafe extern "C" { fn pipe(fds: *mut i32) -> i32; }
    if unsafe { pipe(fds.as_mut_ptr()) } == 0 {
        common().lock().unwrap().pipe_fds.insert(obj as usize, (fds[0], fds[1]));
    }
    obj
}

extern "C" fn pipe_fh_read(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let fd = common().lock().unwrap().pipe_fds.get(&(obj as usize)).map(|&(r, _)| r).unwrap_or(-1);
    let fh = alloc_of("NSFileHandle");
    common().lock().unwrap().fh_fd.insert(fh as usize, fd);
    fh
}

extern "C" fn pipe_fh_write(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let fd = common().lock().unwrap().pipe_fds.get(&(obj as usize)).map(|&(_, w)| w).unwrap_or(-1);
    let fh = alloc_of("NSFileHandle");
    common().lock().unwrap().fh_fd.insert(fh as usize, fd);
    fh
}

extern "C" fn fh_file_descriptor(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    common().lock().unwrap().fh_fd.get(&(obj as usize)).copied().unwrap_or(-1) as isize as usize as *mut c_void
}

extern "C" fn fh_read_to_end(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let fd = common().lock().unwrap().fh_fd.get(&(obj as usize)).copied().unwrap_or(-1);
    if fd < 0 {
        return nsdata_from_bytes(&[]);
    }
    unsafe extern "C" { fn read(fd: i32, buf: *mut c_void, count: usize) -> isize; }
    let mut out = Vec::new();
    let mut tmp = [0u8; 4096];
    loop {
        let n = unsafe { read(fd, tmp.as_mut_ptr() as *mut c_void, tmp.len()) };
        if n <= 0 { break; }
        out.extend_from_slice(&tmp[..n as usize]);
    }
    nsdata_from_bytes(&out)
}

extern "C" fn fh_close(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if let Some(fd) = common().lock().unwrap().fh_fd.remove(&(obj as usize)) {
        if fd >= 0 {
            unsafe extern "C" { fn close(fd: i32) -> i32; }
            unsafe { close(fd); }
        }
    }
    std::ptr::null_mut()
}

// --- NSProgress / NSScanner / NSRegularExpression / NSPropertyListSerialization / NSPredicate / NSTask ---

extern "C" fn prog_with_total(cls: *mut c_void, _: *const c_char, total: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let obj = objc_alloc_init(cls as *const _);
    common().lock().unwrap().progress.insert(obj as usize, (total as i64, 0));
    obj
}

extern "C" fn prog_set_completed(obj: *mut c_void, _: *const c_char, v: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    common().lock().unwrap().progress.entry(obj as usize).or_insert((100, 0)).1 = v as i64;
    std::ptr::null_mut()
}

extern "C" fn prog_completed(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    common().lock().unwrap().progress.get(&(obj as usize)).map(|&(_, c)| c as usize).unwrap_or(0) as *mut c_void
}

extern "C" fn prog_total(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    common().lock().unwrap().progress.get(&(obj as usize)).map(|&(t, _)| t as usize).unwrap_or(0) as *mut c_void
}

extern "C" fn scanner_with_str(cls: *mut c_void, _: *const c_char, s: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let obj = objc_alloc_init(cls as *const _);
    let txt = nsstring_to_string(s as *const c_void).unwrap_or_default();
    common().lock().unwrap().scanner_str.insert(obj as usize, (txt, 0));
    obj
}

extern "C" fn scanner_is_at_end(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let at_end = common().lock().unwrap().scanner_str.get(&(obj as usize)).map(|(s, i)| *i >= s.len()).unwrap_or(true);
    usize::from(at_end) as *mut c_void
}

extern "C" fn regex_with_pat(cls: *mut c_void, _: *const c_char, pat: usize, _opts: usize, err: usize, _: usize) -> *mut c_void {
    if err != 0 { unsafe { *(err as *mut usize) = 0; } }
    let obj = objc_alloc_init(cls as *const _);
    if let Some(p) = nsstring_to_string(pat as *const c_void) {
        common().lock().unwrap().regex_pat.insert(obj as usize, p);
    }
    obj
}

extern "C" fn regex_matches(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    nsarray_from_vec(Vec::new())
}

extern "C" fn plist_from_data(_: *mut c_void, _: *const c_char, data: usize, _opts: usize, _fmt: usize, err: usize) -> *mut c_void {
    if err != 0 { unsafe { *(err as *mut usize) = 0; } }
    let Some(bytes) = nsdata_to_vec(data as *const c_void) else {
        return nsdict_from_pairs(Vec::new());
    };
    let text = String::from_utf8_lossy(&bytes);
    let mut pairs = Vec::new();
    let mut rest = text.as_ref();
    while let Some(ks) = rest.find("<key>") {
        let after_k = &rest[ks + 5..];
        let Some(ke) = after_k.find("</key>") else { break; };
        let key = &after_k[..ke];
        let after = &after_k[ke + 6..];
        if let Some(ss) = after.find("<string>") {
            if let Some(se) = after[ss + 8..].find("</string>") {
                let val = &after[ss + 8..ss + 8 + se];
                pairs.push((nsstring_from_str(key), nsstring_from_str(val)));
                rest = &after[ss + 8 + se + 9..];
                continue;
            }
        }
        rest = after;
    }
    nsdict_from_pairs(pairs)
}

extern "C" fn plist_to_data(_: *mut c_void, _: *const c_char, _obj: usize, _fmt: usize, _opts: usize, err: usize) -> *mut c_void {
    if err != 0 { unsafe { *(err as *mut usize) = 0; } }
    let xml = b"<?xml version=\"1.0\" encoding=\"UTF-8\"?><plist version=\"1.0\"><dict/></plist>";
    nsdata_from_bytes(xml)
}

extern "C" fn pred_with_fmt(cls: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    objc_alloc_init(cls as *const _)
}

extern "C" fn pred_eval(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    1usize as *mut c_void
}

extern "C" fn task_set_launch_path(obj: *mut c_void, _: *const c_char, p: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if let Some(s) = nsstring_to_string(p as *const c_void) {
        common().lock().unwrap().task_exec.insert(obj as usize, s);
    }
    std::ptr::null_mut()
}

extern "C" fn task_set_args(obj: *mut c_void, _: *const c_char, arr: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    if arr != 0 {
        let count = objc_msgSend(arr as *mut c_void, intern_sel("count"), 0, 0, 0, 0) as usize;
        let mut args = Vec::with_capacity(count.min(128));
        for i in 0..count.min(128) {
            let item = objc_msgSend(arr as *mut c_void, intern_sel("objectAtIndex:"), i, 0, 0, 0);
            if let Some(s) = nsstring_to_string(item) {
                args.push(s);
            }
        }
        common().lock().unwrap().task_args.insert(obj as usize, args);
    }
    std::ptr::null_mut()
}

extern "C" fn task_launch(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    let (exe, args) = {
        let st = common().lock().unwrap();
        (st.task_exec.get(&(obj as usize)).cloned(), st.task_args.get(&(obj as usize)).cloned().unwrap_or_default())
    };
    if let Some(path) = exe {
        if let Ok(status) = std::process::Command::new(path).args(args).status() {
            common().lock().unwrap().task_status.insert(obj as usize, status.code().unwrap_or(0));
        }
    }
    std::ptr::null_mut()
}

extern "C" fn task_term_status(obj: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    common().lock().unwrap().task_status.get(&(obj as usize)).copied().unwrap_or(0) as usize as *mut c_void
}

extern "C" fn common_noop(_: *mut c_void, _: *const c_char, _: usize, _: usize, _: usize, _: usize) -> *mut c_void {
    std::ptr::null_mut()
}

pub fn register_common_classes() {
    let ns_obj = get_class("NSObject");

    let url_req = register_class("NSURLRequest", ns_obj);
    add_class_method(url_req, "requestWithURL:", req_with_url as *const c_void);
    add_class_method(url_req, "requestWithURL:cachePolicy:timeoutInterval:", req_with_url as *const c_void);
    add_method(url_req, "initWithURL:", req_init_url as *const c_void);
    add_method(url_req, "initWithURL:cachePolicy:timeoutInterval:", req_init_url as *const c_void);
    add_method(url_req, "URL", req_url as *const c_void);
    add_method(url_req, "HTTPMethod", req_method as *const c_void);
    add_method(url_req, "HTTPBody", req_body as *const c_void);
    add_method(url_req, "allHTTPHeaderFields", req_all_headers as *const c_void);

    let murl_req = register_class("NSMutableURLRequest", url_req);
    add_method(murl_req, "setURL:", req_set_url as *const c_void);
    add_method(murl_req, "setHTTPMethod:", req_set_method as *const c_void);
    add_method(murl_req, "setHTTPBody:", req_set_body as *const c_void);
    add_method(murl_req, "setValue:forHTTPHeaderField:", req_set_header as *const c_void);
    add_method(murl_req, "addValue:forHTTPHeaderField:", req_set_header as *const c_void);

    let scfg = register_class("NSURLSessionConfiguration", ns_obj);
    add_class_method(scfg, "defaultSessionConfiguration", session_cfg_new as *const c_void);
    add_class_method(scfg, "ephemeralSessionConfiguration", session_cfg_new as *const c_void);
    add_class_method(scfg, "backgroundSessionConfigurationWithIdentifier:", session_cfg_new as *const c_void);

    let ucache = register_class("NSURLCache", ns_obj);
    add_class_method(ucache, "sharedURLCache", url_cache_shared as *const c_void);
    add_class_method(ucache, "setSharedURLCache:", common_noop as *const c_void);
    add_method(ucache, "initWithMemoryCapacity:diskCapacity:diskPath:", common_noop as *const c_void);
    add_method(ucache, "removeAllCachedResponses", common_noop as *const c_void);

    let nfmt = register_class("NSNumberFormatter", ns_obj);
    add_method(nfmt, "stringFromNumber:", numfmt_string_from_num as *const c_void);
    add_method(nfmt, "numberFromString:", numfmt_num_from_str as *const c_void);

    let pipe_cls = register_class("NSPipe", ns_obj);
    add_class_method(pipe_cls, "pipe", pipe_new as *const c_void);
    add_method(pipe_cls, "fileHandleForReading", pipe_fh_read as *const c_void);
    add_method(pipe_cls, "fileHandleForWriting", pipe_fh_write as *const c_void);

    let fh_cls = register_class("NSFileHandle", ns_obj);
    add_method(fh_cls, "fileDescriptor", fh_file_descriptor as *const c_void);
    add_method(fh_cls, "readDataToEndOfFile", fh_read_to_end as *const c_void);
    add_method(fh_cls, "closeFile", fh_close as *const c_void);

    let prog = register_class("NSProgress", ns_obj);
    add_class_method(prog, "progressWithTotalUnitCount:", prog_with_total as *const c_void);
    add_method(prog, "setCompletedUnitCount:", prog_set_completed as *const c_void);
    add_method(prog, "completedUnitCount", prog_completed as *const c_void);
    add_method(prog, "totalUnitCount", prog_total as *const c_void);

    let scan = register_class("NSScanner", ns_obj);
    add_class_method(scan, "scannerWithString:", scanner_with_str as *const c_void);
    add_method(scan, "isAtEnd", scanner_is_at_end as *const c_void);

    let regex = register_class("NSRegularExpression", ns_obj);
    add_class_method(regex, "regularExpressionWithPattern:options:error:", regex_with_pat as *const c_void);
    add_method(regex, "matchesInString:options:range:", regex_matches as *const c_void);

    let plist = register_class("NSPropertyListSerialization", ns_obj);
    add_class_method(plist, "propertyListWithData:options:format:error:", plist_from_data as *const c_void);
    add_class_method(plist, "dataWithPropertyList:format:options:error:", plist_to_data as *const c_void);

    let pred = register_class("NSPredicate", ns_obj);
    add_class_method(pred, "predicateWithFormat:", pred_with_fmt as *const c_void);
    add_class_method(pred, "predicateWithValue:", pred_with_fmt as *const c_void);
    add_method(pred, "evaluateWithObject:", pred_eval as *const c_void);

    let task = register_class("NSTask", ns_obj);
    add_method(task, "setLaunchPath:", task_set_launch_path as *const c_void);
    add_method(task, "setArguments:", task_set_args as *const c_void);
    add_method(task, "launch", task_launch as *const c_void);
    add_method(task, "waitUntilExit", common_noop as *const c_void);
    add_method(task, "terminationStatus", task_term_status as *const c_void);
}
