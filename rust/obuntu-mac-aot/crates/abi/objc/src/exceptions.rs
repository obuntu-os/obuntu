//! Objective-C exceptions on the Itanium C++ ABI, as Apple's libobjc does it.
//!
//! `objc_exception_throw` wraps the object in a C++ exception whose type info is an
//! `objc_typeinfo { vtable = objc_ehtype_vtable + 2 words, name, cls }` and raises it with the
//! C++ runtime. `@catch (T *e)` clauses carry `OBJC_EHTYPE_$_T` type infos; the C++ personality
//! asks the catch type's `can_catch` (vtable slot 4 in both libc++abi and libstdc++) whether it
//! matches, which walks the thrown object's class chain (`@catch (id)` has a nil class).
//!
//! Unwinding needs DWARF unwind tables for every guest frame. They exist for x86_64 Mach-O code
//! (registered from `__unwind_info` / `__eh_frame`), so the runtime enables real unwinding for
//! x86_64 programs; translated arm64 code does not have them yet.

use crate::runtime::{objc_release, objc_retain, object_getClass};
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CString};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

/// Apple's `struct objc_typeinfo`.
#[repr(C)]
pub struct ObjcTypeinfo {
    pub vtable: *const usize,
    pub name: *const c_char,
    pub cls: *const c_void,
}

/// The thrown C++ object: the exception plus its own type info (as in libobjc).
#[repr(C)]
struct ObjcException {
    obj: *mut c_void,
    tinfo: ObjcTypeinfo,
}

extern "C" fn ehtype_dtor(_this: *const c_void) {}
extern "C" fn ehtype_noop(_this: *const c_void) {}

/// `can_catch` / `__do_catch`: does a `@catch` of `catch_ti` take an exception of `thrown_ti`?
extern "C" fn ehtype_can_catch(catch_ti: *const ObjcTypeinfo, thrown_ti: *const ObjcTypeinfo, thrown_obj: *mut *mut c_void, _outer: u32) -> bool {
    if catch_ti.is_null() || thrown_ti.is_null() || thrown_obj.is_null() {
        return false;
    }
    if unsafe { (*thrown_ti).vtable } != vtable_address() {
        return false; // a C++ exception, not an Objective-C one
    }
    let obj = unsafe { *thrown_obj };
    let handler = unsafe { (*catch_ti).cls };
    handler.is_null() || crate::dispatch::objc_opt_isKindOfClass(obj, handler as *const _)
}

/// `objc_ehtype_vtable`: offset-to-top, RTTI, two destructors, two no-ops, `can_catch`.
#[repr(C)]
pub struct EhtypeVtable {
    offset_to_top: usize,
    rtti: AtomicUsize,
    d1: extern "C" fn(*const c_void),
    d0: extern "C" fn(*const c_void),
    noop1: extern "C" fn(*const c_void),
    noop2: extern "C" fn(*const c_void),
    can_catch: extern "C" fn(*const ObjcTypeinfo, *const ObjcTypeinfo, *mut *mut c_void, u32) -> bool,
}

pub static OBJC_EHTYPE_VTABLE: EhtypeVtable = EhtypeVtable {
    offset_to_top: 0,
    rtti: AtomicUsize::new(0),
    d1: ehtype_dtor,
    d0: ehtype_dtor,
    noop1: ehtype_noop,
    noop2: ehtype_noop,
    can_catch: ehtype_can_catch,
};

/// `std::type_info` layout used for the vtable's own RTTI.
#[repr(C)]
struct ClassTypeInfo {
    vtable: usize,
    name: *const c_char,
}
unsafe impl Sync for ClassTypeInfo {}

