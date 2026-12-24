//! Pools of pixel buffers: the memory of one that is not used any more is given to the next.

use crate::pixels::{attribute, in_surface, surface_for, B, DONE};
use crate::surface;
use obuntu_abi_foundation::support::*;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

const TYPE_ID: usize = 302;
const CLASS: &str = "_ObuntuPixelBufferPool";
const BAD_ARGUMENT: i32 = -6661;
const TOO_MANY: i32 = -6689;
const BAD_ATTRIBUTES: i32 = -6682;

/// The surfaces of a pool that wait to be used again, and how many are with a buffer.
#[derive(Default)]
pub(crate) struct Shelf(Mutex<(Vec<usize>, usize)>);
impl Shelf {
    fn open(&self) -> std::sync::MutexGuard<'_, (Vec<usize>, usize)> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub(crate) fn put_back(&self, s: usize) {
        /// More than these are not kept.
        const MOST: usize = 16;
        let full = {
            let mut all = self.open();
            all.1 -= 1;
            all.0.push(s);
            if all.0.len() > MOST { Some(all.0.remove(0)) } else { None }
        };
        if let Some(s) = full {
            obuntu_abi_darwin::sysctl::cf_release(s as Id);
        }
    }
    /// One that nothing shows or keeps.
    fn take(&self) -> Option<usize> {
        let mut all = self.open();
        let free = |s: usize| surface::of(s as B).is_some_and(|x| !x.is_in_use()) && obuntu_abi_objc::runtime::objc_retain_count(s as B) == 1;
        let i = all.0.iter().position(|&s| free(s))?;
        Some(all.0.remove(i))
    }
    fn clear(&self) {
        let all = std::mem::take(&mut self.open().0);
        all.into_iter().for_each(|s| obuntu_abi_darwin::sysctl::cf_release(s as Id));
    }
}
impl Drop for Shelf {
    fn drop(&mut self) {
        self.clear();
    }
}

#[derive(Default)]
struct Pool {
    shelf: Arc<Shelf>,
    /// How the pool is, and how the buffers are to be.
    own: Held,
    buffers: Held,
}
fn pool_class() -> Id {
    static MADE: std::sync::Once = std::sync::Once::new();
    MADE.call_once(|| {
        obuntu_abi_foundation::init_foundation_classes();
        define::<Pool>(CLASS, "NSObject");
        obuntu_abi_foundation::toll_free::add_type(CLASS, TYPE_ID);
    });
    class(CLASS)
}
fn read<R>(p: B, usual: R, f: impl FnOnce(&mut Pool) -> R) -> R {
    if is_a(p as Id, CLASS) { with::<Pool, R>(p as Id, f) } else { usual }
}

extern "C" fn create(_: B, own: Id, buffers: Id, out: *mut Id) -> i32 {
    if out.is_null() {
        return BAD_ARGUMENT;
    }
    let copy = |d: Id| if d.is_null() { Held::default() } else { Held::new(objc_autorelease(send(d, "copy", &[]))) };
    let p = Pool { shelf: Default::default(), own: copy(own), buffers: copy(buffers) };
    unsafe { *out = obuntu_abi_foundation::payload::alloc_with_payload(pool_class() as *const _, Mutex::new(p)) };
    DONE
}
extern "C" fn create_buffer(a: B, p: B, out: *mut Id) -> i32 {
    create_buffer_with(a, p, NIL, out)
}
extern "C" fn create_buffer_with(_: B, p: B, more: Id, out: *mut Id) -> i32 {
    let Some((shelf, d)) = read(p, None, |p| Some((p.shelf.clone(), p.buffers.get()))) else { return BAD_ARGUMENT };
    if out.is_null() {
        return BAD_ARGUMENT;
    }
    let most = attribute(more, "BufferPoolAllocationThreshold").unwrap_or(i64::MAX);
    let known = shelf.take();
    let s = match known {
        Some(s) => s,
        None => {
            let there = { let all = shelf.open(); all.1 + all.0.len() };
            if there as i64 >= most {
                return TOO_MANY;
            }
            let get = |k: &str| attribute(d, k).and_then(|n| usize::try_from(n).ok());
            let (Some(w), Some(h), Some(f)) = (get("Width"), get("Height"), get("PixelFormatType")) else { return BAD_ATTRIBUTES };
            match surface_for(w, h, f as u32, d) {
                Ok(s) => s as usize,
                Err(e) => return e,
            }
        }
    };
    shelf.open().1 += 1;
    unsafe { *out = in_surface(s as Id, Some(Arc::downgrade(&shelf))) };
    DONE
}
extern "C" fn flush(p: B, _options: u64) {
    if let Some(s) = read(p, None, |p| Some(p.shelf.clone())) {
        s.clear();
    }
}
extern "C" fn attributes(p: B) -> Id {
    read(p, NIL, |p| p.own.get())
}
extern "C" fn buffer_attributes(p: B) -> Id {
    read(p, NIL, |p| p.buffers.get())
}
extern "C" fn retain(p: Id) -> Id {
    obuntu_abi_darwin::sysctl::cf_retain(p)
}
extern "C" fn release(p: Id) {
    if !p.is_null() {
        obuntu_abi_darwin::sysctl::cf_release(p);
    }
}
extern "C" fn type_id() -> usize {
    TYPE_ID
}

