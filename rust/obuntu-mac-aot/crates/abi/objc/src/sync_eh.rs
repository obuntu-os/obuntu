//! Objective-C `@synchronized` monitors, ARC convenience helpers, exceptions, and enumeration mutation.

use crate::runtime::{objc_autorelease, objc_release, objc_retain};
use std::cell::Cell;
use obuntu_abi_darwin::fast::HashMap;
use std::ffi::{c_char, c_int, c_void};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread::ThreadId;

unsafe extern "C" {
    fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}

const RTLD_LAZY: c_int = 1;
/// Itanium C++ ABI `_URC_CONTINUE_UNWIND`: no handler in this frame, continue unwinding.
const URC_CONTINUE_UNWIND: c_int = 8;

type PersonalityFn = extern "C" fn(c_int, c_int, u64, *mut c_void, *mut c_void) -> c_int;

static HOST_GXX_PERSONALITY: OnceLock<Option<usize>> = OnceLock::new();

/// Resolve host `libc++abi` / `libstdc++`'s `__gxx_personality_v0` via `dlsym`.
pub fn host_gxx_personality_ptr() -> Option<usize> {
    *HOST_GXX_PERSONALITY.get_or_init(|| {
        const SYM: &[u8] = b"__gxx_personality_v0\0";
        let sym_ptr = SYM.as_ptr() as *const c_char;
        let direct = unsafe { dlsym(std::ptr::null_mut(), sym_ptr) };
        if !direct.is_null() {
            return Some(direct as usize);
        }
        for lib in [b"libc++abi.so.1\0".as_slice(), b"libstdc++.so.6\0".as_slice()] {
            let h = unsafe { dlopen(lib.as_ptr() as *const c_char, RTLD_LAZY) };
            if !h.is_null() {
                let p = unsafe { dlsym(h, sym_ptr) };
                if !p.is_null() {
                    return Some(p as usize);
                }
            }
        }
        None
    })
}

/// Objective-C zero-cost exception personality routine (`___objc_personality_v0`).
/// Forwards valid Itanium unwind frames to host `libc++abi`'s `__gxx_personality_v0`
/// and safely returns `_URC_CONTINUE_UNWIND` if arguments are null or no host library is present.
pub extern "C" fn objc_personality_v0(
    version: c_int,
    actions: c_int,
    exception_class: u64,
    exception_object: *mut c_void,
    context: *mut c_void,
) -> c_int {
    if version != 1 || exception_object.is_null() || context.is_null() {
        return URC_CONTINUE_UNWIND;
    }
    if let Some(addr) = host_gxx_personality_ptr() {
        let f: PersonalityFn = unsafe { std::mem::transmute(addr) };
        return f(version, actions, exception_class, exception_object, context);
    }
    URC_CONTINUE_UNWIND
}

struct ReentrantLockState {
    owner: Option<ThreadId>,
    depth: usize,
}

struct ReentrantLock {
    state: Mutex<ReentrantLockState>,
    cvar: Condvar,
}

impl ReentrantLock {
    fn new() -> Self {
        Self {
            state: Mutex::new(ReentrantLockState { owner: None, depth: 0 }),
            cvar: Condvar::new(),
        }
    }

    fn lock(&self) {
        let me = std::thread::current().id();
        let mut guard = self.state.lock().unwrap();
        while let Some(owner) = guard.owner {
            if owner == me {
                guard.depth += 1;
                return;
            }
            guard = self.cvar.wait(guard).unwrap();
        }
        guard.owner = Some(me);
        guard.depth = 1;
    }

    fn unlock(&self) -> bool {
        let me = std::thread::current().id();
        let mut guard = self.state.lock().unwrap();
        if guard.owner != Some(me) || guard.depth == 0 {
            return false;
        }
        guard.depth -= 1;
        if guard.depth == 0 {
            guard.owner = None;
            self.cvar.notify_one();
        }
        true
    }
}

static SYNC_LOCKS: OnceLock<Mutex<HashMap<usize, Arc<ReentrantLock>>>> = OnceLock::new();

fn sync_locks() -> &'static Mutex<HashMap<usize, Arc<ReentrantLock>>> {
    SYNC_LOCKS.get_or_init(|| Mutex::new(HashMap::default()))
}

pub extern "C" fn objc_sync_enter(obj: *mut c_void) -> i32 {
    if obj.is_null() {
        return 0;
    }
    let lock = {
        let mut map = sync_locks().lock().unwrap();
        Arc::clone(map.entry(obj as usize).or_insert_with(|| Arc::new(ReentrantLock::new())))
    };
    lock.lock();
    0
}

pub extern "C" fn objc_sync_exit(obj: *mut c_void) -> i32 {
    if obj.is_null() {
        return 0;
    }
    let lock = {
        let map = sync_locks().lock().unwrap();
        map.get(&(obj as usize)).cloned()
    };
    match lock {
        Some(l) if l.unlock() => 0,
        _ => -1,
    }
}