/// Gives the vtable a real RTTI object: a `__class_type_info` (no bases) built on the host
/// C++ runtime's vtable. C++ catch clauses dynamic-cast the thrown type info through this
/// pointer; with it the cast cleanly fails, so `catch (std::exception&)` does not match an
/// Objective-C exception. (Apple's runtime leaves it nil, which upstream libc++abi rejects.)
fn ensure_rtti() {
    if OBJC_EHTYPE_VTABLE.rtti.load(Ordering::Acquire) != 0 {
        return;
    }
    static RTTI: OnceLock<usize> = OnceLock::new();
    let rtti = *RTTI.get_or_init(|| {
        let Some(vt) = cxx_abi("_ZTVN10__cxxabiv117__class_type_infoE") else { return 0 };
        let ti = Box::new(ClassTypeInfo { vtable: vt + 2 * std::mem::size_of::<usize>(), name: c"N4objc13objc_typeinfoE".as_ptr() });
        Box::leak(ti) as *const ClassTypeInfo as usize
    });
    OBJC_EHTYPE_VTABLE.rtti.store(rtti, Ordering::Release);
}

/// The address type infos store (two words into the vtable, past offset-to-top and RTTI).
pub fn vtable_address() -> *const usize {
    ensure_rtti();
    unsafe { (&OBJC_EHTYPE_VTABLE as *const EhtypeVtable as *const usize).add(2) }
}

/// `OBJC_EHTYPE_$_<Class>` (or `OBJC_EHTYPE_id` for `name == None`) for runtime-provided classes.
pub fn ehtype_for(name: Option<&str>) -> usize {
    static CACHE: OnceLock<Mutex<HashMap<String, usize>>> = OnceLock::new();
    let key = name.unwrap_or("id").to_owned();
    let mut cache = CACHE.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap();
    *cache.entry(key.clone()).or_insert_with(|| {
        let cname = CString::new(key).unwrap_or_default();
        let cls = match name {
            Some(_) => crate::runtime::objc_getClass(cname.as_ptr()) as *const c_void,
            None => std::ptr::null(),
        };
        let ti = Box::new(ObjcTypeinfo { vtable: vtable_address(), name: cname.into_raw(), cls });
        Box::leak(ti) as *const ObjcTypeinfo as usize
    })
}

// --- C++ runtime (libc++abi, the runtime whose personality guest frames use) ---

fn cxx_abi(sym: &str) -> Option<usize> {
    extern "C" {
        fn dlopen(name: *const c_char, flags: i32) -> *mut c_void;
        fn dlsym(h: *mut c_void, name: *const c_char) -> *mut c_void;
    }
    static HANDLE: OnceLock<usize> = OnceLock::new();
    let h = *HANDLE.get_or_init(|| unsafe { dlopen(c"libc++abi.so.1".as_ptr(), 0x101) } as usize);
    let name = CString::new(sym).ok()?;
    let p = unsafe { dlsym(h as *mut c_void, name.as_ptr()) };
    (!p.is_null()).then_some(p as usize)
}

static UNWINDING: AtomicBool = AtomicBool::new(false);
static PREPROCESSOR: AtomicUsize = AtomicUsize::new(0);

/// Enables real zero-cost exception unwinding (the guest's frames have unwind tables).
pub fn set_unwinding_enabled(on: bool) {
    UNWINDING.store(on, Ordering::Release);
}

pub fn unwinding_enabled() -> bool {
    UNWINDING.load(Ordering::Acquire) && cxx_abi("__cxa_throw").is_some()
}

/// `objc_setExceptionPreprocessor(fn)`: returns the previous preprocessor.
pub extern "C" fn objc_set_exception_preprocessor(f: usize) -> usize {
    PREPROCESSOR.swap(f, Ordering::AcqRel)
}

/// Applies the exception preprocessor, if any.
pub fn preprocess(obj: *mut c_void) -> *mut c_void {
    match PREPROCESSOR.load(Ordering::Acquire) {
        0 => obj,
        f => {
            let f: extern "C" fn(*mut c_void) -> *mut c_void = unsafe { std::mem::transmute(f) };
            f(obj)
        }
    }
}

