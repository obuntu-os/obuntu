//! CFNetwork + CoreFoundation networking & system-version APIs:
//! - `CFReadStream` / `CFWriteStream` / `CFStreamCreatePairWithSocket*` over real POSIX TCP sockets
//! - `CFSocket` over real POSIX sockets
//! - `CFHost` over real `getaddrinfo` DNS resolution
//! - `CFHTTPMessage` full HTTP/1.1 request & response parser / serializer
//! - `CFNetService` Bonjour service representation
//! - `_CFCopySystemVersionDictionary`, `__CFStringMakeConstantString`, `kCFCoreFoundationVersionNumber`,
//!   `CFBundleCopyExecutableArchitecturesForURL`, `CFDataIncreaseLength`, `CFURLCreateStringByAddingPercentEscapes`

#![allow(non_snake_case, dead_code)]

use crate::frameworks::corefoundation::cf::{self, bridge, CFTypeRef};
use std::collections::BTreeMap;
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::os::unix::io::{FromRawFd, IntoRawFd};
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex, OnceLock};

// --- CoreFoundation constants & helpers ---

static K_CF_VERSION_NUMBER: f64 = 2400.0; // macOS 15 Sequoia

fn kcell(slot: &AtomicU64, text: &'static str) -> u64 {
    if slot.load(std::sync::atomic::Ordering::Acquire) == 0 {
        let s = bridge::str_immortal(text) as u64;
        let _ = slot.compare_exchange(0, s, std::sync::atomic::Ordering::Release, std::sync::atomic::Ordering::Relaxed);
    }
    slot as *const AtomicU64 as u64
}

static K_SYS_BUILD: AtomicU64 = AtomicU64::new(0);
static K_SYS_NAME: AtomicU64 = AtomicU64::new(0);
static K_SYS_VER: AtomicU64 = AtomicU64::new(0);
static K_SYS_EXTRA: AtomicU64 = AtomicU64::new(0);
static K_STREAM_SEC_LEVEL: AtomicU64 = AtomicU64::new(0);
static K_ERR_DOMAIN_NETSERVICES: i32 = 10;

unsafe extern "C" fn cf_copy_system_version_dict() -> CFTypeRef {
    let ks = [
        bridge::str_new("ProductBuildVersion", false),
        bridge::str_new("ProductName", false),
        bridge::str_new("ProductVersion", false),
        bridge::str_new("ProductVersionExtra", false),
    ];
    let vs = [
        bridge::str_new("24D70", false),
        bridge::str_new("macOS", false),
        bridge::str_new("15.3.1", false),
        bridge::str_new("", false),
    ];
    let d = bridge::dict_from(&ks, &vs, false);
    for r in ks.into_iter().chain(vs.into_iter()) {
        cf::release(r);
    }
    d
}

unsafe extern "C" fn cf_string_make_constant_string(cstr: *const c_char) -> CFTypeRef {
    if cstr.is_null() {
        return bridge::str_immortal("");
    }
    let s = CStr::from_ptr(cstr).to_string_lossy().into_owned();
    static INTERNED: OnceLock<Mutex<BTreeMap<String, usize>>> = OnceLock::new();
    let m = INTERNED.get_or_init(|| Mutex::new(BTreeMap::new()));
    let mut g = m.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(&p) = g.get(&s) {
        return p as CFTypeRef;
    }
    let leaked: &'static str = Box::leak(s.clone().into_boxed_str());
    let obj = bridge::str_immortal(leaked);
    g.insert(s, obj as usize);
    obj
}

unsafe extern "C" fn cf_data_increase_length(data: CFTypeRef, extra: isize) {
    if data.is_null() || extra <= 0 {
        return;
    }
    let zeros = vec![0u8; extra as usize];
    if let Some(a) = crate::frameworks::corefoundation::resolve("_CFDataAppendBytes") {
        let f: unsafe extern "C" fn(CFTypeRef, *const u8, isize) = std::mem::transmute(a);
        f(data, zeros.as_ptr(), extra);
    }
}

unsafe extern "C" fn cf_bundle_copy_executable_archs_for_url(url: CFTypeRef) -> CFTypeRef {
    let mut archs: Vec<i64> = Vec::new();
    if let Some(p) = cf::sec_bridge::url_path(url) {
        if let Ok(bytes) = std::fs::read(&p) {
            for (cputype, _, _) in crate::macho::slices(&bytes) {
                let v = cputype as i64;
                if !archs.contains(&v) {
                    archs.push(v);
                }
            }
        }
    }
    if archs.is_empty() {
        archs.push(0x0100_0007); // CPU_TYPE_X86_64
    }
    let nums: Vec<CFTypeRef> = archs.into_iter().map(bridge::num_i64).collect();
    let arr = bridge::arr_new(&nums, false);
    for n in nums { cf::release(n); }
    arr
}

