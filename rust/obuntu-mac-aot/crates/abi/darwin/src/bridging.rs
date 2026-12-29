//! Core Foundation's objects and Foundation's are the same to an app: either may be passed
//! where the other is meant. Foundation is a layer above this one and says here how one of its
//! objects is read as one of ours, and what to do as the app changes ours through it.

use crate::cf::CF_EXT_MAGIC;
use crate::sysctl::{is_valid_ptr, CF_MAGIC};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

pub struct Bridge {
    /// An object of ours with what one of Foundation's has in it; the same if it is not one.
    pub mirror: fn(*const c_void) -> *const c_void,
    /// The type of one of Foundation's objects, 0 if it has none here.
    pub type_id: fn(*const c_void) -> usize,
    /// Sends a message to one of its objects; `None` if it is not one.
    pub ask: fn(*const c_void, &str, &[usize]) -> Option<usize>,
    /// One of ours was changed as an object of Foundation's perhaps: brings that over.
    pub settle: fn(*const c_void),
    /// One of ours is about to be gone.
    pub gone: fn(*const c_void),
}
static BRIDGE: OnceLock<Bridge> = OnceLock::new();
/// Whether any of ours was used as one of Foundation's.
static USED: AtomicBool = AtomicBool::new(false);

pub fn set_bridge(b: Bridge) {
    let _ = BRIDGE.set(b);
}
pub fn is_used() {
    USED.store(true, Ordering::Release);
}

fn first_word(p: *const c_void) -> crate::sysctl::CfMagic {
    if is_valid_ptr(p) {
        unsafe { *(p as *const crate::sysctl::CfMagic) }
    } else {
        crate::sysctl::CfMagic(std::ptr::null())
    }
}
/// Whether it is one of the objects made here.
pub fn is_ours(p: *const c_void) -> bool {
    let w = first_word(p);
    w == CF_MAGIC || w == CF_EXT_MAGIC
}
/// Whether it can be changed; the word after an object's kind says so.
pub fn is_mutable(p: *const c_void) -> bool {
    is_ours(p) && unsafe { *(p as *const u32).add(3) } != 0
}
pub(crate) fn make_mutable(p: *mut c_void) -> *mut c_void {
    unsafe { *(p as *mut u32).add(3) = 1 };
    p
}

/// What to read in place of an object that was passed in.
pub(crate) fn readable(p: *const c_void) -> *const c_void {
    if !is_valid_ptr(p) {
        return p;
    }
    let Some(b) = BRIDGE.get() else { return p };
    if is_ours(p) {
        if USED.load(Ordering::Acquire) && is_mutable(p) {
            (b.settle)(p);
        }
        p
    } else if crate::cf_extra::is_const_cfstring(p) {
        p
    } else {
        (b.mirror)(p)
    }
}
/// The type of one of Foundation's objects; 0 for ours, which are not asked but read.
pub(crate) fn type_id(p: *const c_void) -> usize {
    if is_ours(p) {
        return 0;
    }
    if let Some(k) = crate::counted::kind_of(p) {
        return k.type_id;
    }
    BRIDGE.get().map_or(0, |b| (b.type_id)(p))
}
/// The answer to a message, if the object is one of Foundation's.
pub(crate) fn ask(p: *const c_void, message: &str, args: &[usize]) -> Option<usize> {
    if !is_valid_ptr(p) || is_ours(p) {
        return None;
    }
    BRIDGE.get().and_then(|b| (b.ask)(p, message, args))
}
/// The same for a change, which is made to one of ours otherwise.
pub(crate) fn told(p: *const c_void, message: &str, args: &[usize]) -> bool {
    if ask(p, message, args).is_some() {
        return true;
    }
    readable(p);
    false
}
pub(crate) fn gone(p: *const c_void) {
    if USED.load(Ordering::Acquire) {
        if let Some(b) = BRIDGE.get() {
            (b.gone)(p);
        }
    }
}

/// A new character set with the bits of a bitmap in it.
pub fn charset(bits: &[u8]) -> *mut c_void {
    let c = crate::cf_fd::cf_character_set_create_mutable(std::ptr::null());
    let set = unsafe { &*(c as *const crate::cf_fd::CfCharSetObj) };
    set.bitmap.lock().unwrap().iter_mut().zip(bits).for_each(|(a, b)| *a = *b);
    c
}
/// Puts other text in a string that can be changed.
pub fn put_text(p: *mut c_void, text: &str) {
    if is_mutable(p) && first_word(p) == CF_MAGIC {
        let o = unsafe { &mut *(p as *mut crate::sysctl::CfObject) };
        o.bytes = text.bytes().chain([0]).collect();
    }
}
/// The same for bytes.
pub fn put_data(p: *mut c_void, bytes: &[u8]) {
    if is_mutable(p) && first_word(p) == CF_MAGIC {
        unsafe { (*(p as *mut crate::sysctl::CfObject)).bytes = bytes.to_vec() };
    }
}
/// What an error of ours says of itself.
pub fn error_parts(p: *const c_void) -> Option<(String, isize, String)> {
    if first_word(p) != CF_EXT_MAGIC {
        return None;
    }
    let e = unsafe { &*(p as *const crate::cf::CfErrorObj) };
    (e.hdr.kind == crate::cf::KIND_ERROR).then(|| (e.domain.clone(), e.code, e.description.clone()))
}
/// A new error of ours.
pub fn error(domain: &str, code: isize, description: &str) -> *mut c_void {
    crate::cf_extra::cf_error_create_internal(domain, code, description)
}
