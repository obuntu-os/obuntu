//! Foundation `NSLocking` classes backed by host pthreads: `NSLock` (error-checking mutex),
//! `NSRecursiveLock` (recursive mutex) and `NSCondition` (mutex + condition variable).

use crate::payload::{add_method, define_class, get_class, payload_ref, set_payload};
use crate::url_date::nsdate_to_unix_secs;
use obuntu_abi_objc::runtime::{objc_release, objc_retain, ObjcClass};
use std::cell::UnsafeCell;
use std::ffi::{c_char, c_int, c_void};
use std::sync::Mutex;

const PTHREAD_MUTEX_RECURSIVE: c_int = 1;
const PTHREAD_MUTEX_ERRORCHECK: c_int = 2;

/// Opaque, over-sized and over-aligned storage for glibc `pthread_*_t` objects.
#[repr(C, align(16))]
struct PthreadStorage([u8; 64]);

#[repr(C)]
struct Timespec {
    tv_sec: i64,
    tv_nsec: i64,
}

extern "C" {
    fn pthread_mutexattr_init(attr: *mut PthreadStorage) -> c_int;
    fn pthread_mutexattr_settype(attr: *mut PthreadStorage, kind: c_int) -> c_int;
    fn pthread_mutexattr_destroy(attr: *mut PthreadStorage) -> c_int;
    fn pthread_mutex_init(m: *mut PthreadStorage, attr: *const PthreadStorage) -> c_int;
    fn pthread_mutex_lock(m: *mut PthreadStorage) -> c_int;
    fn pthread_mutex_trylock(m: *mut PthreadStorage) -> c_int;
    fn pthread_mutex_timedlock(m: *mut PthreadStorage, abstime: *const Timespec) -> c_int;
    fn pthread_mutex_unlock(m: *mut PthreadStorage) -> c_int;
    fn pthread_mutex_destroy(m: *mut PthreadStorage) -> c_int;
    fn pthread_cond_init(c: *mut PthreadStorage, attr: *const c_void) -> c_int;
    fn pthread_cond_wait(c: *mut PthreadStorage, m: *mut PthreadStorage) -> c_int;
    fn pthread_cond_timedwait(c: *mut PthreadStorage, m: *mut PthreadStorage, t: *const Timespec) -> c_int;
    fn pthread_cond_signal(c: *mut PthreadStorage) -> c_int;
    fn pthread_cond_broadcast(c: *mut PthreadStorage) -> c_int;
    fn pthread_cond_destroy(c: *mut PthreadStorage) -> c_int;
}

/// Lock state for one `NSLock`/`NSRecursiveLock`/`NSCondition` instance. The pthread objects
/// are boxed so their addresses stay fixed for the lifetime of the Objective-C object.
struct LockState {
    mutex: Box<UnsafeCell<PthreadStorage>>,
    cond: Option<Box<UnsafeCell<PthreadStorage>>>,
    name: Mutex<usize>,
}

// SAFETY: the pthread objects are designed for concurrent use from multiple threads.
unsafe impl Send for LockState {}
unsafe impl Sync for LockState {}

impl LockState {
    fn new(kind: c_int, with_cond: bool) -> Self {
        let mutex = Box::new(UnsafeCell::new(PthreadStorage([0; 64])));
        let mut attr = PthreadStorage([0; 64]);
        unsafe {
            pthread_mutexattr_init(&mut attr);
            pthread_mutexattr_settype(&mut attr, kind);
            pthread_mutex_init(mutex.get(), &attr);
            pthread_mutexattr_destroy(&mut attr);
        }
        let cond = with_cond.then(|| {
            let c = Box::new(UnsafeCell::new(PthreadStorage([0; 64])));
            unsafe { pthread_cond_init(c.get(), std::ptr::null()) };
            c
        });
        LockState { mutex, cond, name: Mutex::new(0) }
    }
}

