//! `pthread_t`: the object macOS programs have for a thread.
//!
//! They do not only pass it on. `pthread_cleanup_push` is a macro that keeps its list in the
//! object's second word, which in glibc's own is where the thread's variables are found. So
//! programs get an object of ours, and it is exchanged for glibc's wherever one is given back.

use std::cell::Cell;
use std::collections::{HashMap, VecDeque};
use std::ffi::{c_char, c_int, c_void};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard};

/// As much of `struct _opaque_pthread_t` as programs use themselves, and ours after it.
#[repr(C)]
pub struct Thread {
    signature: usize,
    /// The handlers pushed and not yet popped, the last one first.
    cleanup: AtomicUsize,
    /// glibc's. In glibc's own structure the same word is the address of itself, so either
    /// kind of object gives the right answer here.
    host: AtomicUsize,
    state: AtomicU32,
}
const SIGNATURE: usize = 0x5448_5244;
const ENDED: u32 = 1;
const NOT_WAITED_FOR: u32 = 2;

struct Handler {
    routine: usize,
    argument: usize,
    next: *const Handler,
}

#[derive(Default)]
struct Known {
    by_host: HashMap<usize, usize>,
    /// Those of threads long over, to be used again.
    old: VecDeque<usize>,
}
static KNOWN: Mutex<Option<Known>> = Mutex::new(None);
fn known() -> MutexGuard<'static, Option<Known>> {
    KNOWN.lock().unwrap_or_else(|e| e.into_inner())
}
/// How many ended threads can still be told from new ones.
const REMEMBERED: usize = 1024;

fn new(host: usize, state: u32) -> *mut Thread {
    let mut k = known();
    let k = k.get_or_insert_default();
    let t = match (k.old.len() > REMEMBERED).then(|| k.old.pop_front()).flatten() {
        Some(t) => t as *mut Thread,
        None => Box::into_raw(Box::new(Thread { signature: 0, cleanup: AtomicUsize::new(0), host: AtomicUsize::new(0), state: AtomicU32::new(0) })),
    };
    // SAFETY: new, or of a thread that is over and was let go.
    let it = unsafe { &mut *t };
    it.signature = SIGNATURE;
    it.cleanup.store(0, Ordering::Relaxed);
    it.host.store(host, Ordering::Relaxed);
    it.state.store(state, Ordering::Release);
    if host != 0 {
        k.by_host.insert(host, t as usize);
    }
    t
}
fn mark(t: *mut Thread, what: u32) {
    // SAFETY: objects of threads are never freed.
    let Some(it) = (unsafe { t.as_ref() }) else { return };
    let before = it.state.fetch_or(what, Ordering::AcqRel);
    if before & what == 0 && before | what == ENDED | NOT_WAITED_FOR {
        known().get_or_insert_default().old.push_back(t as usize);
    }
}

unsafe extern "C" {
    fn pthread_self() -> usize;
    fn pthread_join(thread: usize, value: *mut *mut c_void) -> c_int;
    fn pthread_detach(thread: usize) -> c_int;
    fn pthread_cancel(thread: usize) -> c_int;
    fn pthread_setcancelstate(state: c_int, old: *mut c_int) -> c_int;
    fn pthread_setcanceltype(kind: c_int, old: *mut c_int) -> c_int;
    fn pthread_getschedparam(thread: usize, policy: *mut c_int, priority: *mut c_int) -> c_int;
    fn pthread_setschedparam(thread: usize, policy: c_int, priority: *const c_int) -> c_int;
}

