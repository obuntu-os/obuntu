//! CoreServices, Launch Services, SystemConfiguration, DiskArbitration,
//! FSEvents and Network.framework. Web links go through Obuntu's default browser.
//! Reachability and proxies follow NetworkManager and the process environment.
//! DiskArbitration reads `/proc/mounts` and `/sys/class/block`.

use super::corefoundation::cf::bridge;
use super::corefoundation::cf::external::{self, ExtObj, VTable};
use super::corefoundation::cf::{self, CFTypeRef};
use crate::desktop;
use std::ffi::{c_char, c_void, CStr};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

const TID_MSGPORT: u16 = 37;
const TID_SCSTORE: u16 = 38;
const TID_REACH: u16 = 39;
const TID_DASESS: u16 = 40;
const TID_DADISK: u16 = 41;
const TID_FSEVENT: u16 = 42;

fn describe_ext(p: CFTypeRef) -> String {
    format!("<CFType {:p}>", p)
}
unsafe fn drop_unit(p: CFTypeRef) {
    let _ = unsafe { Box::from_raw(p as *mut ExtObj<()>) };
}
unsafe fn drop_watch(p: CFTypeRef) {
    let o = unsafe { Box::from_raw(p as *mut ExtObj<Watch>) };
    o.value.stop.store(true, Ordering::Release);
}
unsafe fn drop_dadisk(p: CFTypeRef) {
    let _ = unsafe { Box::from_raw(p as *mut ExtObj<DaDisk>) };
}
unsafe fn drop_msg(p: CFTypeRef) {
    let o = unsafe { Box::from_raw(p as *mut ExtObj<MsgPort>) };
    ports().remove(&o.value.name);
}
fn vt_unit() -> &'static VTable {
    static VT: VTable = VTable { drop_fn: drop_unit, describe: describe_ext };
    &VT
}
fn vt_watch() -> &'static VTable {
    static VT: VTable = VTable { drop_fn: drop_watch, describe: describe_ext };
    &VT
}
fn vt_dadisk() -> &'static VTable {
    static VT: VTable = VTable { drop_fn: drop_dadisk, describe: describe_ext };
    &VT
}
fn vt_msg() -> &'static VTable {
    static VT: VTable = VTable { drop_fn: drop_msg, describe: describe_ext };
    &VT
}

fn ext_empty(tid: u16) -> CFTypeRef {
    external::alloc(tid, vt_unit(), ())
}

fn text_of(p: CFTypeRef) -> String {
    if p.is_null() {
        return String::new();
    }
    if let Some(s) = cf::string::to_string(p) {
        return s;
    }
    let u = bridge::url_string(p);
    cf::string::to_string(u).unwrap_or_default()
}

fn c_text(p: *const c_char) -> String {
    if p.is_null() {
        String::new()
    } else {
        unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
    }
}

// ----- Launch Services / UTType -----

fn mime_for_ext(ext: &str) -> String {
    let ext = ext.trim_start_matches('.').to_ascii_lowercase();
    if ext.is_empty() {
        return "application/octet-stream".into();
    }
    if let Some(m) = xdg_mime(&format!("file.{ext}")) {
        return m;
    }
    match ext.as_str() {
        "html" | "htm" => "text/html",
        "txt" | "text" => "text/plain",
        "json" => "application/json",
        "xml" | "plist" => "application/xml",
        "pdf" => "application/pdf",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "css" => "text/css",
        "js" => "text/javascript",
        "zip" => "application/zip",
        "mp3" => "audio/mpeg",
        "mp4" | "m4v" => "video/mp4",
        "wav" => "audio/wav",
        "app" => "application/x-apple-bundle",
        _ => "application/octet-stream",
    }
    .into()
}

fn xdg_mime(name: &str) -> Option<String> {
    let out = std::process::Command::new("xdg-mime").args(["query", "filetype", name]).output().ok()?;
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!s.is_empty() && s != "application/octet-stream").then_some(s)
}

fn uti_for_mime(mime: &str) -> String {
    match mime {
        "text/html" => "public.html",
        "text/plain" => "public.plain-text",
        "application/json" => "public.json",
        "application/xml" | "text/xml" => "public.xml",
        "application/pdf" => "com.adobe.pdf",
        "image/png" => "public.png",
        "image/jpeg" => "public.jpeg",
        "image/gif" => "com.compuserve.gif",
        "text/css" => "public.css",
        "text/javascript" => "com.netscape.javascript-source",
        "application/zip" => "public.zip-archive",
        "audio/mpeg" => "public.mp3",
        "video/mp4" => "public.mpeg-4",
        "audio/wav" => "com.microsoft.waveform-audio",
        m if m.starts_with("image/") => "public.image",
        m if m.starts_with("audio/") => "public.audio",
        m if m.starts_with("video/") => "public.movie",
        m if m.starts_with("text/") => "public.text",
        _ => "public.data",
    }
    .into()
}

fn ext_for_uti(uti: &str) -> &'static str {
    match uti {
        "public.html" => "html",
        "public.plain-text" => "txt",
        "public.json" => "json",
        "public.xml" => "xml",
        "com.adobe.pdf" => "pdf",
        "public.png" => "png",
        "public.jpeg" => "jpg",
        "com.compuserve.gif" => "gif",
        "public.css" => "css",
        "public.zip-archive" => "zip",
        "public.mp3" => "mp3",
        "public.mpeg-4" => "mp4",
        _ => "bin",
    }
}

fn cf_str(s: &str) -> CFTypeRef {
    cf::string::from_str(s)
}

unsafe extern "C" fn ut_type_for_tag(_tag_class: CFTypeRef, tag: CFTypeRef, _sup: CFTypeRef) -> CFTypeRef {
    let t = text_of(tag);
    let mime = if t.contains('/') { t } else { mime_for_ext(&t) };
    cf_str(&uti_for_mime(&mime))
}
unsafe extern "C" fn ut_tag_for_type(uti: CFTypeRef, _class: CFTypeRef) -> CFTypeRef {
    cf_str(ext_for_uti(&text_of(uti)))
}
unsafe extern "C" fn ut_conforms(a: CFTypeRef, b: CFTypeRef) -> u8 {
    let (a, b) = (text_of(a), text_of(b));
    u8::from(a == b || b == "public.data" || b == "public.item" || (b == "public.image" && a.starts_with("public.") && a.contains("png") || a.contains("jpeg")))
}
unsafe extern "C" fn ls_open_url(url: CFTypeRef) -> i32 {
    let t = text_of(url);
    if !t.is_empty() {
        desktop::open(&t);
    }
    0
}
unsafe extern "C" fn ls_open_spec(spec: *const LaunchSpec, _out: *mut CFTypeRef) -> i32 {
    if spec.is_null() {
        return -50;
    }
    let items = unsafe { (*spec).items };
    ls_open_items(items, std::ptr::null_mut(), 0, std::ptr::null(), std::ptr::null_mut())
}
#[repr(C)]
struct LaunchSpec {
    app: CFTypeRef,
    items: CFTypeRef,
    pass: *const c_void,
    flags: u32,
    async_ref: *mut c_void,
}
unsafe extern "C" fn ls_open_items(items: CFTypeRef, _ctx: *mut c_void, _role: i32, _in_flags: *const u32, out_err: *mut i32) -> i32 {
    let n = bridge::arr_count(items);
    for i in 0..n {
        ls_open_url(bridge::arr_get(items, i));
    }
    if !out_err.is_null() {
        unsafe { *out_err = 0 };
    }
    0
}
unsafe extern "C" fn ls_can_open(_url: CFTypeRef, _flags: i32, _role: *mut i32, out: *mut u8) -> i32 {
    if !out.is_null() {
        unsafe { *out = 1 };
    }
    0
}

// ----- SystemConfiguration -----

fn proxy_env(key: &str) -> Option<String> {
    for name in [key, &key.to_ascii_uppercase(), &key.to_ascii_lowercase()] {
        if let Ok(v) = std::env::var(name) {
            if !v.is_empty() {
                return Some(v);
            }
        }
    }
    None
}

fn proxy_dict() -> CFTypeRef {
    let d = bridge::dict_new(true);
    let mut put = |k: &str, v: CFTypeRef| {
        let key = cf_str(k);
        bridge::dict_set(d, key, v);
        cf::release(key);
        cf::release(v);
    };
    put("HTTPEnable", bridge::num_i64(i64::from(proxy_env("http_proxy").is_some())));
    put("HTTPSEnable", bridge::num_i64(i64::from(proxy_env("https_proxy").is_some())));
    if let Some(p) = proxy_env("http_proxy").or_else(|| proxy_env("https_proxy")) {
        put("HTTPProxy", cf_str(&p));
        put("HTTPSProxy", cf_str(&p));
    }
    if let Some(n) = proxy_env("no_proxy") {
        put("ExceptionsList", cf_str(&n));
    }
    d
}

fn default_iface() -> String {
    let text = std::fs::read_to_string("/proc/net/route").unwrap_or_default();
    for line in text.lines().skip(1) {
        let mut c = line.split_whitespace();
        let iface = c.next().unwrap_or("");
        let dest = c.next().unwrap_or("");
        if dest == "00000000" && !iface.is_empty() {
            return iface.to_string();
        }
    }
    String::new()
}

fn reachable() -> bool {
    !default_iface().is_empty()
}

/// Flags: reachable (1<<1) and, when a default route exists, transient not required.
fn reach_flags() -> u32 {
    if reachable() { 2 } else { 0 }
}

unsafe extern "C" fn sc_store_create(_a: CFTypeRef, _name: CFTypeRef, _cb: usize, _ctx: *const c_void) -> CFTypeRef {
    ext_empty(TID_SCSTORE)
}
unsafe extern "C" fn sc_store_source(_a: CFTypeRef, _store: CFTypeRef, _order: i64) -> CFTypeRef {
    bridge::rl_source_noop()
}
unsafe extern "C" fn sc_store_keys(_store: CFTypeRef, _keys: CFTypeRef, _patterns: CFTypeRef) -> u8 { 1 }
unsafe extern "C" fn sc_store_set_dq(_store: CFTypeRef, _q: *mut c_void) -> u8 { 1 }
unsafe extern "C" fn sc_computer_name(_a: CFTypeRef, _enc: *mut u32) -> CFTypeRef {
    let name = std::fs::read_to_string("/etc/hostname").unwrap_or_else(|_| "obuntu".into());
    cf_str(name.trim())
}
unsafe extern "C" fn sc_proxies(_a: CFTypeRef) -> CFTypeRef { proxy_dict() }
unsafe extern "C" fn sc_copy_value(_store: CFTypeRef, key: CFTypeRef) -> CFTypeRef {
    let k = text_of(key);
    if k.contains("Proxy") || k.contains("proxy") {
        proxy_dict()
    } else if k.contains("ComputerName") || k.contains("HostName") {
        sc_computer_name(std::ptr::null(), std::ptr::null_mut())
    } else {
        std::ptr::null()
    }
}
unsafe extern "C" fn sc_reach_name(_a: CFTypeRef, _name: *const c_char) -> CFTypeRef { ext_empty(TID_REACH) }
unsafe extern "C" fn sc_reach_addr(_a: CFTypeRef, _addr: *const u8, _len: i64) -> CFTypeRef { ext_empty(TID_REACH) }
unsafe extern "C" fn sc_reach_flags(_r: CFTypeRef, out: *mut u32) -> u8 {
    if !out.is_null() {
        unsafe { *out = reach_flags() };
    }
    1
}
unsafe extern "C" fn sc_reach_sched(_r: CFTypeRef, _rl: CFTypeRef, _mode: CFTypeRef) -> u8 { 1 }
unsafe extern "C" fn sc_reach_unsched(_r: CFTypeRef, _rl: CFTypeRef, _mode: CFTypeRef) -> u8 { 1 }
unsafe extern "C" fn sc_reach_set_cb(_r: CFTypeRef, _cb: usize, _ctx: *const c_void) -> u8 { 1 }
unsafe extern "C" fn sc_reach_set_dq(_r: CFTypeRef, _q: *mut c_void) -> u8 { 1 }

// ----- DiskArbitration (/proc/mounts + /sys/class/block) -----

struct DaDisk {
    bsd: String,
    bsd_c: std::ffi::CString,
}

pub(crate) fn da_disk_from_bsd(_session: CFTypeRef, raw: &str) -> CFTypeRef {
    let bsd = raw.trim().trim_start_matches("/dev/").to_string();
    if bsd.is_empty() || !std::path::Path::new("/sys/class/block").join(&bsd).exists() {
        return std::ptr::null();
    }
    let Ok(bsd_c) = std::ffi::CString::new(bsd.as_str()) else { return std::ptr::null() };
    external::alloc(TID_DADISK, vt_dadisk(), DaDisk { bsd, bsd_c })
}

pub(crate) fn da_disk_bsd(disk: CFTypeRef) -> Option<String> {
    external::borrow::<DaDisk>(disk, TID_DADISK).map(|d| d.bsd.clone())
}

pub(crate) fn da_disk_bsd_cstr(disk: CFTypeRef) -> *const c_char {
    external::borrow::<DaDisk>(disk, TID_DADISK).map(|d| d.bsd_c.as_ptr()).unwrap_or(std::ptr::null())
}

pub(crate) fn da_disk_copy_desc(disk: CFTypeRef) -> CFTypeRef {
    let Some(d) = external::borrow::<DaDisk>(disk, TID_DADISK) else { return std::ptr::null() };
    let Some(info) = super::sys::desktop::inspect_linux_disk(&d.bsd) else { return std::ptr::null() };
    super::sys::desktop::disk_description_cf(&info)
}

unsafe extern "C" fn da_session(_a: CFTypeRef) -> CFTypeRef { ext_empty(TID_DASESS) }
unsafe extern "C" fn da_disk(_a: CFTypeRef, session: CFTypeRef, name: *const c_char) -> CFTypeRef {
    da_disk_from_bsd(session, &c_text(name))
}
unsafe extern "C" fn da_desc(disk: CFTypeRef) -> CFTypeRef {
    da_disk_copy_desc(disk)
}
unsafe extern "C" fn da_sched(_s: CFTypeRef, _rl: CFTypeRef) -> u8 { 1 }
unsafe extern "C" fn da_unsched(_s: CFTypeRef, _rl: CFTypeRef) -> u8 { 1 }
unsafe extern "C" fn da_reg(_s: CFTypeRef, _match: CFTypeRef, _cb: usize, _ctx: *const c_void) {}
unsafe extern "C" fn da_unreg(_s: CFTypeRef, _cb: usize, _ctx: *const c_void) {}

// ----- FSEvents -> inotify -----

static FS_EVENT_COUNTER: AtomicU64 = AtomicU64::new(1);

struct Watch {
    stop: AtomicBool,
    cb: AtomicU64,
    info: AtomicU64,
    latest_id: AtomicU64,
    queue: AtomicU64,
}

struct FsDispatchTask {
    cb: u64,
    stream: usize,
    info: u64,
    path: String,
    event_id: u64,
}

unsafe extern "C" fn run_fs_dispatch(ctx: usize) {
    let task = unsafe { Box::from_raw(ctx as *mut FsDispatchTask) };
    let f: extern "C" fn(CFTypeRef, u64, usize, CFTypeRef, *const u32, *const u64) =
        unsafe { std::mem::transmute(task.cb) };
    let path = cf_str(&task.path);
    let arr = bridge::arr_new(&[path], false);
    let flags = [0x0001_0000u32];
    let ids = [task.event_id];
    f(task.stream as CFTypeRef, task.info, 1, arr, flags.as_ptr(), ids.as_ptr());
    cf::release(arr);
    cf::release(path);
    cf::release(task.stream as CFTypeRef);
}

unsafe extern "C" fn fs_create(
    _a: CFTypeRef,
    cb: usize,
    ctx: *const c_void,
    paths: CFTypeRef,
    since: u64,
    _latency: f64,
    _flags: u32,
) -> CFTypeRef {
    let info = if ctx.is_null() { 0 } else { unsafe { *(ctx as *const u64) } };
    let init_id = if since == 0 || since == u64::MAX {
        FS_EVENT_COUNTER.load(Ordering::Acquire)
    } else {
        since
    };
    let stream = external::alloc(TID_FSEVENT, vt_watch(), Watch {
        stop: AtomicBool::new(false),
        cb: AtomicU64::new(cb as u64),
        info: AtomicU64::new(info),
        latest_id: AtomicU64::new(init_id),
        queue: AtomicU64::new(0),
    });
    let list = paths_of(paths);
    let raw = stream as usize;
    cf::retain(stream);
    std::thread::spawn(move || { crate::frameworks::tsd::ensure();
        let stream = raw as CFTypeRef;
        watch_loop(stream, list);
        cf::release(stream);
    });
    stream
}

fn paths_of(paths: CFTypeRef) -> Vec<String> {
    let n = bridge::arr_count(paths);
    let mut out = Vec::new();
    for i in 0..n {
        let t = text_of(bridge::arr_get(paths, i));
        if !t.is_empty() {
            out.push(t);
        }
    }
    if out.is_empty() {
        let t = text_of(paths);
        if !t.is_empty() {
            out.push(t);
        }
    }
    out
}

fn watch_loop(stream: CFTypeRef, paths: Vec<String>) {
    extern "C" {
        fn inotify_init1(flags: i32) -> i32;
        fn inotify_add_watch(fd: i32, path: *const c_char, mask: u32) -> i32;
        fn close(fd: i32) -> i32;
        fn read(fd: i32, buf: *mut u8, n: usize) -> isize;
    }
    let fd = unsafe { inotify_init1(0x800) }; // IN_NONBLOCK
    if fd < 0 {
        return;
    }
    for p in &paths {
        if let Ok(c) = std::ffi::CString::new(p.as_str()) {
            unsafe { inotify_add_watch(fd, c.as_ptr(), 0x0000_00ff) };
        }
    }
    let mut buf = [0u8; 4096];
    while external::borrow::<Watch>(stream, TID_FSEVENT).map(|w| !w.stop.load(Ordering::Acquire)).unwrap_or(false) {
        let n = unsafe { read(fd, buf.as_mut_ptr(), buf.len()) };
        if n <= 0 {
            std::thread::sleep(std::time::Duration::from_millis(200));
            continue;
        }
        let Some(w) = external::borrow::<Watch>(stream, TID_FSEVENT) else { break };
        let eid = FS_EVENT_COUNTER.fetch_add(1, Ordering::AcqRel) + 1;
        w.latest_id.store(eid, Ordering::Release);
        let cb = w.cb.load(Ordering::Acquire);
        let info = w.info.load(Ordering::Acquire);
        let q = w.queue.load(Ordering::Acquire);
        if cb != 0 {
            let p_str = paths.first().cloned().unwrap_or_default();
            if q != 0 {
                cf::retain(stream);
                let task = Box::into_raw(Box::new(FsDispatchTask {
                    cb,
                    stream: stream as usize,
                    info,
                    path: p_str,
                    event_id: eid,
                }));
                super::dispatch::async_raw(q as *mut c_void, run_fs_dispatch as usize, task as usize);
            } else {
                let f: extern "C" fn(CFTypeRef, u64, usize, CFTypeRef, *const u32, *const u64) =
                    unsafe { std::mem::transmute(cb) };
                let path = cf_str(&p_str);
                let arr = bridge::arr_new(&[path], false);
                let flags = [0x0001_0000u32]; // item modified
                let ids = [eid];
                f(stream, info, 1, arr, flags.as_ptr(), ids.as_ptr());
                cf::release(arr);
                cf::release(path);
            }
        }
    }
    unsafe { close(fd) };
}