unsafe extern "C" fn cf_url_create_string_by_adding_percent_escapes(
    _alloc: CFTypeRef,
    orig: CFTypeRef,
    leave_unescaped: CFTypeRef,
    legal_to_escape: CFTypeRef,
    _encoding: u32,
) -> CFTypeRef {
    let s = bridge::str_text(orig).unwrap_or_default();
    let leave = if leave_unescaped.is_null() { String::new() } else { bridge::str_text(leave_unescaped).unwrap_or_default() };
    let force = if legal_to_escape.is_null() { String::new() } else { bridge::str_text(legal_to_escape).unwrap_or_default() };
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        let ch = b as char;
        let is_unreserved = b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~');
        if (is_unreserved && !force.contains(ch)) || (!leave.is_empty() && leave.contains(ch)) {
            out.push(ch);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    bridge::str_new(&out, false)
}

// --- CFReadStream / CFWriteStream ---

const SLOT_STREAM: u16 = 210;
const SLOT_SOCKET: u16 = 211;
const SLOT_HOST: u16 = 212;
const SLOT_HTTP: u16 = 213;
const SLOT_NETSERVICE: u16 = 214;

struct StreamShared {
    host: Option<(String, u16)>,
    fd: i32,
    stream: Option<TcpStream>,
    status: isize, // 0=NotOpen, 1=Opening, 2=Open, 3=Reading, 4=Writing, 5=AtEnd, 6=Closed, 7=Error
    last_err: i32,
    props: BTreeMap<String, usize>,
}
impl Drop for StreamShared {
    fn drop(&mut self) {
        let old = std::mem::take(&mut self.props);
        for (_, v) in old {
            if v != 0 { cf::release(v as CFTypeRef); }
        }
    }
}
struct CfStreamObj {
    shared: Arc<Mutex<StreamShared>>,
    is_write: bool,
}

fn stream_tid() -> u16 {
    crate::cg_type_id!(SLOT_STREAM, stream_destroy, crate::frameworks::coremedia::obj::ptr_equal, crate::frameworks::coremedia::obj::ptr_hash, stream_desc)
}
fn stream_desc(p: CFTypeRef) -> String { format!("<CFStream {:p}>", p) }
fn stream_destroy(p: CFTypeRef) { unsafe { crate::frameworks::coremedia::obj::free::<CfStreamObj>(p) } }

unsafe extern "C" fn cf_stream_create_pair_with_socket(_alloc: CFTypeRef, sock: i32, r_out: *mut CFTypeRef, w_out: *mut CFTypeRef) {
    let tcp = if sock >= 0 {
        extern "C" { fn dup(fd: i32) -> i32; }
        let d = dup(sock);
        if d >= 0 { Some(TcpStream::from_raw_fd(d)) } else { None }
    } else {
        None
    };
    let shared = Arc::new(Mutex::new(StreamShared {
        host: None, fd: sock, stream: tcp, status: 0, last_err: 0, props: BTreeMap::new(),
    }));
    if !r_out.is_null() {
        *r_out = crate::frameworks::coremedia::obj::new(stream_tid(), CfStreamObj { shared: shared.clone(), is_write: false });
    }
    if !w_out.is_null() {
        *w_out = crate::frameworks::coremedia::obj::new(stream_tid(), CfStreamObj { shared, is_write: true });
    }
}

unsafe extern "C" fn cf_stream_create_pair_with_socket_to_host(_alloc: CFTypeRef, host: CFTypeRef, port: u32, r_out: *mut CFTypeRef, w_out: *mut CFTypeRef) {
    let h = bridge::str_text(host).unwrap_or_default();
    let shared = Arc::new(Mutex::new(StreamShared {
        host: Some((h, port as u16)), fd: -1, stream: None, status: 0, last_err: 0, props: BTreeMap::new(),
    }));
    if !r_out.is_null() {
        *r_out = crate::frameworks::coremedia::obj::new(stream_tid(), CfStreamObj { shared: shared.clone(), is_write: false });
    }
    if !w_out.is_null() {
        *w_out = crate::frameworks::coremedia::obj::new(stream_tid(), CfStreamObj { shared, is_write: true });
    }
}

fn stream_open_inner(s: CFTypeRef) -> u8 {
    let Some(obj) = crate::frameworks::coremedia::obj::get::<CfStreamObj>(s, stream_tid()) else { return 0 };
    let mut g = obj.shared.lock().unwrap_or_else(|e| e.into_inner());
    if g.stream.is_none() {
        if let Some((ref host, port)) = g.host {
            match TcpStream::connect((host.as_str(), port)) {
                Ok(ts) => {
                    let _ = ts.set_nonblocking(false);
                    g.stream = Some(ts);
                }
                Err(e) => {
                    g.status = 7;
                    g.last_err = e.raw_os_error().unwrap_or(61);
                    return 0;
                }
            }
        }
    }
    g.status = 2;
    1
}

unsafe extern "C" fn cf_stream_open(s: CFTypeRef) -> u8 { stream_open_inner(s) }
unsafe extern "C" fn cf_stream_close(s: CFTypeRef) {
    if let Some(obj) = crate::frameworks::coremedia::obj::get::<CfStreamObj>(s, stream_tid()) {
        let mut g = obj.shared.lock().unwrap_or_else(|e| e.into_inner());
        g.stream = None;
        g.status = 6;
    }
}
unsafe extern "C" fn cf_stream_get_status(s: CFTypeRef) -> isize {
    crate::frameworks::coremedia::obj::get::<CfStreamObj>(s, stream_tid())
        .map(|o| o.shared.lock().unwrap_or_else(|e| e.into_inner()).status)
        .unwrap_or(6)
}
unsafe extern "C" fn cf_stream_copy_error(s: CFTypeRef) -> CFTypeRef {
    let code = crate::frameworks::coremedia::obj::get::<CfStreamObj>(s, stream_tid())
        .map(|o| o.shared.lock().unwrap_or_else(|e| e.into_inner()).last_err)
        .unwrap_or(0);
    if code == 0 { return std::ptr::null(); }
    crate::frameworks::corefoundation::cf::sec_bridge::error_status(code as i64, "CFStream error")
}
unsafe extern "C" fn cf_stream_set_property(s: CFTypeRef, key: CFTypeRef, val: CFTypeRef) -> u8 {
    let Some(obj) = crate::frameworks::coremedia::obj::get::<CfStreamObj>(s, stream_tid()) else { return 0 };
    let k = bridge::str_text(key).unwrap_or_default();
    let mut g = obj.shared.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(old) = g.props.remove(&k) {
        if old != 0 { cf::release(old as CFTypeRef); }
    }
    if !val.is_null() {
        cf::retain(val);
        g.props.insert(k, val as usize);
    }
    1
}
unsafe extern "C" fn cf_stream_copy_property(s: CFTypeRef, key: CFTypeRef) -> CFTypeRef {
    let Some(obj) = crate::frameworks::coremedia::obj::get::<CfStreamObj>(s, stream_tid()) else { return std::ptr::null() };
    let k = bridge::str_text(key).unwrap_or_default();
    let g = obj.shared.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(&v) = g.props.get(&k) {
        if v != 0 {
            cf::retain(v as CFTypeRef);
            return v as CFTypeRef;
        }
    }
    std::ptr::null()
}
unsafe extern "C" fn cf_stream_set_dispatch_queue(_s: CFTypeRef, _q: *mut c_void) {}

unsafe extern "C" fn cf_read_stream_has_bytes(s: CFTypeRef) -> u8 {
    let Some(obj) = crate::frameworks::coremedia::obj::get::<CfStreamObj>(s, stream_tid()) else { return 0 };
    let g = obj.shared.lock().unwrap_or_else(|e| e.into_inner());
    let Some(ts) = g.stream.as_ref() else { return 0 };
    let mut peek = [0u8; 1];
    let _ = ts.set_nonblocking(true);
    let r = ts.peek(&mut peek);
    let _ = ts.set_nonblocking(false);
    u8::from(matches!(r, Ok(n) if n > 0))
}

unsafe extern "C" fn cf_read_stream_read(s: CFTypeRef, buf: *mut u8, max_len: isize) -> isize {
    if buf.is_null() || max_len <= 0 { return 0; }
    let Some(obj) = crate::frameworks::coremedia::obj::get::<CfStreamObj>(s, stream_tid()) else { return -1 };
    let mut g = obj.shared.lock().unwrap_or_else(|e| e.into_inner());
    let Some(ts) = g.stream.as_mut() else { return -1 };
    let dst = std::slice::from_raw_parts_mut(buf, max_len as usize);
    match ts.read(dst) {
        Ok(0) => { g.status = 5; 0 }
        Ok(n) => n as isize,
        Err(e) => { g.status = 7; g.last_err = e.raw_os_error().unwrap_or(5); -1 }
    }
}

unsafe extern "C" fn cf_write_stream_can_accept(s: CFTypeRef) -> u8 {
    let Some(obj) = crate::frameworks::coremedia::obj::get::<CfStreamObj>(s, stream_tid()) else { return 0 };
    let g = obj.shared.lock().unwrap_or_else(|e| e.into_inner());
    u8::from(g.stream.is_some() && g.status == 2)
}

unsafe extern "C" fn cf_write_stream_write(s: CFTypeRef, buf: *const u8, len: isize) -> isize {
    if buf.is_null() || len <= 0 { return 0; }
    let Some(obj) = crate::frameworks::coremedia::obj::get::<CfStreamObj>(s, stream_tid()) else { return -1 };
    let mut g = obj.shared.lock().unwrap_or_else(|e| e.into_inner());
    let Some(ts) = g.stream.as_mut() else { return -1 };
    let src = std::slice::from_raw_parts(buf, len as usize);
    match ts.write(src) {
        Ok(n) => n as isize,
        Err(e) => { g.status = 7; g.last_err = e.raw_os_error().unwrap_or(5); -1 }
    }
}

// --- CFSocket ---

struct CfSocketObj {
    fd: i32,
    flags: usize,
    valid: bool,
}
impl Drop for CfSocketObj {
    fn drop(&mut self) {
        if self.fd >= 0 && (self.flags & 0x80) != 0 {
            extern "C" { fn close(fd: i32) -> i32; }
            unsafe { close(self.fd) };
        }
    }
}
fn socket_tid() -> u16 {
    crate::cg_type_id!(SLOT_SOCKET, socket_destroy, crate::frameworks::coremedia::obj::ptr_equal, crate::frameworks::coremedia::obj::ptr_hash, socket_desc)
}
fn socket_desc(p: CFTypeRef) -> String { format!("<CFSocket {:p}>", p) }
fn socket_destroy(p: CFTypeRef) { unsafe { crate::frameworks::coremedia::obj::free::<Mutex<CfSocketObj>>(p) } }

unsafe extern "C" fn cf_socket_create(_alloc: CFTypeRef, family: i32, stype: i32, proto: i32, _cb_types: usize, _cb: *const c_void, _ctx: *const c_void) -> CFTypeRef {
    let lfam = if family == 30 { 10 } else { family }; // AF_INET6 macOS=30 -> Linux=10
    extern "C" { fn socket(d: i32, t: i32, p: i32) -> i32; }
    let fd = socket(lfam, stype, proto);
    if fd < 0 { return std::ptr::null(); }
    crate::frameworks::coremedia::obj::new(socket_tid(), Mutex::new(CfSocketObj { fd, flags: 0x80, valid: true }))
}
unsafe extern "C" fn cf_socket_create_with_native(_alloc: CFTypeRef, fd: i32, _cb_types: usize, _cb: *const c_void, _ctx: *const c_void) -> CFTypeRef {
    crate::frameworks::coremedia::obj::new(socket_tid(), Mutex::new(CfSocketObj { fd, flags: 0x80, valid: fd >= 0 }))
}
unsafe extern "C" fn cf_socket_get_native(s: CFTypeRef) -> i32 {
    crate::frameworks::coremedia::obj::get::<Mutex<CfSocketObj>>(s, socket_tid())
        .map(|m| m.lock().unwrap_or_else(|e| e.into_inner()).fd)
        .unwrap_or(-1)
}
unsafe extern "C" fn cf_socket_get_flags(s: CFTypeRef) -> usize {
    crate::frameworks::coremedia::obj::get::<Mutex<CfSocketObj>>(s, socket_tid())
        .map(|m| m.lock().unwrap_or_else(|e| e.into_inner()).flags)
        .unwrap_or(0)
}
unsafe extern "C" fn cf_socket_set_flags(s: CFTypeRef, flags: usize) {
    if let Some(m) = crate::frameworks::coremedia::obj::get::<Mutex<CfSocketObj>>(s, socket_tid()) {
        m.lock().unwrap_or_else(|e| e.into_inner()).flags = flags;
    }
}
unsafe extern "C" fn cf_socket_is_valid(s: CFTypeRef) -> u8 {
    u8::from(crate::frameworks::coremedia::obj::get::<Mutex<CfSocketObj>>(s, socket_tid())
        .map(|m| m.lock().unwrap_or_else(|e| e.into_inner()).valid)
        .unwrap_or(false))
}
unsafe extern "C" fn cf_socket_invalidate(s: CFTypeRef) {
    if let Some(m) = crate::frameworks::coremedia::obj::get::<Mutex<CfSocketObj>>(s, socket_tid()) {
        let mut g = m.lock().unwrap_or_else(|e| e.into_inner());
        g.valid = false;
        if g.fd >= 0 && (g.flags & 0x80) != 0 {
            extern "C" { fn close(fd: i32) -> i32; }
            close(g.fd);
            g.fd = -1;
        }
    }
}
fn mac_sockaddr_to_linux(raw: &[u8]) -> Vec<u8> {
    if raw.len() < 4 { return raw.to_vec(); }
    let mut out = raw.to_vec();
    let fam = raw[1] as u16;
    let lfam: u16 = if fam == 30 { 10 } else { fam };
    out[0..2].copy_from_slice(&lfam.to_ne_bytes());
    out
}
unsafe extern "C" fn cf_socket_set_address(s: CFTypeRef, addr: CFTypeRef) -> isize {
    let fd = cf_socket_get_native(s);
    if fd < 0 || addr.is_null() { return -1; }
    let Some(raw) = bridge::data_bytes(addr) else { return -1 };
    let sa = mac_sockaddr_to_linux(&raw);
    extern "C" { fn bind(fd: i32, sa: *const u8, len: u32) -> i32; }
    if bind(fd, sa.as_ptr(), sa.len() as u32) == 0 { 0 } else { -1 }
}
unsafe extern "C" fn cf_socket_connect_to_address(s: CFTypeRef, addr: CFTypeRef, _timeout: f64) -> isize {
    let fd = cf_socket_get_native(s);
    if fd < 0 || addr.is_null() { return -1; }
    let Some(raw) = bridge::data_bytes(addr) else { return -1 };
    let sa = mac_sockaddr_to_linux(&raw);
    extern "C" { fn connect(fd: i32, sa: *const u8, len: u32) -> i32; }
    if connect(fd, sa.as_ptr(), sa.len() as u32) == 0 { 0 } else { -1 }
}
unsafe extern "C" fn cf_socket_send_data(s: CFTypeRef, addr: CFTypeRef, data: CFTypeRef, _timeout: f64) -> isize {
    let fd = cf_socket_get_native(s);
    if fd < 0 || data.is_null() { return -1; }
    let bytes = bridge::data_bytes(data).unwrap_or_default();
    extern "C" {
        fn send(fd: i32, b: *const u8, n: usize, f: i32) -> isize;
        fn sendto(fd: i32, b: *const u8, n: usize, f: i32, sa: *const u8, l: u32) -> isize;
    }
    let r = if addr.is_null() {
        send(fd, bytes.as_ptr(), bytes.len(), 0)
    } else {
        let raw = bridge::data_bytes(addr).unwrap_or_default();
        let sa = mac_sockaddr_to_linux(&raw);
        sendto(fd, bytes.as_ptr(), bytes.len(), 0, sa.as_ptr(), sa.len() as u32)
    };
    if r >= 0 { 0 } else { -1 }
}
unsafe extern "C" fn cf_socket_create_run_loop_source(_alloc: CFTypeRef, _s: CFTypeRef, _order: isize) -> CFTypeRef {
    if let Some(a) = crate::frameworks::corefoundation::resolve("_CFRunLoopSourceCreate") {
        let mut ctx = [0u8; 80];
        let f: unsafe extern "C" fn(CFTypeRef, isize, *mut u8) -> CFTypeRef = std::mem::transmute(a);
        return f(std::ptr::null(), 0, ctx.as_mut_ptr());
    }
    std::ptr::null()
}

// --- CFHost ---

struct CfHostObj {
    name: String,
    addrs: Vec<Vec<u8>>,
    resolved: bool,
    cb: usize,
    info: usize,
}
fn host_tid() -> u16 {
    crate::cg_type_id!(SLOT_HOST, host_destroy, crate::frameworks::coremedia::obj::ptr_equal, crate::frameworks::coremedia::obj::ptr_hash, host_desc)
}
fn host_desc(p: CFTypeRef) -> String { format!("<CFHost {:p}>", p) }
fn host_destroy(p: CFTypeRef) { unsafe { crate::frameworks::coremedia::obj::free::<Mutex<CfHostObj>>(p) } }

unsafe extern "C" fn cf_host_create_with_name(_alloc: CFTypeRef, name: CFTypeRef) -> CFTypeRef {
    let s = bridge::str_text(name).unwrap_or_default();
    crate::frameworks::coremedia::obj::new(host_tid(), Mutex::new(CfHostObj { name: s, addrs: Vec::new(), resolved: false, cb: 0, info: 0 }))
}
unsafe extern "C" fn cf_host_set_client(h: CFTypeRef, cb: *const c_void, ctx: *const usize) -> u8 {
    let Some(m) = crate::frameworks::coremedia::obj::get::<Mutex<CfHostObj>>(h, host_tid()) else { return 0 };
    let mut g = m.lock().unwrap_or_else(|e| e.into_inner());
    g.cb = cb as usize;
    g.info = if ctx.is_null() { 0 } else { *ctx.add(1) };
    1
}
unsafe extern "C" fn cf_host_start_info_resolution(h: CFTypeRef, info_type: i32, _err: *mut u64) -> u8 {
    let Some(m) = crate::frameworks::coremedia::obj::get::<Mutex<CfHostObj>>(h, host_tid()) else { return 0 };
    let (name, cb, info) = {
        let g = m.lock().unwrap_or_else(|e| e.into_inner());
        (g.name.clone(), g.cb, g.info)
    };
    let mut out = Vec::new();
    if let Ok(iter) = (name.as_str(), 0u16).to_socket_addrs() {
        for sa in iter {
            match sa {
                std::net::SocketAddr::V4(v4) => {
                    let mut b = vec![0u8; 16];
                    b[0] = 16; // sin_len
                    b[1] = 2;  // AF_INET
                    b[4..8].copy_from_slice(&v4.ip().octets());
                    out.push(b);
                }
                std::net::SocketAddr::V6(v6) => {
                    let mut b = vec![0u8; 28];
                    b[0] = 28; // sin6_len
                    b[1] = 30; // macOS AF_INET6
                    b[8..24].copy_from_slice(&v6.ip().octets());
                    out.push(b);
                }
            }
        }
    }
    let ok = !out.is_empty();
    {
        let mut g = m.lock().unwrap_or_else(|e| e.into_inner());
        g.addrs = out;
        g.resolved = true;
    }
    if cb != 0 {
        let f: extern "C" fn(CFTypeRef, i32, *const u64, usize) = std::mem::transmute(cb);
        let err_zero = [0u64; 2];
        f(h, info_type, err_zero.as_ptr(), info);
    }
    u8::from(ok)
}
unsafe extern "C" fn cf_host_get_addressing(h: CFTypeRef, resolved: *mut u8) -> CFTypeRef {
    let Some(m) = crate::frameworks::coremedia::obj::get::<Mutex<CfHostObj>>(h, host_tid()) else { return std::ptr::null() };
    let g = m.lock().unwrap_or_else(|e| e.into_inner());
    if !resolved.is_null() { *resolved = u8::from(g.resolved); }
    let datas: Vec<CFTypeRef> = g.addrs.iter().map(|b| bridge::data_new(b, false)).collect();
    let arr = bridge::arr_new(&datas, false);
    for d in datas { cf::release(d); }
    arr
}
unsafe extern "C" fn cf_host_cancel(_h: CFTypeRef, _info_type: i32) {}
unsafe extern "C" fn cf_host_sched(_h: CFTypeRef, _rl: CFTypeRef, _mode: CFTypeRef) {}

// --- CFHTTPMessage ---

struct CfHttpMsg {
    is_request: bool,
    method: String,
    url: String,
    version: String,
    status_code: isize,
    status_desc: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
    raw_buf: Vec<u8>,
    header_complete: bool,
}
fn http_tid() -> u16 {
    crate::cg_type_id!(SLOT_HTTP, http_destroy, crate::frameworks::coremedia::obj::ptr_equal, crate::frameworks::coremedia::obj::ptr_hash, http_desc)
}
fn http_desc(p: CFTypeRef) -> String { format!("<CFHTTPMessage {:p}>", p) }
fn http_destroy(p: CFTypeRef) { unsafe { crate::frameworks::coremedia::obj::free::<Mutex<CfHttpMsg>>(p) } }

unsafe extern "C" fn cf_http_create_empty(_alloc: CFTypeRef, is_req: u8) -> CFTypeRef {
    crate::frameworks::coremedia::obj::new(http_tid(), Mutex::new(CfHttpMsg {
        is_request: is_req != 0,
        method: String::new(),
        url: String::new(),
        version: "HTTP/1.1".into(),
        status_code: 200,
        status_desc: "OK".into(),
        headers: Vec::new(),
        body: Vec::new(),
        raw_buf: Vec::new(),
        header_complete: false,
    }))
}
unsafe extern "C" fn cf_http_create_request(_alloc: CFTypeRef, method: CFTypeRef, url: CFTypeRef, ver: CFTypeRef) -> CFTypeRef {
    let m = bridge::str_text(method).unwrap_or_else(|| "GET".into());
    let u = bridge::str_text(bridge::url_string(url)).or_else(|| bridge::str_text(url)).unwrap_or_else(|| "/".into());
    let v = bridge::str_text(ver).unwrap_or_else(|| "HTTP/1.1".into());
    crate::frameworks::coremedia::obj::new(http_tid(), Mutex::new(CfHttpMsg {
        is_request: true, method: m, url: u, version: v, status_code: 0, status_desc: String::new(),
        headers: Vec::new(), body: Vec::new(), raw_buf: Vec::new(), header_complete: true,
    }))
}
unsafe extern "C" fn cf_http_create_response(_alloc: CFTypeRef, code: isize, desc: CFTypeRef, ver: CFTypeRef) -> CFTypeRef {
    let d = bridge::str_text(desc).unwrap_or_else(|| "OK".into());
    let v = bridge::str_text(ver).unwrap_or_else(|| "HTTP/1.1".into());
    crate::frameworks::coremedia::obj::new(http_tid(), Mutex::new(CfHttpMsg {
        is_request: false, method: String::new(), url: String::new(), version: v, status_code: code, status_desc: d,
        headers: Vec::new(), body: Vec::new(), raw_buf: Vec::new(), header_complete: true,
    }))
}
unsafe extern "C" fn cf_http_append_bytes(msg: CFTypeRef, bytes: *const u8, len: isize) -> u8 {
    if bytes.is_null() || len < 0 { return 0; }
    let Some(m) = crate::frameworks::coremedia::obj::get::<Mutex<CfHttpMsg>>(msg, http_tid()) else { return 0 };
    let mut g = m.lock().unwrap_or_else(|e| e.into_inner());
    let chunk = std::slice::from_raw_parts(bytes, len as usize);
    if g.header_complete {
        g.body.extend_from_slice(chunk);
        return 1;
    }
    g.raw_buf.extend_from_slice(chunk);
    if let Some(pos) = g.raw_buf.windows(4).position(|w| w == b"\r\n\r\n") {
        let head = String::from_utf8_lossy(&g.raw_buf[..pos]).into_owned();
        let rest = g.raw_buf[pos + 4..].to_vec();
        let mut lines = head.split("\r\n");
        if let Some(first) = lines.next() {
            let parts: Vec<&str> = first.splitn(3, ' ').collect();
            if g.is_request && parts.len() >= 2 {
                g.method = parts[0].to_string();
                g.url = parts[1].to_string();
                if parts.len() >= 3 { g.version = parts[2].to_string(); }
            } else if !g.is_request && parts.len() >= 2 {
                g.version = parts[0].to_string();
                g.status_code = parts[1].parse().unwrap_or(200);
                g.status_desc = parts.get(2).copied().unwrap_or("").to_string();
            }
        }
        for line in lines {
            if let Some((k, v)) = line.split_once(':') {
                g.headers.push((k.trim().to_string(), v.trim().to_string()));
            }
        }
        g.body.extend_from_slice(&rest);
        g.raw_buf.clear();
        g.header_complete = true;
    }
    1
}
unsafe extern "C" fn cf_http_is_header_complete(msg: CFTypeRef) -> u8 {
    u8::from(crate::frameworks::coremedia::obj::get::<Mutex<CfHttpMsg>>(msg, http_tid())
        .map(|m| m.lock().unwrap_or_else(|e| e.into_inner()).header_complete)
        .unwrap_or(false))
}
unsafe extern "C" fn cf_http_copy_body(msg: CFTypeRef) -> CFTypeRef {
    let Some(m) = crate::frameworks::coremedia::obj::get::<Mutex<CfHttpMsg>>(msg, http_tid()) else { return std::ptr::null() };
    bridge::data_new(&m.lock().unwrap_or_else(|e| e.into_inner()).body, false)
}
unsafe extern "C" fn cf_http_copy_all_headers(msg: CFTypeRef) -> CFTypeRef {
    let Some(m) = crate::frameworks::coremedia::obj::get::<Mutex<CfHttpMsg>>(msg, http_tid()) else { return std::ptr::null() };
    let g = m.lock().unwrap_or_else(|e| e.into_inner());
    let ks: Vec<CFTypeRef> = g.headers.iter().map(|(k, _)| bridge::str_new(k, false)).collect();
    let vs: Vec<CFTypeRef> = g.headers.iter().map(|(_, v)| bridge::str_new(v, false)).collect();
    let d = bridge::dict_from(&ks, &vs, false);
    for r in ks.into_iter().chain(vs.into_iter()) { cf::release(r); }
    d
}
unsafe extern "C" fn cf_http_copy_header(msg: CFTypeRef, field: CFTypeRef) -> CFTypeRef {
    let Some(m) = crate::frameworks::coremedia::obj::get::<Mutex<CfHttpMsg>>(msg, http_tid()) else { return std::ptr::null() };
    let want = bridge::str_text(field).unwrap_or_default();
    let g = m.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, v)) = g.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(&want)) {
        bridge::str_new(v, false)
    } else {
        std::ptr::null()
    }
}
unsafe extern "C" fn cf_http_set_header(msg: CFTypeRef, field: CFTypeRef, val: CFTypeRef) {
    let Some(m) = crate::frameworks::coremedia::obj::get::<Mutex<CfHttpMsg>>(msg, http_tid()) else { return };
    let k = bridge::str_text(field).unwrap_or_default();
    let mut g = m.lock().unwrap_or_else(|e| e.into_inner());
    g.headers.retain(|(ek, _)| !ek.eq_ignore_ascii_case(&k));
    if !val.is_null() {
        let v = bridge::str_text(val).unwrap_or_default();
        g.headers.push((k, v));
    }
}
unsafe extern "C" fn cf_http_copy_req_method(msg: CFTypeRef) -> CFTypeRef {
    let Some(m) = crate::frameworks::coremedia::obj::get::<Mutex<CfHttpMsg>>(msg, http_tid()) else { return std::ptr::null() };
    bridge::str_new(&m.lock().unwrap_or_else(|e| e.into_inner()).method, false)
}
unsafe extern "C" fn cf_http_copy_req_url(msg: CFTypeRef) -> CFTypeRef {
    let Some(m) = crate::frameworks::coremedia::obj::get::<Mutex<CfHttpMsg>>(msg, http_tid()) else { return std::ptr::null() };
    let u = m.lock().unwrap_or_else(|e| e.into_inner()).url.clone();
    let s = bridge::str_new(&u, false);
    let url = if let Some(a) = crate::frameworks::corefoundation::resolve("_CFURLCreateWithString") {
        let f: unsafe extern "C" fn(CFTypeRef, CFTypeRef, CFTypeRef) -> CFTypeRef = std::mem::transmute(a);
        f(std::ptr::null(), s, std::ptr::null())
    } else {
        std::ptr::null()
    };
    cf::release(s);
    url
}
unsafe extern "C" fn cf_http_get_status_code(msg: CFTypeRef) -> isize {
    crate::frameworks::coremedia::obj::get::<Mutex<CfHttpMsg>>(msg, http_tid())
        .map(|m| m.lock().unwrap_or_else(|e| e.into_inner()).status_code)
        .unwrap_or(0)
}
unsafe extern "C" fn cf_http_copy_status_line(msg: CFTypeRef) -> CFTypeRef {
    let Some(m) = crate::frameworks::coremedia::obj::get::<Mutex<CfHttpMsg>>(msg, http_tid()) else { return std::ptr::null() };
    let g = m.lock().unwrap_or_else(|e| e.into_inner());
    bridge::str_new(&format!("{} {} {}", g.version, g.status_code, g.status_desc), false)
}
unsafe extern "C" fn cf_http_copy_serialized(msg: CFTypeRef) -> CFTypeRef {
    let Some(m) = crate::frameworks::coremedia::obj::get::<Mutex<CfHttpMsg>>(msg, http_tid()) else { return std::ptr::null() };
    let g = m.lock().unwrap_or_else(|e| e.into_inner());
    let mut out = if g.is_request {
        format!("{} {} {}\r\n", g.method, g.url, g.version).into_bytes()
    } else {
        format!("{} {} {}\r\n", g.version, g.status_code, g.status_desc).into_bytes()
    };
    for (k, v) in &g.headers {
        out.extend_from_slice(format!("{k}: {v}\r\n").as_bytes());
    }
    out.extend_from_slice(b"\r\n");
    out.extend_from_slice(&g.body);
    bridge::data_new(&out, false)
}

