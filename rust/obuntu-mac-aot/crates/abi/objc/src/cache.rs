//! The two things that happen on the way to a method: its class is told to set itself up
//! before its first message (`+initialize`), and what was found is remembered, so that the
//! next message like it takes a few instructions.

use crate::macho_init::{canonical_non_swift_objc_class, canonical_objc_class};
use crate::runtime::{class_getMethodImplementation, is_known_objc_class, object_getClass, ObjcClass};
use std::cell::Cell;
use obuntu_abi_darwin::fast::HashMap;
use std::ffi::{c_char, c_void};
use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex};
use std::thread::ThreadId;

// ---------------------------------------------------------------- What was found before

/// Goes up whenever a class or a method changes: what was found before then is of no use.
static AGE: AtomicUsize = AtomicUsize::new(1);
pub(crate) fn forget() {
    AGE.fetch_add(1, Ordering::Release);
}
#[derive(Clone, Copy)]
struct Found {
    class: usize,
    sel: usize,
    age: usize,
    imp: usize,
}
const PLACES: usize = 4096;
thread_local! {
    static FOUND: [Cell<Found>; PLACES] = const { [const { Cell::new(Found { class: 0, sel: 0, age: 0, imp: 0 }) }; PLACES] };
}
#[inline]
fn place(class: usize, sel: usize) -> usize {
    let h = class.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ sel.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    (h ^ (h >> 27)) & (PLACES - 1)
}
#[inline]
pub(crate) fn recall(class: usize, sel: usize) -> Option<*const c_void> {
    let f = FOUND.try_with(|f| f[place(class, sel)].get()).ok()?;
    (f.class == class && f.sel == sel && f.age == AGE.load(Ordering::Acquire)).then_some(f.imp as *const c_void)
}
/// `age` is what it was before the method was looked for.
pub(crate) fn remember(class: usize, sel: usize, age: usize, imp: *const c_void) {
    if !imp.is_null() {
        let _ = FOUND.try_with(|f| f[place(class, sel)].set(Found { class, sel, age, imp: imp as usize }));
    }
}
pub(crate) fn age() -> usize {
    AGE.load(Ordering::Acquire)
}

/// Where a message goes: who gets it, their class, and the method; null if there is none.
#[inline]
pub(crate) fn resolve(target: *mut c_void, sel: *const c_char) -> (*mut c_void, *const ObjcClass, *const c_void) {
    let at = target as usize;
    if at >= 0x1000 && at & 7 == 0 && at >> 63 == 0 {
        // SAFETY: an object begins with its class.
        let isa = unsafe { *(at as *const usize) };
        if let Some(imp) = recall(isa, sel as usize) {
            return (target, isa as *const ObjcClass, imp);
        }
    }
    resolve_slowly(target, sel)
}
#[cold]
fn resolve_slowly(target: *mut c_void, sel: *const c_char) -> (*mut c_void, *const ObjcClass, *const c_void) {
    let receiver = canonical_non_swift_objc_class(target as usize).map_or(target, |c| c as *mut c_void);
    let class = object_getClass(receiver);
    let now = age();
    let ready = initialize(receiver, class);
    let imp = class_getMethodImplementation(class, sel);
    let at = target as usize;
    if ready && receiver == target && at & 7 == 0 && at >= 0x1000 && at >> 63 == 0 {
        // SAFETY: as above.
        let isa = unsafe { *(at as *const usize) };
        // Only if the class follows from this word alone: not from what else is in the object.
        if isa == class as usize || canonical_objc_class(isa) == Some(class as usize) {
            remember(isa, sel as usize, now, imp);
        }
    }
    (receiver, class, imp)
}

// ---------------------------------------------------------------- Setting up a class

const DONE: u8 = 2;
/// How far a class is, as part of it.
#[derive(Default)]
pub struct Ready(AtomicU8);