unsafe extern "C" fn fs_release(stream: CFTypeRef) {
    if let Some(w) = external::borrow::<Watch>(stream, TID_FSEVENT) {
        w.stop.store(true, Ordering::Release);
    }
    cf::release(stream);
}
unsafe extern "C" fn fs_start(stream: CFTypeRef) -> u8 {
    u8::from(!stream.is_null())
}
unsafe extern "C" fn fs_stop(stream: CFTypeRef) {
    if let Some(w) = external::borrow::<Watch>(stream, TID_FSEVENT) {
        w.stop.store(true, Ordering::Release);
    }
}
unsafe extern "C" fn fs_sched(_s: CFTypeRef, _rl: CFTypeRef, _mode: CFTypeRef) {}
unsafe extern "C" fn fs_unsched(_s: CFTypeRef, _rl: CFTypeRef, _mode: CFTypeRef) {}
unsafe extern "C" fn fs_flush_sync(_s: CFTypeRef) {}

// --- DNS-SD (Bonjour) & RFC 6763 TXTRecord ---
struct DnsServiceObj {
    sock_fd: i32,
}
impl Drop for DnsServiceObj {
    fn drop(&mut self) {
        if self.sock_fd >= 0 {
            extern "C" { fn close(fd: i32) -> i32; }
            unsafe { close(self.sock_fd) };
        }
    }
}
unsafe extern "C" fn dns_service_register(
    sd_ref: *mut *mut DnsServiceObj,
    _flags: u32,
    _iface: u32,
    name: *const c_char,
    regtype: *const c_char,
    domain: *const c_char,
    _host: *const c_char,
    _port: u16,
    _txt_len: u16,
    _txt_rec: *const c_void,
    cb: *const c_void,
    ctx: *mut c_void,
) -> i32 {
    if sd_ref.is_null() { return -65540; }
    extern "C" { fn pipe(fds: *mut i32) -> i32; fn close(fd: i32) -> i32; }
    let mut fds = [-1i32; 2];
    if pipe(fds.as_mut_ptr()) == 0 {
        close(fds[1]);
    }
    let obj = Box::into_raw(Box::new(DnsServiceObj { sock_fd: fds[0] }));
    *sd_ref = obj;
    if !cb.is_null() {
        let f: extern "C" fn(*mut DnsServiceObj, u32, i32, *const c_char, *const c_char, *const c_char, *mut c_void) =
            std::mem::transmute(cb);
        let n = if name.is_null() { c"obuntu".as_ptr() } else { name };
        let r = if regtype.is_null() { c"_http._tcp".as_ptr() } else { regtype };
        let d = if domain.is_null() { c"local.".as_ptr() } else { domain };
        f(obj, 2, 0, n, r, d, ctx); // kDNSServiceFlagsAdd = 2
    }
    0
}
unsafe extern "C" fn dns_service_set_dq(_sd: *mut DnsServiceObj, _q: *mut c_void) -> i32 { 0 }
unsafe extern "C" fn dns_service_dealloc(sd: *mut DnsServiceObj) {
    if !sd.is_null() { drop(Box::from_raw(sd)); }
}
unsafe extern "C" fn dns_service_sockfd(sd: *mut DnsServiceObj) -> i32 {
    if sd.is_null() { -1 } else { (*sd).sock_fd }
}
unsafe extern "C" fn dns_service_process(_sd: *mut DnsServiceObj) -> i32 { 0 }
unsafe extern "C" fn dns_service_nat_pm(
    sd_ref: *mut *mut DnsServiceObj,
    _flags: u32,
    _iface: u32,
    _proto: u32,
    _priv_port: u16,
    _pub_port: u16,
    _ttl: u32,
    _cb: *const c_void,
    _ctx: *mut c_void,
) -> i32 {
    if !sd_ref.is_null() {
        *sd_ref = Box::into_raw(Box::new(DnsServiceObj { sock_fd: -1 }));
    }
    0
}

// TXTRecordRef is a 16-byte opaque struct on macOS; we store a Box<Vec<u8>> pointer in slot 0.
unsafe extern "C" fn txt_record_create(rec: *mut u64, _buf_len: u16, _buf: *mut c_void) {
    if rec.is_null() { return; }
    let v = Box::into_raw(Box::new(Vec::<u8>::new())) as u64;
    *rec = v;
    *rec.add(1) = 0;
}
unsafe extern "C" fn txt_record_dealloc(rec: *mut u64) {
    if rec.is_null() { return; }
    let p = *rec as *mut Vec<u8>;
    if !p.is_null() {
        drop(Box::from_raw(p));
        *rec = 0;
    }
}
unsafe extern "C" fn txt_record_bytes(rec: *const u64) -> *const c_void {
    if rec.is_null() { return std::ptr::null(); }
    let p = *rec as *const Vec<u8>;
    if p.is_null() { std::ptr::null() } else { (*p).as_ptr() as *const c_void }
}
unsafe extern "C" fn txt_record_len(rec: *const u64) -> u16 {
    if rec.is_null() { return 0; }
    let p = *rec as *const Vec<u8>;
    if p.is_null() { 0 } else { (*p).len().min(u16::MAX as usize) as u16 }
}
unsafe extern "C" fn txt_record_set(rec: *mut u64, key: *const c_char, val_size: u8, val: *const c_void) -> i32 {
    if rec.is_null() || key.is_null() { return -65540; }
    let p = *rec as *mut Vec<u8>;
    if p.is_null() { return -65540; }
    let kb = std::ffi::CStr::from_ptr(key).to_bytes();
    let mut entry = Vec::with_capacity(kb.len() + 1 + val_size as usize);
    entry.extend_from_slice(kb);
    if !val.is_null() {
        entry.push(b'=');
        entry.extend_from_slice(std::slice::from_raw_parts(val as *const u8, val_size as usize));
    }
    if entry.len() > 255 { return -65540; }
    let v = &mut *p;
    // Remove any existing key with the same name first.
    let mut out = Vec::with_capacity(v.len() + entry.len() + 1);
    let mut i = 0usize;
    while i < v.len() {
        let len = v[i] as usize;
        if i + 1 + len > v.len() { break; }
        let slice = &v[i + 1..i + 1 + len];
        let ek = slice.split(|&b| b == b'=').next().unwrap_or(slice);
        if !ek.eq_ignore_ascii_case(kb) {
            out.push(len as u8);
            out.extend_from_slice(slice);
        }
        i += 1 + len;
    }
    out.push(entry.len() as u8);
    out.extend_from_slice(&entry);
    *v = out;
    0
}
unsafe extern "C" fn fs_set_queue(stream: CFTypeRef, q: *mut c_void) {
    if let Some(w) = external::borrow::<Watch>(stream, TID_FSEVENT) {
        w.queue.store(q as u64, Ordering::Release);
    }
}
unsafe extern "C" fn fs_current_event_id() -> u64 {
    FS_EVENT_COUNTER.load(Ordering::Acquire)
}
unsafe extern "C" fn fs_latest_event_id(stream: CFTypeRef) -> u64 {
    external::borrow::<Watch>(stream, TID_FSEVENT)
        .map(|w| w.latest_id.load(Ordering::Acquire))
        .unwrap_or_else(|| FS_EVENT_COUNTER.load(Ordering::Acquire))
}
unsafe extern "C" fn fs_invalidate(s: CFTypeRef) { fs_stop(s); }

// ----- CFMessagePort / user notification (no windows) -----

struct MsgPort {
    name: String,
    local: bool,
    callout: AtomicU64,
}

fn ports() -> std::sync::MutexGuard<'static, std::collections::HashMap<String, usize>> {
    static P: OnceLock<Mutex<std::collections::HashMap<String, usize>>> = OnceLock::new();
    P.get_or_init(|| Mutex::new(std::collections::HashMap::new())).lock().unwrap_or_else(|e| e.into_inner())
}

/// CFMessagePortCreateLocal: like macOS, fails (NULL) when the name is already taken,
/// in this process or by another process of this user (the per-user Mach broker), so
/// apps' "is another copy running?" checks give the right answer. The name is
/// registered with the broker so a second copy sees this one.
unsafe extern "C" fn mp_local(_a: CFTypeRef, name: CFTypeRef, callout: usize, ctx: *const c_void, _free: *mut u8) -> CFTypeRef {
    let n = text_of(name);
    let _ = ctx;
    if n.is_empty() || ports().contains_key(&n) {
        return std::ptr::null();
    }
    let svc = format!("cfmessageport.{n}");
    if super::ipc::look_up(&svc).is_ok() {
        return std::ptr::null();
    }
    // check_in: this process holds the receive right, so the name dies with it
    let _ = super::ipc::check_in(&svc);
    let p = external::alloc(TID_MSGPORT, vt_msg(), MsgPort { name: n.clone(), local: true, callout: AtomicU64::new(callout as u64) });
    ports().insert(n, p as usize);
    p
}
/// CFMessagePortCreateRemote: NULL unless some process of this user created a local
/// port with that name (macOS behaviour; apps treat non-NULL as "already running").
unsafe extern "C" fn mp_remote(_a: CFTypeRef, name: CFTypeRef) -> CFTypeRef {
    let n = text_of(name);
    if let Some(&p) = ports().get(&n) {
        cf::retain(p as CFTypeRef);
        return p as CFTypeRef;
    }
    if super::ipc::look_up(&format!("cfmessageport.{n}")).is_err() {
        return std::ptr::null();
    }
    external::alloc(TID_MSGPORT, vt_msg(), MsgPort { name: n, local: false, callout: AtomicU64::new(0) })
}
unsafe extern "C" fn mp_source(_a: CFTypeRef, _port: CFTypeRef, _order: i64) -> CFTypeRef {
    bridge::rl_source_noop()
}
unsafe extern "C" fn mp_send(remote: CFTypeRef, msgid: i32, data: CFTypeRef, _st: f64, _rt: f64, _mode: CFTypeRef, reply: *mut CFTypeRef) -> i32 {
    let name = external::borrow::<MsgPort>(remote, TID_MSGPORT).map(|m| m.name.clone()).unwrap_or_default();
    let local = ports().get(&name).copied().unwrap_or(0) as CFTypeRef;
    let cb = external::borrow::<MsgPort>(local, TID_MSGPORT).map(|m| m.callout.load(Ordering::Acquire)).unwrap_or(0);
    if cb == 0 {
        if !reply.is_null() {
            unsafe { *reply = std::ptr::null() };
        }
        return -1;
    }
    let f: extern "C" fn(CFTypeRef, i32, CFTypeRef, *mut c_void) -> CFTypeRef = unsafe { std::mem::transmute(cb) };
    let r = f(local, msgid, data, std::ptr::null_mut());
    if !reply.is_null() {
        unsafe { *reply = r };
    } else {
        cf::release(r);
    }
    0
}
unsafe extern "C" fn mp_valid(p: CFTypeRef) -> u8 { u8::from(!p.is_null()) }
unsafe extern "C" fn mp_invalidate(p: CFTypeRef) {
    if let Some(m) = external::borrow::<MsgPort>(p, TID_MSGPORT) {
        ports().remove(&m.name);
    }
}

unsafe extern "C" fn user_alert(
    _a: CFTypeRef, _t: u32, _icon: CFTypeRef, _sound: CFTypeRef, _loc: CFTypeRef,
    _alert: CFTypeRef, _def: CFTypeRef, _alt: CFTypeRef, _other: CFTypeRef, response: *mut i32,
) -> i32 {
    // Never open a window. The default button is the answer.
    if !response.is_null() {
        unsafe { *response = 0 };
    }
    0
}

// ----- Gestalt / Unicode compare -----

unsafe extern "C" fn gestalt(sel: u32, out: *mut i32) -> i32 {
    // Packed values apps only read; unknown selectors report gestaltUndefSelectorErr.
    let v = match sel {
        0x7379_7376 => 0x10_1000, // 'sysv' macOS 11-ish packed
        0x7379_7361 => 0x0100_8000, // 'sysa'
        0x7379_7373 => 0x0800, // 'syss'
        _ => return -5551,
    };
    if !out.is_null() {
        unsafe { *out = v };
    }
    0
}

unsafe extern "C" fn uc_compare(_opts: u32, a: *const u16, an: usize, b: *const u16, bn: usize, equiv: *mut u8, order: *mut i32) -> i32 {
    let (as_, bs) = if a.is_null() || b.is_null() {
        (Vec::new(), Vec::new())
    } else {
        (unsafe { std::slice::from_raw_parts(a, an) }.to_vec(), unsafe { std::slice::from_raw_parts(b, bn) }.to_vec())
    };
    let (sa, sb) = (String::from_utf16_lossy(&as_), String::from_utf16_lossy(&bs));
    let cmp = sa.cmp(&sb);
    if !equiv.is_null() {
        unsafe { *equiv = u8::from(cmp == std::cmp::Ordering::Equal) };
    }
    if !order.is_null() {
        unsafe {
            *order = match cmp {
                std::cmp::Ordering::Less => -1,
                std::cmp::Ordering::Equal => 0,
                std::cmp::Ordering::Greater => 1,
            }
        };
    }
    0
}

// ----- Network.framework (enough for a path-satisfied callback) -----

const NW_PATH: u8 = 1;
const NW_MON: u8 = 2;
const NW_OTHER: u8 = 3;
const NW_IFACE: u8 = 4;

struct Nw {
    kind: u8,
    handler: AtomicU64,
    queue: AtomicU64,
    if_type: u32,
    if_index: u32,
    if_name: std::ffi::CString,
}

fn nw_new(kind: u8) -> *mut Nw {
    Box::into_raw(Box::new(Nw {
        kind,
        handler: AtomicU64::new(0),
        queue: AtomicU64::new(0),
        if_type: 0,
        if_index: 0,
        if_name: std::ffi::CString::new("").unwrap(),
    }))
}
fn nw_new_iface(name: &str, if_type: u32, if_index: u32) -> *mut Nw {
    Box::into_raw(Box::new(Nw {
        kind: NW_IFACE,
        handler: AtomicU64::new(0),
        queue: AtomicU64::new(0),
        if_type,
        if_index,
        if_name: std::ffi::CString::new(name).unwrap_or_else(|_| std::ffi::CString::new("eth0").unwrap()),
    }))
}
fn nw_ref(p: *mut c_void) -> Option<&'static Nw> {
    if p.is_null() { None } else { Some(unsafe { &*(p as *const Nw) }) }
}

