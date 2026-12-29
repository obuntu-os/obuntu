//! `CFMessagePort`: named ports that programs of the same person send each other messages
//! through, each a socket in the folder the engine's programs share.
//!
//! A message is its number, whether an answer is wanted, and data; the answer is data or none.

use crate::cf_extra::cf_string_to_rust;
use crate::counted::{leave, own, Counted, Kind};
use crate::guest_call::call_c;
use crate::sysctl::{cf_data_create, cf_data_get_byte_ptr, cf_data_get_length, cf_release};
use std::collections::HashMap;
use std::ffi::c_void;
use std::io::{ErrorKind, Read, Write};
use std::os::fd::{AsRawFd, IntoRawFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

const SENT: i32 = 0;
const SEND_TIMEOUT: i32 = -1;
const RECEIVE_TIMEOUT: i32 = -2;
const IS_INVALID: i32 = -3;
const TRANSPORT_ERROR: i32 = -4;
const BECAME_INVALID: i32 = -5;
const TYPE_ID: usize = 0x1051;
/// No program sends more at once than macOS lets through.
const MOST: usize = 1 << 30;

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct Context {
    version: isize,
    info: usize,
    retain: usize,
    release: usize,
    describe: usize,
}

struct Port {
    uses: AtomicUsize,
    valid: AtomicBool,
    remote: bool,
    name: Mutex<Option<String>>,
    /// The name as apps were given it.
    told_name: AtomicUsize,
    listener: Option<UnixListener>,
    callout: usize,
    context: Context,
    when_invalid: AtomicUsize,
    source: AtomicUsize,
    /// Told to end when the port does.
    on_queue: Mutex<Option<Arc<AtomicBool>>>,
}
impl Counted for Port {
    const KIND: &'static Kind = &Kind { type_id: TYPE_ID, retain, release };
}
fn port<'a>(p: *const c_void) -> Option<&'a Port> {
    // SAFETY: a port the caller holds.
    unsafe { p.cast::<Port>().as_ref() }
}
fn held<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}
extern "C" fn retain(p: *mut c_void) -> *mut c_void {
    if let Some(port) = port(p) {
        port.uses.fetch_add(1, Ordering::Relaxed);
    }
    p
}
extern "C" fn release(p: *mut c_void) {
    if let Some(port) = port(p).filter(|port| port.uses.fetch_sub(1, Ordering::AcqRel) == 1) {
        invalidate(p);
        leave(p);
        let name = port.told_name.swap(0, Ordering::AcqRel);
        if name != 0 {
            cf_release(name as *mut c_void);
        }
        // SAFETY: nobody else has it.
        drop(unsafe { Box::from_raw(p.cast::<Port>()) });
    }
}

/// Every name makes one file name, and different ones different files.
fn place(name: &str) -> PathBuf {
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-');
    let short: String = name.chars().map(|c| if plain(c) { c } else { '_' }).take(24).collect();
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    name.bytes().for_each(|b| hash = (hash ^ b as u64).wrapping_mul(0x100_0000_01b3));
    crate::mach_ipc_broker::default_runtime_dir().join(format!("port-{short}-{hash:016x}"))
}
fn listen(name: &str) -> Option<UnixListener> {
    let at = place(name);
    std::fs::create_dir_all(at.parent()?).ok()?;
    let made = UnixListener::bind(&at).or_else(|e| {
        // One left by a program that is gone answers nobody.
        if e.kind() == ErrorKind::AddrInUse && UnixStream::connect(&at).is_err() {
            std::fs::remove_file(&at)?;
            UnixListener::bind(&at)
        } else {
            Err(e)
        }
    });
    let made = made.ok()?;
    made.set_nonblocking(true).ok()?;
    Some(made)
}

extern "C" fn create_local(_: *const c_void, name: *const c_void, callout: usize, context: *const Context, free_info: *mut bool) -> *mut c_void {
    // SAFETY: the caller's structure and answer, or null.
    let mut context = unsafe { context.as_ref() }.copied().unwrap_or_default();
    if let Some(f) = unsafe { free_info.as_mut() } {
        *f = false;
    }
    let name = cf_string_to_rust(name);
    let listener = match &name {
        Some(n) => match listen(n) {
            Some(l) => Some(l),
            // Taken by another program.
            None => return std::ptr::null_mut(),
        },
        None => None,
    };
    if context.retain != 0 {
        context.info = call_c(context.retain, &[context.info as u64]) as usize;
    }
    make(false, name, listener, callout, context)
}
extern "C" fn create_remote(_: *const c_void, name: *const c_void) -> *mut c_void {
    let Some(name) = cf_string_to_rust(name) else { return std::ptr::null_mut() };
    if UnixStream::connect(place(&name)).is_err() {
        return std::ptr::null_mut();
    }
    make(true, Some(name), None, 0, Context::default())
}
fn make(remote: bool, name: Option<String>, listener: Option<UnixListener>, callout: usize, context: Context) -> *mut c_void {
    own(Port {
        uses: AtomicUsize::new(1),
        valid: AtomicBool::new(true),
        remote,
        name: Mutex::new(name),
        told_name: AtomicUsize::new(0),
        listener,
        callout,
        context,
        when_invalid: AtomicUsize::new(0),
        source: AtomicUsize::new(0),
        on_queue: Mutex::new(None),
    })
}

