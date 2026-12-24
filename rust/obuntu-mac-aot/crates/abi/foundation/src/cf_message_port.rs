//! `CFMessagePort`: messages between programs, by name, with an answer to each.
//!
//! A port here is a socket that has its name among those of this user's Mac apps.

use crate::support::*;
use obuntu_abi_darwin::{guest_call::call_c, queues, runloop, sysctl};
use std::collections::{HashMap, VecDeque};
use std::ffi::{c_int, c_void};
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::linux::net::SocketAddrExt;
use std::os::unix::net::{SocketAddr, UnixListener, UnixStream};
use std::sync::{mpsc, Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

const NAME: &str = "OBCFMessagePort";
const TYPE: usize = 343;
const DONE: i32 = 0;
const SEND_TIMEOUT: i32 = -1;
const RECEIVE_TIMEOUT: i32 = -2;
const INVALID: i32 = -3;
const TROUBLE: i32 = -4;
const BECAME_INVALID: i32 = -5;
/// More than any app sends at once; what says it is longer is no message.
const MOST: u64 = 1 << 30;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Context {
    version: isize,
    info: usize,
    retain: usize,
    release: usize,
    describe: usize,
}
struct Message {
    id: i32,
    data: Option<Vec<u8>>,
    answer: Option<UnixStream>,
}
#[derive(Default)]
struct Shared {
    waiting: VecDeque<Message>,
    source: usize,
    queue: usize,
    /// The one that listens, for ending it.
    ears: Option<UnixListener>,
    port: usize,
}
#[derive(Default)]
struct Port {
    name: String,
    remote: bool,
    gone: bool,
    call: usize,
    context: Context,
    when_gone: usize,
    shared: Arc<Mutex<Shared>>,
    /// To the other program.
    line: Arc<Mutex<Option<UnixStream>>>,
}
impl Drop for Port {
    fn drop(&mut self) {
        ports().remove(&key(&self.shared));
        hang_up(&self.shared);
        if self.context.release != 0 && self.context.info != 0 {
            call_c(self.context.release, &[self.context.info as u64]);
        }
    }
}
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}
fn key(s: &Arc<Mutex<Shared>>) -> usize {
    Arc::as_ptr(s) as usize
}
/// The ports of this program, by what they share with what listens.
fn ports() -> MutexGuard<'static, HashMap<usize, Weak>> {
    static P: OnceLock<Mutex<HashMap<usize, Weak>>> = OnceLock::new();
    lock(P.get_or_init(Default::default))
}
fn hang_up(s: &Arc<Mutex<Shared>>) {
    extern "C" {
        fn shutdown(fd: c_int, how: c_int) -> c_int;
    }
    let mut s = lock(s);
    if let Some(e) = s.ears.take() {
        const BOTH: c_int = 2;
        unsafe { shutdown(e.as_raw_fd(), BOTH) };
    }
    // Nobody answers these any more.
    s.waiting.clear();
}

/// Where a name is, among those of this user and of this set of apps.
fn address(name: &str) -> Option<SocketAddr> {
    let set = std::env::var("OBUNTU_MAC_IPC_RUNTIME_DIR").or_else(|_| std::env::var("XDG_RUNTIME_DIR")).unwrap_or_default();
    let hash = |s: &str| s.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3));
    // Names of any length fit, by two numbers and as much as there is room for.
    let start: String = name.chars().filter(char::is_ascii).take(40).collect();
    SocketAddr::from_abstract_name(format!("obuntu-mac-port/{:x}/{:x}{:x}/{start}", hash(&set), hash(name), hash(&format!("{name}\n")))).ok()
}
/// Whether who is at the other end is this user.
fn is_ours(s: &UnixStream) -> bool {
    extern "C" {
        fn getsockopt(fd: c_int, level: c_int, what: c_int, out: *mut c_void, n: *mut u32) -> c_int;
        fn getuid() -> u32;
    }
    const SOCKET: c_int = 1;
    const PEER: c_int = 17;
    let (mut who, mut n) = ([0u32; 3], 12u32);
    unsafe { getsockopt(s.as_raw_fd(), SOCKET, PEER, who.as_mut_ptr().cast(), &mut n) == 0 && who[1] == getuid() }
}
fn put(s: &mut UnixStream, head: &[u8], data: Option<&[u8]>) -> std::io::Result<()> {
    let n = data.map_or(u64::MAX, |d| d.len() as u64);
    s.write_all(&[head, &n.to_le_bytes(), data.unwrap_or_default()].concat())
}
fn take(s: &mut UnixStream) -> Option<Option<Vec<u8>>> {
    let mut n = [0u8; 8];
    s.read_exact(&mut n).ok()?;
    match u64::from_le_bytes(n) {
        u64::MAX => Some(None),
        n if n > MOST => None,
        n => {
            let mut b = Vec::new();
            (s.take(n).read_to_end(&mut b).ok()? as u64 == n).then_some(Some(b))
        }
    }
}