extern "C" fn exception_cleanup(raw: *mut c_void) {
    let exc = raw as *mut ObjcException;
    if !exc.is_null() {
        objc_release(unsafe { (*exc).obj });
    }
}

/// Raises `obj` as a C++ exception. Never returns.
pub fn throw(obj: *mut c_void) -> ! {
    let alloc = cxx_abi("__cxa_allocate_exception").expect("libc++abi __cxa_allocate_exception");
    let throw_fn = cxx_abi("__cxa_throw").expect("libc++abi __cxa_throw");
    let alloc: extern "C" fn(usize) -> *mut c_void = unsafe { std::mem::transmute(alloc) };
    let throw_fn: extern "C-unwind" fn(*mut c_void, *const c_void, extern "C" fn(*mut c_void)) -> ! =
        unsafe { std::mem::transmute(throw_fn) };
    let exc = alloc(std::mem::size_of::<ObjcException>()) as *mut ObjcException;
    let cls = object_getClass(obj) as *const c_void;
    let name = crate::runtime::class_getName(cls as *const _);
    trace_throw(obj, name);
    unsafe {
        exc.write(ObjcException {
            obj: objc_retain(obj),
            tinfo: ObjcTypeinfo { vtable: vtable_address(), name, cls },
        });
        throw_fn(exc.cast(), &(*exc).tinfo as *const ObjcTypeinfo as *const c_void, exception_cleanup)
    }
}

/// `objc_begin_catch`: enters the catch and returns the caught object.
pub fn begin_catch(exc_buf: *mut c_void) -> *mut c_void {
    let Some(f) = cxx_abi("__cxa_begin_catch") else { return std::ptr::null_mut() };
    let f: extern "C" fn(*mut c_void) -> *mut c_void = unsafe { std::mem::transmute(f) };
    let payload = f(exc_buf) as *const ObjcException;
    if payload.is_null() { std::ptr::null_mut() } else { unsafe { (*payload).obj } }
}

pub fn end_catch() {
    if let Some(f) = cxx_abi("__cxa_end_catch") {
        let f: extern "C" fn() = unsafe { std::mem::transmute(f) };
        f();
    }
}

pub fn rethrow() -> ! {
    let f = cxx_abi("__cxa_rethrow").expect("libc++abi __cxa_rethrow");
    let f: extern "C-unwind" fn() -> ! = unsafe { std::mem::transmute(f) };
    f()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn can_catch_matches_class_hierarchy_and_id() {
        crate::runtime::objc_getClass(c"NSObject".as_ptr());
        let base = crate::runtime::objc_allocateClassPair(std::ptr::null(), c"EhBase".as_ptr(), 0);
        crate::runtime::objc_registerClassPair(base);
        let sub = crate::runtime::objc_allocateClassPair(base, c"EhSub".as_ptr(), 0);
        crate::runtime::objc_registerClassPair(sub);
        let other = crate::runtime::objc_allocateClassPair(std::ptr::null(), c"EhOther".as_ptr(), 0);
        crate::runtime::objc_registerClassPair(other);
        let obj = crate::runtime::class_createInstance(sub, 0);
        let thrown = ObjcTypeinfo { vtable: vtable_address(), name: c"EhSub".as_ptr(), cls: sub.cast() };
        let mut slot = obj;
        let mut check = |name: Option<&str>| {
            let ti = ehtype_for(name) as *const ObjcTypeinfo;
            ehtype_can_catch(ti, &thrown, &mut slot as *mut *mut c_void, 1)
        };
        assert!(check(Some("EhBase")));
        assert!(check(Some("EhSub")));
        assert!(!check(Some("EhOther")));
        assert!(check(None), "@catch (id) catches every Objective-C exception");
        let cxx = ObjcTypeinfo { vtable: std::ptr::null(), name: c"int".as_ptr(), cls: std::ptr::null() };
        assert!(!ehtype_can_catch(ehtype_for(None) as *const ObjcTypeinfo, &cxx, &mut slot, 1));
        assert_eq!(unsafe { *vtable_address().add(4) }, ehtype_can_catch as *const () as usize, "can_catch is virtual slot 4");
        assert_ne!(unsafe { *vtable_address().sub(1) }, 0, "the vtable carries RTTI for C++ catch clauses");
    }
}