pub(crate) fn register(syms: &mut HashMap<&'static str, usize>) {
    pool_class();
    let all: &[(&'static str, P)] = &[
        ("_CVPixelBufferPoolCreate", create as P),
        ("_CVPixelBufferPoolCreatePixelBuffer", create_buffer as P),
        ("_CVPixelBufferPoolCreatePixelBufferWithAuxAttributes", create_buffer_with as P),
        ("_CVPixelBufferPoolFlush", flush as P),
        ("_CVPixelBufferPoolGetAttributes", attributes as P),
        ("_CVPixelBufferPoolGetPixelBufferAttributes", buffer_attributes as P),
        ("_CVPixelBufferPoolRetain", retain as P),
        ("_CVPixelBufferPoolRelease", release as P),
        ("_CVPixelBufferPoolGetTypeID", type_id as P),
    ];
    syms.extend(all.iter().map(|&(n, f)| (n, f as usize)));
}

#[cfg(test)]
mod tests {
    use super::*;
    #[allow(unused_imports)]
    use crate::surface::drop_id;
    use crate::formats::code;

    #[test]
    fn memory_is_used_again_when_nothing_shows_it() {
        let mut syms = HashMap::new();
        crate::register_symbols(&mut syms);
        let d = send(class("NSMutableDictionary"), "dictionary", &[]);
        let put = |d: Id, k: &str, n: i64| drop_id(send(d, "setObject:forKey:", &[obuntu_abi_foundation::values::nsnumber_int(n) as usize, text(k) as usize]));
        [("Width", 64), ("Height", 48), ("PixelFormatType", code(b"420v") as i64)].into_iter().for_each(|(k, n)| put(d, k, n));
        let mut p = NIL;
        assert_eq!(create(std::ptr::null(), NIL, d, &mut p), DONE);
        let surface_of: extern "C" fn(Id) -> Id = unsafe { std::mem::transmute(syms["_CVPixelBufferGetIOSurface"]) };
        let get = |more: Id| {
            let mut b = NIL;
            (create_buffer_with(std::ptr::null(), p, more, &mut b), b)
        };
        let (_, a) = get(NIL);
        let first = surface_of(a);
        release(a);
        let (_, b) = get(NIL);
        assert_eq!(surface_of(b), first);
        // The app has it still, so it is not written over.
        retain(first);
        release(b);
        let (_, c) = get(NIL);
        assert_ne!(surface_of(c), first);
        release(first);
        let few = send(class("NSMutableDictionary"), "dictionary", &[]);
        put(few, "BufferPoolAllocationThreshold", 2);
        let (_, e) = get(few);
        assert_eq!(surface_of(e), first);
        assert_eq!(get(few).0, TOO_MANY);
        // Buffers outlive their pool.
        release(p);
        release(c);
        assert!(surface::of(surface_of(e)).is_some());
        release(e);
    }
}