impl Drop for LockState {
    fn drop(&mut self) {
        unsafe {
            if let Some(c) = &self.cond {
                pthread_cond_destroy(c.get());
            }
            pthread_mutex_destroy(self.mutex.get());
        }
        let name = *self.name.lock().unwrap();
        if name != 0 {
            objc_release(name as *mut c_void);
        }
    }
}

#[derive(Clone, Copy)]
enum LockKind {
    Plain,
    Recursive,
    Condition,
}

fn kind_of(obj: *mut c_void) -> LockKind {
    let is = |name: &str| {
        let cls = get_class(name);
        !cls.is_null() && obuntu_abi_objc::dispatch::objc_opt_isKindOfClass(obj, cls)
    };
    if is("NSRecursiveLock") {
        LockKind::Recursive
    } else if is("NSCondition") {
        LockKind::Condition
    } else {
        LockKind::Plain
    }
}

fn init_state(obj: *mut c_void) {
    let state = match kind_of(obj) {
        LockKind::Plain => LockState::new(PTHREAD_MUTEX_ERRORCHECK, false),
        LockKind::Recursive => LockState::new(PTHREAD_MUTEX_RECURSIVE, false),
        LockKind::Condition => LockState::new(PTHREAD_MUTEX_ERRORCHECK, true),
    };
    set_payload(obj, state);
}

/// Returns the lock state, creating it for instances that skipped `-init`.
fn state(obj: *mut c_void) -> Option<&'static LockState> {
    if obj.is_null() {
        return None;
    }
    if unsafe { payload_ref::<LockState>(obj) }.is_none() {
        init_state(obj);
    }
    unsafe { payload_ref::<LockState>(obj) }
}

fn abstime_from_date(date: *const c_void) -> Timespec {
    let secs = nsdate_to_unix_secs(date).unwrap_or(0.0).max(0.0);
    Timespec { tv_sec: secs.trunc() as i64, tv_nsec: (secs.fract() * 1e9) as i64 }
}

extern "C-unwind" fn lock_init(obj: *mut c_void, _: *const c_char) -> *mut c_void {
    if !obj.is_null() {
        init_state(obj);
    }
    obj
}

extern "C-unwind" fn lock_lock(obj: *mut c_void, _: *const c_char) {
    if let Some(s) = state(obj) {
        unsafe { pthread_mutex_lock(s.mutex.get()) };
    }
}

extern "C-unwind" fn lock_unlock(obj: *mut c_void, _: *const c_char) {
    if let Some(s) = state(obj) {
        unsafe { pthread_mutex_unlock(s.mutex.get()) };
    }
}

extern "C-unwind" fn lock_try(obj: *mut c_void, _: *const c_char) -> bool {
    state(obj).map(|s| unsafe { pthread_mutex_trylock(s.mutex.get()) } == 0).unwrap_or(false)
}

extern "C-unwind" fn lock_before_date(obj: *mut c_void, _: *const c_char, date: *const c_void) -> bool {
    let Some(s) = state(obj) else { return false };
    let t = abstime_from_date(date);
    unsafe { pthread_mutex_timedlock(s.mutex.get(), &t) == 0 }
}

extern "C-unwind" fn lock_name(obj: *mut c_void, _: *const c_char) -> *mut c_void {
    state(obj).map(|s| *s.name.lock().unwrap() as *mut c_void).unwrap_or(std::ptr::null_mut())
}

extern "C-unwind" fn lock_set_name(obj: *mut c_void, _: *const c_char, name: *mut c_void) {
    let Some(s) = state(obj) else { return };
    let new = if name.is_null() { 0 } else { objc_retain(name) as usize };
    let old = std::mem::replace(&mut *s.name.lock().unwrap(), new);
    if old != 0 {
        objc_release(old as *mut c_void);
    }
}

extern "C-unwind" fn cond_wait(obj: *mut c_void, _: *const c_char) {
    if let Some((s, c)) = state(obj).and_then(|s| s.cond.as_ref().map(|c| (s, c))) {
        unsafe { pthread_cond_wait(c.get(), s.mutex.get()) };
    }
}

