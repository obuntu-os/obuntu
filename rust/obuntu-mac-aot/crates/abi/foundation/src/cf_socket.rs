//! `CFSocket`: a socket whose news a run loop brings, over `CFFileDescriptor`.

use crate::support::*;
use crate::toll_free::Ref;
use obuntu_abi_darwin::{cf_fd, guest_call};
use std::collections::HashMap;
use std::ffi::{c_int, c_void};
use std::sync::Mutex;

pub const TYPE: usize = 240;
const CLASS: &str = "__NSCFSocket";

const READ: usize = 1;
const ACCEPT: usize = 2;
const DATA: usize = 3;
/// Which of the three above; the others are a bit each.
const READING: usize = 3;
const CONNECT: usize = 4;
const WRITE: usize = 8;

const AGAIN_READING: usize = READ | ACCEPT;
const AGAIN_WRITING: usize = WRITE;
const LEAVE_ERRORS: usize = 64;
const CLOSE_ON_INVALIDATE: usize = 128;

const CAN_READ: usize = 1;
const CAN_WRITE: usize = 2;

/// What `CFSocketError` says.
const DONE: isize = 0;
const FAILED: isize = -1;
const TIMEOUT: isize = -2;

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Context {
    version: isize,
    info: usize,
    retain: usize,
    release: usize,
    describe: usize,
}

#[derive(Default)]
struct Socket {
    fd: c_int,
    watch: usize,
    wants: usize,
    flags: usize,
    call: usize,
    context: Context,
    connecting: bool,
    gone: bool,
}

mod sys {
    use super::*;
    use obuntu_abi_darwin as darwin;
    pub use darwin::socket::{darwin_accept as accept, darwin_bind as bind, darwin_connect as connect, darwin_getpeername as getpeername, darwin_getsockname as getsockname, darwin_getsockopt as getsockopt, darwin_socket as socket};
    #[allow(clashing_extern_declarations)]
    extern "C" {
        pub fn listen(fd: c_int, n: c_int) -> c_int;
        pub fn recv(fd: c_int, to: *mut c_void, len: usize, flags: c_int) -> isize;
        pub fn send(fd: c_int, from: *const c_void, len: usize, flags: c_int) -> isize;
        pub fn fcntl(fd: c_int, what: c_int, value: c_int) -> c_int;
        pub fn poll(p: *mut [c_int; 2], n: usize, wait: c_int) -> c_int;
    }
}

/// Every socket there is, by its number: asking for one twice gives the same.
static KNOWN: Mutex<Vec<(c_int, usize)>> = Mutex::new(Vec::new());
fn known() -> std::sync::MutexGuard<'static, Vec<(c_int, usize)>> {
    KNOWN.lock().unwrap_or_else(|e| e.into_inner())
}

fn make_socket(fd: c_int, wants: usize, call: usize, context: *const Context) -> Id {
    if fd < 0 {
        return NIL;
    }
    if let Some(s) = known().iter().find(|k| k.0 == fd) {
        return objc_retain(s.1 as Id);
    }
    // SAFETY: the caller's structure.
    let mut context = if context.is_null() { Context::default() } else { unsafe { *context } };
    if context.retain != 0 && context.info != 0 {
        context.info = guest_call::call_c(context.retain, &[context.info as u64]) as usize;
    }
    let s = objc_retain(make(class(CLASS), Socket {
        fd,
        wants,
        call,
        context,
        flags: AGAIN_READING | if wants & READING == DATA { DATA } else { 0 } | CLOSE_ON_INVALIDATE,
        connecting: wants & CONNECT != 0,
        ..Default::default()
    }));
    let at = cf_fd::CfFileDescriptorContext { info: s, ..Default::default() };
    let watch = cf_fd::cf_file_descriptor_create(std::ptr::null(), fd, false, Some(news), &at);
    with::<Socket, _>(s, |s| s.watch = watch as usize);
    known().push((fd, s as usize));
    look(s, true, true);
    s
}

/// Has the run loop look for what is wanted.
fn look(s: Id, reading: bool, writing: bool) {
    let (watch, what) = with::<Socket, _>(s, |s| {
        let mut what = 0;
        if reading && s.wants & READING != 0 {
            what |= CAN_READ;
        }
        if writing && (s.wants & WRITE != 0 || s.wants & CONNECT != 0 && s.connecting) {
            what |= CAN_WRITE;
        }
        (if s.gone { 0 } else { s.watch }, what)
    });
    if watch != 0 && what != 0 {
        cf_fd::cf_file_descriptor_enable_callbacks(watch as *mut c_void, what);
    }
}

fn tell(s: Id, what: usize, address: Id, data: Ref) {
    let (call, info) = with::<Socket, _>(s, |s| (s.call, s.context.info));
    if call != 0 {
        guest_call::call_c(call, &[s as u64, what as u64, address as u64, data as u64, info as u64]);
    }
}

