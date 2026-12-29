//! Shared parts of the AVFoundation classes: class definitions, per-object state that goes
//! away with its object, object references, Foundation values and blocks.

use obuntu_abi_foundation::collections::{nsarray_from_vec, nsdict_from_pairs};
use obuntu_abi_foundation::payload::get_class;
use obuntu_abi_foundation::strings::nsstring_from_str;
use obuntu_abi_foundation::values::{nsdata_from_bytes, nsnumber_bool, nsnumber_double, nsnumber_int};
use obuntu_abi_objc::runtime::{
    class_addMethod, class_add_class_method, class_getMethodImplementation, class_getSuperclass, objc_allocateClassPair,
    objc_autorelease, objc_getClass, objc_msgSend, objc_registerClassPair, objc_release, objc_retain, object_getClass, ObjcClass,
};
use obuntu_abi_objc::selector::intern_sel;
use obuntu_abi_objc::weak::{objc_destroyWeak, objc_initWeak, objc_loadWeakRetained};
use obuntu_bridge_audio::cf::{self, CFTypeRef};
pub use obuntu_bridge_audio::guest::{attach_thread, call_block, copy_block, release_block, run_on};
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CString};
use std::sync::{Arc, Mutex};

pub use crate::obj::lock;

pub type Imp = *const ();

// --- classes ---

/// Drops the state every [`States`] table keeps for an object.
static CLEANERS: Mutex<Vec<fn(u64)>> = Mutex::new(Vec::new());

extern "C-unwind" fn dealloc(this: u64, sel: *const c_char) {
    let cleaners = lock(&CLEANERS).clone();
    for clean in cleaners {
        clean(this);
    }
    // Continue below our classes. An app subclass's own implementation, which called this
    // one, comes first in the chain.
    let mut cls = object_getClass(this as *const c_void);
    while !cls.is_null() && class_getMethodImplementation(cls, sel) != dealloc as *const c_void {
        cls = class_getSuperclass(cls);
    }
    while !cls.is_null() && class_getMethodImplementation(cls, sel) == dealloc as *const c_void {
        cls = class_getSuperclass(cls);
    }
    if !cls.is_null() {
        let imp = class_getMethodImplementation(cls, sel);
        if !imp.is_null() {
            let f: extern "C" fn(u64, *const c_char) = unsafe { std::mem::transmute(imp) };
            f(this, sel);
        }
    }
}

pub fn class(name: &str) -> u64 {
    let c = CString::new(name).unwrap_or_default();
    objc_getClass(c.as_ptr()) as u64
}

/// Defines `name` with class and instance methods. Does nothing when `superclass` is missing
/// (a framework that is not loaded).
pub fn define(name: &str, superclass: &str, class_methods: &[(&str, Imp)], methods: &[(&str, Imp)]) {
    let sup = class(superclass) as *const ObjcClass;
    if sup.is_null() || class(name) != 0 {
        return;
    }
    let c = CString::new(name).unwrap_or_default();
    let cls = objc_allocateClassPair(sup, c.as_ptr(), 0);
    objc_registerClassPair(cls);
    class_addMethod(cls, intern_sel("dealloc"), dealloc as *const c_void, std::ptr::null());
    for (sel, imp) in methods {
        class_addMethod(cls, intern_sel(sel), *imp as *const c_void, std::ptr::null());
    }
    for (sel, imp) in class_methods {
        class_add_class_method(cls, intern_sel(sel), *imp as *const c_void);
    }
}

/// Adds methods to another framework's class, if that class exists.
pub fn extend(name: &str, class_methods: &[(&str, Imp)], methods: &[(&str, Imp)]) {
    let cls = class(name) as *mut ObjcClass;
    if cls.is_null() {
        return;
    }
    for (sel, imp) in methods {
        class_addMethod(cls, intern_sel(sel), *imp as *const c_void, std::ptr::null());
    }
    for (sel, imp) in class_methods {
        class_add_class_method(cls, intern_sel(sel), *imp as *const c_void);
    }
}