extern "C-unwind" fn cond_wait_until(obj: *mut c_void, _: *const c_char, date: *const c_void) -> bool {
    let Some((s, c)) = state(obj).and_then(|s| s.cond.as_ref().map(|c| (s, c))) else { return false };
    let t = abstime_from_date(date);
    unsafe { pthread_cond_timedwait(c.get(), s.mutex.get(), &t) == 0 }
}

extern "C-unwind" fn cond_signal(obj: *mut c_void, _: *const c_char) {
    if let Some(c) = state(obj).and_then(|s| s.cond.as_ref()) {
        unsafe { pthread_cond_signal(c.get()) };
    }
}

extern "C-unwind" fn cond_broadcast(obj: *mut c_void, _: *const c_char) {
    if let Some(c) = state(obj).and_then(|s| s.cond.as_ref()) {
        unsafe { pthread_cond_broadcast(c.get()) };
    }
}

fn define_lock_class(name: &str, superclass: *const ObjcClass) -> *mut ObjcClass {
    let cls = define_class::<LockState>(name, superclass);
    add_method(cls, "init", lock_init as *const c_void);
    add_method(cls, "lock", lock_lock as *const c_void);
    add_method(cls, "unlock", lock_unlock as *const c_void);
    add_method(cls, "tryLock", lock_try as *const c_void);
    add_method(cls, "lockBeforeDate:", lock_before_date as *const c_void);
    add_method(cls, "name", lock_name as *const c_void);
    add_method(cls, "setName:", lock_set_name as *const c_void);
    cls
}

pub fn register_lock_classes() {
    let root = get_class("NSObject");
    define_lock_class("NSLock", root);
    define_lock_class("NSRecursiveLock", root);
    let cond = define_lock_class("NSCondition", root);
    add_method(cond, "wait", cond_wait as *const c_void);
    add_method(cond, "waitUntilDate:", cond_wait_until as *const c_void);
    add_method(cond, "signal", cond_signal as *const c_void);
    add_method(cond, "broadcast", cond_broadcast as *const c_void);
}

#[cfg(test)]
mod tests {
    use crate::payload::get_class;
    use obuntu_abi_objc::runtime::{objc_alloc_init, objc_msgSend};
    use obuntu_abi_objc::selector::intern_sel;

    fn send(obj: *mut std::ffi::c_void, sel: &str) -> usize {
        objc_msgSend(obj, intern_sel(sel), 0, 0, 0, 0) as usize
    }

    #[test]
    fn nslock_recursive_lock_and_condition_behave_like_pthreads() {
        crate::init_foundation_classes();
        let lock = objc_alloc_init(get_class("NSLock"));
        send(lock, "lock");
        let lock_addr = lock as usize;
        let contended = std::thread::spawn(move || send(lock_addr as *mut _, "tryLock") & 0xff)
            .join()
            .unwrap();
        assert_eq!(contended, 0, "tryLock on a held NSLock must fail from another thread");
        send(lock, "unlock");
        assert_eq!(send(lock, "tryLock") & 0xff, 1);
        send(lock, "unlock");

        let rec = objc_alloc_init(get_class("NSRecursiveLock"));
        send(rec, "lock");
        assert_eq!(send(rec, "tryLock") & 0xff, 1, "recursive lock re-enters on the same thread");
        send(rec, "unlock");
        send(rec, "unlock");

        let cond = objc_alloc_init(get_class("NSCondition"));
        let cond_addr = cond as usize;
        send(cond, "lock");
        let waker = std::thread::spawn(move || {
            let c = cond_addr as *mut std::ffi::c_void;
            send(c, "lock");
            send(c, "signal");
            send(c, "unlock");
        });
        send(cond, "wait");
        send(cond, "unlock");
        waker.join().unwrap();
    }
}