/// Whether a class of the runtime's is set up; not known of others.
pub(crate) fn is_ready(c: *const ObjcClass) -> bool {
    // SAFETY: only a class of the runtime's is looked into.
    is_known_objc_class(c as usize) && unsafe { !(*c).is_meta && (*c).ready.0.load(Ordering::Acquire) == DONE }
}

struct UnderWay {
    by: Mutex<Option<HashMap<usize, ThreadId>>>,
    over: Condvar,
}
static UNDER_WAY: UnderWay = UnderWay { by: Mutex::new(None), over: Condvar::new() };

/// Sends `+initialize` to the class of who a message is for, and to those above it before,
/// once. While a class sets itself up it can be used by that thread; others wait. Says
/// whether it is done.
fn initialize(receiver: *mut c_void, class: *const ObjcClass) -> bool {
    if class.is_null() {
        return true;
    }
    // SAFETY: a class of the runtime's.
    let c = if unsafe { (*class).is_meta } {
        // A message to a class itself.
        let own = receiver as usize;
        if is_known_objc_class(own) { own as *const ObjcClass } else { canonical_objc_class(own).unwrap_or(0) as *const ObjcClass }
    } else {
        class
    };
    initialize_class(c)
}
pub fn initialize_class(c: *const ObjcClass) -> bool {
    if c.is_null() {
        return true;
    }
    // SAFETY: a class of the runtime's.
    let class = unsafe { &*c };
    if class.ready.0.load(Ordering::Acquire) == DONE || class.is_meta {
        return true;
    }
    let up = class.superclass;
    if up != c {
        initialize_class(crate::runtime::canonicalize_class_ptr(up));
    }
    let me = std::thread::current().id();
    {
        let mut by = UNDER_WAY.by.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if class.ready.0.load(Ordering::Acquire) == DONE {
                return true;
            }
            match by.get_or_insert_default().get(&(c as usize)) {
                Some(t) if *t == me => return false,
                Some(_) => by = UNDER_WAY.over.wait(by).unwrap_or_else(|e| e.into_inner()),
                None => break,
            }
        }
        by.get_or_insert_default().insert(c as usize, me);
    }
    // Over even if it throws.
    struct Over<'a>(&'a ObjcClass);
    impl Drop for Over<'_> {
        fn drop(&mut self) {
            self.0.ready.0.store(DONE, Ordering::Release);
            let mut by = UNDER_WAY.by.lock().unwrap_or_else(|e| e.into_inner());
            by.get_or_insert_default().remove(&(std::ptr::from_ref(self.0) as usize));
            drop(by);
            UNDER_WAY.over.notify_all();
        }
    }
    let _over = Over(class);
    // For Swift `@objc` classes with resilient fields (`InstanceSize == 0` at `raw_swift_cls + 0x30`),
    // run the class's Swift metadata accessor (`ClassDescriptor->AccessFunctionPtr(0)`) before
    // `+initialize` or `alloc`, matching Apple's `libobjc` realization of Swift classes so
    // `_swift_updateClassMetadata2` fills in `InstanceSize` and all `vpWvd` ivar offset globals.
    let raw_swift = class.raw_swift_cls;
    if raw_swift >= 0x10000 && raw_swift < 0x0000_8000_0000_0000 && (raw_swift & 7) == 0 {
        let data_bits = unsafe { *((raw_swift + 0x20) as *const usize) };
        let inst_size = unsafe { *((raw_swift + 0x30) as *const u32) };
        if (data_bits & 3) != 0 && inst_size == 0 {
            let desc = unsafe { *((raw_swift + 0x40) as *const usize) };
            if desc >= 0x10000 && desc < 0x0000_8000_0000_0000 && (desc & 3) == 0 {
                let dflags = unsafe { *(desc as *const u32) };
                if (dflags & 0x1f) == 16 && (dflags & 0x80) == 0 {
                    let access_rel = unsafe { *((desc + 12) as *const i32) };
                    if access_rel != 0 {
                        let access_fn = ((desc + 12) as isize + access_rel as isize) as usize;
                        if access_fn >= 0x10000 && access_fn < 0x0000_8000_0000_0000 {
                            crate::dispatch::dispatch_imp(
                                access_fn as *const c_void,
                                std::ptr::null_mut(),
                                std::ptr::null(),
                                0,
                                0,
                                0,
                                0,
                            );
                        }
                    }
                }
            }
        }
    }
    let sel = crate::selector::intern_sel("initialize");
    let imp = class_getMethodImplementation(class.isa, sel);
    if !imp.is_null() && imp != crate::runtime::nsobject_initialize as *const c_void {
        // Swift knows its classes by where they are in its own file.
        let own = if class.raw_swift_cls != 0 { class.raw_swift_cls as *mut c_void } else { c as *mut c_void };
        crate::dispatch::dispatch_imp(imp, own, sel, 0, 0, 0, 0);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::method::class_getInstanceMethod;
    use crate::runtime::*;
    use crate::selector::intern_sel;
    use std::sync::atomic::AtomicUsize;

    static LOG: Mutex<Vec<usize>> = Mutex::new(Vec::new());
    static ANSWER: AtomicUsize = AtomicUsize::new(0);
    extern "C-unwind" fn began(c: *mut c_void, _: *const c_char) {
        // It can use itself meanwhile.
        ANSWER.store(objc_msgSend(objc_alloc(c as *const ObjcClass), intern_sel("one"), 0, 0, 0, 0) as usize, Ordering::SeqCst);
        std::thread::sleep(std::time::Duration::from_millis(30));
        LOG.lock().unwrap().push(c as usize);
    }
    extern "C-unwind" fn one(_: *mut c_void, _: *const c_char) -> usize {
        1
    }
    extern "C-unwind" fn two(_: *mut c_void, _: *const c_char) -> usize {
        2
    }

    #[test]
    fn classes_begin_once_and_changed_methods_are_seen() {
        let make = |up: *const ObjcClass, name: &std::ffi::CStr| {
            let c = objc_allocateClassPair(up, name.as_ptr(), 0);
            objc_registerClassPair(c);
            c
        };
        let a = make(ns_object_class(), c"CacheTestA");
        class_addMethod(a, intern_sel("one"), one as *const c_void, std::ptr::null());
        class_addMethod(unsafe { (*a).isa } as *mut ObjcClass, intern_sel("initialize"), began as *const c_void, std::ptr::null());
        let b = make(a, c"CacheTestB");
        let b_at = b as usize;
        let ask = move || {
            let o = objc_msgSend(objc_msgSend(b_at as *mut c_void, intern_sel("alloc"), 0, 0, 0, 0), intern_sel("init"), 0, 0, 0, 0);
            // Whoever comes second waits for the first.
            assert_eq!(LOG.lock().unwrap().len(), 2);
            objc_msgSend(o, intern_sel("one"), 0, 0, 0, 0) as usize
        };
        let others: Vec<_> = (0..4).map(|_| std::thread::spawn(ask)).collect();
        assert!(others.into_iter().all(|t| t.join().unwrap() == 1));
        assert_eq!(*LOG.lock().unwrap(), [a as usize, b as usize]);
        assert_eq!(ANSWER.load(Ordering::SeqCst), 1);
        let o = objc_msgSend(b as *mut c_void, intern_sel("new"), 0, 0, 0, 0);
        let say = || objc_msgSend(o, intern_sel("one"), 0, 0, 0, 0) as usize;
        assert_eq!((say(), say()), (1, 1));
        crate::method::method_setImplementation(class_getInstanceMethod(a, intern_sel("one")), two as *const c_void);
        assert_eq!(say(), 2);
        class_addMethod(b, intern_sel("one"), one as *const c_void, std::ptr::null());
        assert_eq!(say(), 1);
        let t = std::time::Instant::now();
        for _ in 0..1_000_000 {
            say();
        }
        eprintln!("a million messages in {:?}", t.elapsed());
    }
}