// --- uncaught exceptions (libobjc's `_objc_terminate`) ---

static UNCAUGHT_HANDLER: AtomicUsize = AtomicUsize::new(0);
static PREV_TERMINATE: AtomicUsize = AtomicUsize::new(0);

/// `objc_setUncaughtExceptionHandler(fn)`: returns the previous handler. Foundation installs
/// its handler here; it runs when an Objective-C exception escapes every `@catch`.
pub extern "C" fn objc_set_uncaught_exception_handler(f: usize) -> usize {
    install_terminate_handler();
    UNCAUGHT_HANDLER.swap(f, Ordering::AcqRel)
}

/// The Objective-C object of the exception currently being handled, if it is one of ours.
fn current_objc_exception() -> Option<*mut c_void> {
    let ty = cxx_abi("__cxa_current_exception_type")?;
    let ty: extern "C" fn() -> *const ObjcTypeinfo = unsafe { std::mem::transmute(ty) };
    let ti = ty();
    if ti.is_null() || unsafe { (*ti).vtable } != vtable_address() {
        return None;
    }
    let primary = cxx_abi("__cxa_current_primary_exception")?;
    let release = cxx_abi("__cxa_decrement_exception_refcount")?;
    let primary: extern "C" fn() -> *mut ObjcException = unsafe { std::mem::transmute(primary) };
    let release: extern "C" fn(*mut c_void) = unsafe { std::mem::transmute(release) };
    let exc = primary();
    if exc.is_null() {
        return None;
    }
    let obj = unsafe { (*exc).obj };
    release(exc.cast());
    Some(obj)
}

/// Runs something of an app's; what it throws is the answer, for the caller to let go of.
pub fn catching(f: &mut dyn FnMut()) -> Result<(), *mut c_void> {
    unsafe extern "C-unwind" fn go(f: *mut c_void) {
        unsafe { (*(f as *mut &mut dyn FnMut()))() }
    }
    let mut f = f;
    let mut thrown = std::ptr::null_mut();
    let well = obuntu_abi_darwin::guest_call::call_catching_with(go, (&raw mut f).cast(), &mut |_, _| {
        if let Some(o) = current_objc_exception() {
            thrown = objc_retain(o);
        }
    });
    if well { Ok(()) } else { Err(thrown) }
}

/// `std::terminate` handler: hands an escaping Objective-C exception to the uncaught
/// exception handler, then continues with the C++ runtime's previous terminate handler.
extern "C" fn objc_terminate() {
    if let Some(obj) = current_objc_exception() {
        let h = UNCAUGHT_HANDLER.load(Ordering::Acquire);
        if h != 0 {
            obuntu_abi_darwin::guest_call::call_c(h, &[obj as u64]);
        }
    }
    match PREV_TERMINATE.load(Ordering::Acquire) {
        0 => std::process::abort(),
        f => {
            let f: extern "C" fn() = unsafe { std::mem::transmute(f) };
            f();
            std::process::abort()
        }
    }
}

/// Hook that reports an exception which escaped a callout of the application's run loop
/// (`-[NSApplication reportException:]`); returns false when no run loop is reporting.
pub type RunLoopExceptionReporter = fn(obj: *mut c_void) -> bool;

static RUNLOOP_REPORTER: AtomicUsize = AtomicUsize::new(0);

pub fn set_runloop_exception_reporter(f: RunLoopExceptionReporter) {
    RUNLOOP_REPORTER.store(f as usize, Ordering::Release);
}