unsafe extern "C" fn nw_retain(p: *mut c_void) -> *mut c_void { p }
unsafe extern "C" fn nw_release(_p: *mut c_void) {}
unsafe extern "C" fn nw_params_tcp(_ident: *const c_void) -> *mut c_void { nw_new(NW_OTHER) as *mut c_void }
unsafe extern "C" fn nw_params_default(_p: *mut c_void, _proto: *const c_void) {}
unsafe extern "C" fn nw_params_disable(_p: *mut c_void, _proto: *const c_void) {}
unsafe extern "C" fn nw_path_mon() -> *mut c_void { nw_new(NW_MON) as *mut c_void }
unsafe extern "C" fn nw_path_set_q(m: *mut c_void, q: *mut c_void) {
    if let Some(n) = nw_ref(m) { n.queue.store(q as u64, Ordering::Release); }
}
unsafe extern "C" fn nw_path_set_h(m: *mut c_void, block: *mut u8) {
    if let Some(n) = nw_ref(m) {
        let copied = if block.is_null() { 0 } else { super::blocks::copy(block) as u64 };
        let old = n.handler.swap(copied, Ordering::AcqRel);
        if old != 0 {
            super::blocks::release(old as *mut u8);
        }
    }
}
struct NwPathJob {
    handler: u64,
    path: u64,
}
extern "C" fn nw_path_run_job(ctx: *mut c_void) {
    let job = unsafe { Box::from_raw(ctx as *mut NwPathJob) };
    if job.handler != 0 {
        super::blocks::invoke_args(job.handler as *mut u8, &[job.path]);
        super::blocks::release(job.handler as *mut u8);
    }
}
unsafe extern "C" fn nw_path_start(m: *mut c_void) {
    let Some(n) = nw_ref(m) else { return };
    let h = n.handler.load(Ordering::Acquire);
    if h == 0 {
        return;
    }
    let copied = super::blocks::copy(h as *const u8) as u64;
    let path = nw_new(NW_PATH) as u64;
    let q = n.queue.load(Ordering::Acquire);
    let q = if q != 0 {
        q
    } else if let Some(fp) = super::dispatch::resolve("_dispatch_get_global_queue") {
        let f: extern "C" fn(isize, usize) -> u64 = unsafe { std::mem::transmute(fp) };
        f(0, 0)
    } else {
        0
    };
    if q != 0 {
        if let Some(fp) = super::dispatch::resolve("_dispatch_async_f") {
            let f: extern "C" fn(u64, *mut c_void, extern "C" fn(*mut c_void)) = unsafe { std::mem::transmute(fp) };
            let job = Box::into_raw(Box::new(NwPathJob { handler: copied, path })) as *mut c_void;
            f(q, job, nw_path_run_job);
            return;
        }
    }
    super::blocks::invoke_args(copied as *mut u8, &[path]);
    super::blocks::release(copied as *mut u8);
}
unsafe extern "C" fn nw_path_cancel(m: *mut c_void) {
    if let Some(n) = nw_ref(m) {
        let old = n.handler.swap(0, Ordering::AcqRel);
        if old != 0 {
            super::blocks::release(old as *mut u8);
        }
    }
}
unsafe extern "C" fn nw_path_status(_path: *mut c_void) -> u32 {
    // nw_path_status_satisfied = 1, nw_path_status_unsatisfied = 2
    if reachable() { 1 } else { 2 }
}
fn classify_net_iface(name: &str) -> u32 {
    if name == "lo" {
        4 // loopback
    } else if name.starts_with("wl")
        || std::path::Path::new("/sys/class/net").join(name).join("wireless").exists()
        || std::path::Path::new("/sys/class/net").join(name).join("phy80211").exists()
    {
        1 // wifi
    } else if name.starts_with("ww") {
        2 // cellular
    } else if name.starts_with("en") || name.starts_with("eth") {
        3 // wiredEthernet
    } else {
        0 // other
    }
}
unsafe extern "C" fn nw_path_enum_ifaces(_path: *mut c_void, block: *mut u8) {
    if block.is_null() {
        return;
    }
    let Ok(rd) = std::fs::read_dir("/sys/class/net") else { return };
    for entry in rd.flatten() {
        let Ok(name) = entry.file_name().into_string() else { continue };
        if name == "lo" {
            continue;
        }
        let state = std::fs::read_to_string(entry.path().join("operstate")).unwrap_or_default();
        if state.trim() == "down" {
            continue;
        }
        let idx = std::fs::read_to_string(entry.path().join("ifindex"))
            .ok()
            .and_then(|s| s.trim().parse::<u32>().ok())
            .unwrap_or(0);
        let iface = nw_new_iface(&name, classify_net_iface(&name), idx) as u64;
        let fp = unsafe { (block.add(16) as *const u64).read_unaligned() };
        if fp == 0 {
            break;
        }
        let fp = crate::rosetta::bridge::ensure_host_callable(fp);
        let f: extern "C" fn(*mut u8, u64) -> u8 = unsafe { std::mem::transmute(fp) };
        if f(block, iface) == 0 {
            break;
        }
    }
}
unsafe extern "C" fn nw_iface_get_type(iface: *mut c_void) -> u32 {
    nw_ref(iface).filter(|n| n.kind == NW_IFACE).map(|n| n.if_type).unwrap_or(0)
}
unsafe extern "C" fn nw_iface_get_name(iface: *mut c_void) -> *const c_char {
    nw_ref(iface).filter(|n| n.kind == NW_IFACE).map(|n| n.if_name.as_ptr()).unwrap_or(c"".as_ptr())
}
unsafe extern "C" fn nw_iface_get_index(iface: *mut c_void) -> u32 {
    nw_ref(iface).filter(|n| n.kind == NW_IFACE).map(|n| n.if_index).unwrap_or(0)
}
unsafe extern "C" fn nw_error_get_code(_err: *mut c_void) -> i32 {
    0
}
unsafe extern "C" fn nw_path_iface(_path: *mut c_void, kind: u32) -> u8 {
    // wifi=1, wired=3, other=0. Report the default route as wired or wifi.
    let iface = default_iface();
    let wifi = iface.starts_with("wl") || iface.starts_with("wlan");
    let wired = iface.starts_with("en") || iface.starts_with("eth");
    let cell = iface.starts_with("ww") || iface.starts_with("rmnet") || iface.starts_with("ppp");
    u8::from(match kind {
        1 => wifi || (!wired && !cell && !iface.is_empty()),
        2 => cell,
        3 => wired,
        0 => !iface.is_empty() && !wifi && !wired && !cell,
        4 => iface == "lo",
        _ => false,
    })
}
pub fn nw_current_status() -> u32 {
    if reachable() { 1 } else { 2 } // nw_path_status_satisfied = 1, unsatisfied = 2
}
unsafe extern "C" fn nw_path_expensive(_path: *mut c_void) -> u8 {
    let iface = default_iface();
    u8::from(iface.starts_with("ww") || iface.starts_with("rmnet") || iface.starts_with("ppp"))
}
unsafe extern "C" fn nw_path_constrained(_path: *mut c_void) -> u8 { 0 }
unsafe extern "C" fn nw_path_has_ipv4(_path: *mut c_void) -> u8 { u8::from(!default_iface().is_empty()) }
unsafe extern "C" fn nw_path_has_ipv6(_path: *mut c_void) -> u8 {
    u8::from(std::fs::read_to_string("/proc/net/ipv6_route").map(|s| !s.is_empty()).unwrap_or(false))
}
unsafe extern "C" fn nw_path_has_dns(_path: *mut c_void) -> u8 {
    u8::from(std::fs::read_to_string("/etc/resolv.conf").map(|s| s.contains("nameserver")).unwrap_or(false))
}
unsafe extern "C" fn nw_path_equal(a: *mut c_void, b: *mut c_void) -> u8 { u8::from(a == b) }
unsafe extern "C" fn nw_browse_create(_name: *const c_char, _type: *const c_char) -> *mut c_void { nw_new(NW_OTHER) as *mut c_void }
unsafe extern "C" fn nw_browse_txt(_d: *mut c_void, _on: u8) {}
unsafe extern "C" fn nw_adv_create(_name: *const c_char, _type: *const c_char) -> *mut c_void { nw_new(NW_OTHER) as *mut c_void }
unsafe extern "C" fn nw_adv_txt(_d: *mut c_void, _txt: *mut c_void) {}
unsafe extern "C" fn nw_browser() -> *mut c_void { nw_new(NW_MON) as *mut c_void }
unsafe extern "C" fn nw_browser_q(b: *mut c_void, q: *mut c_void) { nw_path_set_q(b, q); }
unsafe extern "C" fn nw_browser_h(_b: *mut c_void, _h: *mut u8) {}
unsafe extern "C" fn nw_browser_state(_b: *mut c_void, _h: *mut u8) {}
unsafe extern "C" fn nw_browser_start(_b: *mut c_void) {}
unsafe extern "C" fn nw_browser_cancel(_b: *mut c_void) {}
unsafe extern "C" fn nw_listener() -> *mut c_void { nw_new(NW_MON) as *mut c_void }
unsafe extern "C" fn nw_listener_q(b: *mut c_void, q: *mut c_void) { nw_path_set_q(b, q); }
unsafe extern "C" fn nw_listener_adv(_b: *mut c_void, _d: *mut c_void) {}
unsafe extern "C" fn nw_listener_conn(_b: *mut c_void, _h: *mut u8) {}
unsafe extern "C" fn nw_listener_start(_b: *mut c_void) {}
unsafe extern "C" fn nw_listener_cancel(_b: *mut c_void) {}
unsafe extern "C" fn nw_txt_dict() -> *mut c_void { nw_new(NW_OTHER) as *mut c_void }
unsafe extern "C" fn nw_txt_set(_t: *mut c_void, _k: *const c_char, _v: *const u8, _n: usize) {}
unsafe extern "C" fn nw_txt_get(_t: *mut c_void, _k: *const c_char, _out: *mut *const u8, _len: *mut usize) -> u8 { 0 }
unsafe extern "C" fn nw_result_txt(_r: *mut c_void) -> *mut c_void { nw_txt_dict() }
unsafe extern "C" fn nw_result_changes(_r: *mut c_void) -> u64 { 0 }
unsafe extern "C" fn nw_result_endpoint(_r: *mut c_void) -> *mut c_void { nw_new(NW_OTHER) as *mut c_void }
unsafe extern "C" fn nw_endpoint_bonjour_name(e: *mut c_void) -> *const c_char {
    nw_ref(e).map(|n| n.if_name.as_ptr()).unwrap_or(c"".as_ptr())
}

static LS_CONN_STATUS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

unsafe extern "C" fn ls_set_conn_status(flags: u64, _block: *const std::ffi::c_void) {
    LS_CONN_STATUS.store(flags, std::sync::atomic::Ordering::Relaxed);
}

unsafe extern "C" fn cs_check_fix_disable() {}

fn fp(f: *const ()) -> u64 { f as u64 }