// --- CFNetService ---

struct CfNetServiceObj {
    domain: String,
    stype: String,
    name: String,
    port: i32,
}
fn netservice_tid() -> u16 {
    crate::cg_type_id!(SLOT_NETSERVICE, netservice_destroy, crate::frameworks::coremedia::obj::ptr_equal, crate::frameworks::coremedia::obj::ptr_hash, netservice_desc)
}
fn netservice_desc(p: CFTypeRef) -> String { format!("<CFNetService {:p}>", p) }
fn netservice_destroy(p: CFTypeRef) { unsafe { crate::frameworks::coremedia::obj::free::<CfNetServiceObj>(p) } }

unsafe extern "C" fn cf_ns_create(_alloc: CFTypeRef, domain: CFTypeRef, stype: CFTypeRef, name: CFTypeRef, port: i32) -> CFTypeRef {
    crate::frameworks::coremedia::obj::new(netservice_tid(), CfNetServiceObj {
        domain: bridge::str_text(domain).unwrap_or_default(),
        stype: bridge::str_text(stype).unwrap_or_default(),
        name: bridge::str_text(name).unwrap_or_default(),
        port,
    })
}
unsafe extern "C" fn cf_ns_copy(_alloc: CFTypeRef, s: CFTypeRef) -> CFTypeRef {
    let Some(o) = crate::frameworks::coremedia::obj::get::<CfNetServiceObj>(s, netservice_tid()) else { return std::ptr::null() };
    crate::frameworks::coremedia::obj::new(netservice_tid(), CfNetServiceObj {
        domain: o.domain.clone(), stype: o.stype.clone(), name: o.name.clone(), port: o.port,
    })
}
unsafe extern "C" fn cf_ns_get_name(s: CFTypeRef) -> CFTypeRef {
    let n = crate::frameworks::coremedia::obj::get::<CfNetServiceObj>(s, netservice_tid()).map(|o| o.name.clone()).unwrap_or_default();
    bridge::str_new(&n, false)
}
unsafe extern "C" fn cf_ns_get_type(s: CFTypeRef) -> CFTypeRef {
    let t = crate::frameworks::coremedia::obj::get::<CfNetServiceObj>(s, netservice_tid()).map(|o| o.stype.clone()).unwrap_or_default();
    bridge::str_new(&t, false)
}
unsafe extern "C" fn cf_ns_get_target_host(_s: CFTypeRef) -> CFTypeRef { bridge::str_immortal("localhost") }
unsafe extern "C" fn cf_ns_ret1(_s: CFTypeRef, _a: u64, _b: u64) -> u8 { 1 }
unsafe extern "C" fn cf_ns_noop(_s: CFTypeRef) {}
unsafe extern "C" fn cf_ns_sched(_s: CFTypeRef, _rl: CFTypeRef, _mode: CFTypeRef) {}