extern "C" fn invalidate(p: *mut c_void) {
    let Some(port) = port(p) else { return };
    if !port.valid.swap(false, Ordering::AcqRel) {
        return;
    }
    if let (Some(_), Some(name)) = (&port.listener, held(&port.name).as_deref()) {
        let _ = std::fs::remove_file(place(name));
    }
    if let Some(end) = held(&port.on_queue).take() {
        end.store(true, Ordering::Release);
    }
    let source = port.source.swap(0, Ordering::AcqRel);
    if source != 0 {
        crate::runloop::cf_runloop_source_invalidate(source as *mut c_void);
        cf_release(source as *mut c_void);
    }
    let told = port.when_invalid.swap(0, Ordering::AcqRel);
    if told != 0 {
        call_c(told, &[p as u64, port.context.info as u64]);
    }
    if port.context.release != 0 {
        call_c(port.context.release, &[port.context.info as u64]);
    }
}
extern "C" fn is_valid(p: *mut c_void) -> bool {
    let Some(port) = port(p) else { return false };
    // Another program's port ends with that program.
    let gone = port.remote && held(&port.name).as_deref().is_none_or(|n| UnixStream::connect(place(n)).is_err());
    if gone {
        invalidate(p);
    }
    port.valid.load(Ordering::Acquire)
}

/// Answers whoever is waiting at a port, one message each.
fn serve(p: *mut c_void) {
    let Some(at) = port(p) else { return };
    while let Some((mut from, _)) = at.listener.as_ref().filter(|_| at.valid.load(Ordering::Acquire)).and_then(|l| l.accept().ok()) {
        let _ = from.set_read_timeout(Some(Duration::from_secs(5)));
        // One that only looks whether the port is there says nothing.
        let mut head = [0u8; 16];
        if from.read_exact(&mut head).is_err() {
            continue;
        }
        let word = |i: usize| u32::from_le_bytes(head[i..i + 4].try_into().unwrap());
        let (number, wants, size) = (word(0), word(4), u64::from_le_bytes(head[8..].try_into().unwrap()));
        let mut data = Vec::new();
        if size > MOST as u64 || (&from).take(size).read_to_end(&mut data).map_or(true, |n| n as u64 != size) {
            continue;
        }
        let given = cf_data_create(std::ptr::null(), data.as_ptr(), data.len() as isize);
        let answer = if at.callout == 0 { 0 } else { call_c(at.callout, &[p as u64, number as u64, given as u64, at.context.info as u64]) };
        cf_release(given);
        let bytes = if answer == 0 { None } else { Some(contents(answer as *const c_void)) };
        if wants & 1 != 0 {
            let _ = from.write_all(&(bytes.as_ref().map_or(u64::MAX, |b| b.len() as u64)).to_le_bytes()).and_then(|()| from.write_all(bytes.as_deref().unwrap_or_default()));
        }
        if answer != 0 {
            cf_release(answer as *mut c_void);
        }
    }
}
fn contents(data: *const c_void) -> Vec<u8> {
    let n = if data.is_null() { 0 } else { cf_data_get_length(data).max(0) as usize };
    // SAFETY: the data's own bytes.
    if n == 0 { Vec::new() } else { unsafe { std::slice::from_raw_parts(cf_data_get_byte_ptr(data), n) }.to_vec() }
}

