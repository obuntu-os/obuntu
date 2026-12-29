//! `notify.h`: names that anyone can wait for and anyone can say, in all processes.
//!
//! What is said here goes to other processes by whoever [`set_carrier`] names.

use crate::queues::{self, dispatch_async_f};
use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_void, CStr};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

const OK: u32 = 0;
const INVALID_NAME: u32 = 1;
const INVALID_TOKEN: u32 = 2;
const FAILED: u32 = 1_000_000;

#[derive(Clone)]
enum How {
    /// Asks when it wants to know.
    Asks,
    /// A block on a queue.
    Block { queue: usize, block: usize },
    /// The number of the token, written.
    File(c_int),
    Signal(c_int),
    Own(Arc<dyn Fn(c_int) + Send + Sync>),
}
struct Wait {
    name: String,
    how: How,
    /// What had been said when it last asked; it is told once in the beginning.
    seen: Option<u64>,
    suspended: usize,
    missed: bool,
}
#[derive(Default)]
struct All {
    waits: HashMap<c_int, Wait>,
    /// How often each was said, and the number that goes with it.
    names: HashMap<String, (u64, u64)>,
    last: c_int,
}
fn all() -> MutexGuard<'static, All> {
    static A: OnceLock<Mutex<All>> = OnceLock::new();
    A.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}
type Carrier = fn(&str);
static CARRIER: OnceLock<(Carrier, Carrier)> = OnceLock::new();
/// Names who tells other processes what is said here, and hears which names are waited for.
pub fn set_carrier(carry: Carrier, wanted: Carrier) {
    let _ = CARRIER.set((carry, wanted));
}

extern "C" {
    fn pipe2(fds: *mut c_int, flags: c_int) -> c_int;
    fn dup(fd: c_int) -> c_int;
    fn write(fd: c_int, at: *const c_void, n: usize) -> isize;
    fn close(fd: c_int) -> c_int;
    fn kill(pid: c_int, signal: c_int) -> c_int;
    fn getpid() -> c_int;
}

fn text(name: *const c_char) -> Option<String> {
    (!name.is_null()).then(|| unsafe { CStr::from_ptr(name) }.to_string_lossy().into_owned())
}
fn wait(name: String, how: How) -> c_int {
    if let Some(c) = CARRIER.get() {
        c.1(&name);
    }
    let mut a = all();
    a.last += 1;
    let token = a.last;
    a.waits.insert(token, Wait { name, how, seen: None, suspended: 0, missed: false });
    token
}
/// Has `f` called with the token whenever a name is said, by anyone.
pub fn listen(name: &str, f: impl Fn(c_int) + Send + Sync + 'static) -> c_int {
    wait(name.into(), How::Own(Arc::new(f)))
}
extern "C" fn run(job: *mut c_void) {
    let (block, token) = *unsafe { Box::from_raw(job as *mut (usize, c_int)) };
    crate::guest_call::call_c(unsafe { *(block as *const usize).add(2) }, &[block as u64, token as u64]);
    crate::sync::block_release(block as *mut c_void);
}
fn tell(token: c_int, how: &How) {
    match how {
        How::Asks => {}
        How::Block { queue, block } => {
            let job = Box::new((crate::sync::block_copy(*block as *mut c_void) as usize, token));
            dispatch_async_f(*queue as *mut c_void, Box::into_raw(job) as *mut c_void, run);
        }
        How::File(fd) => {
            let n = token.to_be_bytes();
            // Full means that it has not looked yet, and will.
            unsafe { write(*fd, n.as_ptr() as *const c_void, n.len()) };
        }
        How::Signal(s) => {
            unsafe { kill(getpid(), crate::dir_sig::darwin_to_linux_sig(*s)) };
        }
        How::Own(f) => f(token),
    }
}
/// Tells those who wait here that a name was said.
pub fn heard(name: &str) {
    let to: Vec<(c_int, How)> = {
        let mut a = all();
        a.names.entry(name.into()).or_default().0 += 1;
        let named = a.waits.iter_mut().filter(|w| w.1.name == name);
        named
            .filter_map(|(&t, w)| {
                w.missed |= w.suspended > 0;
                (w.suspended == 0).then(|| (t, w.how.clone()))
            })
            .collect()
    };
    to.iter().for_each(|(t, how)| tell(*t, how));
}
/// Says a name to everyone.
pub fn post(name: &str) {
    if let Some(c) = CARRIER.get() {
        c.0(name);
    }
    heard(name);
}

