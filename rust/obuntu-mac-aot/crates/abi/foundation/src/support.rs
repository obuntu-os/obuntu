//! What the modules that define classes in Rust have in common.

pub(crate) use crate::calendar::Held;
use crate::payload::{add_class_method, add_method, alloc_with_payload, get_class, payload_init_if_null, payload_ref};
use crate::strings::{nsstring_from_str, nsstring_to_string};
pub(crate) use obuntu_abi_objc::dispatch::{objc_autorelease, objc_retain};
use obuntu_abi_objc::runtime::{class_getMethodImplementation, objc_msgSend, objc_opt_isKindOfClass, object_getClass, ObjcClass};
use obuntu_abi_objc::selector::intern_sel;
use std::ffi::{c_char, c_void};
use std::sync::Mutex;

pub(crate) type Id = *mut c_void;
pub(crate) type Sel = *const c_char;
pub(crate) type P = *const c_void;
pub(crate) const NIL: Id = std::ptr::null_mut();
pub(crate) const NOT_FOUND: usize = isize::MAX as usize;

pub(crate) fn send(o: Id, m: &str, a: &[usize]) -> Id {
    let arg = |i: usize| a.get(i).copied().unwrap_or(0);
    objc_msgSend(o, intern_sel(m), arg(0), arg(1), arg(2), arg(3))
}
/// The answer of a method that gives a BOOL.
pub(crate) fn asks(o: Id, m: &str, a: &[usize]) -> bool {
    send(o, m, a) as usize & 0xff != 0
}
pub(crate) fn class(name: &str) -> Id {
    get_class(name) as Id
}
pub(crate) fn text(s: &str) -> Id {
    objc_autorelease(nsstring_from_str(s))
}
pub(crate) fn string(o: Id) -> Option<String> {
    if o.is_null() { None } else { nsstring_to_string(o) }
}
pub(crate) fn is_a(o: Id, class: &str) -> bool {
    !o.is_null() && objc_opt_isKindOfClass(o, get_class(class))
}
pub(crate) fn responds(o: Id, m: &str) -> bool {
    !o.is_null() && !class_getMethodImplementation(object_getClass(o), intern_sel(m)).is_null()
}
pub(crate) fn array(items: Vec<Id>) -> Id {
    objc_autorelease(crate::collections::nsarray_from_vec(items))
}
/// A new autoreleased object of a class whose state is `T`.
pub(crate) fn make<T: 'static>(class: Id, state: T) -> Id {
    objc_autorelease(alloc_with_payload(class as *const ObjcClass, Mutex::new(state)))
}
/// Reads or changes an object's state, which begins as its default.
pub(crate) fn with<T: Default + 'static, R>(o: Id, f: impl FnOnce(&mut T) -> R) -> R {
    let state = unsafe { payload_ref::<Mutex<T>>(o) }.or_else(|| unsafe { payload_init_if_null::<Mutex<T>>(o) }.map(|m| &*m));
    match state {
        Some(m) => f(&mut m.lock().unwrap_or_else(|e| e.into_inner())),
        None => f(&mut T::default()),
    }
}
pub(crate) extern "C" fn init<T: Default + 'static>(this: Id, _: Sel) -> Id {
    with::<T, _>(this, |_| ());
    this
}
pub(crate) extern "C" fn same(this: Id, _: Sel) -> Id {
    objc_retain(this)
}
/// Calls a block; its code is the third word.
pub(crate) fn call(block: Id, args: &[u64]) -> u64 {
    if block.is_null() {
        return 0;
    }
    let mut all = vec![block as u64];
    all.extend(args);
    obuntu_abi_darwin::guest_call::call_c(unsafe { *(block as *const usize).add(2) }, &all)
}
pub(crate) fn methods(c: Id, list: &[(&str, P)]) {
    list.iter().for_each(|&(s, f)| add_method(c as *mut ObjcClass, s, f));
}
pub(crate) fn class_methods(c: Id, list: &[(&str, P)]) {
    list.iter().for_each(|&(s, f)| add_class_method(c as *mut ObjcClass, s, f));
}
pub(crate) fn define<T: 'static>(name: &str, parent: &str) -> Id {
    crate::payload::define_class::<Mutex<T>>(name, get_class(parent)) as Id
}
/// Gives `c` the methods another class of ours has for the same state.
pub(crate) fn borrow(c: Id, from: &str, selectors: &[&str]) {
    for s in selectors {
        let f = class_getMethodImplementation(get_class(from), intern_sel(s));
        assert!(!f.is_null(), "{from} has no {s}");
        add_method(c as *mut ObjcClass, s, f);
    }
}
/// A reference that does not keep its object, and is nil once it is gone.
pub(crate) struct Weak(Box<Id>);
unsafe impl Send for Weak {}
unsafe impl Sync for Weak {}
impl Weak {
    pub(crate) fn new(o: Id) -> Weak {
        let mut place = Box::new(NIL);
        obuntu_abi_objc::weak::objc_initWeak(&mut *place, o);
        Weak(place)
    }
    /// The object, autoreleased, or nil.
    pub(crate) fn get(&self) -> Id {
        let o = obuntu_abi_objc::weak::objc_loadWeakRetained(&*self.0 as *const Id as *mut Id);
        if o.is_null() { NIL } else { objc_autorelease(o) }
    }
}
impl Default for Weak {
    fn default() -> Weak {
        Weak::new(NIL)
    }
}
impl Clone for Weak {
    fn clone(&self) -> Weak {
        Weak::new(self.get())
    }
}
impl Drop for Weak {
    fn drop(&mut self) {
        obuntu_abi_objc::weak::objc_destroyWeak(&mut *self.0);
    }
}
/// A block kept: one on the stack has to be copied.
pub(crate) fn keep_block(block: Id) -> Held {
    if block.is_null() { Held::default() } else { Held::new(objc_autorelease(obuntu_abi_objc::blocks::block_copy(block))) }
}
/// Runs `f` with what it autoreleases let go afterwards.
pub(crate) fn pooled<R>(f: impl FnOnce() -> R) -> R {
    let pool = obuntu_abi_objc::dispatch::objc_autoreleasePoolPush();
    let r = f();
    obuntu_abi_objc::dispatch::objc_autoreleasePoolPop(pool);
    r
}
/// Posts a notification here and now.
pub(crate) fn notify(name: &str, object: Id, info: Id) {
    let center = send(class("NSNotificationCenter"), "defaultCenter", &[]);
    send(center, "postNotificationName:object:userInfo:", &[text(name) as usize, object as usize, info as usize]);
}