pub fn resolve(name: &str) -> Option<u64> {
    let n = name.strip_prefix('_').unwrap_or(name);
    let p: *const () = match n {
        "kCFCoreFoundationVersionNumber" => return Some(&raw const K_CF_VERSION_NUMBER as u64),
        "_CFCopySystemVersionDictionary" => cf_copy_system_version_dict as *const (),
        "_kCFSystemVersionBuildVersionKey" => return Some(kcell(&K_SYS_BUILD, "ProductBuildVersion")),
        "_kCFSystemVersionProductNameKey" => return Some(kcell(&K_SYS_NAME, "ProductName")),
        "_kCFSystemVersionProductVersionKey" => return Some(kcell(&K_SYS_VER, "ProductVersion")),
        "_kCFSystemVersionProductVersionExtraKey" => return Some(kcell(&K_SYS_EXTRA, "ProductVersionExtra")),
        "__CFStringMakeConstantString" => cf_string_make_constant_string as *const (),
        "CFDataIncreaseLength" => cf_data_increase_length as *const (),
        "CFBundleCopyExecutableArchitecturesForURL" => cf_bundle_copy_executable_archs_for_url as *const (),
        "CFURLCreateStringByAddingPercentEscapes" => cf_url_create_string_by_adding_percent_escapes as *const (),
        "kCFStreamPropertySocketSecurityLevel" => return Some(kcell(&K_STREAM_SEC_LEVEL, "kCFStreamPropertySocketSecurityLevel")),
        "kCFStreamErrorDomainNetServices" => return Some(&raw const K_ERR_DOMAIN_NETSERVICES as u64),
        // CFStream
        "CFStreamCreatePairWithSocket" => cf_stream_create_pair_with_socket as *const (),
        "CFStreamCreatePairWithSocketToHost" => cf_stream_create_pair_with_socket_to_host as *const (),
        "CFReadStreamOpen" | "CFWriteStreamOpen" => cf_stream_open as *const (),
        "CFReadStreamClose" | "CFWriteStreamClose" => cf_stream_close as *const (),
        "CFReadStreamGetStatus" | "CFWriteStreamGetStatus" => cf_stream_get_status as *const (),
        "CFReadStreamCopyError" | "CFWriteStreamCopyError" => cf_stream_copy_error as *const (),
        "CFReadStreamSetProperty" | "CFWriteStreamSetProperty" => cf_stream_set_property as *const (),
        "CFReadStreamCopyProperty" | "CFWriteStreamCopyProperty" => cf_stream_copy_property as *const (),
        "CFReadStreamSetDispatchQueue" | "CFWriteStreamSetDispatchQueue" => cf_stream_set_dispatch_queue as *const (),
        "CFReadStreamHasBytesAvailable" => cf_read_stream_has_bytes as *const (),
        "CFReadStreamRead" => cf_read_stream_read as *const (),
        "CFWriteStreamCanAcceptBytes" => cf_write_stream_can_accept as *const (),
        "CFWriteStreamWrite" => cf_write_stream_write as *const (),
        // CFSocket
        "CFSocketCreate" => cf_socket_create as *const (),
        "CFSocketCreateWithNative" => cf_socket_create_with_native as *const (),
        "CFSocketGetNative" => cf_socket_get_native as *const (),
        "CFSocketGetSocketFlags" => cf_socket_get_flags as *const (),
        "CFSocketSetSocketFlags" => cf_socket_set_flags as *const (),
        "CFSocketIsValid" => cf_socket_is_valid as *const (),
        "CFSocketInvalidate" => cf_socket_invalidate as *const (),
        "CFSocketSetAddress" => cf_socket_set_address as *const (),
        "CFSocketConnectToAddress" => cf_socket_connect_to_address as *const (),
        "CFSocketSendData" => cf_socket_send_data as *const (),
        "CFSocketCreateRunLoopSource" => cf_socket_create_run_loop_source as *const (),
        // CFHost
        "CFHostCreateWithName" => cf_host_create_with_name as *const (),
        "CFHostSetClient" => cf_host_set_client as *const (),
        "CFHostStartInfoResolution" => cf_host_start_info_resolution as *const (),
        "CFHostGetAddressing" => cf_host_get_addressing as *const (),
        "CFHostCancelInfoResolution" => cf_host_cancel as *const (),
        "CFHostScheduleWithRunLoop" | "CFHostUnscheduleFromRunLoop" => cf_host_sched as *const (),
        // CFHTTPMessage
        "CFHTTPMessageCreateEmpty" => cf_http_create_empty as *const (),
        "CFHTTPMessageCreateRequest" => cf_http_create_request as *const (),
        "CFHTTPMessageCreateResponse" => cf_http_create_response as *const (),
        "CFHTTPMessageAppendBytes" => cf_http_append_bytes as *const (),
        "CFHTTPMessageIsHeaderComplete" => cf_http_is_header_complete as *const (),
        "CFHTTPMessageCopyBody" => cf_http_copy_body as *const (),
        "CFHTTPMessageCopyAllHeaderFields" => cf_http_copy_all_headers as *const (),
        "CFHTTPMessageCopyHeaderFieldValue" => cf_http_copy_header as *const (),
        "CFHTTPMessageSetHeaderFieldValue" => cf_http_set_header as *const (),
        "CFHTTPMessageCopyRequestMethod" => cf_http_copy_req_method as *const (),
        "CFHTTPMessageCopyRequestURL" => cf_http_copy_req_url as *const (),
        "CFHTTPMessageGetResponseStatusCode" => cf_http_get_status_code as *const (),
        "CFHTTPMessageCopyResponseStatusLine" => cf_http_copy_status_line as *const (),
        "CFHTTPMessageCopySerializedMessage" => cf_http_copy_serialized as *const (),
        // CFNetService
        "CFNetServiceCreate" => cf_ns_create as *const (),
        "CFNetServiceCreateCopy" => cf_ns_copy as *const (),
        "CFNetServiceGetName" => cf_ns_get_name as *const (),
        "CFNetServiceGetType" => cf_ns_get_type as *const (),
        "CFNetServiceGetTargetHost" => cf_ns_get_target_host as *const (),
        "CFNetServiceRegisterWithOptions" | "CFNetServiceResolveWithTimeout" | "CFNetServiceSetClient" => cf_ns_ret1 as *const (),
        "CFNetServiceCancel" => cf_ns_noop as *const (),
        "CFNetServiceScheduleWithRunLoop" | "CFNetServiceUnscheduleFromRunLoop" => cf_ns_sched as *const (),
        _ => return None,
    };
    Some(p as u64)
}