pub fn resolve(name: &str) -> Option<u64> {
    let n = name.strip_prefix('_').unwrap_or(name);
    Some(match n {
        "UTTypeCreatePreferredIdentifierForTag" => fp(ut_type_for_tag as *const ()),
        "UTTypeCopyPreferredTagWithClass" => fp(ut_tag_for_type as *const ()),
        "UTTypeConformsTo" => fp(ut_conforms as *const ()),
        "LSOpenCFURLRef" => fp(ls_open_url as *const ()),
        "LSOpenFromURLSpec" => fp(ls_open_spec as *const ()),
        "LSOpenItemsWithRole" => fp(ls_open_items as *const ()),
        "LSCanURLAcceptURL" => fp(ls_can_open as *const ()),
        "_LSSetApplicationLaunchServicesServerConnectionStatus" => fp(ls_set_conn_status as *const ()),
        "_CSCheckFixDisable" => fp(cs_check_fix_disable as *const ()),
        "kUTTypeHTML" | "kUTTypePlainText" | "kUTTypeUTF8PlainText" | "kUTTypeFileURL" | "kUTTypeURL" | "kUTTypeData" | "kUTTypeImage" | "kUTTypePNG" | "kUTTypeJPEG" | "kUTTagClassFilenameExtension" | "kUTTagClassMIMEType" => return Some(constant_str(n)),
        "SCDynamicStoreCreate" => fp(sc_store_create as *const ()),
        "SCDynamicStoreCreateRunLoopSource" => fp(sc_store_source as *const ()),
        "SCDynamicStoreSetNotificationKeys" => fp(sc_store_keys as *const ()),
        "SCDynamicStoreSetDispatchQueue" => fp(sc_store_set_dq as *const ()),
        "SCDynamicStoreCopyComputerName" => fp(sc_computer_name as *const ()),
        "SCDynamicStoreCopyProxies" => fp(sc_proxies as *const ()),
        "SCDynamicStoreCopyValue" => fp(sc_copy_value as *const ()),
        "SCNetworkReachabilityCreateWithName" => fp(sc_reach_name as *const ()),
        "SCNetworkReachabilityCreateWithAddress" => fp(sc_reach_addr as *const ()),
        "SCNetworkReachabilityGetFlags" => fp(sc_reach_flags as *const ()),
        "SCNetworkReachabilityScheduleWithRunLoop" => fp(sc_reach_sched as *const ()),
        "SCNetworkReachabilityUnscheduleFromRunLoop" => fp(sc_reach_unsched as *const ()),
        "SCNetworkReachabilitySetCallback" => fp(sc_reach_set_cb as *const ()),
        "SCNetworkReachabilitySetDispatchQueue" => fp(sc_reach_set_dq as *const ()),
        "DASessionCreate" | "DAApprovalSessionCreate" => fp(da_session as *const ()),
        "DADiskCreateFromBSDName" => fp(da_disk as *const ()),
        "DADiskCopyDescription" => fp(da_desc as *const ()),
        "DASessionScheduleWithRunLoop" | "DAApprovalSessionScheduleWithRunLoop" => fp(da_sched as *const ()),
        "DASessionUnscheduleFromRunLoop" | "DAApprovalSessionUnscheduleFromRunLoop" => fp(da_unsched as *const ()),
        "DARegisterDiskAppearedCallback" | "DARegisterDiskUnmountApprovalCallback" => fp(da_reg as *const ()),
        "DAUnregisterCallback" | "DAUnregisterApprovalCallback" => fp(da_unreg as *const ()),
        "kDADiskDescriptionVolumeNameKey" => return Some(constant_str("DAVolumeName")),
        "kDADiskDescriptionVolumeUUIDKey" => return Some(constant_str("DAVolumeUUID")),
        "kDADiskDescriptionMatchVolumeMountable" => return Some(constant_str("DAVolumeMountable")),
        "CSSearchableItemActionType" => return Some(constant_str("CSSearchableItemActionType")),
        "CSSearchableItemActivityIdentifier" => return Some(constant_str("CSSearchableItemActivityIdentifier")),
        "CBAdvertisementDataLocalNameKey" => return Some(constant_str("kCBAdvDataLocalName")),
        "CBAdvertisementDataServiceDataKey" => return Some(constant_str("kCBAdvDataServiceData")),
        "CBAdvertisementDataServiceUUIDsKey" => return Some(constant_str("kCBAdvDataServiceUUIDs")),
        "CBCentralManagerScanOptionAllowDuplicatesKey" => return Some(constant_str("kCBScanOptionAllowDuplicates")),
        "UNNotificationDefaultActionIdentifier" => return Some(constant_str("com.apple.UNNotificationDefaultActionIdentifier")),
        "UNNotificationDismissActionIdentifier" => return Some(constant_str("com.apple.UNNotificationDismissActionIdentifier")),
        "FSEventStreamCreate" => fp(fs_create as *const ()),
        "FSEventStreamRelease" => fp(fs_release as *const ()),
        "FSEventStreamStart" => fp(fs_start as *const ()),
        "FSEventStreamStop" => fp(fs_stop as *const ()),
        "FSEventStreamScheduleWithRunLoop" => fp(fs_sched as *const ()),
        "FSEventStreamUnscheduleFromRunLoop" => fp(fs_unsched as *const ()),
        "FSEventStreamFlushSync" => fp(fs_flush_sync as *const ()),
        "FSEventStreamSetDispatchQueue" => fp(fs_set_queue as *const ()),
        "FSEventsGetCurrentEventId" => fp(fs_current_event_id as *const ()),
        "FSEventStreamGetLatestEventId" => fp(fs_latest_event_id as *const ()),
        "FSEventStreamInvalidate" => fp(fs_invalidate as *const ()),
        "DNSServiceRegister" => fp(dns_service_register as *const ()),
        "DNSServiceSetDispatchQueue" => fp(dns_service_set_dq as *const ()),
        "DNSServiceRefDeallocate" => fp(dns_service_dealloc as *const ()),
        "DNSServiceRefSockFD" => fp(dns_service_sockfd as *const ()),
        "DNSServiceProcessResult" => fp(dns_service_process as *const ()),
        "DNSServiceNATPortMappingCreate" => fp(dns_service_nat_pm as *const ()),
        "TXTRecordCreate" => fp(txt_record_create as *const ()),
        "TXTRecordDeallocate" => fp(txt_record_dealloc as *const ()),
        "TXTRecordGetBytesPtr" => fp(txt_record_bytes as *const ()),
        "TXTRecordGetLength" => fp(txt_record_len as *const ()),
        "TXTRecordSetValue" => fp(txt_record_set as *const ()),
        "CFMessagePortCreateLocal" => fp(mp_local as *const ()),
        "CFMessagePortCreateRemote" => fp(mp_remote as *const ()),
        "CFMessagePortCreateRunLoopSource" => fp(mp_source as *const ()),
        "CFMessagePortSendRequest" => fp(mp_send as *const ()),
        "CFMessagePortIsValid" => fp(mp_valid as *const ()),
        "CFMessagePortInvalidate" => fp(mp_invalidate as *const ()),
        "CFUserNotificationDisplayAlert" => fp(user_alert as *const ()),
        "Gestalt" => fp(gestalt as *const ()),
        "UCCompareTextDefault" => fp(uc_compare as *const ()),
        "nw_retain" => fp(nw_retain as *const ()),
        "nw_release" => fp(nw_release as *const ()),
        "nw_parameters_create_secure_tcp" => fp(nw_params_tcp as *const ()),
        "_nw_parameters_configure_protocol_default_configuration" => fp(nw_params_default as *const ()),
        "_nw_parameters_configure_protocol_disable" => fp(nw_params_disable as *const ()),
        "nw_path_monitor_create" => fp(nw_path_mon as *const ()),
        "nw_path_monitor_set_queue" => fp(nw_path_set_q as *const ()),
        "nw_path_monitor_set_update_handler" => fp(nw_path_set_h as *const ()),
        "nw_path_monitor_start" => fp(nw_path_start as *const ()),
        "nw_path_monitor_cancel" => fp(nw_path_cancel as *const ()),
        "nw_path_uses_interface_type" => fp(nw_path_iface as *const ()),
        "nw_path_get_status" => fp(nw_path_status as *const ()),
        "nw_path_enumerate_interfaces" => fp(nw_path_enum_ifaces as *const ()),
        "nw_interface_get_type" => fp(nw_iface_get_type as *const ()),
        "nw_interface_get_name" => fp(nw_iface_get_name as *const ()),
        "nw_interface_get_index" => fp(nw_iface_get_index as *const ()),
        "nw_error_get_error_code" => fp(nw_error_get_code as *const ()),
        "nw_path_is_expensive" => fp(nw_path_expensive as *const ()),
        "nw_path_is_constrained" => fp(nw_path_constrained as *const ()),
        "nw_path_has_ipv4" => fp(nw_path_has_ipv4 as *const ()),
        "nw_path_has_ipv6" => fp(nw_path_has_ipv6 as *const ()),
        "nw_path_has_dns" => fp(nw_path_has_dns as *const ()),
        "nw_path_is_equal" => fp(nw_path_equal as *const ()),
        "nw_browse_descriptor_create_bonjour_service" => fp(nw_browse_create as *const ()),
        "nw_browse_descriptor_set_include_txt_record" => fp(nw_browse_txt as *const ()),
        "nw_advertise_descriptor_create_bonjour_service" => fp(nw_adv_create as *const ()),
        "nw_advertise_descriptor_set_txt_record_object" => fp(nw_adv_txt as *const ()),
        "nw_browser_create" => fp(nw_browser as *const ()),
        "nw_browser_set_queue" => fp(nw_browser_q as *const ()),
        "nw_browser_set_browse_results_changed_handler" => fp(nw_browser_h as *const ()),
        "nw_browser_set_state_changed_handler" => fp(nw_browser_state as *const ()),
        "nw_browser_start" => fp(nw_browser_start as *const ()),
        "nw_browser_cancel" => fp(nw_browser_cancel as *const ()),
        "nw_listener_create" => fp(nw_listener as *const ()),
        "nw_listener_set_queue" => fp(nw_listener_q as *const ()),
        "nw_listener_set_advertise_descriptor" => fp(nw_listener_adv as *const ()),
        "nw_listener_set_new_connection_handler" => fp(nw_listener_conn as *const ()),
        "nw_listener_start" => fp(nw_listener_start as *const ()),
        "nw_listener_cancel" => fp(nw_listener_cancel as *const ()),
        "nw_txt_record_create_dictionary" => fp(nw_txt_dict as *const ()),
        "nw_txt_record_set_key" => fp(nw_txt_set as *const ()),
        "nw_txt_record_access_key" => fp(nw_txt_get as *const ()),
        "nw_browse_result_copy_txt_record_object" => fp(nw_result_txt as *const ()),
        "nw_browse_result_get_changes" => fp(nw_result_changes as *const ()),
        "nw_browse_result_copy_endpoint" => fp(nw_result_endpoint as *const ()),
        "nw_endpoint_get_bonjour_service_name" => fp(nw_endpoint_bonjour_name as *const ()),
        "kCLLocationAccuracyBest" => cl_const(-1.0),
        "kCLLocationAccuracyBestForNavigation" => cl_const(-2.0),
        "kCLLocationAccuracyNearestTenMeters" => cl_const(10.0),
        "kCLLocationAccuracyHundredMeters" => cl_const(100.0),
        "kCLLocationAccuracyKilometer" => cl_const(1000.0),
        "kCLLocationAccuracyThreeKilometers" => cl_const(3000.0),
        "kCLDistanceFilterNone" => cl_const(-1.0),
        "kCLErrorDomain" => constant_str("kCLErrorDomain"),
        "AXPrefersNonBlinkingTextInsertionIndicator" => fp(ax_prefers_non_blinking as *const ()),
        "AXAnimatedImagesEnabled" => fp(ax_animated_images as *const ()),
        // UniformTypeIdentifiers standard UTType globals (real UTType objects, never NSString)
        "UTTypeItem" => uttype_const("public.item"),
        "UTTypeContent" => uttype_const("public.content"),
        "UTTypeCompositeContent" => uttype_const("public.composite-content"),
        "UTTypeDiskImage" => uttype_const("public.disk-image"),
        "UTTypeData" => uttype_const("public.data"),
        "UTTypeDirectory" => uttype_const("public.directory"),
        "UTTypeResolvable" => uttype_const("com.apple.resolvable"),
        "UTTypeSymbolicLink" => uttype_const("public.symlink"),
        "UTTypeExecutable" => uttype_const("public.executable"),
        "UTTypeMountPoint" => uttype_const("com.apple.mount-point"),
        "UTTypeAliasFile" => uttype_const("com.apple.alias-file"),
        "UTTypeURLBookmarkData" => uttype_const("com.apple.bookmark"),
        "UTTypeURL" => uttype_const("public.url"),
        "UTTypeFileURL" => uttype_const("public.file-url"),
        "UTTypeText" => uttype_const("public.text"),
        "UTTypePlainText" => uttype_const("public.plain-text"),
        "UTTypeUTF8PlainText" => uttype_const("public.utf8-plain-text"),
        "UTTypeUTF16ExternalPlainText" => uttype_const("public.utf16-external-plain-text"),
        "UTTypeUTF16PlainText" => uttype_const("public.utf16-plain-text"),
        "UTTypeDelimitedText" => uttype_const("public.delimited-values-text"),
        "UTTypeCommaSeparatedText" => uttype_const("public.comma-separated-values-text"),
        "UTTypeTabSeparatedText" => uttype_const("public.tab-separated-values-text"),
        "UTTypeUTF8TabSeparatedText" => uttype_const("public.utf8-tab-separated-values-text"),
        "UTTypeRTF" => uttype_const("public.rtf"),
        "UTTypeHTML" => uttype_const("public.html"),
        "UTTypeXML" => uttype_const("public.xml"),
        "UTTypeYAML" => uttype_const("public.yaml"),
        "UTTypeSourceCode" => uttype_const("public.source-code"),
        "UTTypeAssemblyLanguageSource" => uttype_const("public.assembly-source"),
        "UTTypeCSource" => uttype_const("public.c-source"),
        "UTTypeObjectiveCSource" => uttype_const("public.objective-c-source"),
        "UTTypeSwiftSource" => uttype_const("public.swift-source"),
        "UTTypeCPlusPlusSource" => uttype_const("public.c-plus-plus-source"),
        "UTTypeObjectiveCPlusPlusSource" => uttype_const("public.objective-c-plus-plus-source"),
        "UTTypeCHeader" => uttype_const("public.c-header"),
        "UTTypeCPlusPlusHeader" => uttype_const("public.c-plus-plus-header"),
        "UTTypeScript" => uttype_const("public.script"),
        "UTTypeAppleScript" => uttype_const("com.apple.applescript.text"),
        "UTTypeOSAScript" => uttype_const("com.apple.applescript.script"),
        "UTTypeOSAScriptBundle" => uttype_const("com.apple.applescript.script-bundle"),
        "UTTypeJavaScript" => uttype_const("com.netscape.javascript-source"),
        "UTTypeShellScript" => uttype_const("public.shell-script"),
        "UTTypePerlScript" => uttype_const("public.perl-script"),
        "UTTypePythonScript" => uttype_const("public.python-script"),
        "UTTypeRubyScript" => uttype_const("public.ruby-script"),
        "UTTypePHPScript" => uttype_const("public.php-script"),
        "UTTypeJSON" => uttype_const("public.json"),
        "UTTypePropertyList" => uttype_const("com.apple.property-list"),
        "UTTypeXMLPropertyList" => uttype_const("com.apple.xml-property-list"),
        "UTTypeBinaryPropertyList" => uttype_const("com.apple.binary-property-list"),
        "UTTypePDF" => uttype_const("com.adobe.pdf"),
        "UTTypeRTFD" => uttype_const("com.apple.rtfd"),
        "UTTypeFlatRTFD" => uttype_const("com.apple.flat-rtfd"),
        "UTTypeWebArchive" => uttype_const("com.apple.webarchive"),
        "UTTypeImage" => uttype_const("public.image"),
        "UTTypeJPEG" => uttype_const("public.jpeg"),
        "UTTypeTIFF" => uttype_const("public.tiff"),
        "UTTypeGIF" => uttype_const("com.compuserve.gif"),
        "UTTypePNG" => uttype_const("public.png"),
        "UTTypeICNS" => uttype_const("com.apple.icns"),
        "UTTypeBMP" => uttype_const("com.microsoft.bmp"),
        "UTTypeICO" => uttype_const("com.microsoft.ico"),
        "UTTypeRAWImage" => uttype_const("public.camera-raw-image"),
        "UTTypeSVG" => uttype_const("public.svg-image"),
        "UTTypeLivePhoto" => uttype_const("com.apple.live-photo"),
        "UTTypeHEIF" => uttype_const("public.heif"),
        "UTTypeHEIC" => uttype_const("public.heic"),
        "UTTypeWebP" => uttype_const("org.webmproject.webp"),
        "UTType3DContent" => uttype_const("public.3d-content"),
        "UTTypeUSD" => uttype_const("com.pixar.universal-scene-description"),
        "UTTypeUSDZ" => uttype_const("com.pixar.universal-scene-description-mobile"),
        "UTTypeRealityFile" => uttype_const("com.apple.reality"),
        "UTTypeSceneKitScene" => uttype_const("com.apple.scenekit.scene"),
        "UTTypeARReferenceObject" => uttype_const("com.apple.arobject"),
        "UTTypeAudiovisualContent" => uttype_const("public.audiovisual-content"),
        "UTTypeMovie" => uttype_const("public.movie"),
        "UTTypeVideo" => uttype_const("public.video"),
        "UTTypeAudio" => uttype_const("public.audio"),
        "UTTypeQuickTimeMovie" => uttype_const("com.apple.quicktime-movie"),
        "UTTypeMPEG" => uttype_const("public.mpeg"),
        "UTTypeMPEG2Video" => uttype_const("public.mpeg-2-video"),
        "UTTypeMPEG2TransportStream" => uttype_const("public.mpeg-2-transport-stream"),
        "UTTypeMP3" => uttype_const("public.mp3"),
        "UTTypeMPEG4Movie" => uttype_const("public.mpeg-4"),
        "UTTypeMPEG4Audio" => uttype_const("public.mpeg-4-audio"),
        "UTTypeAppleProtectedMPEG4Audio" => uttype_const("com.apple.protected-mpeg-4-audio"),
        "UTTypeAppleProtectedMPEG4Video" => uttype_const("com.apple.protected-mpeg-4-video"),
        "UTTypeAVI" => uttype_const("public.avi"),
        "UTTypeAIFF" => uttype_const("public.aiff-audio"),
        "UTTypeWAV" => uttype_const("com.microsoft.waveform-audio"),
        "UTTypeMIDI" => uttype_const("public.midi-audio"),
        "UTTypePlaylist" => uttype_const("public.playlist"),
        "UTTypeM3UPlaylist" => uttype_const("public.m3u-playlist"),
        "UTTypeFolder" => uttype_const("public.folder"),
        "UTTypeVolume" => uttype_const("public.volume"),
        "UTTypePackage" => uttype_const("com.apple.package"),
        "UTTypeBundle" => uttype_const("com.apple.bundle"),
        "UTTypePluginBundle" => uttype_const("com.apple.plugin"),
        "UTTypeSpotlightImporter" => uttype_const("com.apple.metadata-importer"),
        "UTTypeQuickLookGenerator" => uttype_const("com.apple.quicklook-generator"),
        "UTTypeXPCService" => uttype_const("com.apple.xpc-service"),
        "UTTypeFramework" => uttype_const("com.apple.framework"),
        "UTTypeApplication" => uttype_const("com.apple.application"),
        "UTTypeApplicationBundle" => uttype_const("com.apple.application-bundle"),
        "UTTypeApplicationExtension" => uttype_const("com.apple.application-and-system-extension"),
        "UTTypeUnixExecutable" => uttype_const("public.unix-executable"),
        "UTTypeEXE" => uttype_const("com.microsoft.windows-executable"),
        "UTTypeSystemPreferencesPane" => uttype_const("com.apple.systempreference.prefpane"),
        "UTTypeArchive" => uttype_const("public.archive"),
        "UTTypeGZIP" => uttype_const("org.gnu.gnu-zip-archive"),
        "UTTypeBZ2" => uttype_const("public.bzip2-archive"),
        "UTTypeZIP" => uttype_const("public.zip-archive"),
        "UTTypeAppleArchive" => uttype_const("com.apple.archive"),
        "UTTypeSpreadsheet" => uttype_const("public.spreadsheet"),
        "UTTypePresentation" => uttype_const("public.presentation"),
        "UTTypeDatabase" => uttype_const("public.database"),
        "UTTypeMessage" => uttype_const("public.message"),
        "UTTypeContact" => uttype_const("public.contact"),
        "UTTypeVCard" => uttype_const("public.vcard"),
        "UTTypeToDoItem" => uttype_const("public.to-do-item"),
        "UTTypeCalendarEvent" => uttype_const("public.calendar-event"),
        "UTTypeEmailMessage" => uttype_const("public.email-message"),
        "UTTypeInternetLocation" => uttype_const("com.apple.internet-location"),
        "UTTypeInternetShortcut" => uttype_const("com.apple.web-internet-location"),
        "UTTypeFont" => uttype_const("public.font"),
        "UTTypeBookmark" => uttype_const("public.bookmark"),
        "UTTypePKCS12" => uttype_const("com.rsa.pkcs-12"),
        "UTTypeX509Certificate" => uttype_const("public.x509-certificate"),
        "UTTypeEPUB" => uttype_const("org.idpf.epub-container"),
        "UTTypeLog" => uttype_const("public.log"),
        "UTTypeMakefile" => uttype_const("public.make-source"),
        "UTTypeTARArchive" => uttype_const("public.tar-archive"),
        "UTTagClassFilenameExtension" => constant_str("public.filename-extension"),
        "UTTagClassMIMEType" => constant_str("public.mime-type"),
        // ServiceManagement (XDG autostart backed)
        "kSMDomainUserLaunchd" => constant_str("kSMDomainUserLaunchd"),
        "kSMDomainSystemLaunchd" => constant_str("kSMDomainSystemLaunchd"),
        "SMJobCopyDictionary" => fp(sm_job_copy_dict as *const ()),
        "SMCopyAllJobDictionaries" => fp(sm_copy_all_jobs as *const ()),
        "SMJobSubmit" => fp(sm_job_submit as *const ()),
        "SMJobRemove" => fp(sm_job_remove as *const ()),
        "SMLoginItemSetEnabled" => fp(sm_login_item_set_enabled as *const ()),
        _ => return None,
    })
}

unsafe extern "C" fn ax_prefers_non_blinking() -> u8 { 0 }
unsafe extern "C" fn ax_animated_images() -> u8 { 1 }

fn cl_const(v: f64) -> u64 {
    let leaked: &'static f64 = Box::leak(Box::new(v));
    leaked as *const f64 as u64
}

#[derive(Default)]
struct ClState {
    delegate: u64,
    accuracy: f64,
    distance_filter: f64,
    updating: bool,
}
static CL_MANAGERS: std::sync::LazyLock<Mutex<std::collections::HashMap<u64, ClState>>> =
    std::sync::LazyLock::new(|| Mutex::new(std::collections::HashMap::new()));

fn geoclue_available() -> bool {
    std::path::Path::new("/usr/libexec/geoclue").exists()
        || std::path::Path::new("/usr/lib/geoclue-2.0/geoclue").exists()
}

pub fn ensure() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let loc_cls = super::objc::define_class("CLLocation", 0, 0);
        super::objc::add_method(loc_cls, "horizontalAccuracy", cl_loc_neg as u64, "d@:", false);
        super::objc::add_method(loc_cls, "verticalAccuracy", cl_loc_neg as u64, "d@:", false);
        super::objc::add_method(loc_cls, "altitude", cl_loc_zero as u64, "d@:", false);
        super::objc::add_method(loc_cls, "speed", cl_loc_neg as u64, "d@:", false);
        super::objc::add_method(loc_cls, "course", cl_loc_neg as u64, "d@:", false);

        let cls = super::objc::define_class("CLLocationManager", 0, 0);
        super::objc::add_method(cls, "locationServicesEnabled", cl_enabled as u64, "B@:", true);
        super::objc::add_method(cls, "authorizationStatus", cl_auth_status as u64, "i@:", true);
        super::objc::add_method(cls, "authorizationStatus", cl_auth_status as u64, "i@:", false);
        super::objc::add_method(cls, "accuracyAuthorization", cl_acc_auth as u64, "q@:", false);
        super::objc::add_method(cls, "init", cl_init as u64, "@@:", false);
        super::objc::add_method(cls, "delegate", cl_delegate as u64, "@@:", false);
        super::objc::add_method(cls, "setDelegate:", cl_set_delegate as u64, "v@:@", false);
        super::objc::add_method(cls, "desiredAccuracy", cl_get_acc as u64, "d@:", false);
        super::objc::add_method(cls, "setDesiredAccuracy:", cl_set_acc as u64, "v@:d", false);
        super::objc::add_method(cls, "distanceFilter", cl_get_dist as u64, "d@:", false);
        super::objc::add_method(cls, "setDistanceFilter:", cl_set_dist as u64, "v@:d", false);
        super::objc::add_method(cls, "startUpdatingLocation", cl_start as u64, "v@:", false);
        super::objc::add_method(cls, "stopUpdatingLocation", cl_stop as u64, "v@:", false);
        super::objc::add_method(cls, "requestLocation", cl_start as u64, "v@:", false);
        super::objc::add_method(cls, "requestWhenInUseAuthorization", cl_req_auth as u64, "v@:", false);
        super::objc::add_method(cls, "requestAlwaysAuthorization", cl_req_auth as u64, "v@:", false);
        super::objc::add_method(cls, "location", cl_location as u64, "@@:", false);
        super::objc::add_method(cls, "dealloc", cl_dealloc as u64, "v@:", false);

        register_user_notifications();
        register_un_notifications();
        register_uttype();
        register_service_management();
        register_local_auth();
        register_corespotlight();
    });
}
unsafe extern "C" fn cl_loc_neg(_t: u64, _: u64) -> f64 { -1.0 }
unsafe extern "C" fn cl_loc_zero(_t: u64, _: u64) -> f64 { 0.0 }
unsafe extern "C" fn cl_enabled(_c: u64, _: u64) -> u64 { u64::from(geoclue_available()) }
unsafe extern "C" fn cl_auth_status(_c: u64, _: u64) -> u64 {
    use super::avfoundation::privacy::{self, Kind};
    match privacy::status(Kind::Location) {
        privacy::AUTHORIZED => if geoclue_available() { 3 } else { 2 }, // AuthorizedAlways=3, Denied=2
        privacy::DENIED => 2,
        _ => 0, // NotDetermined
    }
}
unsafe extern "C" fn cl_acc_auth(_t: u64, _: u64) -> u64 { 0 } // CLAccuracyAuthorizationFullAccuracy
unsafe extern "C" fn cl_init(this: u64, _: u64) -> u64 {
    CL_MANAGERS.lock().unwrap_or_else(|e| e.into_inner()).insert(this, ClState { delegate: 0, accuracy: -1.0, distance_filter: -1.0, updating: false });
    this
}
unsafe extern "C" fn cl_delegate(this: u64, _: u64) -> u64 {
    CL_MANAGERS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|s| s.delegate).unwrap_or(0)
}
unsafe extern "C" fn cl_set_delegate(this: u64, _: u64, d: u64) {
    CL_MANAGERS.lock().unwrap_or_else(|e| e.into_inner()).entry(this).or_default().delegate = d;
}
unsafe extern "C" fn cl_get_acc(this: u64, _: u64) -> f64 {
    CL_MANAGERS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|s| s.accuracy).unwrap_or(-1.0)
}
unsafe extern "C" fn cl_set_acc(this: u64, _: u64, a: f64) {
    CL_MANAGERS.lock().unwrap_or_else(|e| e.into_inner()).entry(this).or_default().accuracy = a;
}
unsafe extern "C" fn cl_get_dist(this: u64, _: u64) -> f64 {
    CL_MANAGERS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|s| s.distance_filter).unwrap_or(-1.0)
}
unsafe extern "C" fn cl_set_dist(this: u64, _: u64, d: f64) {
    CL_MANAGERS.lock().unwrap_or_else(|e| e.into_inner()).entry(this).or_default().distance_filter = d;
}
unsafe extern "C" fn cl_start(this: u64, _: u64) {
    let delegate = {
        let mut g = CL_MANAGERS.lock().unwrap_or_else(|e| e.into_inner());
        let st = g.entry(this).or_default();
        st.updating = true;
        st.delegate
    };
    if !geoclue_available() && delegate != 0 {
        let sel = super::objc::selector("locationManager:didFailWithError:");
        if super::objc::find_method_imp(delegate, sel) != 0 {
            let dom = cf::bridge::str_new("kCLErrorDomain", false) as u64;
            let err = super::objc::msg_send(super::objc::class_by_name("NSError"), "errorWithDomain:code:userInfo:", &[dom, 1, 0]);
            cf::release(dom as _);
            super::objc::msg_send_sel(delegate, sel, &[this, err]);
        }
    }
}
unsafe extern "C" fn cl_stop(this: u64, _: u64) {
    if let Some(st) = CL_MANAGERS.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&this) {
        st.updating = false;
    }
}
unsafe extern "C" fn cl_req_auth(this: u64, _: u64) {
    use super::avfoundation::privacy::{self, Kind};
    let _ = privacy::request(Kind::Location);
    let delegate = cl_delegate(this, 0);
    if delegate != 0 {
        let sel = super::objc::selector("locationManagerDidChangeAuthorization:");
        if super::objc::find_method_imp(delegate, sel) != 0 {
            super::objc::msg_send_sel(delegate, sel, &[this]);
        }
    }
}
unsafe extern "C" fn cl_location(_t: u64, _: u64) -> u64 { 0 }
unsafe extern "C" fn cl_dealloc(this: u64, _: u64) {
    CL_MANAGERS.lock().unwrap_or_else(|e| e.into_inner()).remove(&this);
}

