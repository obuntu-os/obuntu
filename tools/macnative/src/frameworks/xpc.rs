//! XPC on top of the Mach broker. Objects are reference-counted values.
//! A connection is a Mach send/receive pair rendezvoused through bootstrap.
//! `Contents/XPCServices/*.xpc` is started with `obuntu-mac run` on first look-up.

use super::abi::fp;
use super::blocks;
use super::dispatch;
use super::ipc;
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

pub static TYPE_NULL: u64 = 1;
pub static TYPE_BOOL: u64 = 2;
pub static TYPE_INT64: u64 = 3;
pub static TYPE_UINT64: u64 = 4;
pub static TYPE_STRING: u64 = 5;
pub static TYPE_DATA: u64 = 6;
pub static TYPE_ARRAY: u64 = 7;
pub static TYPE_DICT: u64 = 8;
pub static TYPE_FD: u64 = 9;
pub static TYPE_UUID: u64 = 10;
pub static TYPE_ENDPOINT: u64 = 11;
pub static TYPE_DATE: u64 = 12;
pub static TYPE_ERROR: u64 = 13;
pub static TYPE_CONNECTION: u64 = 14;
pub static TYPE_SHMEM: u64 = 15;

pub static BOOL_TRUE: u64 = 1;
pub static BOOL_FALSE: u64 = 0;
pub static ERR_INTERRUPTED: u64 = 1;
pub static ERR_INVALID: u64 = 2;
pub static ERR_TERMINATION: u64 = 3;

const KIND_NULL: u8 = 1;
const KIND_BOOL: u8 = 2;
const KIND_I64: u8 = 3;
const KIND_U64: u8 = 4;
const KIND_STR: u8 = 5;
const KIND_DATA: u8 = 6;
const KIND_ARR: u8 = 7;
const KIND_DICT: u8 = 8;
const KIND_FD: u8 = 9;
const KIND_UUID: u8 = 10;
const KIND_END: u8 = 11;
const KIND_DATE: u8 = 12;
const KIND_ERR: u8 = 13;
const KIND_CONN: u8 = 14;

const MSG_HELLO: u8 = 2;
const MSG_DATA: u8 = 1;
const MSG_ACK: u8 = 5;
const LISTENER: u64 = 1;

fn type_of(kind: u8) -> *const u64 {
    match kind {
        KIND_NULL => &TYPE_NULL,
        KIND_BOOL => &TYPE_BOOL,
        KIND_I64 => &TYPE_INT64,
        KIND_U64 => &TYPE_UINT64,
        KIND_STR => &TYPE_STRING,
        KIND_DATA => &TYPE_DATA,
        KIND_ARR => &TYPE_ARRAY,
        KIND_DICT => &TYPE_DICT,
        KIND_FD => &TYPE_FD,
        KIND_UUID => &TYPE_UUID,
        KIND_END => &TYPE_ENDPOINT,
        KIND_DATE => &TYPE_DATE,
        KIND_ERR => &TYPE_ERROR,
        KIND_CONN => &TYPE_CONNECTION,
        _ => &TYPE_NULL,
    }
}

enum Val {
    Null,
    Bool(bool),
    I64(i64),
    U64(u64),
    Str(String),
    Data(Vec<u8>),
    Arr(Vec<u64>),
    Dict(Vec<(String, u64)>),
    Fd(i32),
    Uuid([u8; 16]),
    Endpoint(u32),
    Date(i64),
    Err(i64, String),
    // Connections live in `Obj::link`, not here.
}

struct Conn {
    service: String,
    listener: bool,
    remote: AtomicU32,
    local: AtomicU32,
    handler: Mutex<usize>,
    target: AtomicU64,
    suspend: AtomicU32,
    pending_reply: Mutex<Option<u32>>,
    inbox: Mutex<Vec<u64>>,
    peer: u64,
    stop: AtomicBool,
    acked: AtomicBool,
    /// The peers table and the reader thread each hold a reference. Peer
    /// connections created for an incoming hello have no other owner.
    reading: AtomicBool,
}

struct Obj {
    refs: AtomicUsize,
    kind: u8,
    val: Mutex<Val>,
    /// `Arc<Conn>` for connection objects. 0 otherwise.
    link: AtomicU64,
}

impl Drop for Obj {
    fn drop(&mut self) {
        let raw = self.link.load(Ordering::Acquire);
        if raw != 0 {
            unsafe { drop(Arc::from_raw(raw as *const Conn)) };
        }
    }
}

fn obj<'a>(p: u64) -> Option<&'a Obj> {
    if p == 0 { None } else { Some(unsafe { &*(p as *const Obj) }) }
}

fn retain_p(p: u64) -> u64 {
    if let Some(o) = obj(p) {
        o.refs.fetch_add(1, Ordering::Relaxed);
    }
    p
}

fn release_p(p: u64) {
    let Some(o) = obj(p) else { return };
    if o.refs.fetch_sub(1, Ordering::Release) == 1 {
        std::sync::atomic::fence(Ordering::Acquire);
        unsafe { drop(Box::from_raw(p as *mut Obj)) };
    }
}

fn make(kind: u8, val: Val) -> u64 {
    Box::into_raw(Box::new(Obj {
        refs: AtomicUsize::new(1),
        kind,
        val: Mutex::new(val),
        link: AtomicU64::new(0),
    })) as u64
}

fn cstr(p: *const c_char) -> String {
    if p.is_null() { String::new() } else { unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned() }
}

static NEXT_PEER: AtomicU64 = AtomicU64::new(1);
fn peers() -> std::sync::MutexGuard<'static, HashMap<u64, u64>> {
    static P: OnceLock<Mutex<HashMap<u64, u64>>> = OnceLock::new();
    P.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap_or_else(|e| e.into_inner())
}

fn conn_of(p: u64) -> Option<u64> {
    let o = obj(p)?;
    if o.kind == KIND_CONN { Some(p) } else { None }
}

fn with_conn<T>(p: u64, f: impl FnOnce(&Conn) -> T) -> Option<T> {
    let o = obj(p)?;
    let raw = o.link.load(Ordering::Acquire);
    if raw == 0 {
        return None;
    }
    let arc = unsafe { Arc::from_raw(raw as *const Conn) };
    let out = f(&arc);
    std::mem::forget(arc);
    Some(out)
}

// ----- serialization -----

fn put_u32(b: &mut Vec<u8>, v: u32) { b.extend_from_slice(&v.to_le_bytes()); }
fn put_u64(b: &mut Vec<u8>, v: u64) { b.extend_from_slice(&v.to_le_bytes()); }
fn put_i64(b: &mut Vec<u8>, v: i64) { b.extend_from_slice(&v.to_le_bytes()); }