/// State of the objects of a class, by address, dropped when an object is deallocated.
/// Threads that outlive an object hold the `Arc` and find [`States::get`] empty.
pub struct States<T> {
    map: Mutex<Option<HashMap<u64, Arc<T>>>>,
}
impl<T: Default + Send + Sync> States<T> {
    pub const fn new() -> Self {
        States { map: Mutex::new(None) }
    }
    /// The object's state, created on first use.
    pub fn of(&self, this: u64) -> Arc<T> {
        lock(&self.map).get_or_insert_with(HashMap::new).entry(this).or_default().clone()
    }
    pub fn get(&self, this: u64) -> Option<Arc<T>> {
        lock(&self.map).as_ref()?.get(&this).cloned()
    }
    pub fn all(&self) -> Vec<(u64, Arc<T>)> {
        lock(&self.map).iter().flatten().map(|(o, t)| (*o, t.clone())).collect()
    }
    pub fn forget(&self, this: u64) {
        let old = lock(&self.map).as_mut().and_then(|m| m.remove(&this));
        drop(old);
    }
}
/// Registers tables to be cleaned when their objects go away.
#[macro_export]
macro_rules! forget_on_dealloc {
    ($($table:ident),*) => { $( $crate::avf::util::on_dealloc(|this| $table.forget(this)); )* };
}
pub fn on_dealloc(f: fn(u64)) {
    lock(&CLEANERS).push(f);
}

// --- references ---

/// An owned reference to an Objective-C object (possibly nil).
#[derive(Default)]
pub struct Strong(u64);
impl Strong {
    pub fn retain(o: u64) -> Strong {
        objc_retain(o as *mut c_void);
        Strong(o)
    }
    /// Takes over a reference the caller owns.
    pub fn owned(o: u64) -> Strong {
        Strong(o)
    }
    pub fn id(&self) -> u64 {
        self.0
    }
    /// Gives the reference to the caller.
    pub fn into_owned(mut self) -> u64 {
        std::mem::take(&mut self.0)
    }
}
impl Clone for Strong {
    fn clone(&self) -> Strong {
        Strong::retain(self.0)
    }
}
impl Drop for Strong {
    fn drop(&mut self) {
        if self.0 != 0 {
            objc_release(self.0 as *mut c_void);
        }
    }
}

/// A zeroing weak reference (delegates, back pointers).
pub struct Weak(Box<*mut c_void>);
unsafe impl Send for Weak {}
unsafe impl Sync for Weak {}
impl Weak {
    pub fn new(o: u64) -> Weak {
        let mut slot = Box::new(std::ptr::null_mut());
        objc_initWeak(&mut *slot, o as *mut c_void);
        Weak(slot)
    }
    /// The object, or nil when it is gone.
    pub fn load(&self) -> Strong {
        Strong(objc_loadWeakRetained(&*self.0 as *const *mut c_void as *mut *mut c_void) as u64)
    }
}
impl Default for Weak {
    fn default() -> Weak {
        Weak(Box::new(std::ptr::null_mut()))
    }
}
impl Drop for Weak {
    fn drop(&mut self) {
        objc_destroyWeak(&mut *self.0);
    }
}

/// An owned copy of a block.
#[derive(Default)]
pub struct Block(u64);
impl Block {
    pub fn copy(b: u64) -> Block {
        Block(copy_block(b))
    }
    pub fn id(&self) -> u64 {
        self.0
    }
    pub fn call(&self, args: &[u64]) -> u64 {
        call_block(self.0, args)
    }
}
impl Clone for Block {
    fn clone(&self) -> Block {
        Block::copy(self.0)
    }
}
impl Drop for Block {
    fn drop(&mut self) {
        release_block(self.0);
    }
}

// --- messages ---

pub fn send(o: u64, sel: &str, args: &[u64]) -> u64 {
    debug_assert!(args.len() <= 4);
    let a = |i: usize| args.get(i).copied().unwrap_or(0) as usize;
    objc_msgSend(o as *mut c_void, intern_sel(sel), a(0), a(1), a(2), a(3)) as u64
}
pub fn responds(o: u64, sel: &str) -> bool {
    o != 0 && send(o, "respondsToSelector:", &[intern_sel(sel) as u64]) & 0xff != 0
}
/// Releases the receiver of an initializer that fails.
pub fn release_self(this: u64) {
    objc_release(this as *mut c_void);
}
pub fn new_object(name: &str) -> Strong {
    Strong(send(class(name), "new", &[]))
}
pub fn autorelease(o: u64) -> u64 {
    objc_autorelease(o as *mut c_void) as u64
}
/// `[[cls alloc] init...]` result of a convenience constructor.
pub fn alloc(cls: u64) -> u64 {
    send(cls, "alloc", &[])
}
/// The one object of a class (`+sharedInstance`), created on first use.
pub fn singleton(slot: &Mutex<u64>, cls: u64) -> u64 {
    let mut g = lock(slot);
    if *g == 0 {
        *g = send(cls, "new", &[]);
    }
    *g
}