/// Policy for an exception that escaped a top-level callout (a queue's block, a timer):
/// inside the application's run loop AppKit reports it and keeps running (its default,
/// `NSApplicationCrashOnExceptions` off); anywhere else it is uncaught.
pub fn handle_escaped_exception(thrown: *mut c_void, tinfo: *const c_void) {
    let is_objc = !tinfo.is_null() && unsafe { (*(tinfo as *const ObjcTypeinfo)).vtable } == vtable_address();
    if !is_objc {
        eprintln!("libc++abi: terminating due to uncaught exception of foreign type");
        std::process::abort();
    }
    let obj = unsafe { (*(thrown as *const ObjcException)).obj };
    let r = RUNLOOP_REPORTER.load(Ordering::Acquire);
    if r != 0 {
        let r: RunLoopExceptionReporter = unsafe { std::mem::transmute(r) };
        if r(obj) {
            return;
        }
    }
    let h = UNCAUGHT_HANDLER.load(Ordering::Acquire);
    if h != 0 {
        obuntu_abi_darwin::guest_call::call_c(h, &[obj as u64]);
    }
    std::process::abort();
}

/// Installs `objc_terminate` as libc++abi's terminate handler (once).
pub fn install_terminate_handler() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        if let Some(set) = cxx_abi("_ZSt13set_terminatePFvvE") {
            let set: extern "C" fn(extern "C" fn()) -> usize = unsafe { std::mem::transmute(set) };
            PREV_TERMINATE.store(set(objc_terminate), Ordering::Release);
        }
    });
}

/// `OBUNTU_MAC_TRACE_EXCEPTIONS=1`: logs each Objective-C exception as it is thrown.
fn trace_throw(obj: *mut c_void, class_name: *const c_char) {
    static ON: OnceLock<bool> = OnceLock::new();
    if !*ON.get_or_init(|| std::env::var_os("OBUNTU_MAC_TRACE_EXCEPTIONS").is_some()) {
        return;
    }
    let text = |sel: &str| -> String {
        let s = crate::dispatch::objc_msgSend(obj, crate::selector::intern_sel(sel), 0, 0, 0, 0);
        if s.is_null() {
            return String::new();
        }
        let p = crate::dispatch::objc_msgSend(s, crate::selector::intern_sel("UTF8String"), 0, 0, 0, 0) as *const c_char;
        if p.is_null() { String::new() } else { unsafe { std::ffi::CStr::from_ptr(p) }.to_string_lossy().into_owned() }
    };
    let cls = if class_name.is_null() { "?".into() } else { unsafe { std::ffi::CStr::from_ptr(class_name) }.to_string_lossy() };
    eprintln!("[objc] throw {cls} name='{}' reason='{}'", text("name"), text("reason"));
}

#[cfg(all(test, target_arch = "x86_64"))]
mod escape_tests {
    use super::*;

    static CAUGHT: AtomicUsize = AtomicUsize::new(0);

    fn reporter(obj: *mut c_void) -> bool {
        CAUGHT.store(obj as usize, Ordering::SeqCst);
        true
    }

    unsafe extern "C-unwind" fn raises(obj: *mut c_void) {
        throw(obj);
    }

    #[test]
    fn objc_exception_escaping_a_callout_reaches_the_run_loop_reporter() {
        if cxx_abi("__cxa_throw").is_none() {
            return;
        }
        set_runloop_exception_reporter(reporter);
        obuntu_abi_darwin::guest_call::set_caught_exception_handler(handle_escaped_exception);
        let cls = crate::runtime::objc_getClass(c"NSObject".as_ptr());
        let obj = crate::dispatch::objc_alloc_init(cls);
        assert!(!obj.is_null());
        assert!(!obuntu_abi_darwin::guest_call::call_catching(raises, obj));
        assert_eq!(CAUGHT.load(Ordering::SeqCst), obj as usize);
    }
}