struct Rd<'a> { b: &'a [u8], i: usize }
impl<'a> Rd<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        if self.i + n > self.b.len() { return None; }
        let s = &self.b[self.i..self.i + n];
        self.i += n;
        Some(s)
    }
    fn u8(&mut self) -> Option<u8> { Some(self.take(1)?[0]) }
    fn u32(&mut self) -> Option<u32> { Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?)) }
    fn u64(&mut self) -> Option<u64> { Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?)) }
    fn i64(&mut self) -> Option<i64> { Some(self.u64()? as i64) }
}

fn write_obj(b: &mut Vec<u8>, p: u64) {
    let Some(o) = obj(p) else { b.push(KIND_NULL); return };
    b.push(o.kind);
    let g = o.val.lock().unwrap_or_else(|e| e.into_inner());
    match &*g {
        Val::Null => {}
        Val::Bool(v) => b.push(u8::from(*v)),
        Val::I64(v) => put_i64(b, *v),
        Val::U64(v) => put_u64(b, *v),
        Val::Date(v) => put_i64(b, *v),
        Val::Str(s) | Val::Err(_, s) => {
            if let Val::Err(code, _) = &*g { put_i64(b, *code); }
            put_u32(b, s.len() as u32);
            b.extend_from_slice(s.as_bytes());
        }
        Val::Data(d) => {
            put_u32(b, d.len() as u32);
            b.extend_from_slice(d);
        }
        Val::Uuid(u) => b.extend_from_slice(u),
        Val::Fd(fd) => put_u32(b, *fd as u32),
        Val::Endpoint(port) => put_u32(b, *port),
        Val::Arr(items) => {
            put_u32(b, items.len() as u32);
            let items = items.clone();
            drop(g);
            for it in items { write_obj(b, it); }
            return;
        }
        Val::Dict(items) => {
            put_u32(b, items.len() as u32);
            let items = items.clone();
            drop(g);
            for (k, v) in items {
                put_u32(b, k.len() as u32);
                b.extend_from_slice(k.as_bytes());
                write_obj(b, v);
            }
            return;
        }
    }
}

fn read_obj(r: &mut Rd) -> Option<u64> {
    let kind = r.u8()?;
    let val = match kind {
        KIND_NULL => Val::Null,
        KIND_BOOL => Val::Bool(r.u8()? != 0),
        KIND_I64 => Val::I64(r.i64()?),
        KIND_U64 => Val::U64(r.u64()?),
        KIND_DATE => Val::Date(r.i64()?),
        KIND_STR => {
            let n = r.u32()? as usize;
            Val::Str(String::from_utf8_lossy(r.take(n)?).into_owned())
        }
        KIND_ERR => {
            let code = r.i64()?;
            let n = r.u32()? as usize;
            Val::Err(code, String::from_utf8_lossy(r.take(n)?).into_owned())
        }
        KIND_DATA => {
            let n = r.u32()? as usize;
            Val::Data(r.take(n)?.to_vec())
        }
        KIND_UUID => {
            let mut u = [0u8; 16];
            u.copy_from_slice(r.take(16)?);
            Val::Uuid(u)
        }
        KIND_FD => Val::Fd(r.u32()? as i32),
        KIND_END => Val::Endpoint(r.u32()?),
        KIND_ARR => {
            let n = r.u32()? as usize;
            let mut items = Vec::with_capacity(n);
            for _ in 0..n { items.push(read_obj(r)?); }
            Val::Arr(items)
        }
        KIND_DICT => {
            let n = r.u32()? as usize;
            let mut items = Vec::with_capacity(n);
            for _ in 0..n {
                let kn = r.u32()? as usize;
                let k = String::from_utf8_lossy(r.take(kn)?).into_owned();
                items.push((k, read_obj(r)?));
            }
            Val::Dict(items)
        }
        _ => return None,
    };
    Some(make(kind, val))
}

fn mach_bytes(remote: u32, remote_disp: u32, local: u32, local_disp: u32, payload: &[u8]) -> Vec<u8> {
    let size = 24 + payload.len();
    let mut m = vec![0u8; size];
    let bits = (remote_disp & 0xff) | ((local_disp & 0xff) << 8);
    m[0..4].copy_from_slice(&bits.to_le_bytes());
    m[4..8].copy_from_slice(&(size as u32).to_le_bytes());
    m[8..12].copy_from_slice(&remote.to_le_bytes());
    m[12..16].copy_from_slice(&local.to_le_bytes());
    m[20..24].copy_from_slice(&0x5850_4331u32.to_le_bytes());
    m[24..].copy_from_slice(payload);
    m
}

fn send_payload(remote: u32, remote_disp: u32, local: u32, local_disp: u32, payload: &[u8]) -> i32 {
    let mut m = mach_bytes(remote, remote_disp, local, local_disp, payload);
    ipc::mach_msg(m.as_mut_ptr(), ipc::MACH_SEND_MSG | ipc::MACH_SEND_TIMEOUT, m.len() as u32, 0, 0, 2000, 0)
}

fn payload_of(msg: &[u8]) -> &[u8] {
    let n = u32::from_le_bytes(msg.get(4..8).unwrap_or(&[0; 4]).try_into().unwrap_or([0; 4])) as usize;
    let n = n.min(msg.len());
    if n <= 24 { &[] } else { &msg[24..n] }
}

// ----- connections -----

fn new_conn(service: &str, listener: bool) -> u64 {
    let peer = NEXT_PEER.fetch_add(1, Ordering::Relaxed);
    let c = Conn {
        service: service.to_string(),
        listener,
        remote: AtomicU32::new(0),
        local: AtomicU32::new(0),
        handler: Mutex::new(0),
        target: AtomicU64::new(0),
        suspend: AtomicU32::new(1),
        pending_reply: Mutex::new(None),
        inbox: Mutex::new(Vec::new()),
        peer,
        stop: AtomicBool::new(false),
        acked: AtomicBool::new(false),
        reading: AtomicBool::new(false),
    };
    let p = make(KIND_CONN, Val::Null);
    let raw = Arc::into_raw(Arc::new(c)) as u64;
    unsafe { &*(p as *const Obj) }.link.store(raw, Ordering::Release);
    // The table owns one reference for the life of the connection. The pointer
    // returned to the caller is a second reference.
    peers().insert(peer, p);
    retain_p(p);
    p
}

fn start_reader(conn: u64) {
    let already = with_conn(conn, |c| c.reading.swap(true, Ordering::AcqRel)).unwrap_or(true);
    if already {
        return;
    }
    retain_p(conn);
    std::thread::spawn(move || { crate::frameworks::tsd::ensure();
        reader(conn);
        release_p(conn);
    });
}

struct Deliver {
    block: usize,
    obj: u64,
}
extern "C" fn deliver(ctx: *mut c_void) {
    let d = unsafe { Box::from_raw(ctx as *mut Deliver) };
    if d.block != 0 && d.obj != 0 {
        blocks::invoke_args(d.block as *mut u8, &[d.obj]);
    }
    release_p(d.obj);
}