// ---------------------------------------------------------------- Hearing

fn listen(shared: &Arc<Mutex<Shared>>, name: &str) -> bool {
    let Some(ears) = address(name).and_then(|a| UnixListener::bind_addr(&a).ok()) else { return false };
    let Ok(own) = ears.try_clone() else { return false };
    lock(shared).ears = Some(own);
    let shared = Arc::downgrade(shared);
    let _ = obuntu_abi_darwin::gs_tls::spawn_named("message port", move || {
        while let Ok((s, _)) = ears.accept() {
            if shared.strong_count() == 0 {
                break;
            }
            if is_ours(&s) {
                let shared = shared.clone();
                // One for each that sends, so what it sends stays in order.
                let _ = obuntu_abi_darwin::gs_tls::spawn_named("message port", move || hear(s, &shared));
            }
        }
    });
    true
}
fn hear(mut s: UnixStream, shared: &std::sync::Weak<Mutex<Shared>>) {
    let mut head = [0u8; 5];
    while s.read_exact(&mut head).is_ok() {
        let id = i32::from_le_bytes([head[0], head[1], head[2], head[3]]);
        let Some(data) = take(&mut s) else { break };
        let answer = if head[4] != 0 { s.try_clone().ok() } else { None };
        let Some(shared) = shared.upgrade() else { break };
        let (source, queue) = {
            let mut l = lock(&shared);
            if l.ears.is_none() {
                break;
            }
            l.waiting.push_back(Message { id, data, answer });
            // Held, as the port may be let go of meanwhile.
            (if l.source == 0 { 0 } else { sysctl::cf_retain(l.source as *mut c_void) as usize }, l.queue)
        };
        if queue != 0 {
            on_queue(queue, key(&shared));
        }
        if source != 0 {
            runloop::cf_runloop_source_signal(source as *mut c_void);
            sysctl::cf_release(source as *mut c_void);
        }
    }
}
fn on_queue(queue: usize, k: usize) {
    queues::dispatch_async_f(queue as *mut c_void, k as *mut c_void, perform);
}
/// Has the app hear all that came.
extern "C" fn perform(k: *mut c_void) {
    let Some(port) = ports().get(&(k as usize)).map(Weak::held).filter(|p| !p.get().is_null()) else { return };
    pooled(|| loop {
        let (shared, call, info, gone) = with::<Port, _>(port.get(), |p| (p.shared.clone(), p.call, p.context.info, p.gone));
        let next = lock(&shared).waiting.pop_front();
        let Some(m) = next.filter(|_| !gone) else { break };
        let data = m.data.map_or(NIL, |d| data(&d));
        let answer = if call == 0 { NIL } else { call_c(call, &[port.get() as u64, m.id as u32 as u64, data as u64, info as u64]) as Id };
        if let Some(mut s) = m.answer {
            let b = (!answer.is_null()).then(|| bytes(answer));
            let _ = put(&mut s, &[], b.as_deref());
        }
        // It is ours from here on.
        if !answer.is_null() {
            sysctl::cf_release(answer as *mut c_void);
        }
    });
}
fn data(b: &[u8]) -> Id {
    send(class("NSData"), "dataWithBytes:length:", &[b.as_ptr() as usize, b.len()])
}
fn bytes(d: Id) -> Vec<u8> {
    let (at, n) = (send(d, "bytes", &[]) as *const u8, send(d, "length", &[]) as usize);
    if at.is_null() { Vec::new() } else { unsafe { std::slice::from_raw_parts(at, n) }.to_vec() }
}