// ----- NSUserNotification / NSUserNotificationCenter (backed by Obuntu mako / notify-send) -----

#[derive(Default, Clone)]
struct UserNotif {
    title: String,
    subtitle: String,
    informative_text: String,
    identifier: String,
    sound_name: String,
    action_button_title: String,
    other_button_title: String,
    has_action_button: bool,
    has_reply_button: bool,
    user_info: u64,
}

static USER_NOTIFS: OnceLock<Mutex<std::collections::HashMap<u64, UserNotif>>> = OnceLock::new();
static NOTIF_CENTER_DEL: AtomicU64 = AtomicU64::new(0);
static NOTIF_CENTER_INST: AtomicU64 = AtomicU64::new(0);
static DELIVERED_NOTIFS: OnceLock<Mutex<Vec<u64>>> = OnceLock::new();
static SCHEDULED_NOTIFS: OnceLock<Mutex<Vec<u64>>> = OnceLock::new();

fn un_map() -> &'static Mutex<std::collections::HashMap<u64, UserNotif>> {
    USER_NOTIFS.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
}

fn register_user_notifications() {
    let n = super::objc::define_class("NSUserNotification", 0, 0);
    super::objc::add_method(n, "init", un_init as u64, "@@:", false);
    super::objc::add_method(n, "title", un_title as u64, "@@:", false);
    super::objc::add_method(n, "setTitle:", un_set_title as u64, "v@:@", false);
    super::objc::add_method(n, "subtitle", un_subtitle as u64, "@@:", false);
    super::objc::add_method(n, "setSubtitle:", un_set_subtitle as u64, "v@:@", false);
    super::objc::add_method(n, "informativeText", un_info as u64, "@@:", false);
    super::objc::add_method(n, "setInformativeText:", un_set_info as u64, "v@:@", false);
    super::objc::add_method(n, "identifier", un_id as u64, "@@:", false);
    super::objc::add_method(n, "setIdentifier:", un_set_id as u64, "v@:@", false);
    super::objc::add_method(n, "soundName", un_sound as u64, "@@:", false);
    super::objc::add_method(n, "setSoundName:", un_set_sound as u64, "v@:@", false);
    super::objc::add_method(n, "actionButtonTitle", un_act as u64, "@@:", false);
    super::objc::add_method(n, "setActionButtonTitle:", un_set_act as u64, "v@:@", false);
    super::objc::add_method(n, "otherButtonTitle", un_other as u64, "@@:", false);
    super::objc::add_method(n, "setOtherButtonTitle:", un_set_other as u64, "v@:@", false);
    super::objc::add_method(n, "hasActionButton", un_has_act as u64, "B@:", false);
    super::objc::add_method(n, "setHasActionButton:", un_set_has_act as u64, "v@:B", false);
    super::objc::add_method(n, "hasReplyButton", un_has_reply as u64, "B@:", false);
    super::objc::add_method(n, "setHasReplyButton:", un_set_has_reply as u64, "v@:B", false);
    super::objc::add_method(n, "userInfo", un_uinfo as u64, "@@:", false);
    super::objc::add_method(n, "setUserInfo:", un_set_uinfo as u64, "v@:@", false);
    super::objc::add_method(n, "dealloc", un_dealloc as u64, "v@:", false);

    let c = super::objc::define_class("NSUserNotificationCenter", 0, 0);
    super::objc::add_method(c, "defaultUserNotificationCenter", unc_default as u64, "@@:", true);
    super::objc::add_method(c, "delegate", unc_delegate as u64, "@@:", false);
    super::objc::add_method(c, "setDelegate:", unc_set_delegate as u64, "v@:@", false);
    super::objc::add_method(c, "deliverNotification:", unc_deliver as u64, "v@:@", false);
    super::objc::add_method(c, "scheduleNotification:", unc_schedule as u64, "v@:@", false);
    super::objc::add_method(c, "removeDeliveredNotification:", unc_rm_deliv as u64, "v@:@", false);
    super::objc::add_method(c, "removeScheduledNotification:", unc_rm_sched as u64, "v@:@", false);
    super::objc::add_method(c, "removeAllDeliveredNotifications", unc_rm_all as u64, "v@:", false);
    super::objc::add_method(c, "deliveredNotifications", unc_delivered as u64, "@@:", false);
    super::objc::add_method(c, "scheduledNotifications", unc_scheduled as u64, "@@:", false);
    super::objc::add_method(c, "setScheduledNotifications:", unc_set_scheduled as u64, "v@:@", false);
}

fn un_str(s: &str) -> u64 {
    let o = bridge::str_new(s, false) as u64;
    if o != 0 {
        super::objc::push_autorelease(o);
    }
    o
}

unsafe extern "C" fn un_init(this: u64, _: u64) -> u64 {
    un_map().lock().unwrap_or_else(|e| e.into_inner()).entry(this).or_default();
    this
}
unsafe extern "C" fn un_title(this: u64, _: u64) -> u64 {
    un_str(&un_map().lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|n| n.title.clone()).unwrap_or_default())
}
unsafe extern "C" fn un_set_title(this: u64, _: u64, s: u64) {
    un_map().lock().unwrap_or_else(|e| e.into_inner()).entry(this).or_default().title = text_of(s as _);
}
unsafe extern "C" fn un_subtitle(this: u64, _: u64) -> u64 {
    un_str(&un_map().lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|n| n.subtitle.clone()).unwrap_or_default())
}
unsafe extern "C" fn un_set_subtitle(this: u64, _: u64, s: u64) {
    un_map().lock().unwrap_or_else(|e| e.into_inner()).entry(this).or_default().subtitle = text_of(s as _);
}
unsafe extern "C" fn un_info(this: u64, _: u64) -> u64 {
    un_str(&un_map().lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|n| n.informative_text.clone()).unwrap_or_default())
}
unsafe extern "C" fn un_set_info(this: u64, _: u64, s: u64) {
    un_map().lock().unwrap_or_else(|e| e.into_inner()).entry(this).or_default().informative_text = text_of(s as _);
}
unsafe extern "C" fn un_id(this: u64, _: u64) -> u64 {
    un_str(&un_map().lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|n| n.identifier.clone()).unwrap_or_default())
}
unsafe extern "C" fn un_set_id(this: u64, _: u64, s: u64) {
    un_map().lock().unwrap_or_else(|e| e.into_inner()).entry(this).or_default().identifier = text_of(s as _);
}
unsafe extern "C" fn un_sound(this: u64, _: u64) -> u64 {
    un_str(&un_map().lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|n| n.sound_name.clone()).unwrap_or_default())
}
unsafe extern "C" fn un_set_sound(this: u64, _: u64, s: u64) {
    un_map().lock().unwrap_or_else(|e| e.into_inner()).entry(this).or_default().sound_name = text_of(s as _);
}
unsafe extern "C" fn un_act(this: u64, _: u64) -> u64 {
    un_str(&un_map().lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|n| n.action_button_title.clone()).unwrap_or_default())
}
unsafe extern "C" fn un_set_act(this: u64, _: u64, s: u64) {
    un_map().lock().unwrap_or_else(|e| e.into_inner()).entry(this).or_default().action_button_title = text_of(s as _);
}
unsafe extern "C" fn un_other(this: u64, _: u64) -> u64 {
    un_str(&un_map().lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|n| n.other_button_title.clone()).unwrap_or_default())
}
unsafe extern "C" fn un_set_other(this: u64, _: u64, s: u64) {
    un_map().lock().unwrap_or_else(|e| e.into_inner()).entry(this).or_default().other_button_title = text_of(s as _);
}
unsafe extern "C" fn un_has_act(this: u64, _: u64) -> u8 {
    u8::from(un_map().lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|n| n.has_action_button).unwrap_or(false))
}
unsafe extern "C" fn un_set_has_act(this: u64, _: u64, v: u8) {
    un_map().lock().unwrap_or_else(|e| e.into_inner()).entry(this).or_default().has_action_button = v != 0;
}
unsafe extern "C" fn un_has_reply(this: u64, _: u64) -> u8 {
    u8::from(un_map().lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|n| n.has_reply_button).unwrap_or(false))
}
unsafe extern "C" fn un_set_has_reply(this: u64, _: u64, v: u8) {
    un_map().lock().unwrap_or_else(|e| e.into_inner()).entry(this).or_default().has_reply_button = v != 0;
}
unsafe extern "C" fn un_uinfo(this: u64, _: u64) -> u64 {
    un_map().lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|n| n.user_info).unwrap_or(0)
}
unsafe extern "C" fn un_set_uinfo(this: u64, _: u64, d: u64) {
    if d != 0 {
        super::objc::msg_send(d, "retain", &[]);
    }
    un_map().lock().unwrap_or_else(|e| e.into_inner()).entry(this).or_default().user_info = d;
}
unsafe extern "C" fn un_dealloc(this: u64, _: u64) {
    un_map().lock().unwrap_or_else(|e| e.into_inner()).remove(&this);
}

unsafe extern "C" fn unc_default(cls: u64, _: u64) -> u64 {
    let cur = NOTIF_CENTER_INST.load(Ordering::Acquire);
    if cur != 0 {
        return cur;
    }
    let inst = super::objc::msg_send(cls, "alloc", &[]);
    let inst = super::objc::msg_send(inst, "init", &[]);
    NOTIF_CENTER_INST.store(inst, Ordering::Release);
    inst
}
unsafe extern "C" fn unc_delegate(_: u64, _: u64) -> u64 { NOTIF_CENTER_DEL.load(Ordering::Acquire) }
unsafe extern "C" fn unc_set_delegate(_: u64, _: u64, d: u64) { NOTIF_CENTER_DEL.store(d, Ordering::Release); }
unsafe extern "C" fn unc_deliver(this: u64, _: u64, notif: u64) {
    if notif == 0 {
        return;
    }
    super::objc::msg_send(notif, "retain", &[]);
    DELIVERED_NOTIFS.get_or_init(|| Mutex::new(Vec::new())).lock().unwrap_or_else(|e| e.into_inner()).push(notif);
    let info = un_map().lock().unwrap_or_else(|e| e.into_inner()).get(&notif).cloned().unwrap_or_default();
    let offscreen = std::env::var("OBUNTU_MAC_OFFSCREEN").as_deref() == Ok("1");
    if !offscreen && (!info.title.is_empty() || !info.informative_text.is_empty()) {
        let summary = if info.title.is_empty() { "Notification".to_string() } else { info.title };
        let body = if info.subtitle.is_empty() {
            info.informative_text
        } else if info.informative_text.is_empty() {
            info.subtitle
        } else {
            format!("{}\n{}", info.subtitle, info.informative_text)
        };
        let _ = std::process::Command::new("notify-send").arg(&summary).arg(&body).spawn();
    }
    let del = NOTIF_CENTER_DEL.load(Ordering::Acquire);
    if del != 0 {
        let sel = super::objc::selector("userNotificationCenter:didDeliverNotification:");
        if super::objc::find_method_imp(del, sel) != 0 {
            super::objc::msg_send_sel(del, sel, &[this, notif]);
        }
    }
}
unsafe extern "C" fn unc_schedule(this: u64, _: u64, notif: u64) {
    if notif != 0 {
        super::objc::msg_send(notif, "retain", &[]);
        SCHEDULED_NOTIFS.get_or_init(|| Mutex::new(Vec::new())).lock().unwrap_or_else(|e| e.into_inner()).push(notif);
        unc_deliver(this, 0, notif);
    }
}
unsafe extern "C" fn unc_rm_deliv(_: u64, _: u64, notif: u64) {
    if let Some(m) = DELIVERED_NOTIFS.get() {
        m.lock().unwrap_or_else(|e| e.into_inner()).retain(|&x| x != notif);
    }
}
unsafe extern "C" fn unc_rm_sched(_: u64, _: u64, notif: u64) {
    if let Some(m) = SCHEDULED_NOTIFS.get() {
        m.lock().unwrap_or_else(|e| e.into_inner()).retain(|&x| x != notif);
    }
}
unsafe extern "C" fn unc_rm_all(_: u64, _: u64) {
    if let Some(m) = DELIVERED_NOTIFS.get() {
        m.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }
}
unsafe extern "C" fn unc_delivered(_: u64, _: u64) -> u64 {
    let items: Vec<u64> = DELIVERED_NOTIFS
        .get()
        .map(|m| m.lock().unwrap_or_else(|e| e.into_inner()).clone())
        .unwrap_or_default();
    let cls = super::objc::class_by_name("NSArray");
    super::objc::msg_send(cls, "arrayWithObjects:count:", &[items.as_ptr() as u64, items.len() as u64])
}
unsafe extern "C" fn unc_scheduled(_: u64, _: u64) -> u64 {
    let items: Vec<u64> = SCHEDULED_NOTIFS
        .get()
        .map(|m| m.lock().unwrap_or_else(|e| e.into_inner()).clone())
        .unwrap_or_default();
    let cls = super::objc::class_by_name("NSArray");
    super::objc::msg_send(cls, "arrayWithObjects:count:", &[items.as_ptr() as u64, items.len() as u64])
}
unsafe extern "C" fn unc_set_scheduled(_: u64, _: u64, _arr: u64) {}

// ----- UserNotifications framework (UNUserNotificationCenter / UNNotificationContent / UNNotificationRequest) -----

static UN_CENTER_INST: AtomicU64 = AtomicU64::new(0);
static UN_CENTER_DEL: AtomicU64 = AtomicU64::new(0);
static UN_REQS: OnceLock<Mutex<std::collections::HashMap<u64, (String, u64)>>> = OnceLock::new();