fn emit(conn: u64, event: u64) {
    let (susp, handler, target) = with_conn(conn, |c| {
        (c.suspend.load(Ordering::Acquire), *c.handler.lock().unwrap_or_else(|e| e.into_inner()), c.target.load(Ordering::Acquire))
    }).unwrap_or((1, 0, 0));
    // A resume/suspend counter above a handful means the count was corrupted; a live handler should still run.
    let running = handler != 0 && (susp == 0 || susp > 4);
    if !running {
        with_conn(conn, |c| c.inbox.lock().unwrap_or_else(|e| e.into_inner()).push(event));
        return;
    }
    let ctx = Box::into_raw(Box::new(Deliver { block: handler, obj: retain_p(event) })) as usize;
    if target == 0 {
        std::thread::spawn(move || { crate::frameworks::tsd::ensure(); deliver(ctx as *mut std::ffi::c_void) });
    } else {
        dispatch::async_raw(target as *mut c_void, deliver as usize, ctx);
    }
    release_p(event);
}

fn flush(conn: u64) {
    let queued = with_conn(conn, |c| std::mem::take(&mut *c.inbox.lock().unwrap_or_else(|e| e.into_inner()))).unwrap_or_default();
    for ev in queued {
        emit(conn, ev);
    }
}

fn reader(conn: u64) {
    let local = with_conn(conn, |c| c.local.load(Ordering::Acquire)).unwrap_or(0);
    if std::env::var_os("OBUNTU_MAC_XPC_DEBUG").is_some() {
        eprintln!("xpc reader conn={conn:#x} local={local}");
    }
    if local == 0 { return; }
    let mut buf = vec![0u8; 64 * 1024];
    while with_conn(conn, |c| !c.stop.load(Ordering::Acquire)).unwrap_or(false) {
        let rc = ipc::mach_msg(buf.as_mut_ptr(), ipc::MACH_RCV_MSG | ipc::MACH_RCV_TIMEOUT, 0, buf.len() as u32, local, 500, 0);
        if std::env::var_os("OBUNTU_MAC_XPC_DEBUG").is_some() && rc != ipc::MACH_RCV_TIMED_OUT {
            eprintln!("xpc reader local={local} rc={rc:#x}");
        }
        if rc == ipc::MACH_RCV_TIMED_OUT { continue; }
        if rc != 0 { break; }
        on_mach(conn, &buf);
    }
}

fn on_mach(conn: u64, msg: &[u8]) {
    let remote = u32::from_le_bytes(msg.get(8..12).unwrap_or(&[0; 4]).try_into().unwrap_or([0; 4]));
    let body = payload_of(msg);
    if std::env::var_os("OBUNTU_MAC_XPC_DEBUG").is_some() {
        let sz = u32::from_le_bytes(msg.get(4..8).unwrap_or(&[0; 4]).try_into().unwrap_or([0; 4]));
        eprintln!("xpc recv sz={sz} body={} kind={}", body.len(), body.first().copied().unwrap_or(0));
    }
    if body.is_empty() { return; }
    let kind = body[0];
    let peer_id = u64::from_le_bytes(body.get(1..9).unwrap_or(&[0; 8]).try_into().unwrap_or([0; 8]));
    let rest = if body.len() > 9 { &body[9..] } else { &[] };
    if std::env::var_os("OBUNTU_MAC_XPC_DEBUG").is_some() {
        let busy = obj(conn).map(|o| o.val.try_lock().is_err()).unwrap_or(true);
        eprintln!("xpc flag-try conn={conn:#x} busy={busy}");
    }
    let listener = with_conn(conn, |c| c.listener).unwrap_or(false);
    if std::env::var_os("OBUNTU_MAC_XPC_DEBUG").is_some() {
        eprintln!("xpc on_mach listener={listener} kind={kind} remote={remote} peer={peer_id}");
    }
    if listener && kind == MSG_HELLO {
        let peer = new_conn(&with_conn(conn, |c| c.service.clone()).unwrap_or_default(), false);
        with_conn(peer, |c| { c.remote.store(remote, Ordering::Release); });
        let local = ipc::allocate(ipc::MACH_PORT_RIGHT_RECEIVE).unwrap_or(0);
        let _ = ipc::insert_right(local, local, ipc::MACH_MSG_TYPE_MAKE_SEND);
        with_conn(peer, |c| {
            c.local.store(local, Ordering::Release);
            c.acked.store(true, Ordering::Release);
        });
        if std::env::var_os("OBUNTU_MAC_XPC_DEBUG").is_some() {
            eprintln!("xpc peer-port remote_name={remote} local_name={local}");
        }
        let id = with_conn(peer, |c| c.peer).unwrap_or(0);
        let mut ack = Vec::new();
        ack.push(MSG_ACK);
        ack.extend_from_slice(&id.to_le_bytes());
        if remote != 0 {
            let _ = send_payload(remote, ipc::MACH_MSG_TYPE_COPY_SEND, local, ipc::MACH_MSG_TYPE_MAKE_SEND, &ack);
        }
        start_reader(peer);
        emit(conn, peer);
        return;
    }
    if kind == MSG_ACK {
        with_conn(conn, |c| {
            if remote != 0 { c.remote.store(remote, Ordering::Release); }
            c.acked.store(true, Ordering::Release);
        });
        return;
    }
    let target = if listener {
        peers().get(&peer_id).copied().unwrap_or(conn)
    } else {
        conn
    };
    if remote != 0 {
        with_conn(target, |c| *c.pending_reply.lock().unwrap_or_else(|e| e.into_inner()) = Some(remote));
    }
    let mut rd = Rd { b: rest, i: 0 };
    if let Some(obj) = read_obj(&mut rd) {
        if std::env::var_os("OBUNTU_MAC_XPC_DEBUG").is_some() {
            let (h, susp) = with_conn(target, |c| (*c.handler.lock().unwrap_or_else(|e| e.into_inner()), c.suspend.load(Ordering::Acquire))).unwrap_or((0, 9));
            eprintln!("xpc deliver target={target:#x} handler={h:#x} susp={susp}");
        }
        emit(target, obj);
    } else if std::env::var_os("OBUNTU_MAC_XPC_DEBUG").is_some() {
        eprintln!("xpc decode failed");
    }
}