// --- Foundation values (autoreleased) ---

pub fn ns(s: &str) -> u64 {
    autorelease(nsstring_from_str(s) as u64)
}
pub fn text(o: u64) -> String {
    if o == 0 { String::new() } else { cf::str_text(o as CFTypeRef).unwrap_or_default() }
}
pub fn number(v: i64) -> u64 {
    autorelease(nsnumber_int(v) as u64)
}
pub fn number_f(v: f64) -> u64 {
    autorelease(nsnumber_double(v) as u64)
}
pub fn boolean(v: bool) -> u64 {
    autorelease(nsnumber_bool(v) as u64)
}
pub fn data(bytes: &[u8]) -> u64 {
    autorelease(nsdata_from_bytes(bytes) as u64)
}
pub fn array(items: &[u64]) -> u64 {
    autorelease(nsarray_from_vec(items.iter().map(|o| *o as *mut c_void).collect()) as u64)
}
pub fn array_of(items: &[Strong]) -> u64 {
    array(&items.iter().map(|s| s.id()).collect::<Vec<_>>())
}
pub fn array_items(a: u64) -> Vec<u64> {
    cf::arr_values(a as CFTypeRef).into_iter().map(|p| p as u64).collect()
}
pub fn dict(pairs: &[(&str, u64)]) -> u64 {
    autorelease(nsdict_from_pairs(pairs.iter().map(|(k, v)| (ns(k) as *mut c_void, *v as *mut c_void)).collect()) as u64)
}
/// Value of a settings dictionary (borrowed), or 0. `keys` are alternative names.
pub fn setting(d: u64, keys: &[&str]) -> u64 {
    keys.iter().map(|k| cf::dict_get_text(d as CFTypeRef, k) as u64).find(|v| *v != 0).unwrap_or(0)
}
pub fn setting_i64(d: u64, keys: &[&str]) -> Option<i64> {
    cf::num_as_i64(setting(d, keys) as CFTypeRef)
}

// --- errors and notifications ---

pub const ERR_UNKNOWN: i64 = -11800;
pub const ERR_SESSION_NOT_RUNNING: i64 = -11803;
pub const ERR_DEVICE_NOT_CONNECTED: i64 = -11814;
pub const ERR_DECODE_FAILED: i64 = -11821;
pub const ERR_FILE_FORMAT: i64 = -11828;
pub const ERR_DECODER_NOT_FOUND: i64 = -11833;
pub const ERR_NOT_AUTHORIZED: i64 = -11852;

/// An `AVFoundationErrorDomain` error (autoreleased).
pub fn error(code: i64, description: &str) -> u64 {
    let info = dict(&[("NSLocalizedDescription", ns(description))]);
    send(get_class("NSError") as u64, "errorWithDomain:code:userInfo:", &[ns("AVFoundationErrorDomain"), code as u64, info])
}
/// Stores an error where the caller asked for one.
pub fn set_error(slot: u64, code: i64, description: &str) {
    if slot != 0 {
        unsafe { *(slot as *mut u64) = error(code, description) };
    }
}
pub fn notify(name: &str, object: u64, info: u64) {
    let center = send(get_class("NSNotificationCenter") as u64, "defaultCenter", &[]);
    send(center, "postNotificationName:object:userInfo:", &[ns(name), object, info]);
}

/// Runs `f` on the main queue, where apps expect to hear about changes.
pub fn on_main(f: impl FnOnce() + Send + 'static) {
    run_on(obuntu_abi_darwin::sync::dispatch_get_main_queue() as u64, f);
}
/// Changes a property others may be observing.
pub fn change(o: u64, key: &str, f: impl FnOnce()) {
    send(o, "willChangeValueForKey:", &[ns(key)]);
    f();
    send(o, "didChangeValueForKey:", &[ns(key)]);
}

/// Prints a trace line when `OBUNTU_MAC_TRACE_MEDIA` is set.
pub fn trace(message: impl FnOnce() -> String) {
    if std::env::var_os("OBUNTU_MAC_TRACE_MEDIA").is_some() {
        eprintln!("[media] {}", message());
    }
}