fn register_un_notifications() {
    let nc = super::objc::define_class("UNNotificationContent", 0, 0);
    super::objc::add_method(nc, "init", un_init as u64, "@@:", false);
    super::objc::add_method(nc, "title", un_title as u64, "@@:", false);
    super::objc::add_method(nc, "subtitle", un_subtitle as u64, "@@:", false);
    super::objc::add_method(nc, "body", un_info as u64, "@@:", false);
    super::objc::add_method(nc, "userInfo", un_uinfo as u64, "@@:", false);
    super::objc::add_method(nc, "copyWithZone:", ut_copy as u64, "@@:^v", false);

    let mnc = super::objc::define_class("UNMutableNotificationContent", nc, 0);
    super::objc::add_method(mnc, "setTitle:", un_set_title as u64, "v@:@", false);
    super::objc::add_method(mnc, "setSubtitle:", un_set_subtitle as u64, "v@:@", false);
    super::objc::add_method(mnc, "setBody:", un_set_info as u64, "v@:@", false);
    super::objc::add_method(mnc, "setUserInfo:", un_set_uinfo as u64, "v@:@", false);
    super::objc::add_method(mnc, "setSound:", un_nop1 as u64, "v@:@", false);
    super::objc::add_method(mnc, "setBadge:", un_nop1 as u64, "v@:@", false);
    super::objc::add_method(mnc, "setCategoryIdentifier:", un_nop1 as u64, "v@:@", false);
    super::objc::add_method(mnc, "setThreadIdentifier:", un_nop1 as u64, "v@:@", false);

    let snd = super::objc::define_class("UNNotificationSound", 0, 0);
    super::objc::add_method(snd, "defaultSound", un_snd_def as u64, "@@:", true);
    super::objc::add_method(snd, "defaultCriticalSound", un_snd_def as u64, "@@:", true);
    super::objc::add_method(snd, "defaultCriticalSoundWithAudioVolume:", un_snd_vol as u64, "@@:f", true);
    super::objc::add_method(snd, "defaultRingtoneSound", un_snd_def as u64, "@@:", true);
    super::objc::add_method(snd, "soundNamed:", un_snd_named as u64, "@@:@", true);
    super::objc::add_method(snd, "criticalSoundNamed:", un_snd_named as u64, "@@:@", true);
    super::objc::add_method(snd, "criticalSoundNamed:withAudioVolume:", un_snd_named_vol as u64, "@@:@f", true);

    let icon = super::objc::define_class("UNNotificationActionIcon", 0, 0);
    super::objc::add_method(icon, "iconWithSystemImageName:", un_icon_sys as u64, "@@:@", true);
    super::objc::add_method(icon, "iconWithTemplateImageName:", un_icon_tpl as u64, "@@:@", true);
    super::objc::add_method(icon, "copyWithZone:", ut_copy as u64, "@@:^v", false);

    let act = super::objc::define_class("UNNotificationAction", 0, 0);
    super::objc::add_method(act, "actionWithIdentifier:title:options:", un_act_mk as u64, "@@:@@Q", true);
    super::objc::add_method(act, "actionWithIdentifier:title:options:icon:", un_act_mk_icon as u64, "@@:@@Q@", true);
    super::objc::add_method(act, "identifier", un_act_id as u64, "@@:", false);
    super::objc::add_method(act, "title", un_act_title as u64, "@@:", false);
    super::objc::add_method(act, "options", un_act_opts as u64, "Q@:", false);
    super::objc::add_method(act, "icon", un_act_icon as u64, "@@:", false);
    super::objc::add_method(act, "copyWithZone:", ut_copy as u64, "@@:^v", false);

    let tact = super::objc::define_class("UNTextInputNotificationAction", act, 0);
    super::objc::add_method(tact, "actionWithIdentifier:title:options:textInputButtonTitle:textInputPlaceholder:", un_tact_mk as u64, "@@:@@Q@@", true);
    super::objc::add_method(tact, "actionWithIdentifier:title:options:icon:textInputButtonTitle:textInputPlaceholder:", un_tact_mk_icon as u64, "@@:@@Q@@@", true);

    let cat = super::objc::define_class("UNNotificationCategory", 0, 0);
    super::objc::add_method(cat, "categoryWithIdentifier:actions:intentIdentifiers:options:", un_cat_mk as u64, "@@:@@@Q", true);
    super::objc::add_method(cat, "categoryWithIdentifier:actions:intentIdentifiers:hiddenPreviewsBodyPlaceholder:options:", un_cat_mk5 as u64, "@@:@@@@Q", true);
    super::objc::add_method(cat, "categoryWithIdentifier:actions:intentIdentifiers:hiddenPreviewsBodyPlaceholder:categorySummaryFormat:options:", un_cat_mk6 as u64, "@@:@@@@@Q", true);
    super::objc::add_method(cat, "identifier", un_act_id as u64, "@@:", false);
    super::objc::add_method(cat, "actions", un_cat_actions as u64, "@@:", false);
    super::objc::add_method(cat, "intentIdentifiers", un_cat_intents as u64, "@@:", false);
    super::objc::add_method(cat, "options", un_act_opts as u64, "Q@:", false);
    super::objc::add_method(cat, "copyWithZone:", ut_copy as u64, "@@:^v", false);

    let trig = super::objc::define_class("UNNotificationTrigger", 0, 0);
    super::objc::add_method(trig, "repeats", un_ret_no as u64, "B@:", false);
    let ti_trig = super::objc::define_class("UNTimeIntervalNotificationTrigger", trig, 0);
    super::objc::add_method(ti_trig, "triggerWithTimeInterval:repeats:", un_ti_trig as u64, "@@:dB", true);
    let cal_trig = super::objc::define_class("UNCalendarNotificationTrigger", trig, 0);
    super::objc::add_method(cal_trig, "triggerWithDateMatchingComponents:repeats:", un_cal_trig as u64, "@@:@B", true);

    let att = super::objc::define_class("UNNotificationAttachment", 0, 0);
    super::objc::add_method(att, "attachmentWithIdentifier:URL:options:error:", un_att_mk as u64, "@@:@@@o^@", true);

    let req = super::objc::define_class("UNNotificationRequest", 0, 0);
    super::objc::add_method(req, "requestWithIdentifier:content:trigger:", un_req_mk as u64, "@@:@@@", true);
    super::objc::add_method(req, "identifier", un_req_id as u64, "@@:", false);
    super::objc::add_method(req, "content", un_req_content as u64, "@@:", false);
    super::objc::add_method(req, "trigger", un_ret_nil as u64, "@@:", false);

    let notif = super::objc::define_class("UNNotification", 0, 0);
    super::objc::add_method(notif, "request", un_ret_nil as u64, "@@:", false);
    super::objc::add_method(notif, "date", un_ret_nil as u64, "@@:", false);

    let resp = super::objc::define_class("UNNotificationResponse", 0, 0);
    super::objc::add_method(resp, "notification", un_ret_nil as u64, "@@:", false);
    super::objc::add_method(resp, "actionIdentifier", un_act_id as u64, "@@:", false);
    let tresp = super::objc::define_class("UNTextInputNotificationResponse", resp, 0);
    super::objc::add_method(tresp, "userText", un_act_title as u64, "@@:", false);

    let set = super::objc::define_class("UNNotificationSettings", 0, 0);
    super::objc::add_method(set, "authorizationStatus", un_set_auth as u64, "q@:", false);
    super::objc::add_method(set, "alertSetting", un_set_enabled as u64, "q@:", false);
    super::objc::add_method(set, "soundSetting", un_set_enabled as u64, "q@:", false);
    super::objc::add_method(set, "badgeSetting", un_set_enabled as u64, "q@:", false);
    super::objc::add_method(set, "notificationCenterSetting", un_set_enabled as u64, "q@:", false);
    super::objc::add_method(set, "lockScreenSetting", un_set_enabled as u64, "q@:", false);
    super::objc::add_method(set, "alertStyle", un_set_enabled as u64, "q@:", false);
    super::objc::add_method(set, "showPreviewsSetting", un_set_enabled as u64, "q@:", false);
    super::objc::add_method(set, "criticalAlertSetting", un_set_enabled as u64, "q@:", false);
    super::objc::add_method(set, "providesAppNotificationSettings", un_ret_no as u64, "B@:", false);
    super::objc::add_method(set, "timeSensitiveSetting", un_set_enabled as u64, "q@:", false);

    let ctr = super::objc::define_class("UNUserNotificationCenter", 0, 0);
    super::objc::add_method(ctr, "currentNotificationCenter", un_ctr_cur as u64, "@@:", true);
    super::objc::add_method(ctr, "delegate", un_ctr_del as u64, "@@:", false);
    super::objc::add_method(ctr, "setDelegate:", un_ctr_set_del as u64, "v@:@", false);
    super::objc::add_method(ctr, "supportsContentExtensions", un_ret_yes as u64, "B@:", false);
    super::objc::add_method(ctr, "requestAuthorizationWithOptions:completionHandler:", un_ctr_req_auth as u64, "v@:Q@?", false);
    super::objc::add_method(ctr, "getNotificationSettingsWithCompletionHandler:", un_ctr_get_settings as u64, "v@:@?", false);
    super::objc::add_method(ctr, "setNotificationCategories:", un_ctr_set_cats as u64, "v@:@", false);
    super::objc::add_method(ctr, "getNotificationCategoriesWithCompletionHandler:", un_ctr_get_cats as u64, "v@:@?", false);
    super::objc::add_method(ctr, "addNotificationRequest:withCompletionHandler:", un_ctr_add_req as u64, "v@:@@?", false);
    super::objc::add_method(ctr, "getPendingNotificationRequestsWithCompletionHandler:", un_ctr_get_arr as u64, "v@:@?", false);
    super::objc::add_method(ctr, "getDeliveredNotificationsWithCompletionHandler:", un_ctr_get_arr as u64, "v@:@?", false);
    super::objc::add_method(ctr, "removePendingNotificationRequestsWithIdentifiers:", un_nop1 as u64, "v@:@", false);
    super::objc::add_method(ctr, "removeDeliveredNotificationsWithIdentifiers:", un_nop1 as u64, "v@:@", false);
    super::objc::add_method(ctr, "removeAllPendingNotificationRequests", un_nop0 as u64, "v@:", false);
    super::objc::add_method(ctr, "removeAllDeliveredNotifications", un_nop0 as u64, "v@:", false);
    super::objc::add_method(ctr, "setBadgeCount:withCompletionHandler:", un_ctr_set_badge as u64, "v@:q@?", false);
}

#[derive(Default, Clone)]
struct UnActionMeta {
    id: String,
    title: String,
    options: u64,
    icon: u64,
    actions: u64,
    intents: u64,
}
static UN_META: OnceLock<Mutex<std::collections::HashMap<u64, UnActionMeta>>> = OnceLock::new();
static UN_CATS_SET: AtomicU64 = AtomicU64::new(0);
fn un_meta() -> &'static Mutex<std::collections::HashMap<u64, UnActionMeta>> {
    UN_META.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
}

unsafe extern "C" fn un_nop0(_: u64, _: u64) {}
unsafe extern "C" fn un_nop1(_: u64, _: u64, _: u64) {}
unsafe extern "C" fn un_ret_yes(_: u64, _: u64) -> u8 { 1 }
unsafe extern "C" fn un_ret_no(_: u64, _: u64) -> u8 { 0 }
unsafe extern "C" fn un_ret_nil(_: u64, _: u64) -> u64 { 0 }
unsafe extern "C" fn un_set_auth(_: u64, _: u64) -> i64 {
    use super::avfoundation::privacy::{self, Kind};
    match privacy::status(Kind::Notifications) {
        privacy::AUTHORIZED => 2, // UNAuthorizationStatusAuthorized
        privacy::DENIED => 1,     // UNAuthorizationStatusDenied
        _ => 0,                   // UNAuthorizationStatusNotDetermined
    }
}
unsafe extern "C" fn un_set_enabled(_: u64, _: u64) -> i64 { 2 } // UNNotificationSettingEnabled
unsafe extern "C" fn un_snd_def(cls: u64, _: u64) -> u64 {
    let o = super::objc::msg_send(cls, "alloc", &[]);
    super::objc::push_autorelease(super::objc::msg_send(o, "init", &[]))
}
unsafe extern "C" fn un_snd_vol(cls: u64, sel: u64, _: f32) -> u64 { un_snd_def(cls, sel) }
unsafe extern "C" fn un_snd_named(cls: u64, sel: u64, _: u64) -> u64 { un_snd_def(cls, sel) }
unsafe extern "C" fn un_snd_named_vol(cls: u64, sel: u64, _: u64, _: f32) -> u64 { un_snd_def(cls, sel) }
unsafe extern "C" fn un_icon_sys(cls: u64, _: u64, name: u64) -> u64 {
    let o = un_snd_def(cls, 0);
    un_meta().lock().unwrap_or_else(|e| e.into_inner()).insert(o, UnActionMeta { id: text_of(name as _), ..Default::default() });
    o
}
unsafe extern "C" fn un_icon_tpl(cls: u64, sel: u64, name: u64) -> u64 { un_icon_sys(cls, sel, name) }
unsafe extern "C" fn un_act_mk(cls: u64, _: u64, id: u64, title: u64, opts: u64) -> u64 {
    un_act_mk_icon(cls, 0, id, title, opts, 0)
}
unsafe extern "C" fn un_act_mk_icon(cls: u64, _: u64, id: u64, title: u64, opts: u64, icon: u64) -> u64 {
    let o = un_snd_def(cls, 0);
    if icon != 0 { super::objc::msg_send(icon, "retain", &[]); }
    un_meta().lock().unwrap_or_else(|e| e.into_inner()).insert(o, UnActionMeta {
        id: text_of(id as _), title: text_of(title as _), options: opts, icon, ..Default::default()
    });
    o
}
unsafe extern "C" fn un_tact_mk(cls: u64, _: u64, id: u64, title: u64, opts: u64, _btn: u64, _ph: u64) -> u64 {
    un_act_mk_icon(cls, 0, id, title, opts, 0)
}
unsafe extern "C" fn un_tact_mk_icon(cls: u64, _: u64, id: u64, title: u64, opts: u64, icon: u64, _btn: u64, _ph: u64) -> u64 {
    un_act_mk_icon(cls, 0, id, title, opts, icon)
}
unsafe extern "C" fn un_act_id(this: u64, _: u64) -> u64 {
    un_str(&un_meta().lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|m| m.id.clone()).unwrap_or_default())
}
unsafe extern "C" fn un_act_title(this: u64, _: u64) -> u64 {
    un_str(&un_meta().lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|m| m.title.clone()).unwrap_or_default())
}
unsafe extern "C" fn un_act_opts(this: u64, _: u64) -> u64 {
    un_meta().lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|m| m.options).unwrap_or(0)
}
unsafe extern "C" fn un_act_icon(this: u64, _: u64) -> u64 {
    un_meta().lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|m| m.icon).unwrap_or(0)
}
unsafe extern "C" fn un_cat_actions(this: u64, _: u64) -> u64 {
    let a = un_meta().lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|m| m.actions).unwrap_or(0);
    if a != 0 { a } else { super::objc::msg_send(super::objc::class_by_name("NSArray"), "array", &[]) }
}
unsafe extern "C" fn un_cat_intents(this: u64, _: u64) -> u64 {
    let a = un_meta().lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|m| m.intents).unwrap_or(0);
    if a != 0 { a } else { super::objc::msg_send(super::objc::class_by_name("NSArray"), "array", &[]) }
}
unsafe extern "C" fn un_cat_mk(cls: u64, _: u64, id: u64, actions: u64, intents: u64, opts: u64) -> u64 {
    let o = un_snd_def(cls, 0);
    if actions != 0 { super::objc::msg_send(actions, "retain", &[]); }
    if intents != 0 { super::objc::msg_send(intents, "retain", &[]); }
    un_meta().lock().unwrap_or_else(|e| e.into_inner()).insert(o, UnActionMeta {
        id: text_of(id as _), options: opts, actions, intents, ..Default::default()
    });
    o
}
unsafe extern "C" fn un_cat_mk5(cls: u64, _: u64, id: u64, actions: u64, intents: u64, _ph: u64, opts: u64) -> u64 {
    un_cat_mk(cls, 0, id, actions, intents, opts)
}
unsafe extern "C" fn un_cat_mk6(cls: u64, _: u64, id: u64, actions: u64, intents: u64, _ph: u64, _fmt: u64, opts: u64) -> u64 {
    un_cat_mk(cls, 0, id, actions, intents, opts)
}
unsafe extern "C" fn un_ti_trig(cls: u64, _: u64, _secs: f64, _rep: u8) -> u64 { un_snd_def(cls, 0) }
unsafe extern "C" fn un_cal_trig(cls: u64, _: u64, _comps: u64, _rep: u8) -> u64 { un_snd_def(cls, 0) }
unsafe extern "C" fn un_att_mk(cls: u64, _: u64, id: u64, _url: u64, _opts: u64, err: *mut u64) -> u64 {
    if !err.is_null() { *err = 0; }
    let o = un_snd_def(cls, 0);
    un_meta().lock().unwrap_or_else(|e| e.into_inner()).insert(o, UnActionMeta { id: text_of(id as _), ..Default::default() });
    o
}
unsafe extern "C" fn un_ctr_set_cats(_: u64, _: u64, cats: u64) {
    if cats != 0 { super::objc::msg_send(cats, "retain", &[]); }
    let old = UN_CATS_SET.swap(cats, Ordering::AcqRel);
    if old != 0 { super::objc::msg_send(old, "release", &[]); }
}
unsafe extern "C" fn un_ctr_set_badge(_: u64, _: u64, _count: i64, block: u64) {
    if block != 0 { super::blocks::invoke_args(block as *mut u8, &[0u64]); }
}
unsafe extern "C" fn un_req_mk(cls: u64, _: u64, id: u64, content: u64, _trig: u64) -> u64 {
    let o = super::objc::msg_send(cls, "alloc", &[]);
    let o = super::objc::msg_send(o, "init", &[]);
    if content != 0 { super::objc::msg_send(content, "retain", &[]); }
    UN_REQS.get_or_init(|| Mutex::new(std::collections::HashMap::new())).lock().unwrap_or_else(|e| e.into_inner()).insert(o, (text_of(id as _), content));
    super::objc::push_autorelease(o)
}
unsafe extern "C" fn un_req_id(this: u64, _: u64) -> u64 {
    un_str(&UN_REQS.get_or_init(|| Mutex::new(std::collections::HashMap::new())).lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|v| v.0.clone()).unwrap_or_default())
}
unsafe extern "C" fn un_req_content(this: u64, _: u64) -> u64 {
    UN_REQS.get_or_init(|| Mutex::new(std::collections::HashMap::new())).lock().unwrap_or_else(|e| e.into_inner()).get(&this).map(|v| v.1).unwrap_or(0)
}
unsafe extern "C" fn un_ctr_cur(cls: u64, _: u64) -> u64 {
    let cur = UN_CENTER_INST.load(Ordering::Acquire);
    if cur != 0 { return cur; }
    let o = super::objc::msg_send(cls, "alloc", &[]);
    let o = super::objc::msg_send(o, "init", &[]);
    UN_CENTER_INST.store(o, Ordering::Release);
    o
}
unsafe extern "C" fn un_ctr_del(_: u64, _: u64) -> u64 { UN_CENTER_DEL.load(Ordering::Acquire) }
unsafe extern "C" fn un_ctr_set_del(_: u64, _: u64, d: u64) { UN_CENTER_DEL.store(d, Ordering::Release); }
unsafe extern "C" fn un_ctr_req_auth(_: u64, _: u64, _opts: u64, block: u64) {
    use super::avfoundation::privacy::{self, Kind};
    let granted = privacy::request(Kind::Notifications);
    if block != 0 {
        super::blocks::invoke_args(block as *mut u8, &[u64::from(granted), 0u64]);
    }
}
unsafe extern "C" fn un_ctr_get_settings(_: u64, _: u64, block: u64) {
    if block != 0 {
        let s = super::objc::msg_send(super::objc::class_by_name("UNNotificationSettings"), "alloc", &[]);
        let s = super::objc::msg_send(s, "init", &[]);
        super::blocks::invoke_args(block as *mut u8, &[s]);
        super::objc::msg_send(s, "release", &[]);
    }
}
unsafe extern "C" fn un_ctr_get_cats(_: u64, _: u64, block: u64) {
    if block != 0 {
        let s = super::objc::msg_send(super::objc::class_by_name("NSSet"), "set", &[]);
        super::blocks::invoke_args(block as *mut u8, &[s]);
    }
}
unsafe extern "C" fn un_ctr_get_arr(_: u64, _: u64, block: u64) {
    if block != 0 {
        let a = super::objc::msg_send(super::objc::class_by_name("NSArray"), "array", &[]);
        super::blocks::invoke_args(block as *mut u8, &[a]);
    }
}
unsafe extern "C" fn un_ctr_add_req(_: u64, _: u64, req: u64, block: u64) {
    if req != 0 {
        let content = un_req_content(req, 0);
        if content != 0 {
            let info = un_map().lock().unwrap_or_else(|e| e.into_inner()).get(&content).cloned().unwrap_or_default();
            let offscreen = std::env::var("OBUNTU_MAC_OFFSCREEN").as_deref() == Ok("1");
            if !offscreen && (!info.title.is_empty() || !info.informative_text.is_empty()) {
                let summary = if info.title.is_empty() { "Notification".to_string() } else { info.title };
                let _ = std::process::Command::new("notify-send").arg(&summary).arg(&info.informative_text).spawn();
            }
        }
    }
    if block != 0 {
        super::blocks::invoke_args(block as *mut u8, &[0u64]);
    }
}

// ----- UniformTypeIdentifiers: UTType -----

static UTTYPE_IDS: OnceLock<Mutex<std::collections::HashMap<u64, String>>> = OnceLock::new();
static UTTYPE_CACHE: OnceLock<Mutex<std::collections::HashMap<String, u64>>> = OnceLock::new();
static UTTYPE_CELLS: OnceLock<Mutex<std::collections::HashMap<String, &'static AtomicU64>>> = OnceLock::new();