fn ensure_service(name: &str) -> Result<u32, i32> {
    if let Ok(p) = ipc::look_up(name) {
        return Ok(p);
    }
    if !launch_service(name) {
        return ipc::look_up(name);
    }
    for _ in 0..250 {
        if let Ok(p) = ipc::look_up(name) {
            return Ok(p);
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    ipc::look_up(name)
}

fn launch_service(name: &str) -> bool {
    let exe = crate::libsystem::executable_path();
    if exe.is_empty() { return false; }
    let Some(xpc) = find_xpc(&exe, name) else { return false };
    let self_exe = std::env::current_exe().unwrap_or_default();
    std::process::Command::new(self_exe)
        .arg("run")
        .arg(&xpc)
        .env("XPC_SERVICE_NAME", name)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .is_ok()
}

fn find_xpc(exe: &str, name: &str) -> Option<String> {
    let mut dir = std::path::PathBuf::from(exe);
    // .../Contents/MacOS/Name -> .../Contents/XPCServices
    dir.pop();
    dir.pop();
    let services = dir.join("XPCServices");
    let rd = std::fs::read_dir(&services).ok()?;
    for ent in rd.flatten() {
        let p = ent.path();
        if p.extension().and_then(|s| s.to_str()) != Some("xpc") { continue; }
        let plist = p.join("Contents/Info.plist");
        let text = std::fs::read_to_string(&plist).unwrap_or_default();
        let id = plist_string(&text, "CFBundleIdentifier").unwrap_or_default();
        let bin_name = plist_string(&text, "CFBundleExecutable").unwrap_or_else(|| {
            p.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_string()
        });
        let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        if id == name || stem == name || bin_name == name {
            let prog = p.join("Contents/MacOS").join(&bin_name);
            if prog.is_file() { return Some(prog.display().to_string()); }
        }
    }
    None
}

fn plist_string(text: &str, key: &str) -> Option<String> {
    let k = format!("<key>{key}</key>");
    let i = text.find(&k)?;
    let rest = &text[i + k.len()..];
    let s = rest.find("<string>")? + "<string>".len();
    let e = rest[s..].find("</string>")?;
    Some(rest[s..s + e].to_string())
}

extern "C" fn xpc_retain(o: u64) -> u64 { retain_p(o) }
extern "C" fn xpc_release(o: u64) { release_p(o); }
extern "C" fn xpc_get_type(o: u64) -> *const u64 {
    obj(o).map(|x| type_of(x.kind)).unwrap_or(std::ptr::null())
}
extern "C" fn xpc_type_get_name(t: *const u64) -> *const u8 {
    if t.is_null() { return b"unknown\0".as_ptr(); }
    let v = unsafe { *t };
    let s: &'static [u8] = match v {
        8 => b"dictionary\0",
        7 => b"array\0",
        5 => b"string\0",
        3 => b"int64\0",
        4 => b"uint64\0",
        2 => b"bool\0",
        6 => b"data\0",
        9 => b"fd\0",
        10 => b"uuid\0",
        11 => b"endpoint\0",
        14 => b"connection\0",
        13 => b"error\0",
        _ => b"object\0",
    };
    s.as_ptr()
}

extern "C" fn dict_create(_k: *const *const c_char, _v: *const u64, _n: usize) -> u64 {
    make(KIND_DICT, Val::Dict(Vec::new()))
}
extern "C" fn dict_set(d: u64, key: *const c_char, val: u64) {
    let Some(o) = obj(d) else { return };
    let k = cstr(key);
    if let Val::Dict(items) = &mut *o.val.lock().unwrap_or_else(|e| e.into_inner()) {
        items.retain(|(ek, _)| ek != &k);
        items.push((k, retain_p(val)));
    }
}
extern "C" fn dict_get(d: u64, key: *const c_char) -> u64 {
    let Some(o) = obj(d) else { return 0 };
    let k = cstr(key);
    if let Val::Dict(items) = &*o.val.lock().unwrap_or_else(|e| e.into_inner()) {
        items.iter().find(|(ek, _)| ek == &k).map(|(_, v)| *v).unwrap_or(0)
    } else { 0 }
}
extern "C" fn dict_set_string(d: u64, key: *const c_char, val: *const c_char) {
    let s = make(KIND_STR, Val::Str(cstr(val)));
    dict_set(d, key, s);
    release_p(s);
}
extern "C" fn dict_get_string(d: u64, key: *const c_char) -> *const c_char {
    let v = dict_get(d, key);
    string_ptr(v)
}
extern "C" fn dict_set_i64(d: u64, key: *const c_char, val: i64) {
    let o = make(KIND_I64, Val::I64(val));
    dict_set(d, key, o);
    release_p(o);
}
extern "C" fn dict_get_i64(d: u64, key: *const c_char) -> i64 {
    let v = dict_get(d, key);
    obj(v).and_then(|o| match &*o.val.lock().unwrap_or_else(|e| e.into_inner()) { Val::I64(n) => Some(*n), Val::U64(n) => Some(*n as i64), _ => None }).unwrap_or(0)
}
extern "C" fn dict_set_u64(d: u64, key: *const c_char, val: u64) {
    let o = make(KIND_U64, Val::U64(val));
    dict_set(d, key, o);
    release_p(o);
}
extern "C" fn dict_get_u64(d: u64, key: *const c_char) -> u64 {
    let v = dict_get(d, key);
    obj(v).and_then(|o| match &*o.val.lock().unwrap_or_else(|e| e.into_inner()) { Val::U64(n) => Some(*n), Val::I64(n) => Some(*n as u64), _ => None }).unwrap_or(0)
}
extern "C" fn dict_set_bool(d: u64, key: *const c_char, val: u8) {
    let o = make(KIND_BOOL, Val::Bool(val != 0));
    dict_set(d, key, o);
    release_p(o);
}
extern "C" fn dict_get_bool(d: u64, key: *const c_char) -> u8 {
    let v = dict_get(d, key);
    u8::from(obj(v).and_then(|o| match &*o.val.lock().unwrap_or_else(|e| e.into_inner()) { Val::Bool(b) => Some(*b), _ => None }).unwrap_or(false))
}
extern "C" fn dict_set_data(d: u64, key: *const c_char, bytes: *const u8, n: usize) {
    let data = if bytes.is_null() || n == 0 { Vec::new() } else { unsafe { std::slice::from_raw_parts(bytes, n) }.to_vec() };
    let o = make(KIND_DATA, Val::Data(data));
    dict_set(d, key, o);
    release_p(o);
}
extern "C" fn dict_get_data(d: u64, key: *const c_char, len: *mut usize) -> *const u8 {
    let v = dict_get(d, key);
    data_ptr(v, len)
}
extern "C" fn dict_set_fd(d: u64, key: *const c_char, fd: i32) {
    let o = fd_create(fd);
    dict_set(d, key, o);
    release_p(o);
}
extern "C" fn dict_dup_fd(d: u64, key: *const c_char) -> i32 {
    fd_dup(dict_get(d, key))
}
extern "C" fn dict_set_uuid(d: u64, key: *const c_char, u: *const u8) {
    let o = uuid_create(u);
    dict_set(d, key, o);
    release_p(o);
}
extern "C" fn dict_get_uuid(d: u64, key: *const c_char) -> *const u8 {
    uuid_bytes(dict_get(d, key))
}

extern "C" fn array_create(_v: *const u64, _n: usize) -> u64 { make(KIND_ARR, Val::Arr(Vec::new())) }
extern "C" fn array_append(a: u64, v: u64) {
    if let Some(o) = obj(a) {
        if let Val::Arr(items) = &mut *o.val.lock().unwrap_or_else(|e| e.into_inner()) {
            items.push(retain_p(v));
        }
    }
}
extern "C" fn array_set(a: u64, i: usize, v: u64) {
    if let Some(o) = obj(a) {
        if let Val::Arr(items) = &mut *o.val.lock().unwrap_or_else(|e| e.into_inner()) {
            if i < items.len() { release_p(items[i]); items[i] = retain_p(v); }
        }
    }
}
extern "C" fn array_count(a: u64) -> usize {
    obj(a).and_then(|o| match &*o.val.lock().unwrap_or_else(|e| e.into_inner()) { Val::Arr(v) => Some(v.len()), _ => None }).unwrap_or(0)
}
extern "C" fn array_get(a: u64, i: usize) -> u64 {
    obj(a).and_then(|o| match &*o.val.lock().unwrap_or_else(|e| e.into_inner()) { Val::Arr(v) => v.get(i).copied(), _ => None }).unwrap_or(0)
}
extern "C" fn array_get_string(a: u64, i: usize) -> *const c_char { string_ptr(array_get(a, i)) }
extern "C" fn array_set_string(a: u64, i: usize, s: *const c_char) {
    let o = string_create(s);
    array_set(a, i, o);
    release_p(o);
}
extern "C" fn array_get_i64(a: u64, i: usize) -> i64 {
    obj(array_get(a, i)).and_then(|o| match &*o.val.lock().unwrap_or_else(|e| e.into_inner()) { Val::I64(n) => Some(*n), _ => None }).unwrap_or(0)
}

extern "C" fn string_create(s: *const c_char) -> u64 { make(KIND_STR, Val::Str(cstr(s))) }
fn string_ptr(p: u64) -> *const c_char {
    let Some(o) = obj(p) else { return std::ptr::null() };
    let mut g = o.val.lock().unwrap_or_else(|e| e.into_inner());
    if let Val::Str(s) = &mut *g {
        if !s.ends_with('\0') { s.push('\0'); }
        return s.as_ptr() as *const c_char;
    }
    std::ptr::null()
}
extern "C" fn string_get(p: u64) -> *const c_char { string_ptr(p) }
extern "C" fn i64_create(v: i64) -> u64 { make(KIND_I64, Val::I64(v)) }
extern "C" fn i64_get(p: u64) -> i64 {
    obj(p).and_then(|o| match &*o.val.lock().unwrap_or_else(|e| e.into_inner()) { Val::I64(n) => Some(*n), _ => None }).unwrap_or(0)
}
extern "C" fn u64_create(v: u64) -> u64 { make(KIND_U64, Val::U64(v)) }
extern "C" fn u64_get(p: u64) -> u64 {
    obj(p).and_then(|o| match &*o.val.lock().unwrap_or_else(|e| e.into_inner()) { Val::U64(n) => Some(*n), _ => None }).unwrap_or(0)
}
extern "C" fn bool_create(v: u8) -> u64 {
    if v != 0 { &BOOL_TRUE as *const u64 as u64 } else { &BOOL_FALSE as *const u64 as u64 }
}
extern "C" fn bool_get(p: u64) -> u8 {
    if p == &BOOL_TRUE as *const u64 as u64 { return 1; }
    if p == &BOOL_FALSE as *const u64 as u64 { return 0; }
    u8::from(obj(p).and_then(|o| match &*o.val.lock().unwrap_or_else(|e| e.into_inner()) { Val::Bool(b) => Some(*b), _ => None }).unwrap_or(false))
}
extern "C" fn data_create(bytes: *const u8, n: usize) -> u64 {
    let data = if bytes.is_null() || n == 0 { Vec::new() } else { unsafe { std::slice::from_raw_parts(bytes, n) }.to_vec() };
    make(KIND_DATA, Val::Data(data))
}
fn data_ptr(p: u64, len: *mut usize) -> *const u8 {
    let Some(o) = obj(p) else { return std::ptr::null() };
    if let Val::Data(d) = &*o.val.lock().unwrap_or_else(|e| e.into_inner()) {
        if !len.is_null() { unsafe { *len = d.len() }; }
        return d.as_ptr();
    }
    std::ptr::null()
}
extern "C" fn data_bytes(p: u64, len: *mut usize) -> *const u8 { data_ptr(p, len) }
extern "C" fn data_len(p: u64) -> usize {
    obj(p).and_then(|o| match &*o.val.lock().unwrap_or_else(|e| e.into_inner()) { Val::Data(d) => Some(d.len()), _ => None }).unwrap_or(0)
}
extern "C" {
    #[link_name = "dup"]
    fn libc_dup(fd: i32) -> i32;
}
extern "C" fn fd_create(fd: i32) -> u64 {
    let n = unsafe { libc_dup(fd) };
    make(KIND_FD, Val::Fd(n))
}
extern "C" fn fd_dup(p: u64) -> i32 {
    let fd = obj(p).and_then(|o| match &*o.val.lock().unwrap_or_else(|e| e.into_inner()) { Val::Fd(f) => Some(*f), _ => None }).unwrap_or(-1);
    if fd < 0 { -1 } else { unsafe { libc_dup(fd) } }
}
extern "C" fn uuid_create(bytes: *const u8) -> u64 {
    let mut u = [0u8; 16];
    if !bytes.is_null() { unsafe { std::ptr::copy_nonoverlapping(bytes, u.as_mut_ptr(), 16) }; }
    make(KIND_UUID, Val::Uuid(u))
}
fn uuid_bytes(p: u64) -> *const u8 {
    let Some(o) = obj(p) else { return std::ptr::null() };
    if let Val::Uuid(u) = &*o.val.lock().unwrap_or_else(|e| e.into_inner()) {
        return u.as_ptr();
    }
    std::ptr::null()
}
extern "C" fn uuid_get(p: u64) -> *const u8 { uuid_bytes(p) }
extern "C" fn date_create(v: i64) -> u64 { make(KIND_DATE, Val::Date(v)) }
extern "C" fn date_create_from_current() -> u64 {
    let ns = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as i64)
        .unwrap_or(0);
    make(KIND_DATE, Val::Date(ns))
}
extern "C" fn endpoint_create(conn: u64) -> u64 {
    let port = with_conn(conn, |c| c.local.load(Ordering::Acquire)).unwrap_or(0);
    make(KIND_END, Val::Endpoint(port))
}