struct Own(Cell<*mut Thread>);
impl Drop for Own {
    fn drop(&mut self) {
        let t = self.0.get();
        // SAFETY: as above.
        if let Some(it) = unsafe { t.as_ref() } {
            known().get_or_insert_default().by_host.remove(&it.host.load(Ordering::Acquire));
            mark(t, ENDED);
        }
    }
}
thread_local! {
    static OWN: Own = const { Own(Cell::new(std::ptr::null_mut())) };
    /// The same, for what is asked while the thread's variables are being taken down.
    static NOW: Cell<*mut Thread> = const { Cell::new(std::ptr::null_mut()) };
}
fn become_thread(t: *mut Thread) {
    NOW.set(t);
    let _ = OWN.try_with(|o| o.0.set(t));
}
/// The thread that asks.
pub extern "C" fn current() -> *mut Thread {
    let t = NOW.get();
    if !t.is_null() {
        return t;
    }
    // One that no program made is not waited for by any.
    let t = new(unsafe { pthread_self() }, NOT_WAITED_FOR);
    become_thread(t);
    t
}
/// glibc's thread for a program's, which may be glibc's already.
pub fn host_of(t: usize) -> usize {
    // SAFETY: both kinds have it in their third word.
    if t == 0 { 0 } else { unsafe { *((t + std::mem::offset_of!(Thread, host)) as *const usize) } }
}
/// A program's thread for glibc's; none if it is not known here.
pub fn of_host(host: usize) -> usize {
    if host == unsafe { pthread_self() } {
        return current() as usize;
    }
    known().as_ref().and_then(|k| k.by_host.get(&host).copied()).unwrap_or(0)
}

/// The object of a thread about to be made.
pub(crate) fn expect(detached: bool) -> *mut Thread {
    new(0, if detached { NOT_WAITED_FOR } else { 0 })
}
/// The new thread's first act.
pub(crate) fn began(t: *mut Thread) {
    let host = unsafe { pthread_self() };
    // SAFETY: made above for this thread.
    unsafe { &*t }.host.store(host, Ordering::Release);
    known().get_or_insert_default().by_host.insert(host, t as usize);
    become_thread(t);
}
/// The thread was made, though it may not have run yet.
pub(crate) fn is_host(t: *mut Thread, host: usize) {
    unsafe { &*t }.host.store(host, Ordering::Release);
}
/// It could not be made.
pub(crate) fn never(t: *mut Thread) {
    mark(t, ENDED);
    mark(t, NOT_WAITED_FOR);
}

fn told(error: c_int) -> c_int {
    if error == 0 { 0 } else { crate::sysctl::linux_to_darwin_errno(error) }
}
const ESRCH: c_int = 3;
extern "C" fn join(t: usize, value: *mut *mut c_void) -> c_int {
    let host = host_of(t);
    if host == 0 {
        return ESRCH;
    }
    let mut v = std::ptr::null_mut();
    let e = unsafe { pthread_join(host, &mut v) };
    if e == 0 {
        // What a thread that was cancelled ends with has another value there.
        const CANCELED_HERE: usize = usize::MAX;
        const CANCELED: usize = 1;
        if let Some(to) = unsafe { value.as_mut() } {
            *to = if v as usize == CANCELED_HERE { CANCELED as *mut c_void } else { v };
        }
        mark(t as *mut Thread, NOT_WAITED_FOR);
    }
    told(e)
}
extern "C" fn detach(t: usize) -> c_int {
    let host = host_of(t);
    if host == 0 {
        return ESRCH;
    }
    let e = unsafe { pthread_detach(host) };
    if e == 0 {
        mark(t as *mut Thread, NOT_WAITED_FOR);
    }
    told(e)
}
extern "C" fn equal(a: usize, b: usize) -> c_int {
    (a == b) as c_int
}
extern "C" fn cancel(t: usize) -> c_int {
    match host_of(t) {
        0 => ESRCH,
        host => told(unsafe { pthread_cancel(host) }),
    }
}
/// Whether to let itself be cancelled, and when: both have the opposite numbers here.
fn turned(to: c_int, old: *mut c_int, f: unsafe extern "C" fn(c_int, *mut c_int) -> c_int, one: c_int) -> c_int {
    const EINVAL: c_int = 22;
    if !(0..=one).contains(&to) {
        return EINVAL;
    }
    let mut before = 0;
    let e = unsafe { f(one - to, &mut before) };
    if let Some(o) = unsafe { old.as_mut() } {
        *o = one - before;
    }
    told(e)
}
extern "C" fn set_cancel_state(to: c_int, old: *mut c_int) -> c_int {
    turned(to, old, pthread_setcancelstate, 1)
}
/// At once is 0 there and later 2; here they are 1 and 0.
extern "C" fn set_cancel_type(to: c_int, old: *mut c_int) -> c_int {
    let mut before = 0;
    let e = turned(to / 2, &mut before, pthread_setcanceltype, 1);
    if let Some(o) = unsafe { old.as_mut() } {
        *o = before * 2;
    }
    e
}
/// Runs what is still to be done when a thread ends in the middle of something.
fn clean_up() {
    let t = current();
    // SAFETY: the list is on this thread's stack, which is still in use.
    while let Some(h) = unsafe { ((*t).cleanup.load(Ordering::Acquire) as *const Handler).as_ref() } {
        unsafe { &*t }.cleanup.store(h.next as usize, Ordering::Release);
        crate::guest_call::call_c(h.routine, &[h.argument as u64]);
    }
}
extern "C-unwind" fn end(value: *mut c_void) -> ! {
    unsafe extern "C-unwind" {
        fn pthread_exit(value: *mut c_void) -> !;
    }
    clean_up();
    unsafe { pthread_exit(value) }
}