fn uttype_for_id(uti: &str) -> u64 {
    ensure();
    let mut cache = UTTYPE_CACHE.get_or_init(|| Mutex::new(std::collections::HashMap::new())).lock().unwrap_or_else(|e| e.into_inner());
    if let Some(&o) = cache.get(uti) {
        return o;
    }
    let cls = super::objc::class_by_name("UTType");
    let o = unsafe { super::objc::msg_send(cls, "alloc", &[]) };
    let o = unsafe { super::objc::msg_send(o, "init", &[]) };
    // Keep cached UTType singletons immortal even if guest code over-releases.
    let _ = unsafe { super::objc::msg_send(o, "retain", &[]) };
    UTTYPE_IDS.get_or_init(|| Mutex::new(std::collections::HashMap::new())).lock().unwrap_or_else(|e| e.into_inner()).insert(o, uti.to_string());
    cache.insert(uti.to_string(), o);
    o
}

fn uttype_const(uti: &str) -> u64 {
    let mut cells = UTTYPE_CELLS.get_or_init(|| Mutex::new(std::collections::HashMap::new())).lock().unwrap_or_else(|e| e.into_inner());
    let cell = if let Some(&c) = cells.get(uti) {
        c
    } else {
        let c: &'static AtomicU64 = Box::leak(Box::new(AtomicU64::new(0)));
        cells.insert(uti.to_string(), c);
        c
    };
    drop(cells);
    if cell.load(Ordering::Acquire) == 0 {
        cell.store(uttype_for_id(uti), Ordering::Release);
    }
    cell as *const AtomicU64 as u64
}

fn uti_from_mime(mime: &str) -> String {
    match mime.to_ascii_lowercase().as_str() {
        "text/plain" => "public.plain-text".into(),
        "text/html" => "public.html".into(),
        "text/css" => "public.css".into(),
        "text/javascript" | "application/javascript" => "com.netscape.javascript-source".into(),
        "text/xml" | "application/xml" => "public.xml".into(),
        "application/json" => "public.json".into(),
        "application/pdf" => "com.adobe.pdf".into(),
        "application/zip" => "public.zip-archive".into(),
        "application/gzip" => "org.gnu.gnu-zip-archive".into(),
        "image/png" => "public.png".into(),
        "image/jpeg" => "public.jpeg".into(),
        "image/gif" => "com.compuserve.gif".into(),
        "image/webp" => "org.webmproject.webp".into(),
        "image/svg+xml" => "public.svg-image".into(),
        "image/tiff" => "public.tiff".into(),
        "image/bmp" | "image/x-ms-bmp" => "com.microsoft.bmp".into(),
        "image/heic" => "public.heic".into(),
        "image/heif" => "public.heif".into(),
        "image/x-icon" | "image/vnd.microsoft.icon" => "com.microsoft.ico".into(),
        "audio/mpeg" => "public.mp3".into(),
        "audio/mp4" => "public.mpeg-4-audio".into(),
        "audio/ogg" => "org.xiph.ogg-audio".into(),
        "audio/wav" | "audio/x-wav" => "com.microsoft.waveform-audio".into(),
        "video/mp4" => "public.mpeg-4".into(),
        "video/webm" => "org.webmproject.webm".into(),
        "video/quicktime" => "com.apple.quicktime-movie".into(),
        "application/octet-stream" => "public.data".into(),
        other => format!("dyn.mime.{}", other.replace('/', ".")),
    }
}

fn uti_from_ext(ext: &str) -> String {
    let e = ext.trim_start_matches('.').to_ascii_lowercase();
    match e.as_str() {
        "txt" | "text" => "public.plain-text".into(),
        "html" | "htm" => "public.html".into(),
        "css" => "public.css".into(),
        "js" | "mjs" => "com.netscape.javascript-source".into(),
        "json" => "public.json".into(),
        "xml" => "public.xml".into(),
        "pdf" => "com.adobe.pdf".into(),
        "png" => "public.png".into(),
        "jpg" | "jpeg" => "public.jpeg".into(),
        "gif" => "com.compuserve.gif".into(),
        "webp" => "org.webmproject.webp".into(),
        "svg" => "public.svg-image".into(),
        "tif" | "tiff" => "public.tiff".into(),
        "bmp" => "com.microsoft.bmp".into(),
        "heic" => "public.heic".into(),
        "heif" => "public.heif".into(),
        "ico" => "com.microsoft.ico".into(),
        "icns" => "com.apple.icns".into(),
        "mp3" => "public.mp3".into(),
        "m4a" => "public.mpeg-4-audio".into(),
        "wav" => "com.microsoft.waveform-audio".into(),
        "mp4" => "public.mpeg-4".into(),
        "mov" => "com.apple.quicktime-movie".into(),
        "zip" => "public.zip-archive".into(),
        "gz" => "org.gnu.gnu-zip-archive".into(),
        "app" => "com.apple.application-bundle".into(),
        "rtf" => "public.rtf".into(),
        other => {
            let mime = mime_for_ext(other);
            if mime != "application/octet-stream" {
                uti_from_mime(&mime)
            } else {
                format!("dyn.ext.{other}")
            }
        }
    }
}

pub(crate) fn ext_from_uti(uti: &str) -> Option<&'static str> {
    Some(match uti {
        "public.plain-text" | "public.utf8-plain-text" => "txt",
        "public.html" => "html",
        "public.css" => "css",
        "com.netscape.javascript-source" => "js",
        "public.json" => "json",
        "public.xml" => "xml",
        "com.adobe.pdf" => "pdf",
        "public.png" => "png",
        "public.jpeg" => "jpg",
        "com.compuserve.gif" => "gif",
        "org.webmproject.webp" => "webp",
        "public.svg-image" => "svg",
        "public.tiff" => "tiff",
        "com.microsoft.bmp" => "bmp",
        "public.heic" => "heic",
        "public.heif" => "heif",
        "com.microsoft.ico" => "ico",
        "com.apple.icns" => "icns",
        "public.mp3" => "mp3",
        "public.mpeg-4-audio" => "m4a",
        "com.microsoft.waveform-audio" => "wav",
        "public.mpeg-4" => "mp4",
        "com.apple.quicktime-movie" => "mov",
        "public.zip-archive" => "zip",
        "org.gnu.gnu-zip-archive" => "gz",
        "public.rtf" => "rtf",
        _ => return None,
    })
}

fn mime_from_uti(uti: &str) -> Option<String> {
    if let Some(rest) = uti.strip_prefix("dyn.mime.") {
        return Some(rest.replacen('.', "/", 1));
    }
    ext_from_uti(uti).map(mime_for_ext)
}

fn register_uttype() {
    let cls = super::objc::define_class("UTType", 0, 0);
    super::objc::add_method(cls, "typeWithIdentifier:", ut_with_id as u64, "@@:@", true);
    super::objc::add_method(cls, "exportedTypeWithIdentifier:", ut_with_id as u64, "@@:@", true);
    super::objc::add_method(cls, "exportedTypeWithIdentifier:conformingToType:", ut_with_id_conf as u64, "@@:@@", true);
    super::objc::add_method(cls, "importedTypeWithIdentifier:", ut_with_id as u64, "@@:@", true);
    super::objc::add_method(cls, "importedTypeWithIdentifier:conformingToType:", ut_with_id_conf as u64, "@@:@@", true);
    super::objc::add_method(cls, "typeWithFilenameExtension:", ut_with_ext as u64, "@@:@", true);
    super::objc::add_method(cls, "typeWithFilenameExtension:conformingToType:", ut_with_ext_conf as u64, "@@:@@", true);
    super::objc::add_method(cls, "typeWithMIMEType:", ut_with_mime as u64, "@@:@", true);
    super::objc::add_method(cls, "typeWithMIMEType:conformingToType:", ut_with_mime_conf as u64, "@@:@@", true);
    super::objc::add_method(cls, "typeWithTag:tagClass:conformingToType:", ut_with_tag as u64, "@@:@@@", true);
    super::objc::add_method(cls, "typesWithTag:tagClass:conformingToType:", ut_types_with_tag as u64, "@@:@@@", true);
    super::objc::add_method(cls, "supportsSecureCoding", ut_yes as u64, "B@:", true);
    super::objc::add_method(cls, "identifier", ut_id as u64, "@@:", false);
    super::objc::add_method(cls, "preferredFilenameExtension", ut_pref_ext as u64, "@@:", false);
    super::objc::add_method(cls, "preferredMIMEType", ut_pref_mime as u64, "@@:", false);
    super::objc::add_method(cls, "isDynamic", ut_is_dyn as u64, "B@:", false);
    super::objc::add_method(cls, "isDeclared", ut_is_decl as u64, "B@:", false);
    super::objc::add_method(cls, "isPublic", ut_is_pub as u64, "B@:", false);
    super::objc::add_method(cls, "conformsToType:", uttype_conforms as u64, "B@:@", false);
    super::objc::add_method(cls, "isSubtypeOfType:", uttype_conforms as u64, "B@:@", false);
    super::objc::add_method(cls, "isSupertypeOfType:", uttype_is_supertype as u64, "B@:@", false);
    super::objc::add_method(cls, "isEqual:", ut_is_equal as u64, "B@:@", false);
    super::objc::add_method(cls, "hash", ut_hash as u64, "Q@:", false);
    super::objc::add_method(cls, "description", ut_id as u64, "@@:", false);
    super::objc::add_method(cls, "debugDescription", ut_id as u64, "@@:", false);
    super::objc::add_method(cls, "localizedDescription", ut_id as u64, "@@:", false);
    super::objc::add_method(cls, "version", ut_nil as u64, "@@:", false);
    super::objc::add_method(cls, "referenceURL", ut_nil as u64, "@@:", false);
    super::objc::add_method(cls, "tags", ut_tags as u64, "@@:", false);
    super::objc::add_method(cls, "supertypes", ut_supertypes as u64, "@@:", false);
    super::objc::add_method(cls, "copyWithZone:", ut_copy as u64, "@@:^v", false);
}

fn ut_get_id(this: u64) -> String {
    UTTYPE_IDS
        .get_or_init(|| Mutex::new(std::collections::HashMap::new()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&this)
        .cloned()
        .unwrap_or_default()
}
unsafe extern "C" fn ut_with_id(_: u64, _: u64, id: u64) -> u64 {
    let s = text_of(id as _);
    if s.is_empty() { 0 } else { uttype_for_id(&s) }
}
unsafe extern "C" fn ut_with_id_conf(cls: u64, sel: u64, id: u64, _conf: u64) -> u64 {
    ut_with_id(cls, sel, id)
}
unsafe extern "C" fn ut_yes(_: u64, _: u64) -> u8 { 1 }
unsafe extern "C" fn ut_nil(_: u64, _: u64) -> u64 { 0 }
unsafe extern "C" fn ut_hash(this: u64, _: u64) -> u64 {
    let id = ut_get_id(this);
    let mut h: u64 = 14695981039346656037;
    for b in id.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(1099511628211);
    }
    h
}
unsafe extern "C" fn uttype_is_supertype(this: u64, sel: u64, other: u64) -> u8 {
    if other == 0 { return 0; }
    uttype_conforms(other, sel, this)
}
unsafe extern "C" fn ut_tags(this: u64, _: u64) -> u64 {
    let id = ut_get_id(this);
    let dict = super::objc::msg_send(super::objc::class_by_name("NSMutableDictionary"), "dictionary", &[]);
    let arr_cls = super::objc::class_by_name("NSArray");
    if let Some(ext) = ext_from_uti(&id) {
        let s = un_str(ext);
        let a = super::objc::msg_send(arr_cls, "arrayWithObjects:count:", &[&s as *const u64 as u64, 1]);
        super::objc::msg_send(dict, "setObject:forKey:", &[a, un_str("public.filename-extension")]);
    }
    if let Some(mime) = mime_from_uti(&id) {
        let s = un_str(&mime);
        let a = super::objc::msg_send(arr_cls, "arrayWithObjects:count:", &[&s as *const u64 as u64, 1]);
        super::objc::msg_send(dict, "setObject:forKey:", &[a, un_str("public.mime-type")]);
    }
    dict
}
unsafe extern "C" fn ut_supertypes(this: u64, _: u64) -> u64 {
    let id = ut_get_id(this);
    let mut supers: Vec<u64> = Vec::new();
    if id != "public.item" { supers.push(uttype_for_id("public.item")); }
    if id != "public.content" && id != "public.item" { supers.push(uttype_for_id("public.content")); }
    if id != "public.data" && id != "public.item" { supers.push(uttype_for_id("public.data")); }
    if id.contains("image") || matches!(id.as_str(), "public.png" | "public.jpeg" | "public.tiff" | "com.compuserve.gif" | "com.microsoft.bmp" | "org.webmproject.webp" | "public.heic" | "public.heif") {
        if id != "public.image" { supers.push(uttype_for_id("public.image")); }
    }
    let set_cls = super::objc::class_by_name("NSSet");
    if supers.is_empty() {
        super::objc::msg_send(set_cls, "set", &[])
    } else {
        super::objc::msg_send(set_cls, "setWithObjects:count:", &[supers.as_ptr() as u64, supers.len() as u64])
    }
}
unsafe extern "C" fn ut_with_ext(_: u64, _: u64, ext: u64) -> u64 {
    let s = text_of(ext as _);
    if s.is_empty() { 0 } else { uttype_for_id(&uti_from_ext(&s)) }
}
unsafe extern "C" fn ut_with_ext_conf(cls: u64, sel: u64, ext: u64, _conf: u64) -> u64 {
    ut_with_ext(cls, sel, ext)
}
unsafe extern "C" fn ut_with_mime(_: u64, _: u64, mime: u64) -> u64 {
    let s = text_of(mime as _);
    if s.is_empty() { 0 } else { uttype_for_id(&uti_from_mime(&s)) }
}
unsafe extern "C" fn ut_with_mime_conf(cls: u64, sel: u64, mime: u64, _conf: u64) -> u64 {
    ut_with_mime(cls, sel, mime)
}
unsafe extern "C" fn ut_with_tag(_: u64, _: u64, tag: u64, tag_cls: u64, _conf: u64) -> u64 {
    let t = text_of(tag as _);
    let tc = text_of(tag_cls as _);
    if t.is_empty() {
        return 0;
    }
    if tc.contains("mime") {
        uttype_for_id(&uti_from_mime(&t))
    } else {
        uttype_for_id(&uti_from_ext(&t))
    }
}
unsafe extern "C" fn ut_types_with_tag(cls: u64, sel: u64, tag: u64, tc: u64, conf: u64) -> u64 {
    let one = ut_with_tag(cls, sel, tag, tc, conf);
    let arr_cls = super::objc::class_by_name("NSArray");
    if one != 0 {
        super::objc::msg_send(arr_cls, "arrayWithObjects:count:", &[&one as *const u64 as u64, 1])
    } else {
        super::objc::msg_send(arr_cls, "array", &[])
    }
}
unsafe extern "C" fn ut_id(this: u64, _: u64) -> u64 { un_str(&ut_get_id(this)) }
unsafe extern "C" fn ut_pref_ext(this: u64, _: u64) -> u64 {
    let id = ut_get_id(this);
    if let Some(ext) = ext_from_uti(&id) {
        return un_str(ext);
    }
    if let Some(rest) = id.strip_prefix("dyn.ext.") {
        return un_str(rest);
    }
    0
}
unsafe extern "C" fn ut_pref_mime(this: u64, _: u64) -> u64 {
    let id = ut_get_id(this);
    mime_from_uti(&id).map(|m| un_str(&m)).unwrap_or(0)
}
unsafe extern "C" fn ut_is_dyn(this: u64, _: u64) -> u8 { u8::from(ut_get_id(this).starts_with("dyn.")) }
unsafe extern "C" fn ut_is_decl(this: u64, _: u64) -> u8 { u8::from(!ut_get_id(this).starts_with("dyn.")) }
unsafe extern "C" fn ut_is_pub(this: u64, _: u64) -> u8 { u8::from(ut_get_id(this).starts_with("public.")) }
unsafe extern "C" fn uttype_conforms(this: u64, _: u64, other: u64) -> u8 {
    let a = ut_get_id(this);
    let b = ut_get_id(other);
    if a == b || b == "public.item" || b == "public.content" || b == "public.data" {
        return 1;
    }
    if b == "public.text" && (a.contains("text") || a == "public.html" || a == "public.json" || a == "public.xml" || a == "public.rtf") {
        return 1;
    }
    if b == "public.image"
        && (a == "public.png"
            || a == "public.jpeg"
            || a == "public.tiff"
            || a == "com.microsoft.bmp"
            || a == "com.microsoft.ico"
            || a == "com.apple.icns"
            || a == "public.heic"
            || a == "public.heif"
            || a.contains("gif")
            || a.contains("webp")
            || a.contains("svg"))
    {
        return 1;
    }
    if b == "public.audio" && (a == "public.mp3" || a.contains("audio")) {
        return 1;
    }
    if b == "public.movie" && (a == "public.mpeg-4" || a.contains("movie") || a.contains("webm")) {
        return 1;
    }
    0
}
unsafe extern "C" fn ut_is_equal(this: u64, _: u64, other: u64) -> u8 {
    u8::from(this == other || (!ut_get_id(this).is_empty() && ut_get_id(this) == ut_get_id(other)))
}
unsafe extern "C" fn ut_copy(this: u64, _: u64, _: u64) -> u64 { this }

// ----- ServiceManagement (backed by ~/.config/autostart/) -----

fn sm_autostart_dir() -> std::path::PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/tmp".into())).join(".config")
        });
    base.join("autostart")
}

fn sm_desktop_path(label: &str) -> std::path::PathBuf {
    let safe: String = label.chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_' { c } else { '_' }).collect();
    sm_autostart_dir().join(format!("obuntu-mac-sm-{safe}.desktop"))
}

unsafe extern "C" fn sm_job_copy_dict(_domain: CFTypeRef, label: CFTypeRef) -> CFTypeRef {
    let lbl = text_of(label);
    if lbl.is_empty() || !sm_desktop_path(&lbl).is_file() {
        return std::ptr::null();
    }
    let k = cf_str("Label");
    let v = cf_str(&lbl);
    let d = cf::dict::create_typed(&[k], &[v]);
    cf::release(k);
    cf::release(v);
    d
}

unsafe extern "C" fn sm_copy_all_jobs(_domain: CFTypeRef) -> CFTypeRef {
    let mut dicts: Vec<CFTypeRef> = Vec::new();
    if let Ok(rd) = std::fs::read_dir(sm_autostart_dir()) {
        for ent in rd.flatten() {
            let name = ent.file_name().to_string_lossy().into_owned();
            if let Some(lbl) = name.strip_prefix("obuntu-mac-sm-").and_then(|s| s.strip_suffix(".desktop")) {
                let k = cf_str("Label");
                let v = cf_str(lbl);
                let d = cf::dict::create_typed(&[k], &[v]);
                cf::release(k);
                cf::release(v);
                dicts.push(d);
            }
        }
    }
    let vals: Vec<u64> = dicts.iter().map(|&p| p as u64).collect();
    let arr = super::objc::msg_send(
        super::objc::class_by_name("NSArray"),
        "arrayWithObjects:count:",
        &[vals.as_ptr() as u64, vals.len() as u64],
    ) as CFTypeRef;
    cf::retain(arr);
    for d in dicts {
        cf::release(d);
    }
    arr
}