extern "C" fn conn_create(name: *const c_char, queue: *mut c_void) -> u64 {
    conn_create_mach(name, queue, 0)
}
extern "C" fn conn_create_mach(name: *const c_char, queue: *mut c_void, flags: u64) -> u64 {
    let c = new_conn(&cstr(name), flags & LISTENER != 0);
    with_conn(c, |cn| cn.target.store(queue as u64, Ordering::Release));
    c
}
extern "C" fn conn_create_endpoint(ep: u64) -> u64 {
    let port = obj(ep).and_then(|o| match &*o.val.lock().unwrap_or_else(|e| e.into_inner()) { Val::Endpoint(p) => Some(*p), _ => None }).unwrap_or(0);
    let c = new_conn("", false);
    with_conn(c, |cn| cn.remote.store(port, Ordering::Release));
    c
}
extern "C" fn conn_set_handler(c: u64, block: *mut u8) {
    let copied = blocks::copy(block) as usize;
    with_conn(c, |cn| *cn.handler.lock().unwrap_or_else(|e| e.into_inner()) = copied);
}
extern "C" fn conn_set_queue(c: u64, q: *mut c_void) {
    with_conn(c, |cn| cn.target.store(q as u64, Ordering::Release));
}
extern "C" fn conn_resume(c: u64) {
    let was = with_conn(c, |cn| cn.suspend.fetch_sub(1, Ordering::AcqRel)).unwrap_or(0);
    if was != 1 { return; }
    let (listener, name, remote_set) = with_conn(c, |cn| (cn.listener, cn.service.clone(), cn.remote.load(Ordering::Acquire) != 0)).unwrap_or((false, String::new(), false));
    if listener {
        if let Ok((port, _)) = ipc::check_in(&name).map(|p| (p, ())) {
            with_conn(c, |cn| cn.local.store(port, Ordering::Release));
            if std::env::var_os("OBUNTU_MAC_XPC_DEBUG").is_some() { eprintln!("xpc listener check_in {name} -> {port}"); }
        } else if std::env::var_os("OBUNTU_MAC_XPC_DEBUG").is_some() {
            eprintln!("xpc listener check_in {name} FAILED");
        }
    } else if !remote_set {
        if let Ok(port) = ensure_service(&name) {
            let local = ipc::allocate(ipc::MACH_PORT_RIGHT_RECEIVE).unwrap_or(0);
            let _ = ipc::insert_right(local, local, ipc::MACH_MSG_TYPE_MAKE_SEND);
            with_conn(c, |cn| {
                cn.remote.store(port, Ordering::Release);
                cn.local.store(local, Ordering::Release);
            });
            let id = with_conn(c, |cn| cn.peer).unwrap_or(0);
            let mut hello = Vec::new();
            hello.push(MSG_HELLO);
            hello.extend_from_slice(&id.to_le_bytes());
            let hello_rc = send_payload(port, ipc::MACH_MSG_TYPE_COPY_SEND, local, ipc::MACH_MSG_TYPE_MAKE_SEND, &hello);
            if std::env::var_os("OBUNTU_MAC_XPC_DEBUG").is_some() { eprintln!("xpc hello rc={hello_rc:#x} remote={port} local={local}"); }
        }
    }
    start_reader(c);
    flush(c);
}
extern "C" fn conn_suspend(c: u64) {
    with_conn(c, |cn| { cn.suspend.fetch_add(1, Ordering::AcqRel); });
}
extern "C" fn conn_cancel(c: u64) {
    let peer = with_conn(c, |cn| {
        cn.stop.store(true, Ordering::Release);
        cn.peer
    }).unwrap_or(0);
    if peer != 0 && peers().remove(&peer).is_some() {
        release_p(c);
    }
    let err = make(KIND_ERR, Val::Err(ipc::MACH_SEND_INVALID_DEST as i64, "connection invalid".into()));
    emit(c, err);
}
extern "C" fn conn_get_name(c: u64) -> *const c_char {
    let name = with_conn(c, |cn| cn.service.clone()).unwrap_or_default();
    std::ffi::CString::new(name).unwrap_or_else(|_| std::ffi::CString::new("").unwrap()).into_raw()
}