fn error_of(fd: c_int, clear: bool) -> i32 {
    const SOL_SOCKET: c_int = 0xffff;
    const SO_ERROR: c_int = 0x1007;
    let (mut e, mut len) = (0i32, 4u32);
    if clear {
        // SAFETY: fills in `e`.
        sys::getsockopt(fd, SOL_SOCKET, SO_ERROR, (&raw mut e).cast(), &mut len);
    }
    e
}

/// Room for an address of any kind.
fn address(f: impl FnOnce(*mut u8, *mut u32) -> c_int) -> Id {
    let (mut b, mut len) = ([0u8; 128], 128u32);
    if f(b.as_mut_ptr(), &mut len) < 0 { NIL } else { crate::values::nsdata_from_bytes(&b[..len.min(128) as usize]) }
}

extern "C" fn news(_: *mut c_void, what: usize, s: *mut c_void) {
    let s = objc_retain(s as Id);
    let (fd, wants, flags, connecting, gone) = with::<Socket, _>(s, |s| (s.fd, s.wants, s.flags, s.connecting, s.gone));
    if !gone && what & CAN_READ != 0 {
        match wants & READING {
            READ => tell(s, READ, NIL, std::ptr::null()),
            ACCEPT => {
                let mut new = -1;
                let from = objc_autorelease(address(|a, n| {
                    new = sys::accept(fd, a, n);
                    new
                }));
                if new >= 0 {
                    tell(s, ACCEPT, from, (&raw const new).cast());
                }
            }
            _ => {
                let mut b = vec![0u8; 65536];
                // SAFETY: as much as there is room for.
                let n = unsafe { sys::recv(fd, b.as_mut_ptr().cast(), b.len(), 0x40) }.max(0) as usize;
                let from = objc_autorelease(address(|a, n| sys::getpeername(fd, a, n)));
                let data = objc_autorelease(crate::values::nsdata_from_bytes(&b[..n]));
                tell(s, DATA, from, data as Ref);
            }
        }
    }
    let mut write_again = false;
    if !gone && what & CAN_WRITE != 0 {
        if connecting && wants & CONNECT != 0 {
            with::<Socket, _>(s, |s| s.connecting = false);
            let e = error_of(fd, flags & LEAVE_ERRORS == 0);
            tell(s, CONNECT, NIL, if e == 0 { std::ptr::null() } else { (&raw const e).cast() });
            write_again = wants & WRITE != 0;
        } else {
            tell(s, WRITE, NIL, std::ptr::null());
            write_again = flags & AGAIN_WRITING != 0;
        }
    }
    look(s, what & CAN_READ != 0 && flags & READING != 0, write_again);
    obuntu_abi_objc::dispatch::objc_release(s);
}