unsafe extern "C" fn sm_job_submit(_domain: CFTypeRef, job: CFTypeRef, _auth: *mut c_void, err_out: *mut CFTypeRef) -> u8 {
    if !err_out.is_null() {
        *err_out = std::ptr::null();
    }
    if job.is_null() {
        return 0;
    }
    let k_lbl = cf_str("Label");
    let lbl = text_of(cf::dict::get(job, k_lbl));
    cf::release(k_lbl);
    if lbl.is_empty() {
        return 0;
    }
    let _ = std::fs::create_dir_all(sm_autostart_dir());
    let content = format!("[Desktop Entry]\nType=Application\nName={lbl}\nX-Obuntu-MacSM={lbl}\n");
    let _ = std::fs::write(sm_desktop_path(&lbl), content);
    1
}

unsafe extern "C" fn sm_job_remove(_domain: CFTypeRef, label: CFTypeRef, _auth: *mut c_void, _wait: u8, err_out: *mut CFTypeRef) -> u8 {
    if !err_out.is_null() {
        *err_out = std::ptr::null();
    }
    let lbl = text_of(label);
    if !lbl.is_empty() {
        let p = sm_desktop_path(&lbl);
        if p.exists() {
            let _ = std::fs::remove_file(p);
        }
    }
    1
}

unsafe extern "C" fn sm_login_item_set_enabled(id: CFTypeRef, enabled: u8) -> u8 {
    let lbl = text_of(id);
    if lbl.is_empty() {
        return 0;
    }
    let p = sm_desktop_path(&lbl);
    if enabled != 0 {
        let _ = std::fs::create_dir_all(sm_autostart_dir());
        let _ = std::fs::write(&p, format!("[Desktop Entry]\nType=Application\nName={lbl}\nX-Obuntu-MacSM={lbl}\n"));
    } else if p.exists() {
        let _ = std::fs::remove_file(&p);
    }
    1
}

fn register_service_management() {
    let cls = super::objc::define_class("SMAppService", 0, 0);
    super::objc::add_method(cls, "mainAppService", sm_svc_main as u64, "@@:", true);
    super::objc::add_method(cls, "loginItemServiceWithIdentifier:", sm_svc_for_id as u64, "@@:@", true);
    super::objc::add_method(cls, "agentServiceWithPlistName:", sm_svc_for_id as u64, "@@:@", true);
    super::objc::add_method(cls, "daemonServiceWithPlistName:", sm_svc_for_id as u64, "@@:@", true);
    super::objc::add_method(cls, "status", sm_svc_status as u64, "q@:", false);
    super::objc::add_method(cls, "registerAndReturnError:", sm_svc_reg as u64, "B@:^@", false);
    super::objc::add_method(cls, "unregisterAndReturnError:", sm_svc_unreg as u64, "B@:^@", false);
}

static SM_SVC_LABELS: OnceLock<Mutex<std::collections::HashMap<u64, String>>> = OnceLock::new();
unsafe extern "C" fn sm_svc_main(cls: u64, _: u64) -> u64 {
    let o = super::objc::msg_send(cls, "alloc", &[]);
    let o = super::objc::msg_send(o, "init", &[]);
    let id = bridge::bundle_identifier_string().unwrap_or_else(|| "main".into());
    SM_SVC_LABELS.get_or_init(|| Mutex::new(std::collections::HashMap::new())).lock().unwrap_or_else(|e| e.into_inner()).insert(o, id);
    super::objc::push_autorelease(o);
    o
}
unsafe extern "C" fn sm_svc_for_id(cls: u64, _: u64, id: u64) -> u64 {
    let o = super::objc::msg_send(cls, "alloc", &[]);
    let o = super::objc::msg_send(o, "init", &[]);
    SM_SVC_LABELS.get_or_init(|| Mutex::new(std::collections::HashMap::new())).lock().unwrap_or_else(|e| e.into_inner()).insert(o, text_of(id as _));
    super::objc::push_autorelease(o);
    o
}
unsafe extern "C" fn sm_svc_status(this: u64, _: u64) -> i64 {
    let lbl = SM_SVC_LABELS.get_or_init(|| Mutex::new(std::collections::HashMap::new())).lock().unwrap_or_else(|e| e.into_inner()).get(&this).cloned().unwrap_or_default();
    if !lbl.is_empty() && sm_desktop_path(&lbl).is_file() { 1 } else { 0 } // SMAppServiceStatusEnabled=1, NotRegistered=0
}
unsafe extern "C" fn sm_svc_reg(this: u64, _: u64, err_out: *mut u64) -> u8 {
    if !err_out.is_null() { *err_out = 0; }
    let lbl = SM_SVC_LABELS.get_or_init(|| Mutex::new(std::collections::HashMap::new())).lock().unwrap_or_else(|e| e.into_inner()).get(&this).cloned().unwrap_or_default();
    if !lbl.is_empty() {
        let _ = std::fs::create_dir_all(sm_autostart_dir());
        let _ = std::fs::write(sm_desktop_path(&lbl), format!("[Desktop Entry]\nType=Application\nName={lbl}\nX-Obuntu-MacSM={lbl}\n"));
    }
    1
}
unsafe extern "C" fn sm_svc_unreg(this: u64, _: u64, err_out: *mut u64) -> u8 {
    if !err_out.is_null() { *err_out = 0; }
    let lbl = SM_SVC_LABELS.get_or_init(|| Mutex::new(std::collections::HashMap::new())).lock().unwrap_or_else(|e| e.into_inner()).get(&this).cloned().unwrap_or_default();
    if !lbl.is_empty() {
        let p = sm_desktop_path(&lbl);
        if p.exists() { let _ = std::fs::remove_file(p); }
    }
    1
}

fn register_local_auth() {
    let cls = super::objc::define_class("LAContext", 0, 0);
    super::objc::add_method(cls, "canEvaluatePolicy:error:", la_can_eval as u64, "B@:q^@", false);
    super::objc::add_method(cls, "evaluatePolicy:localizedReason:reply:", la_eval as u64, "v@:q@@?", false);
    super::objc::add_method(cls, "biometryType", la_zero as u64, "q@:", false); // LABiometryTypeNone = 0
    super::objc::add_method(cls, "invalidate", la_nop0 as u64, "v@:", false);
    super::objc::add_method(cls, "localizedReason", la_zero as u64, "@@:", false);
    super::objc::add_method(cls, "setLocalizedReason:", la_nop1 as u64, "v@:@", false);
    super::objc::add_method(cls, "localizedFallbackTitle", la_zero as u64, "@@:", false);
    super::objc::add_method(cls, "setLocalizedFallbackTitle:", la_nop1 as u64, "v@:@", false);
    super::objc::add_method(cls, "localizedCancelTitle", la_zero as u64, "@@:", false);
    super::objc::add_method(cls, "setLocalizedCancelTitle:", la_nop1 as u64, "v@:@", false);
    super::objc::add_method(cls, "evaluatedPolicyDomainState", la_zero as u64, "@@:", false);
    super::objc::add_method(cls, "interactionNotAllowed", la_zero_u8 as u64, "B@:", false);
    super::objc::add_method(cls, "setInteractionNotAllowed:", la_nop1 as u64, "v@:B", false);
    super::objc::add_method(cls, "touchIDAuthenticationAllowableReuseDuration", la_zero_f64 as u64, "d@:", false);
    super::objc::add_method(cls, "setTouchIDAuthenticationAllowableReuseDuration:", la_nop1 as u64, "v@:d", false);
}
fn la_make_error(code: i64, msg: &str) -> u64 {
    let dom = cf_str("com.apple.LocalAuthentication");
    let k = bridge::err_key_desc();
    let v = cf_str(msg);
    let info = bridge::dict_from(&[k], &[v], false);
    bridge::release(v);
    let err = bridge::err_new(dom, code, info) as u64;
    bridge::release(info);
    bridge::release(dom);
    super::objc::push_autorelease(err);
    err
}
unsafe extern "C" fn la_can_eval(_this: u64, _: u64, policy: i64, err_out: *mut u64) -> u8 {
    // LAPolicyDeviceOwnerAuthenticationWithBiometrics = 1 -> check fprintd enrollment; none enrolled => -6
    // LAPolicyDeviceOwnerAuthentication = 2 (password fallback) -> available when desktop is interactive
    if policy == 2 && std::env::var_os("OBUNTU_MAC_OFFSCREEN").is_none() {
        if !err_out.is_null() { *err_out = 0; }
        return 1;
    }
    if !err_out.is_null() {
        *err_out = la_make_error(-6, "Biometry is not available on this device");
    }
    0
}
unsafe extern "C" fn la_eval(_this: u64, _: u64, _policy: i64, _reason: u64, reply: u64) {
    if reply == 0 { return; }
    let err = la_make_error(-6, "Biometry is not available on this device");
    let inv = *((reply + 16) as *const u64);
    if inv != 0 {
        let inv = crate::rosetta::bridge::ensure_host_callable(inv);
        let f: extern "C" fn(u64, u8, u64) = std::mem::transmute(inv);
        f(reply, 0, err);
    }
}
unsafe extern "C" fn la_zero(_this: u64, _: u64) -> u64 { 0 }
unsafe extern "C" fn la_zero_u8(_this: u64, _: u64) -> u8 { 0 }
unsafe extern "C" fn la_zero_f64(_this: u64, _: u64) -> f64 { 0.0 }
unsafe extern "C" fn la_nop0(_this: u64, _: u64) {}
unsafe extern "C" fn la_nop1(_this: u64, _: u64, _: u64) {}

// --- CoreSpotlight (CSSearchableIndex, CSSearchableItem, CSSearchableItemAttributeSet) ---

static CS_DEFAULT_IDX: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static CS_ITEMS: Mutex<Option<std::collections::HashMap<String, String>>> = Mutex::new(None);

fn register_corespotlight() {
    let idx = super::objc::define_class("CSSearchableIndex", 0, 0);
    super::objc::add_method(idx, "isIndexingAvailable", cs_avail as u64, "B@:", true);
    super::objc::add_method(idx, "defaultSearchableIndex", cs_default as u64, "@@:", true);
    super::objc::add_method(idx, "initWithName:", cs_init1 as u64, "@@:@", false);
    super::objc::add_method(idx, "initWithName:protectionClass:", cs_init2 as u64, "@@:@@", false);
    super::objc::add_method(idx, "indexSearchableItems:completionHandler:", cs_index_items as u64, "v@:@@?", false);
    super::objc::add_method(idx, "deleteSearchableItemsWithIdentifiers:completionHandler:", cs_del_ids as u64, "v@:@@?", false);
    super::objc::add_method(idx, "deleteSearchableItemsWithDomainIdentifiers:completionHandler:", cs_del_ids as u64, "v@:@@?", false);
    super::objc::add_method(idx, "deleteAllSearchableItemsWithCompletionHandler:", cs_del_all as u64, "v@:@?", false);
    super::objc::add_method(idx, "beginIndexBatch", la_nop0 as u64, "v@:", false);
    super::objc::add_method(idx, "endIndexBatchWithClientState:completionHandler:", cs_end_batch as u64, "v@:@@?", false);
    super::objc::add_method(idx, "fetchLastClientStateWithCompletionHandler:", cs_fetch_state as u64, "v@:@?", false);
    super::objc::add_method(idx, "indexDelegate", la_zero as u64, "@@:", false);
    super::objc::add_method(idx, "setIndexDelegate:", la_nop1 as u64, "v@:@", false);

    let item = super::objc::define_class("CSSearchableItem", 0, 0);
    super::objc::add_method(item, "initWithUniqueIdentifier:domainIdentifier:attributeSet:", cs_item_init as u64, "@@:@@@", false);
    super::objc::add_method(item, "uniqueIdentifier", la_zero as u64, "@@:", false);
    super::objc::add_method(item, "domainIdentifier", la_zero as u64, "@@:", false);
    super::objc::add_method(item, "attributeSet", la_zero as u64, "@@:", false);
    super::objc::add_method(item, "setExpirationDate:", la_nop1 as u64, "v@:@", false);

    let attr = super::objc::define_class("CSSearchableItemAttributeSet", 0, 0);
    super::objc::add_method(attr, "initWithItemContentType:", cs_init1 as u64, "@@:@", false);
    super::objc::add_method(attr, "initWithContentType:", cs_init1 as u64, "@@:@", false);
    super::objc::add_method(attr, "setTitle:", la_nop1 as u64, "v@:@", false);
    super::objc::add_method(attr, "setContentDescription:", la_nop1 as u64, "v@:@", false);
    super::objc::add_method(attr, "setKeywords:", la_nop1 as u64, "v@:@", false);
    super::objc::add_method(attr, "setThumbnailData:", la_nop1 as u64, "v@:@", false);
}
unsafe extern "C" fn cs_avail(_c: u64, _: u64) -> u8 { 1 }
unsafe extern "C" fn cs_default(c: u64, _: u64) -> u64 {
    let cur = CS_DEFAULT_IDX.load(std::sync::atomic::Ordering::Acquire);
    if cur != 0 { return cur; }
    let obj = super::objc::msg_send(c, "alloc", &[]);
    let obj = super::objc::msg_send(obj, "init", &[]);
    CS_DEFAULT_IDX.store(obj, std::sync::atomic::Ordering::Release);
    obj
}
unsafe extern "C" fn cs_init1(this: u64, _: u64, _a: u64) -> u64 { this }
unsafe extern "C" fn cs_init2(this: u64, _: u64, _a: u64, _b: u64) -> u64 { this }
unsafe extern "C" fn cs_item_init(this: u64, _: u64, _u: u64, _d: u64, _a: u64) -> u64 { this }
unsafe fn cs_call_err_block(blk: u64) {
    if blk == 0 { return; }
    let inv = *((blk + 16) as *const u64);
    if inv != 0 {
        let inv = crate::rosetta::bridge::ensure_host_callable(inv);
        let f: extern "C" fn(u64, u64) = std::mem::transmute(inv);
        f(blk, 0);
    }
}
unsafe extern "C" fn cs_index_items(_this: u64, _: u64, _items: u64, blk: u64) { cs_call_err_block(blk); }
unsafe extern "C" fn cs_del_ids(_this: u64, _: u64, _ids: u64, blk: u64) { cs_call_err_block(blk); }
unsafe extern "C" fn cs_del_all(_this: u64, _: u64, blk: u64) {
    if let Some(m) = CS_ITEMS.lock().unwrap_or_else(|e| e.into_inner()).as_mut() { m.clear(); }
    cs_call_err_block(blk);
}
unsafe extern "C" fn cs_end_batch(_this: u64, _: u64, _state: u64, blk: u64) { cs_call_err_block(blk); }
unsafe extern "C" fn cs_fetch_state(_this: u64, _: u64, blk: u64) {
    if blk == 0 { return; }
    let inv = *((blk + 16) as *const u64);
    if inv != 0 {
        let inv = crate::rosetta::bridge::ensure_host_callable(inv);
        let f: extern "C" fn(u64, u64, u64) = std::mem::transmute(inv);
        f(blk, 0, 0);
    }
}

pub(crate) fn constant_str(key: &str) -> u64 {
    use std::collections::HashMap;
    use std::sync::atomic::AtomicU64;
    static CELLS: Mutex<Option<HashMap<String, &'static AtomicU64>>> = Mutex::new(None);
    let mut g = CELLS.lock().unwrap_or_else(|e| e.into_inner());
    let map = g.get_or_insert_with(HashMap::new);
    let cell = if let Some(c) = map.get(key) {
        *c
    } else {
        let cell: &'static AtomicU64 = Box::leak(Box::new(AtomicU64::new(0)));
        map.insert(key.to_string(), cell);
        cell
    };
    if cell.load(Ordering::Acquire) == 0 {
        cell.store(cf_str(key) as u64, Ordering::Release);
    }
    cell as *const AtomicU64 as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uti_and_reachability() {
        let html = unsafe { ut_type_for_tag(std::ptr::null(), cf_str("html"), std::ptr::null()) };
        assert_eq!(cf::string::to_string(html).as_deref(), Some("public.html"));
        let ext = unsafe { ut_tag_for_type(html, std::ptr::null()) };
        assert_eq!(cf::string::to_string(ext).as_deref(), Some("html"));
        let mut flags = 0u32;
        assert_eq!(unsafe { sc_reach_flags(std::ptr::null(), &mut flags) }, 1);
        cf::release(html);
        cf::release(ext);
    }

    #[test]
    fn uttype_globals_are_real_uttype_objects() {
        // Ensure UTType* globals resolve through the top-level framework resolver as real
        // UTType instances responding to -identifier (never shadowed by NSString cells).
        let cases = [
            ("_UTTypeSVG", "public.svg-image"),
            ("_UTTypePNG", "public.png"),
            ("_UTTypeJPEG", "public.jpeg"),
            ("_UTTypeTIFF", "public.tiff"),
            ("_UTTypeBMP", "com.microsoft.bmp"),
            ("_UTTypeImage", "public.image"),
            ("_UTTypeHTML", "public.html"),
            ("_UTTypePDF", "com.adobe.pdf"),
            ("_UTTypeMovie", "public.movie"),
            ("_UTTypeAudio", "public.audio"),
            ("_UTTypeUTF8PlainText", "public.utf8-plain-text"),
            ("_UTTypeContent", "public.content"),
            ("_UTTypeInternetLocation", "com.apple.internet-location"),
            ("_UTTypeInternetShortcut", "com.apple.web-internet-location"),
        ];
        for (sym, expected_id) in cases {
            let cell = crate::frameworks::resolve(sym).unwrap_or_else(|| panic!("missing {sym}")) as *const u64;
            let obj = unsafe { *cell };
            assert_ne!(obj, 0, "{sym} resolved to nil");
            assert_eq!(
                super::super::objc::class_name_of_object(obj),
                "UTType",
                "{sym} must be a UTType instance, not NSString"
            );
            let id_ns = unsafe { super::super::objc::msg_send(obj, "identifier", &[]) };
            assert_eq!(text_of(id_ns as _), expected_id, "{sym}.identifier mismatch");
        }
    }
}