pub extern "C" fn objc_storeStrong(location: *mut *mut c_void, obj: *mut c_void) {
    if location.is_null() {
        return;
    }
    let prev = unsafe { *location };
    if prev == obj {
        return;
    }
    objc_retain(obj);
    unsafe {
        *location = obj;
    }
    objc_release(prev);
}

pub extern "C" fn objc_retainAutorelease(obj: *mut c_void) -> *mut c_void {
    objc_autorelease(objc_retain(obj))
}

pub extern "C" fn objc_retainAutoreleaseReturnValue(obj: *mut c_void) -> *mut c_void {
    objc_retainAutorelease(obj)
}

pub extern "C" fn objc_unsafeClaimAutoreleasedReturnValue(obj: *mut c_void) -> *mut c_void {
    obj
}

pub extern "C" fn objc_opt_self(obj: *mut c_void) -> *mut c_void {
    crate::macho_init::canonical_non_swift_objc_class(obj as usize)
        .map(|c| c as *mut c_void)
        .unwrap_or(obj)
}

pub extern "C" fn objc_retainBlock(blk: *mut c_void) -> *mut c_void {
    if blk.is_null() { std::ptr::null_mut() } else { crate::blocks::block_copy(blk) }
}

pub extern "C-unwind" fn objc_getProperty(
    obj: *mut c_void,
    _sel: *const std::ffi::c_char,
    offset: isize,
    _atomic: bool,
) -> *mut c_void {
    if obj.is_null() || offset < 0 {
        return std::ptr::null_mut();
    }
    let val = unsafe { *((obj as *const u8).offset(offset) as *const *mut c_void) };
    objc_autorelease(objc_retain(val))
}

pub extern "C-unwind" fn objc_setProperty_nonatomic(
    obj: *mut c_void,
    _sel: *const std::ffi::c_char,
    new_val: *mut c_void,
    offset: isize,
) {
    if obj.is_null() || offset < 0 {
        return;
    }
    let slot = unsafe { (obj as *mut u8).offset(offset) as *mut *mut c_void };
    objc_storeStrong(slot, new_val);
}

pub extern "C-unwind" fn objc_setProperty_copy(
    obj: *mut c_void,
    _sel: *const std::ffi::c_char,
    new_val: *mut c_void,
    offset: isize,
) {
    if obj.is_null() || offset < 0 {
        return;
    }
    let copied = if new_val.is_null() {
        std::ptr::null_mut()
    } else {
        let c = crate::runtime::objc_msgSend(new_val, crate::selector::intern_sel("copy"), 0, 0, 0, 0);
        if c.is_null() { new_val } else { c }
    };
    let slot = unsafe { (obj as *mut u8).offset(offset) as *mut *mut c_void };
    objc_storeStrong(slot, copied);
}

pub extern "C-unwind" fn objc_exception_rethrow() {
    if crate::exceptions::unwinding_enabled() {
        crate::exceptions::rethrow();
    }
    let cur = LAST_EXCEPTION.with(|c| c.get() as *mut c_void);
    if !cur.is_null() {
        objc_exception_throw(cur);
    }
}

pub extern "C" fn objc_terminate() {
    std::process::abort();
}

thread_local! {
    static LAST_EXCEPTION: Cell<usize> = const { Cell::new(0) };
    static MUTATION_COUNT: Cell<usize> = const { Cell::new(0) };
}

pub extern "C-unwind" fn objc_exception_throw(exception: *mut c_void) {
    let exception = crate::exceptions::preprocess(exception);
    if crate::exceptions::unwinding_enabled() {
        crate::exceptions::throw(exception);
    }
    if !exception.is_null() {
        objc_retain(exception);
    }
    let prev = LAST_EXCEPTION.with(|c| c.replace(exception as usize));
    if prev != 0 {
        objc_release(prev as *mut c_void);
    }
}

pub extern "C" fn objc_begin_catch(exc_buf: *mut c_void) -> *mut c_void {
    if crate::exceptions::unwinding_enabled() {
        return crate::exceptions::begin_catch(exc_buf);
    }
    if !exc_buf.is_null() {
        return exc_buf;
    }
    LAST_EXCEPTION.with(|c| c.get() as *mut c_void)
}

pub extern "C" fn objc_end_catch() {
    if crate::exceptions::unwinding_enabled() {
        crate::exceptions::end_catch();
        return;
    }
    let prev = LAST_EXCEPTION.with(|c| c.replace(0));
    if prev != 0 {
        objc_release(prev as *mut c_void);
    }
}

pub extern "C-unwind" fn objc_enumerationMutation(obj: *mut c_void) {
    MUTATION_COUNT.with(|c| c.set(c.get() + 1));
    objc_exception_throw(obj);
}

pub fn last_exception() -> *mut c_void {
    LAST_EXCEPTION.with(|c| c.get() as *mut c_void)
}

pub fn enumeration_mutation_count() -> usize {
    MUTATION_COUNT.with(|c| c.get())
}
