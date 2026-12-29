//! Core Foundation objects that other layers make as plain structures, such as images and colours.
//! `CFRetain` and `CFRelease` take any object, and so do the lists it may be put in: this knows
//! what each of these is and how it is counted.

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::Mutex;

pub struct Kind {
    /// What `CFGetTypeID` says.
    pub type_id: usize,
    pub retain: extern "C" fn(*mut c_void) -> *mut c_void,
    /// Has to call [`leave`] before the object is freed.
    pub release: extern "C" fn(*mut c_void),
}
/// A structure that is such an object.
pub trait Counted {
    const KIND: &'static Kind;
}

const SHARDS: usize = 64;
static ALL: [Mutex<Option<HashMap<usize, &'static Kind>>>; SHARDS] = [const { Mutex::new(None) }; SHARDS];
/// How many objects there are for each value of a hash of their addresses: most addresses that
/// are asked about are none of these, and that is told without a lock.
const SLOTS: usize = 1 << 16;
static SEEN: [AtomicU32; SLOTS] = [const { AtomicU32::new(0) }; SLOTS];

fn hash(p: usize) -> usize {
    (p >> 4).wrapping_mul(0x9e37_79b9_7f4a_7c15)
}
fn slot(p: usize) -> &'static AtomicU32 {
    &SEEN[hash(p) >> 48]
}
fn shard(p: usize) -> std::sync::MutexGuard<'static, Option<HashMap<usize, &'static Kind>>> {
    ALL[hash(p) >> 32 & (SHARDS - 1)].lock().unwrap_or_else(|e| e.into_inner())
}

/// Makes a structure an object, which the caller has one use of.
pub fn own<T: Counted>(v: T) -> *mut c_void {
    let p = Box::into_raw(Box::new(v)) as usize;
    if shard(p).get_or_insert_default().insert(p, T::KIND).is_none() {
        slot(p).fetch_add(1, Ordering::Release);
    }
    p as *mut c_void
}
/// An object is about to be freed.
pub fn leave(p: *mut c_void) {
    if slot(p as usize).load(Ordering::Acquire) == 0 {
        return;
    }
    if shard(p as usize).as_mut().is_some_and(|s| s.remove(&(p as usize)).is_some()) {
        slot(p as usize).fetch_sub(1, Ordering::Release);
    }
}
/// What something is, if it is one of these.
pub fn kind_of(p: *const c_void) -> Option<&'static Kind> {
    if slot(p as usize).load(Ordering::Acquire) == 0 {
        return None;
    }
    shard(p as usize).as_ref()?.get(&(p as usize)).copied()
}

/// A structure that says by itself how many uses there are of it.
pub trait Uses: Counted {
    fn uses(&self) -> &AtomicUsize;
}
/// `CFRetain` of such a structure.
pub extern "C" fn retain<T: Uses>(p: *mut c_void) -> *mut c_void {
    // SAFETY: called for what `own` made, by someone who has a use of it.
    unsafe { &*p.cast::<T>() }.uses().fetch_add(1, Ordering::Relaxed);
    p
}
/// `CFRelease` of such a structure.
pub extern "C" fn release<T: Uses>(p: *mut c_void) {
    // SAFETY: as above; with the last use gone nobody else has it.
    unsafe {
        if (*p.cast::<T>()).uses().fetch_sub(1, Ordering::AcqRel) == 1 {
            leave(p);
            drop(Box::from_raw(p.cast::<T>()));
        }
    }
}
/// A use of a structure, for as long as this is kept.
pub struct Hold<T: Uses>(*mut T);
impl<T: Uses> Hold<T> {
    /// `None` if it is no such structure, or is no more.
    pub fn of(p: *const c_void) -> Option<Hold<T>> {
        if slot(p as usize).load(Ordering::Acquire) == 0 {
            return None;
        }
        // It is not freed while this is locked, as it leaves the list first.
        let all = shard(p as usize);
        let kind = all.as_ref()?.get(&(p as usize))?;
        if kind.type_id != T::KIND.type_id {
            return None;
        }
        let v = p as *mut T;
        unsafe { &*v }.uses().try_update(Ordering::AcqRel, Ordering::Acquire, |n| (n > 0).then(|| n + 1)).ok()?;
        Some(Hold(v))
    }
    pub fn at(&self) -> *mut c_void {
        self.0.cast()
    }
}
impl<T: Uses> std::ops::Deref for Hold<T> {
    type Target = T;
    fn deref(&self) -> &T {
        // SAFETY: held.
        unsafe { &*self.0 }
    }
}
impl<T: Uses> Drop for Hold<T> {
    fn drop(&mut self) {
        release::<T>(self.0.cast());
    }
}