/// Ways to share a processor: macOS's numbers for the usual one, the first come and in turns.
const POLICIES: [(c_int, c_int); 3] = [(1, 0), (4, 1), (2, 2)];
extern "C" fn get_schedule(t: usize, policy: *mut c_int, priority: *mut c_int) -> c_int {
    let (mut p, mut n) = (0, 0);
    let e = unsafe { pthread_getschedparam(host_of(t), &mut p, &mut n) };
    if e == 0 {
        // The usual one has priorities there and none here: the middle is what threads begin with.
        const USUAL: c_int = 31;
        unsafe {
            if let Some(to) = policy.as_mut() {
                *to = POLICIES.iter().find(|x| x.1 == p).map_or(1, |x| x.0);
            }
            if let Some(to) = priority.as_mut() {
                *to = if p == 0 { USUAL } else { n };
            }
        }
    }
    told(e)
}
extern "C" fn set_schedule(t: usize, policy: c_int, priority: *const c_int) -> c_int {
    const EINVAL: c_int = 22;
    let (Some(p), Some(&n)) = (POLICIES.iter().find(|x| x.0 == policy).map(|x| x.1), unsafe { priority.as_ref() }) else { return EINVAL };
    if !(0..=127).contains(&n) {
        return EINVAL;
    }
    let n = if p == 0 { 0 } else { n.clamp(1, 99) };
    let e = unsafe { pthread_setschedparam(host_of(t), p, &n) };
    // Any thread may ask for more there; here it goes on as before when that is not allowed.
    const EPERM: c_int = 1;
    if e == EPERM { 0 } else { told(e) }
}
extern "C" fn main_thread() -> usize {
    static MAIN: AtomicUsize = AtomicUsize::new(0);
    if MAIN.load(Ordering::Acquire) == 0 && crate::runloop::is_main_thread() {
        MAIN.store(current() as usize, Ordering::Release);
    }
    MAIN.load(Ordering::Acquire)
}

// ---------------------------------------------------------------- std::thread, which holds one