const READABLE: usize = 1;
extern "C" fn called(watcher: *mut c_void, _: usize, p: *mut c_void) {
    retain(p);
    serve(p);
    if port(p).is_some_and(|p| p.valid.load(Ordering::Acquire)) {
        crate::cf_fd::cf_file_descriptor_enable_callbacks(watcher, READABLE);
    }
    release(p);
}
extern "C" fn create_source(_: *const c_void, p: *mut c_void, order: isize) -> *mut c_void {
    let Some(at) = port(p).filter(|p| p.valid.load(Ordering::Acquire)) else { return std::ptr::null_mut() };
    if at.source.load(Ordering::Acquire) == 0 {
        // The port ends its source before it goes itself, so the source needs no use of it.
        let Some(fd) = at.listener.as_ref().and_then(|l| l.try_clone().ok()).map(IntoRawFd::into_raw_fd) else { return std::ptr::null_mut() };
        let context = crate::cf_fd::CfFileDescriptorContext { info: p, ..Default::default() };
        let watcher = crate::cf_fd::cf_file_descriptor_create(std::ptr::null(), fd, true, Some(called), &context);
        crate::cf_fd::cf_file_descriptor_enable_callbacks(watcher, READABLE);
        let made = crate::cf_fd::cf_file_descriptor_create_run_loop_source(std::ptr::null(), watcher, order);
        at.source.store(made as usize, Ordering::Release);
    }
    crate::sysctl::cf_retain(at.source.load(Ordering::Acquire) as *mut c_void)
}
extern "C" fn set_queue(p: *mut c_void, queue: *mut c_void) {
    let Some(at) = port(p) else { return };
    if let Some(end) = held(&at.on_queue).take() {
        end.store(true, Ordering::Release);
    }
    let Some(listener) = at.listener.as_ref().and_then(|l| l.try_clone().ok()).filter(|_| !queue.is_null()) else { return };
    let end = Arc::new(AtomicBool::new(false));
    *held(&at.on_queue) = Some(end.clone());
    let (p, queue) = (p as usize, queue as usize);
    std::thread::spawn(move || {
        extern "C" fn work(p: *mut c_void) {
            serve(p);
            release(p);
        }
        while !end.load(Ordering::Acquire) {
            // Now and then to see whether the port is still wanted.
            if wait_readable(listener.as_raw_fd(), Duration::from_millis(500)) && !end.load(Ordering::Acquire) {
                retain(p as *mut c_void);
                crate::queues::dispatch_async_f(queue as *mut c_void, p as *mut c_void, work);
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    });
}
fn wait_readable(fd: i32, long: Duration) -> bool {
    use crate::cf_fd::{poll, PollFd};
    const POLLIN: i16 = 1;
    let mut p = PollFd { fd, events: POLLIN, revents: 0 };
    // SAFETY: one entry, as said.
    unsafe { poll(&mut p, 1, long.as_millis().min(i32::MAX as u128) as i32) > 0 }
}

/// Runs the loop's `mode` while it waits, so that this thread's own ports and timers go on.
fn wait_for(fd: i32, seconds: f64, mode: *const c_void) -> bool {
    let end = Instant::now() + Duration::from_secs_f64(seconds.clamp(0.0, 1e9));
    const STEP: Duration = Duration::from_millis(5);
    loop {
        let left = end.saturating_duration_since(Instant::now());
        if wait_readable(fd, if mode.is_null() { left } else { Duration::ZERO }) {
            return true;
        }
        if left.is_zero() {
            return false;
        }
        if !mode.is_null() {
            crate::runloop::cf_runloop_run_in_mode(mode, STEP.min(left).as_secs_f64(), true);
        }
    }
}
extern "C" fn send(p: *mut c_void, number: i32, data: *const c_void, send_timeout: f64, receive_timeout: f64, mode: *const c_void, answer: *mut *mut c_void) -> i32 {
    // SAFETY: room for the answer, or null.
    if let Some(a) = unsafe { answer.as_mut() } {
        *a = std::ptr::null_mut();
    }
    let Some(at) = port(p).filter(|p| p.valid.load(Ordering::Acquire)) else { return IS_INVALID };
    let to = held(&at.name).as_deref().map(place);
    let Some(mut s) = to.and_then(|to| UnixStream::connect(to).ok()) else {
        invalidate(p);
        return BECAME_INVALID;
    };
    let _ = s.set_write_timeout(Some(Duration::from_secs_f64(send_timeout.clamp(0.001, 1e9))));
    let data = contents(data);
    let mut message = Vec::with_capacity(16 + data.len());
    message.extend(number.to_le_bytes());
    message.extend(u32::from(!mode.is_null()).to_le_bytes());
    message.extend((data.len() as u64).to_le_bytes());
    message.extend(data);
    if let Err(e) = s.write_all(&message) {
        return if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) { SEND_TIMEOUT } else { TRANSPORT_ERROR };
    }
    // Without a mode to wait in, no answer is waited for.
    if mode.is_null() {
        return SENT;
    }
    if !wait_for(s.as_raw_fd(), receive_timeout, mode) {
        return RECEIVE_TIMEOUT;
    }
    let mut size = [0u8; 8];
    if s.read_exact(&mut size).is_err() {
        return BECAME_INVALID;
    }
    let size = u64::from_le_bytes(size);
    if size == u64::MAX {
        return SENT;
    }
    let mut data = Vec::new();
    if size > MOST as u64 || (&s).take(size).read_to_end(&mut data).map_or(true, |n| n as u64 != size) {
        return TRANSPORT_ERROR;
    }
    if let Some(a) = unsafe { answer.as_mut() } {
        *a = cf_data_create(std::ptr::null(), data.as_ptr(), data.len() as isize);
    }
    SENT
}

extern "C" fn name_of(p: *const c_void) -> *const c_void {
    let Some(at) = port(p) else { return std::ptr::null() };
    let name = held(&at.name);
    let told = at.told_name.load(Ordering::Acquire);
    let (0, Some(n)) = (told, name.as_deref()) else { return told as *const c_void };
    let made = crate::cf_extra::new_cf_string_from_str(n);
    at.told_name.store(made as usize, Ordering::Release);
    made
}
extern "C" fn set_name(p: *mut c_void, name: *const c_void) -> bool {
    // Only for the program's own; one with a name is known to others by it already.
    let Some(at) = port(p).filter(|p| !p.remote && p.listener.is_none()) else { return false };
    let Some(name) = cf_string_to_rust(name) else { return false };
    *held(&at.name) = Some(name);
    true
}
extern "C" fn is_remote(p: *const c_void) -> bool {
    port(p).is_some_and(|p| p.remote)
}
extern "C" fn context_of(p: *const c_void, out: *mut Context) {
    // SAFETY: room for the structure, or null.
    if let (Some(p), Some(out)) = (port(p), unsafe { out.as_mut() }) {
        *out = p.context;
    }
}
extern "C" fn when_invalid(p: *const c_void) -> usize {
    port(p).map_or(0, |p| p.when_invalid.load(Ordering::Acquire))
}
extern "C" fn set_when_invalid(p: *mut c_void, f: usize) {
    let Some(at) = port(p) else { return };
    if at.valid.load(Ordering::Acquire) {
        at.when_invalid.store(f, Ordering::Release);
    } else if f != 0 {
        call_c(f, &[p as u64, at.context.info as u64]);
    }
}
extern "C" fn type_id() -> usize {
    TYPE_ID
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    type P = *const c_void;
    let all: [(&'static str, P); 14] = [
        ("_CFMessagePortCreateLocal", create_local as P),
        ("_CFMessagePortCreateRemote", create_remote as P),
        ("_CFMessagePortCreateRunLoopSource", create_source as P),
        ("_CFMessagePortInvalidate", invalidate as P),
        ("_CFMessagePortIsValid", is_valid as P),
        ("_CFMessagePortSendRequest", send as P),
        ("_CFMessagePortSetDispatchQueue", set_queue as P),
        ("_CFMessagePortGetName", name_of as P),
        ("_CFMessagePortSetName", set_name as P),
        ("_CFMessagePortIsRemote", is_remote as P),
        ("_CFMessagePortGetContext", context_of as P),
        ("_CFMessagePortGetInvalidationCallBack", when_invalid as P),
        ("_CFMessagePortSetInvalidationCallBack", set_when_invalid as P),
        ("_CFMessagePortGetTypeID", type_id as P),
    ];
    syms.extend(all.map(|(n, f)| (n, f as usize)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cf_extra::new_cf_string_from_str as text;

    #[test]
    fn a_message_is_answered_and_a_port_ends() {
        extern "C" fn double(_: *mut c_void, number: i32, data: *const c_void, seen: *mut i32) -> *mut c_void {
            unsafe { *seen += number };
            let twice = contents(data).repeat(2);
            cf_data_create(std::ptr::null(), twice.as_ptr(), twice.len() as isize)
        }
        let (name, mode) = (text(&format!("obuntu.test port/{}", std::process::id())), text("kCFRunLoopDefaultMode"));
        assert!(create_remote(std::ptr::null(), name).is_null(), "nobody has it yet");
        let mut seen = 0;
        let context = Context { info: (&raw mut seen) as usize, ..Default::default() };
        let mine = create_local(std::ptr::null(), name, double as *const () as usize, &context, std::ptr::null_mut());
        assert!(!mine.is_null());
        assert!(create_local(std::ptr::null(), name, 0, std::ptr::null(), std::ptr::null_mut()).is_null(), "a name is one program's");
        let source = create_source(std::ptr::null(), mine, 0);
        crate::runloop::cf_runloop_add_source(crate::runloop::cf_runloop_get_current(), source, mode);
        let theirs = create_remote(std::ptr::null(), name);
        assert!(is_valid(theirs) && is_remote(theirs) && !is_remote(mine));
        let (data, mut answer) = (cf_data_create(std::ptr::null(), b"ab".as_ptr(), 2), std::ptr::null_mut());
        assert_eq!(send(theirs, 7, data, 1.0, 5.0, mode, &mut answer), SENT);
        assert_eq!((seen, contents(answer)), (7, b"abab".to_vec()));
        cf_release(answer);
        invalidate(mine);
        assert!(!is_valid(theirs));
        assert_eq!(send(theirs, 1, data, 1.0, 1.0, mode, &mut answer), IS_INVALID);
        [data, source, mine, theirs].into_iter().for_each(|o| cf_release(o));
    }
}