extern "C" fn create(_: Ref, family: i32, kind: i32, protocol: i32, wants: usize, call: usize, context: *const Context) -> Id {
    const INTERNET: i32 = 2;
    const STREAM: i32 = 1;
    let family = if family <= 0 { INTERNET } else { family };
    let kind = if kind <= 0 { STREAM } else { kind };
    make_socket(sys::socket(family, kind, protocol.max(0)), wants, call, context)
}
extern "C" fn create_native(_: Ref, fd: c_int, wants: usize, call: usize, context: *const Context) -> Id {
    make_socket(fd, wants, call, context)
}
extern "C" fn native(s: Id) -> c_int {
    with::<Socket, _>(s, |s| if s.gone { -1 } else { s.fd })
}
extern "C" fn valid(s: Id) -> bool {
    with::<Socket, _>(s, |s| !s.gone)
}
extern "C" fn get_flags(s: Id) -> usize {
    with::<Socket, _>(s, |s| s.flags)
}
extern "C" fn set_flags(s: Id, flags: usize) {
    with::<Socket, _>(s, |s| s.flags = flags);
}
extern "C" fn get_context(s: Id, out: *mut Context) {
    let c = with::<Socket, _>(s, |s| s.context);
    // SAFETY: the caller's structure.
    unsafe { *out = c };
}
extern "C" fn enable(s: Id, what: usize) {
    with::<Socket, _>(s, |s| s.wants |= what & (CONNECT | WRITE) | if s.wants & READING == 0 { what & READING } else { 0 });
    look(s, what & READING != 0, what & (CONNECT | WRITE) != 0);
}
extern "C" fn disable(s: Id, what: usize) {
    let watch = with::<Socket, _>(s, |s| s.watch);
    let stop = if what & READING != 0 { CAN_READ } else { 0 } | if what & (CONNECT | WRITE) != 0 { CAN_WRITE } else { 0 };
    cf_fd::cf_file_descriptor_disable_callbacks(watch as *mut c_void, stop);
}
extern "C" fn source(_: Ref, s: Id, order: isize) -> *mut c_void {
    let (watch, gone) = with::<Socket, _>(s, |s| (s.watch, s.gone));
    if gone { std::ptr::null_mut() } else { cf_fd::cf_file_descriptor_create_run_loop_source(std::ptr::null(), watch as *mut c_void, order) }
}
extern "C" fn invalidate(s: Id) {
    let Some((fd, watch, flags, context)) = with::<Socket, _>(s, |s| {
        (!std::mem::replace(&mut s.gone, true)).then_some((s.fd, s.watch, s.flags, s.context))
    }) else {
        return;
    };
    known().retain(|k| k.0 != fd);
    cf_fd::cf_file_descriptor_invalidate(watch as *mut c_void);
    if flags & CLOSE_ON_INVALIDATE != 0 {
        obuntu_abi_darwin::posix::darwin_close(fd);
    }
    if context.release != 0 && context.info != 0 {
        guest_call::call_c(context.release, &[context.info as u64]);
    }
}
fn bytes(d: Ref) -> Vec<u8> {
    crate::values::nsdata_to_vec(d as Id).unwrap_or_default()
}
extern "C" fn set_address(s: Id, a: Ref) -> isize {
    const WAITING: c_int = 256;
    let (fd, a) = (native(s), bytes(a));
    // SAFETY: a socket of ours.
    if sys::bind(fd, a.as_ptr().cast(), a.len() as u32) != 0 || unsafe { sys::listen(fd, WAITING) } != 0 { FAILED } else { DONE }
}
extern "C" fn connect_to(s: Id, a: Ref, wait: f64) -> isize {
    const F_GETFL: c_int = 3;
    const F_SETFL: c_int = 4;
    const NONBLOCK: c_int = 0o4000;
    let (fd, a) = (native(s), bytes(a));
    // Without waiting for it, or for as long as was said.
    // SAFETY: a socket of ours.
    let before = unsafe { sys::fcntl(fd, F_GETFL, 0) };
    unsafe { sys::fcntl(fd, F_SETFL, before | NONBLOCK) };
    let started = sys::connect(fd, a.as_ptr().cast(), a.len() as u32) == 0;
    const EINPROGRESS: c_int = 36;
    // SAFETY: this thread's error number.
    let under_way = started || unsafe { *obuntu_abi_darwin::error_number() } == EINPROGRESS;
    if wait < 0.0 {
        with::<Socket, _>(s, |s| s.connecting = true);
        look(s, false, true);
        return if under_way { DONE } else { FAILED };
    }
    const POLLOUT: c_int = 4;
    // SAFETY: as above.
    let ready = started || under_way && unsafe { sys::poll(&mut [fd, POLLOUT], 1, (wait * 1000.0).min(2e9) as c_int) } == 1;
    unsafe { sys::fcntl(fd, F_SETFL, before) };
    with::<Socket, _>(s, |s| s.connecting = false);
    match () {
        _ if !under_way => FAILED,
        _ if !ready => TIMEOUT,
        _ if error_of(fd, true) != 0 => FAILED,
        _ => DONE,
    }
}
extern "C" fn send_data(s: Id, _to: Ref, data: Ref, _wait: f64) -> isize {
    let (fd, d) = (native(s), bytes(data));
    const NO_SIGNAL: c_int = 0x4000;
    // SAFETY: a socket of ours.
    if unsafe { sys::send(fd, d.as_ptr().cast(), d.len(), NO_SIGNAL) } < 0 { FAILED } else { DONE }
}
extern "C" fn own_address(s: Id) -> Id {
    address(|a, n| sys::getsockname(native(s), a, n))
}
extern "C" fn peer_address(s: Id) -> Id {
    address(|a, n| sys::getpeername(native(s), a, n))
}
extern "C" fn type_id() -> usize {
    TYPE
}

pub fn init() {
    define::<Socket>(CLASS, "NSObject");
    crate::toll_free::add_type(CLASS, TYPE);
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    let all: [(&'static str, P); 17] = [
        ("_CFSocketCreate", create as P),
        ("_CFSocketCreateWithNative", create_native as P),
        ("_CFSocketGetNative", native as P),
        ("_CFSocketIsValid", valid as P),
        ("_CFSocketGetSocketFlags", get_flags as P),
        ("_CFSocketSetSocketFlags", set_flags as P),
        ("_CFSocketGetContext", get_context as P),
        ("_CFSocketEnableCallBacks", enable as P),
        ("_CFSocketDisableCallBacks", disable as P),
        ("_CFSocketCreateRunLoopSource", source as P),
        ("_CFSocketInvalidate", invalidate as P),
        ("_CFSocketSetAddress", set_address as P),
        ("_CFSocketConnectToAddress", connect_to as P),
        ("_CFSocketSendData", send_data as P),
        ("_CFSocketCopyAddress", own_address as P),
        ("_CFSocketCopyPeerAddress", peer_address as P),
        ("_CFSocketGetTypeID", type_id as P),
    ];
    syms.extend(all.map(|(n, f)| (n, f as usize)));
}