// ---------------------------------------------------------------- What apps call

fn is_port(p: Id) -> bool {
    is_a(p, NAME)
}
fn read<R>(p: Id, f: impl FnOnce(&mut Port) -> R) -> Option<R> {
    is_port(p).then(|| with::<Port, _>(p, f))
}
extern "C" fn create_local(_alloc: Id, name: Id, call: usize, context: *const Context, no_info: *mut bool) -> Id {
    let had = |yes| {
        if !no_info.is_null() {
            unsafe { *no_info = yes };
        }
    };
    had(false);
    let name = string(name).unwrap_or_default();
    if !name.is_empty() {
        // One of this program's own is that one again.
        let all: Vec<Held> = ports().values().map(Weak::held).collect();
        if let Some(p) = all.iter().find(|p| !p.get().is_null() && with::<Port, _>(p.get(), |p| p.name == name && !p.gone)) {
            had(true);
            return objc_retain(p.get());
        }
    }
    let shared = Arc::new(Mutex::new(Shared::default()));
    if !name.is_empty() && !listen(&shared, &name) {
        return NIL;
    }
    let mut context = unsafe { context.as_ref() }.copied().unwrap_or_default();
    if context.retain != 0 && context.info != 0 {
        context.info = call_c(context.retain, &[context.info as u64]) as usize;
    }
    let k = key(&shared);
    let mut own = Port::default();
    (own.name, own.call, own.context, own.shared) = (name, call, context, shared.clone());
    let p = objc_retain(make(class(NAME), own));
    lock(&shared).port = p as usize;
    ports().insert(k, Weak::new(p));
    p
}
extern "C" fn create_remote(_alloc: Id, name: Id) -> Id {
    let name = string(name).unwrap_or_default();
    let line = address(&name).filter(|_| !name.is_empty()).and_then(|a| UnixStream::connect_addr(&a).ok()).filter(is_ours);
    match line {
        Some(l) => {
            let mut own = Port::default();
            (own.name, own.remote, own.line) = (name, true, Arc::new(Mutex::new(Some(l))));
            objc_retain(make(class(NAME), own))
        }
        None => NIL,
    }
}
extern "C" fn invalidate(p: Id) {
    let Some(false) = read(p, |p| std::mem::replace(&mut p.gone, true)) else { return };
    let own = Held::new(p);
    let (shared, f, info, line, remote) = with::<Port, _>(p, |p| (p.shared.clone(), p.when_gone, p.context.info, p.line.clone(), p.remote));
    hang_up(&shared);
    if remote {
        // Outside of the lock that one who sends has.
        if let Ok(mut l) = line.try_lock() {
            *l = None;
        }
    }
    let source = std::mem::take(&mut lock(&shared).source);
    if source != 0 {
        runloop::cf_runloop_source_invalidate(source as *mut c_void);
        sysctl::cf_release(source as *mut c_void);
    }
    if f != 0 {
        call_c(f, &[own.get() as u64, info as u64]);
    }
}
extern "C" fn source(_alloc: Id, p: Id, order: isize) -> *mut c_void {
    let Some(Some(shared)) = read(p, |p| (!p.gone && !p.remote).then(|| p.shared.clone())) else { return std::ptr::null_mut() };
    let (s, late) = {
        let mut l = lock(&shared);
        if l.source == 0 {
            let mut c = [0usize; 10];
            (c[1], c[9]) = (key(&shared), perform as *const () as usize);
            l.source = runloop::cf_runloop_source_create(std::ptr::null(), order, c.as_ptr().cast()) as usize;
        }
        (l.source, !l.waiting.is_empty())
    };
    if late {
        runloop::cf_runloop_source_signal(s as *mut c_void);
    }
    sysctl::cf_retain(s as *mut c_void)
}
extern "C" fn set_queue(p: Id, queue: *mut c_void) {
    let Some(shared) = read(p, |p| p.shared.clone()) else { return };
    let late = {
        let mut l = lock(&shared);
        l.queue = queue as usize;
        !l.waiting.is_empty()
    };
    if late && !queue.is_null() {
        on_queue(queue as usize, key(&shared));
    }
}
extern "C" fn request(p: Id, id: i32, d: Id, send_in: f64, answer_in: f64, mode: Id, out: *mut Id) -> i32 {
    if !out.is_null() {
        unsafe { *out = NIL };
    }
    let Some((line, true)) = read(p, |p| (p.line.clone(), p.remote && !p.gone)) else { return INVALID };
    let own = Held::new(p);
    let (data, wants) = ((!d.is_null()).then(|| bytes(d)), !mode.is_null());
    let (t, r) = mpsc::channel();
    let secs = |s: f64| Duration::from_secs_f64(s.clamp(0.0, 86_400.0 * 365.0));
    // The other program may be this one, which has to go on to answer.
    let started = obuntu_abi_darwin::gs_tls::spawn_named("message", move || {
        let mut l = lock(&line);
        let Some(s) = l.as_mut() else {
            let _ = t.send(Err(INVALID));
            return;
        };
        let limit = |d: Duration| Some(d.max(Duration::from_millis(1)));
        let _ = s.set_write_timeout(limit(secs(send_in)));
        let late = |e: &std::io::Error| matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut);
        let id = id.to_le_bytes();
        if let Err(e) = put(s, &[id[0], id[1], id[2], id[3], wants as u8], data.as_deref()) {
            let _ = t.send(Err(if late(&e) { SEND_TIMEOUT } else { BECAME_INVALID }));
            // Part of a message may be on it.
            *l = None;
            return;
        }
        let _ = t.send(Ok(None));
        if wants {
            let _ = s.set_read_timeout(limit(secs(answer_in)));
            let answer = take(s);
            if answer.is_none() {
                // What comes late would be taken for the next one's answer: a line of its own for that.
                *l = l.as_ref().and_then(|s| s.peer_addr().ok()).and_then(|a| UnixStream::connect_addr(&a).ok()).filter(is_ours);
            }
            let _ = t.send(answer.map(Some).ok_or(if l.is_some() { RECEIVE_TIMEOUT } else { BECAME_INVALID }));
        }
    });
    if started.is_err() {
        return TROUBLE;
    }
    let done = |r: i32| {
        if r == BECAME_INVALID {
            invalidate(own.get());
        }
        r
    };
    match r.recv() {
        Ok(Ok(_)) if !wants => return DONE,
        Ok(Ok(_)) => {}
        Ok(Err(e)) => return done(e),
        Err(_) => return TROUBLE,
    }
    let end = Instant::now() + secs(answer_in) + Duration::from_secs(1);
    loop {
        // What the app has on its run loop for this goes on.
        match r.try_recv() {
            Ok(Ok(answer)) => {
                if let (Some(Some(b)), false) = (answer, out.is_null()) {
                    unsafe { *out = objc_retain(pooled(|| Held::new(self::data(&b))).get()) };
                }
                return DONE;
            }
            Ok(Err(e)) => return done(e),
            Err(mpsc::TryRecvError::Disconnected) => return TROUBLE,
            Err(mpsc::TryRecvError::Empty) if Instant::now() > end => return RECEIVE_TIMEOUT,
            Err(_) => {}
        }
        const A_LITTLE: f64 = 0.002;
        const NOTHING_TO_DO: i32 = 1;
        if runloop::cf_runloop_run_in_mode(mode as *const c_void, A_LITTLE, true) as i32 == NOTHING_TO_DO {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}
extern "C" fn is_valid(p: Id) -> bool {
    let Some((gone, line)) = read(p, |p| (p.gone, p.remote.then(|| p.line.clone()))) else { return false };
    if gone {
        return false;
    }
    // One whose other end went has no more to say.
    let ended = line.is_some_and(|l| {
        l.try_lock().is_ok_and(|l| {
            l.as_ref().is_none_or(|s| {
                extern "C" {
                    fn recv(fd: c_int, at: *mut c_void, n: usize, flags: c_int) -> isize;
                }
                const LOOK_NOW: c_int = 2 | 0x40;
                let mut b = [0u8; 1];
                unsafe { recv(s.as_raw_fd(), b.as_mut_ptr().cast(), 1, LOOK_NOW) == 0 }
            })
        })
    });
    if ended {
        invalidate(p);
    }
    !ended
}
extern "C" fn is_remote(p: Id) -> bool {
    read(p, |p| p.remote).unwrap_or(false)
}
extern "C" fn name(p: Id) -> Id {
    read(p, |p| p.name.clone()).filter(|n| !n.is_empty()).map_or(NIL, |n| objc_autorelease(objc_retain(text(&n))))
}
extern "C" fn set_name(p: Id, n: Id) -> bool {
    let n = string(n).unwrap_or_default();
    let Some(Some(shared)) = read(p, |p| (!p.remote && !p.gone).then(|| p.shared.clone())) else { return false };
    let old = lock(&shared).ears.take();
    if !n.is_empty() && !listen(&shared, &n) {
        lock(&shared).ears = old;
        return false;
    }
    // Those that know the old name are not cut off, and nobody finds it any more.
    if let Some(old) = old {
        extern "C" {
            fn shutdown(fd: c_int, how: c_int) -> c_int;
        }
        unsafe { shutdown(old.as_raw_fd(), 2) };
    }
    with::<Port, _>(p, |p| p.name = n);
    true
}
extern "C" fn context(p: Id, out: *mut Context) {
    if let (Some(c), false) = (read(p, |p| p.context), out.is_null()) {
        unsafe { *out = c };
    }
}
extern "C" fn set_when_gone(p: Id, f: usize) {
    // It is told at once when that is so already.
    if read(p, |p| std::mem::replace(&mut p.when_gone, f) != f && p.gone) == Some(true) && f != 0 {
        let info = with::<Port, _>(p, |p| p.context.info);
        call_c(f, &[p as u64, info as u64]);
    }
}
extern "C" fn when_gone(p: Id) -> usize {
    read(p, |p| p.when_gone).unwrap_or(0)
}
extern "C" fn type_id() -> usize {
    TYPE
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    define::<Port>(NAME, "NSObject");
    crate::toll_free::add_type(NAME, TYPE);
    let functions: &[(&'static str, P)] = &[
        ("_CFMessagePortGetTypeID", type_id as P),
        ("_CFMessagePortCreateLocal", create_local as P),
        ("_CFMessagePortCreateRemote", create_remote as P),
        ("_CFMessagePortCreateRunLoopSource", source as P),
        ("_CFMessagePortSetDispatchQueue", set_queue as P),
        ("_CFMessagePortSendRequest", request as P),
        ("_CFMessagePortInvalidate", invalidate as P),
        ("_CFMessagePortIsValid", is_valid as P),
        ("_CFMessagePortIsRemote", is_remote as P),
        ("_CFMessagePortGetName", name as P),
        ("_CFMessagePortSetName", set_name as P),
        ("_CFMessagePortGetContext", context as P),
        ("_CFMessagePortSetInvalidationCallBack", set_when_gone as P),
        ("_CFMessagePortGetInvalidationCallBack", when_gone as P),
    ];
    syms.extend(functions.iter().map(|&(n, f)| (n, f as usize)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use obuntu_abi_objc::dispatch::objc_release;
    use std::sync::atomic::{AtomicI32, Ordering::SeqCst};

    static LAST: AtomicI32 = AtomicI32::new(0);
    static ENDED: AtomicI32 = AtomicI32::new(0);
    extern "C" fn heard(p: Id, id: i32, d: Id, info: usize) -> Id {
        assert!(is_port(p) && info == 9);
        LAST.fetch_add(id, SeqCst);
        if d.is_null() {
            return NIL;
        }
        let mut b = bytes(d);
        b.reverse();
        objc_retain(data(&b))
    }
    extern "C" fn ended(_p: Id, _info: usize) {
        ENDED.fetch_add(1, SeqCst);
    }
    #[test]
    fn messages_are_heard_and_answered() {
        crate::init_foundation_classes();
        let mut syms = HashMap::new();
        register(&mut syms);
        pooled(|| {
            let n = text(&format!("org.obuntu.test.{}", std::process::id()));
            let mode = text("kCFRunLoopDefaultMode");
            assert!(create_remote(NIL, n).is_null());
            let c = Context { info: 9, ..Default::default() };
            let mut again = true;
            let p = create_local(NIL, n, heard as *const () as usize, &c, &mut again);
            assert!(!p.is_null() && !again);
            assert_eq!((create_local(NIL, n, 0, &c, &mut again), again), (p, true));
            objc_release(p);
            let l = runloop::cf_runloop_get_current();
            let s = source(NIL, p, 0);
            runloop::cf_runloop_add_source(l, s, mode as *const c_void);
            let r = create_remote(NIL, n);
            assert!(is_remote(r) && is_valid(r) && string(name(r)) == string(n));
            // Longer than fits on a line at once, to this very thread.
            let long: Vec<u8> = (0..3_000_000u32).map(|i| i as u8).collect();
            let mut out = NIL;
            assert_eq!(request(r, 5, data(&long), 5.0, 5.0, mode, &mut out), DONE);
            assert!(bytes(out).iter().rev().eq(long.iter()));
            objc_release(out);
            assert_eq!((request(r, 6, NIL, 5.0, 5.0, mode, &mut out), out), (DONE, NIL));
            assert_eq!(request(r, 7, NIL, 5.0, 0.0, NIL, std::ptr::null_mut()), DONE);
            let t = Instant::now();
            while LAST.load(SeqCst) != 18 && t.elapsed() < Duration::from_secs(5) {
                runloop::cf_runloop_run_in_mode(mode as *const c_void, 0.01, true);
            }
            assert_eq!(LAST.load(SeqCst), 18);
            // One that does not answer, and the next after it that has its own answer.
            let other = text(&format!("org.obuntu.test.{}.other", std::process::id()));
            let (q, no) = (create_local(NIL, other, heard as *const () as usize, &c, &mut again), create_remote(NIL, other));
            assert_eq!(request(no, 0, data(b"a"), 1.0, 0.05, mode, &mut out), RECEIVE_TIMEOUT);
            let late = source(NIL, q, 0);
            runloop::cf_runloop_add_source(l, late, mode as *const c_void);
            assert_eq!(request(no, 0, data(b"bc"), 1.0, 5.0, mode, &mut out), DONE);
            assert_eq!(bytes(out), b"cb");
            objc_release(out);
            set_when_gone(r, ended as *const () as usize);
            invalidate(p);
            assert!(!is_valid(p) && create_remote(NIL, n).is_null());
            assert_eq!(request(r, 1, NIL, 1.0, 1.0, mode, &mut out), BECAME_INVALID);
            assert_eq!((is_valid(r), ENDED.load(SeqCst), request(r, 1, NIL, 1.0, 1.0, mode, &mut out)), (false, 1, INVALID));
            invalidate(q);
            sysctl::cf_release(late);
            sysctl::cf_release(s);
            objc_release(no);
            objc_release(q);
            objc_release(r);
            objc_release(p);
        });
    }
}