fn send_on(c: u64, event: u64, reply_port: u32) -> i32 {
    let listener = with_conn(c, |cn| cn.listener).unwrap_or(false);
    if !listener {
        let start = std::time::Instant::now();
        while !with_conn(c, |cn| cn.acked.load(Ordering::Acquire)).unwrap_or(true) {
            if start.elapsed() > std::time::Duration::from_secs(2) { break; }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }
    let (remote, peer) = with_conn(c, |cn| (cn.remote.load(Ordering::Acquire), cn.peer)).unwrap_or((0, 0));
    if remote == 0 { return ipc::KERN_FAILURE; }
    let mut payload = Vec::new();
    payload.push(MSG_DATA);
    payload.extend_from_slice(&peer.to_le_bytes());
    write_obj(&mut payload, event);
    let (local, ldisp) = if reply_port != 0 {
        (reply_port, ipc::MACH_MSG_TYPE_MAKE_SEND_ONCE)
    } else {
        (0, 0)
    };
    // A pending reply captured from the peer is preferred when the handler replies.
    let pending = with_conn(c, |cn| cn.pending_reply.lock().unwrap_or_else(|e| e.into_inner()).take()).unwrap_or(None);
    if let Some(dest) = pending {
        let rc = send_payload(dest, ipc::MACH_MSG_TYPE_MOVE_SEND_ONCE, 0, 0, &payload);
        if std::env::var_os("OBUNTU_MAC_XPC_DEBUG").is_some() { eprintln!("xpc reply-send rc={rc:#x} dest={dest}"); }
        return rc;
    }
    let rc = send_payload(remote, ipc::MACH_MSG_TYPE_COPY_SEND, local, ldisp, &payload);
    if std::env::var_os("OBUNTU_MAC_XPC_DEBUG").is_some() { eprintln!("xpc send rc={rc:#x} remote={remote} reply={reply_port}"); }
    rc
}

extern "C" fn conn_send(c: u64, msg: u64) { let _ = send_on(c, msg, 0); }
extern "C" fn conn_send_reply(c: u64, msg: u64, queue: *mut c_void, handler: *mut u8) {
    let reply = ipc::allocate(ipc::MACH_PORT_RIGHT_RECEIVE).unwrap_or(0);
    let _ = send_on(c, msg, reply);
    let copied = blocks::copy(handler) as usize;
    let q = queue as usize;
    std::thread::spawn(move || { crate::frameworks::tsd::ensure();
        let mut buf = vec![0u8; 64 * 1024];
        let rc = ipc::mach_msg(buf.as_mut_ptr(), ipc::MACH_RCV_MSG | ipc::MACH_RCV_TIMEOUT, 0, buf.len() as u32, reply, 5000, 0);
        let obj = if rc == 0 {
            let body = payload_of(&buf);
            let rest = if body.len() > 9 { &body[9..] } else { &[] };
            let mut rd = Rd { b: rest, i: 0 };
            read_obj(&mut rd).unwrap_or(0)
        } else { 0 };
        if copied != 0 {
            let ctx = Box::into_raw(Box::new(Deliver { block: copied, obj: obj }));
            dispatch::async_raw(q as *mut c_void, deliver as usize, ctx as usize);
        }
    });
}
extern "C" fn conn_send_sync(c: u64, msg: u64) -> u64 {
    let reply = ipc::allocate(ipc::MACH_PORT_RIGHT_RECEIVE).unwrap_or(0);
    if send_on(c, msg, reply) != 0 { return 0; }
    let mut buf = vec![0u8; 64 * 1024];
    let rc = ipc::mach_msg(buf.as_mut_ptr(), ipc::MACH_RCV_MSG | ipc::MACH_RCV_TIMEOUT, 0, buf.len() as u32, reply, 5000, 0);
    if rc != 0 { return 0; }
    let body = payload_of(&buf);
    let rest = if body.len() > 9 { &body[9..] } else { &[] };
    let mut rd = Rd { b: rest, i: 0 };
    read_obj(&mut rd).unwrap_or(0)
}

extern "C" fn xpc_main(handler: *mut u8) {
    let name = std::env::var("XPC_SERVICE_NAME").unwrap_or_default();
    let c = conn_create_mach(CString_ptr(&name), std::ptr::null_mut(), LISTENER);
    conn_set_handler(c, handler);
    conn_resume(c);
    loop { std::thread::park(); }
}
fn CString_ptr(s: &str) -> *const c_char {
    // The service name must stay alive for the process.
    let c = std::ffi::CString::new(s).unwrap_or_else(|_| std::ffi::CString::new("").unwrap());
    let p = c.into_raw();
    p as *const c_char
}

extern "C" fn pipe_create(port: u32) -> u64 {
    let c = new_conn("pipe", false);
    with_conn(c, |cn| cn.remote.store(port, Ordering::Release));
    c
}
extern "C" fn pipe_routine(pipe: u64, msg: u64, reply: *mut u64) -> i32 {
    let obj = conn_send_sync(pipe, msg);
    if obj == 0 { return 1; }
    if !reply.is_null() { unsafe { *reply = obj }; }
    0
}

/// Helpers Foundation uses for NSXPCConnection. The class layer does not touch Mach itself.
pub fn ns_connect(name: &str, listener: bool) -> u64 {
    conn_create_mach(CString_ptr(name), std::ptr::null_mut(), if listener { LISTENER } else { 0 })
}
pub fn ns_resume(c: u64) { conn_resume(c); }
pub fn ns_cancel(c: u64) { conn_cancel(c); }
pub fn ns_set_handler(c: u64, block: *mut u8) { conn_set_handler(c, block); }
pub fn ns_send(c: u64, msg: u64) { conn_send(c, msg); }
pub fn ns_send_sync(c: u64, msg: u64) -> u64 { conn_send_sync(c, msg) }

pub fn resolve(name: &str) -> Option<u64> {
    Some(match name {
        "_xpc_retain" => fp(xpc_retain as *const ()),
        "_xpc_release" => fp(xpc_release as *const ()),
        "_xpc_get_type" => fp(xpc_get_type as *const ()),
        "_xpc_type_get_name" => fp(xpc_type_get_name as *const ()),
        "_xpc_dictionary_create" => fp(dict_create as *const ()),
        "_xpc_dictionary_set_value" => fp(dict_set as *const ()),
        "_xpc_dictionary_get_value" => fp(dict_get as *const ()),
        "_xpc_dictionary_set_string" => fp(dict_set_string as *const ()),
        "_xpc_dictionary_get_string" => fp(dict_get_string as *const ()),
        "_xpc_dictionary_set_int64" => fp(dict_set_i64 as *const ()),
        "_xpc_dictionary_get_int64" => fp(dict_get_i64 as *const ()),
        "_xpc_dictionary_set_uint64" => fp(dict_set_u64 as *const ()),
        "_xpc_dictionary_get_uint64" => fp(dict_get_u64 as *const ()),
        "_xpc_dictionary_set_bool" => fp(dict_set_bool as *const ()),
        "_xpc_dictionary_get_bool" => fp(dict_get_bool as *const ()),
        "_xpc_dictionary_set_data" => fp(dict_set_data as *const ()),
        "_xpc_dictionary_get_data" => fp(dict_get_data as *const ()),
        "_xpc_dictionary_set_fd" => fp(dict_set_fd as *const ()),
        "_xpc_dictionary_dup_fd" => fp(dict_dup_fd as *const ()),
        "_xpc_dictionary_set_uuid" => fp(dict_set_uuid as *const ()),
        "_xpc_dictionary_get_uuid" => fp(dict_get_uuid as *const ()),
        "_xpc_array_create" => fp(array_create as *const ()),
        "_xpc_array_append_value" => fp(array_append as *const ()),
        "_xpc_array_set_value" => fp(array_set as *const ()),
        "_xpc_array_get_count" => fp(array_count as *const ()),
        "_xpc_array_get_value" => fp(array_get as *const ()),
        "_xpc_array_get_string" => fp(array_get_string as *const ()),
        "_xpc_array_set_string" => fp(array_set_string as *const ()),
        "_xpc_array_get_int64" => fp(array_get_i64 as *const ()),
        "_xpc_string_create" => fp(string_create as *const ()),
        "_xpc_string_get_string_ptr" => fp(string_get as *const ()),
        "_xpc_int64_create" => fp(i64_create as *const ()),
        "_xpc_int64_get_value" => fp(i64_get as *const ()),
        "_xpc_uint64_create" => fp(u64_create as *const ()),
        "_xpc_uint64_get_value" => fp(u64_get as *const ()),
        "_xpc_bool_create" => fp(bool_create as *const ()),
        "_xpc_bool_get_value" => fp(bool_get as *const ()),
        "_xpc_data_create" => fp(data_create as *const ()),
        "_xpc_data_get_bytes_ptr" => fp(data_bytes as *const ()),
        "_xpc_data_get_length" => fp(data_len as *const ()),
        "_xpc_fd_create" => fp(fd_create as *const ()),
        "_xpc_fd_dup" => fp(fd_dup as *const ()),
        "_xpc_uuid_create" => fp(uuid_create as *const ()),
        "_xpc_uuid_get_bytes" => fp(uuid_get as *const ()),
        "_xpc_date_create" => fp(date_create as *const ()),
        "_xpc_date_create_from_current" => fp(date_create_from_current as *const ()),
        "_xpc_endpoint_create" => fp(endpoint_create as *const ()),
        "_xpc_connection_create" => fp(conn_create as *const ()),
        "_xpc_connection_create_mach_service" => fp(conn_create_mach as *const ()),
        "_xpc_connection_create_from_endpoint" => fp(conn_create_endpoint as *const ()),
        "_xpc_connection_set_event_handler" => fp(conn_set_handler as *const ()),
        "_xpc_connection_set_target_queue" => fp(conn_set_queue as *const ()),
        "_xpc_connection_resume" => fp(conn_resume as *const ()),
        "_xpc_connection_suspend" => fp(conn_suspend as *const ()),
        "_xpc_connection_cancel" => fp(conn_cancel as *const ()),
        "_xpc_connection_send_message" => fp(conn_send as *const ()),
        "_xpc_connection_send_message_with_reply" => fp(conn_send_reply as *const ()),
        "_xpc_connection_send_message_with_reply_sync" => fp(conn_send_sync as *const ()),
        "_xpc_connection_get_name" => fp(conn_get_name as *const ()),
        "_xpc_main" => fp(xpc_main as *const ()),
        "_xpc_pipe_create_from_port" => fp(pipe_create as *const ()),
        "_xpc_pipe_routine" => fp(pipe_routine as *const ()),
        "__xpc_type_null" => &TYPE_NULL as *const u64 as u64,
        "__xpc_type_bool" => &TYPE_BOOL as *const u64 as u64,
        "__xpc_type_int64" => &TYPE_INT64 as *const u64 as u64,
        "__xpc_type_uint64" => &TYPE_UINT64 as *const u64 as u64,
        "__xpc_type_string" => &TYPE_STRING as *const u64 as u64,
        "__xpc_type_data" => &TYPE_DATA as *const u64 as u64,
        "__xpc_type_array" => &TYPE_ARRAY as *const u64 as u64,
        "__xpc_type_dictionary" => &TYPE_DICT as *const u64 as u64,
        "__xpc_type_fd" => &TYPE_FD as *const u64 as u64,
        "__xpc_type_uuid" => &TYPE_UUID as *const u64 as u64,
        "__xpc_type_endpoint" => &TYPE_ENDPOINT as *const u64 as u64,
        "__xpc_type_date" => &TYPE_DATE as *const u64 as u64,
        "__xpc_type_error" => &TYPE_ERROR as *const u64 as u64,
        "__xpc_type_connection" => &TYPE_CONNECTION as *const u64 as u64,
        "__xpc_type_shmem" => &TYPE_SHMEM as *const u64 as u64,
        "__xpc_bool_true" => &BOOL_TRUE as *const u64 as u64,
        "__xpc_bool_false" => &BOOL_FALSE as *const u64 as u64,
        "__xpc_error_connection_interrupted" => &ERR_INTERRUPTED as *const u64 as u64,
        "__xpc_error_connection_invalid" => &ERR_INVALID as *const u64 as u64,
        "__xpc_error_termination_imminent" => &ERR_TERMINATION as *const u64 as u64,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[repr(C)]
    struct Block {
        isa: u64,
        flags: i32,
        reserved: i32,
        invoke: u64,
        desc: u64,
    }
    #[repr(C)]
    struct Desc { reserved: u64, size: u64 }

    fn make_block(f: usize) -> Block {
        Block { isa: &super::super::blocks::NS_GLOBAL as *const u8 as u64, flags: 1 << 28, reserved: 0, invoke: f as u64, desc: 0 }
    }

    #[test]
    fn cross_process_xpc() {
        if std::env::var("OBUNTU_MAC_XPC_ROLE").ok().as_deref() == Some("child") {
            if std::panic::catch_unwind(child).is_err() { std::process::exit(2); }
            std::process::exit(0);
        }
        parent();
    }

    fn child() {
        let name = std::env::var("OBUNTU_MAC_XPC_NAME").unwrap();
        let c = conn_create_mach(super::CString_ptr(&name), std::ptr::null_mut(), LISTENER);
        // Handler receives the new peer connection.
        extern "C" fn on_listener(block: *mut u8, event: u64) {
            let _ = block;
            extern "C" fn on_peer(block: *mut u8, event: u64) {
                let _ = block;
                let conn = super::peers().iter().find(|(_, p)| **p != 0).map(|(_, p)| *p).unwrap_or(0);
                // The peer connection is the receiver of this handler; recover it from the
                // most recently created non-listener connection that has this event queued.
                let _ = conn;
                let text = super::dict_get_string(event, c"op".as_ptr());
                let s = if text.is_null() { String::new() } else { unsafe { CStr::from_ptr(text) }.to_string_lossy().into_owned() };
                if s == "ping" {
                    let reply = super::dict_create(std::ptr::null(), std::ptr::null(), 0);
                    super::dict_set_string(reply, c"op".as_ptr(), c"pong".as_ptr());
                    // Send on every live peer; the one with a pending reply delivers it.
                    let peers = super::peers().clone();
                    for (_, p) in peers {
                        if super::with_conn(p, |c| !c.listener && c.pending_reply.lock().unwrap().is_some()).unwrap_or(false) {
                            super::conn_send(p, reply);
                        }
                    }
                    super::release_p(reply);
                }
            }
            let b = Box::leak(Box::new(make_block(on_peer as usize)));
            super::conn_set_handler(event, b as *mut Block as *mut u8);
            super::conn_resume(event);
        }
        let b = Box::leak(Box::new(make_block(on_listener as usize)));
        conn_set_handler(c, b as *mut Block as *mut u8);
        conn_resume(c);
        // Stay alive long enough for the parent's sync receive, then exit.
        // The parent also kills us once it has the reply.
        std::thread::sleep(std::time::Duration::from_secs(8));
    }

    fn parent() {
        let _ = ipc::bootstrap_port();
        let name = format!("obuntu.mac.xpc.{}", std::process::id());
        let exe = std::env::current_exe().unwrap();
        let mut child = std::process::Command::new(exe)
            .args(["--exact", "frameworks::xpc::tests::cross_process_xpc", "--nocapture"])
            .env("OBUNTU_MAC_XPC_ROLE", "child")
            .env("OBUNTU_MAC_XPC_NAME", &name)
            .spawn()
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(200));
        let c = conn_create_mach(super::CString_ptr(&name), std::ptr::null_mut(), 0);
        conn_resume(c);
        let msg = dict_create(std::ptr::null(), std::ptr::null(), 0);
        dict_set_string(msg, c"op".as_ptr(), c"ping".as_ptr());
        let mut reply = 0u64;
        for _ in 0..4 {
            reply = conn_send_sync(c, msg);
            if reply != 0 { break; }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let text = dict_get_string(reply, c"op".as_ptr());
        let s = if text.is_null() { String::new() } else { unsafe { CStr::from_ptr(text) }.to_string_lossy().into_owned() };
        let _ = child.kill();
        let _ = child.wait();
        assert_eq!(s, "pong", "xpc reply was {s:?} obj {reply}");
    }
}