extern "C" fn notify_post(name: *const c_char) -> u32 {
    let Some(name) = text(name) else { return INVALID_NAME };
    post(&name);
    OK
}
fn give(out: *mut c_int, name: *const c_char, how: impl FnOnce() -> Option<How>) -> u32 {
    let Some(name) = text(name) else { return INVALID_NAME };
    if out.is_null() {
        return FAILED;
    }
    let Some(how) = how() else { return FAILED };
    unsafe { *out = wait(name, how) };
    OK
}
extern "C" fn notify_register_check(name: *const c_char, out: *mut c_int) -> u32 {
    give(out, name, || Some(How::Asks))
}
extern "C" fn notify_register_dispatch(name: *const c_char, out: *mut c_int, queue: *mut c_void, block: *mut c_void) -> u32 {
    give(out, name, || {
        let queue = if queue.is_null() { queues::dispatch_get_main_queue() } else { queue };
        crate::sync::dispatch_retain(queue);
        (!block.is_null()).then(|| How::Block { queue: queue as usize, block: crate::sync::block_copy(block) as usize })
    })
}
extern "C" fn notify_register_signal(name: *const c_char, signal: c_int, out: *mut c_int) -> u32 {
    give(out, name, || Some(How::Signal(signal)))
}
pub extern "C" fn notify_register_file_descriptor(name: *const c_char, fd: *mut c_int, flags: c_int, out: *mut c_int) -> u32 {
    if fd.is_null() {
        return FAILED;
    }
    const REUSE: c_int = 1;
    const NON_BLOCKING_AND_CLOSED_BY_EXEC: c_int = 0o2004000;
    if flags & REUSE != 0 {
        // The end that is written to is known by the one apps read.
        let kept = files().lock().unwrap_or_else(|e| e.into_inner()).get(&unsafe { *fd }).copied();
        return give(out, name, || kept.map(|k| How::File(unsafe { dup(k) })));
    }
    let mut ends = [0; 2];
    if unsafe { pipe2(ends.as_mut_ptr(), NON_BLOCKING_AND_CLOSED_BY_EXEC) } != 0 {
        return FAILED;
    }
    files().lock().unwrap_or_else(|e| e.into_inner()).insert(ends[0], ends[1]);
    unsafe { *fd = ends[0] };
    give(out, name, || Some(How::File(unsafe { dup(ends[1]) })))
}
/// By the end apps read, the one that is written to.
fn files() -> &'static Mutex<HashMap<c_int, c_int>> {
    static F: OnceLock<Mutex<HashMap<c_int, c_int>>> = OnceLock::new();
    F.get_or_init(Default::default)
}
pub extern "C" fn notify_cancel(token: c_int) -> u32 {
    let Some(w) = all().waits.remove(&token) else { return INVALID_TOKEN };
    match w.how {
        How::Block { queue, block } => {
            crate::sync::block_release(block as *mut c_void);
            crate::sync::dispatch_release(queue as *mut c_void);
        }
        How::File(fd) => {
            unsafe { close(fd) };
        }
        _ => {}
    }
    OK
}
extern "C" fn notify_check(token: c_int, out: *mut c_int) -> u32 {
    let mut a = all();
    let a = &mut *a;
    let Some(w) = a.waits.get_mut(&token) else { return INVALID_TOKEN };
    let now = a.names.get(&w.name).map_or(0, |n| n.0);
    let new = w.seen != Some(now);
    w.seen = Some(now);
    if !out.is_null() {
        unsafe { *out = new as c_int };
    }
    OK
}
extern "C" fn notify_get_state(token: c_int, out: *mut u64) -> u32 {
    let a = all();
    let Some(w) = a.waits.get(&token) else { return INVALID_TOKEN };
    if !out.is_null() {
        unsafe { *out = a.names.get(&w.name).map_or(0, |n| n.1) };
    }
    OK
}
extern "C" fn notify_set_state(token: c_int, state: u64) -> u32 {
    let mut a = all();
    let Some(name) = a.waits.get(&token).map(|w| w.name.clone()) else { return INVALID_TOKEN };
    a.names.entry(name).or_default().1 = state;
    OK
}
extern "C" fn notify_suspend(token: c_int) -> u32 {
    let mut a = all();
    let Some(w) = a.waits.get_mut(&token) else { return INVALID_TOKEN };
    w.suspended += 1;
    OK
}
extern "C" fn notify_resume(token: c_int) -> u32 {
    let how = {
        let mut a = all();
        let Some(w) = a.waits.get_mut(&token) else { return INVALID_TOKEN };
        w.suspended = w.suspended.saturating_sub(1);
        (w.suspended == 0 && std::mem::take(&mut w.missed)).then(|| w.how.clone())
    };
    if let Some(h) = how {
        tell(token, &h);
    }
    OK
}
extern "C" fn notify_is_valid_token(token: c_int) -> bool {
    all().waits.contains_key(&token)
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    type P = *const c_void;
    let functions: &[(&'static str, P)] = &[
        ("_notify_post", notify_post as P),
        ("_notify_register_check", notify_register_check as P),
        ("_notify_register_dispatch", notify_register_dispatch as P),
        ("_notify_register_signal", notify_register_signal as P),
        ("_notify_register_file_descriptor", notify_register_file_descriptor as P),
        ("_notify_cancel", notify_cancel as P),
        ("_notify_check", notify_check as P),
        ("_notify_get_state", notify_get_state as P),
        ("_notify_set_state", notify_set_state as P),
        ("_notify_suspend", notify_suspend as P),
        ("_notify_resume", notify_resume as P),
        ("_notify_is_valid_token", notify_is_valid_token as P),
    ];
    syms.extend(functions.iter().map(|&(n, f)| (n, f as usize)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_heard_by_those_who_wait() {
        let name = c"org.obuntu.test.name";
        let (mut a, mut b, mut fd, mut new) = (0, 0, 0, 0);
        assert_eq!(notify_register_check(name.as_ptr(), &mut a), OK);
        assert_eq!(notify_register_file_descriptor(name.as_ptr(), &mut fd, 0, &mut b), OK);
        // The first look always says yes.
        assert_eq!((notify_check(a, &mut new), new), (OK, 1));
        assert_eq!((notify_check(a, &mut new), new), (OK, 0));
        notify_post(name.as_ptr());
        assert_eq!((notify_check(a, &mut new), new), (OK, 1));
        extern "C" {
            fn read(fd: c_int, at: *mut c_void, n: usize) -> isize;
        }
        let mut n = [0u8; 4];
        assert_eq!(unsafe { read(fd, n.as_mut_ptr() as *mut c_void, 4) }, 4);
        assert_eq!(c_int::from_be_bytes(n), b);
        let mut state = 9;
        notify_get_state(a, &mut state);
        assert_eq!(state, 0);
        notify_set_state(b, 7);
        notify_get_state(a, &mut state);
        assert_eq!(state, 7);
        // What came while it did not listen comes once afterwards.
        notify_suspend(b);
        heard("org.obuntu.test.name");
        heard("org.obuntu.test.name");
        assert_eq!(unsafe { read(fd, n.as_mut_ptr() as *mut c_void, 4) }, -1);
        notify_resume(b);
        assert_eq!(unsafe { read(fd, n.as_mut_ptr() as *mut c_void, 4) }, 4);
        assert_eq!((notify_cancel(a), notify_cancel(a), notify_is_valid_token(b)), (OK, INVALID_TOKEN, true));
    }
}