fn cpp(name: &std::ffi::CStr) -> usize {
    unsafe extern "C" {
        fn dlopen(name: *const c_char, how: c_int) -> *mut c_void;
        fn dlsym(from: *mut c_void, name: *const c_char) -> *mut c_void;
    }
    const RTLD_LAZY: c_int = 1;
    // SAFETY: a library's function by name.
    unsafe { dlsym(dlopen(c"libc++.so.1".as_ptr(), RTLD_LAZY), name.as_ptr()) as usize }
}
fn give_up(what: &std::ffi::CStr, error: c_int) -> ! {
    let f = cpp(c"_ZNSt3__120__throw_system_errorEiPKc");
    assert!(f != 0, "libc++ is needed");
    let f: extern "C-unwind" fn(c_int, *const c_char) -> ! = unsafe { std::mem::transmute(f) };
    f(error, what.as_ptr())
}
extern "C-unwind" fn cpp_join(this: *mut usize) {
    const EINVAL: c_int = 22;
    let t = unsafe { *this };
    let e = if t == 0 { EINVAL } else { join(t, std::ptr::null_mut()) };
    if e != 0 {
        give_up(c"thread::join failed", e);
    }
    unsafe { *this = 0 };
}
extern "C-unwind" fn cpp_detach(this: *mut usize) {
    const EINVAL: c_int = 22;
    let t = unsafe { *this };
    let e = if t == 0 { EINVAL } else { detach(t) };
    if e != 0 {
        give_up(c"thread::detach failed", e);
    }
    unsafe { *this = 0 };
}
/// One still running that nobody waits for ends the program, as the language says.
extern "C-unwind" fn cpp_drop(this: *const usize) -> *const usize {
    if unsafe { *this } != 0 {
        let f = cpp(c"_ZSt9terminatev");
        assert!(f != 0, "libc++ is needed");
        let f: extern "C-unwind" fn() -> ! = unsafe { std::mem::transmute(f) };
        f()
    }
    this
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    type P = *const c_void;
    let all: [(&'static str, P); 16] = [
        ("_pthread_self", current as P),
        ("_pthread_main_thread_np", main_thread as P),
        ("_pthread_join", join as P),
        ("_pthread_detach", detach as P),
        ("_pthread_equal", equal as P),
        ("_pthread_cancel", cancel as P),
        ("_pthread_setcancelstate", set_cancel_state as P),
        ("_pthread_setcanceltype", set_cancel_type as P),
        ("_pthread_exit", end as P),
        ("_pthread_getschedparam", get_schedule as P),
        ("_pthread_setschedparam", set_schedule as P),
        ("_pthread_create_from_mach_thread", crate::gs_tls::darwin_pthread_create as P),
        ("__ZNSt3__16thread4joinEv", cpp_join as P),
        ("__ZNSt3__16thread6detachEv", cpp_detach as P),
        ("__ZNSt3__16threadD1Ev", cpp_drop as P),
        ("__ZNSt3__16threadD2Ev", cpp_drop as P),
    ];
    syms.extend(all.map(|(n, f)| (n, f as usize)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gs_tls::darwin_pthread_create;

    thread_local!(static VARIABLE: Cell<u32> = const { Cell::new(7) });
    static CLEANED: AtomicU32 = AtomicU32::new(0);
    extern "C" fn clean(n: *mut c_void) {
        CLEANED.fetch_add(n as usize as u32, Ordering::Relaxed);
    }
    /// What the macro does, in a thread that then ends in the middle.
    extern "C" fn pushes(own: *mut c_void) -> *mut c_void {
        let t = current();
        assert_eq!(unsafe { *(own as *const usize) }, 0, "nothing was given yet");
        let h = Handler { routine: clean as *const () as usize, argument: 5, next: unsafe { &*t }.cleanup.load(Ordering::Relaxed) as *const Handler };
        unsafe { *(t as *mut usize).add(1) = &raw const h as usize };
        // The thread's own variables are where they were.
        assert_eq!(VARIABLE.get(), 7);
        t as *mut c_void
    }

    #[test]
    fn a_thread_is_the_same_to_all_that_ask() {
        let empty = 0usize;
        let mut t = 0;
        assert_eq!(darwin_pthread_create(&mut t, std::ptr::null(), Some(pushes), (&raw const empty) as *mut c_void), 0);
        let mut said = std::ptr::null_mut();
        assert_eq!(join(t, &mut said), 0);
        assert_eq!(said as usize, t, "it says it is what its maker was given");
        let me = current() as usize;
        assert_eq!((host_of(me), of_host(unsafe { pthread_self() })), (unsafe { pthread_self() }, me));
        assert_eq!(host_of(unsafe { pthread_self() }), unsafe { pthread_self() }, "glibc's own is taken too");
        let (mut policy, mut priority) = (0, 0);
        assert_eq!((get_schedule(me, &mut policy, &mut priority), policy, priority), (0, 1, 31));
    }

    #[test]
    fn what_was_pushed_is_done_when_a_thread_ends_itself() {
        extern "C" fn ends(_: *mut c_void) -> *mut c_void {
            let h = Handler { routine: clean as *const () as usize, argument: 40, next: std::ptr::null() };
            unsafe { *(current() as *mut usize).add(1) = &raw const h as usize };
            let end: extern "C" fn(*mut c_void) -> ! = unsafe { std::mem::transmute(super::end as *const c_void) };
            end(9 as *mut c_void)
        }
        let mut t = 0;
        assert_eq!(darwin_pthread_create(&mut t, std::ptr::null(), Some(ends), std::ptr::null_mut()), 0);
        let mut said = std::ptr::null_mut();
        assert_eq!((join(t, &mut said), said as usize), (0, 9));
        assert_eq!(CLEANED.load(Ordering::Relaxed), 40);
    }
}
