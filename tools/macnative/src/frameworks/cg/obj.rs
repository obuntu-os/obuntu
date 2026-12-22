//! CF objects whose body is a Rust allocation. The header stays first so CFRetain works.

use crate::frameworks::corefoundation::cf::{self, CFTypeRef, ExtOps};
use std::sync::atomic::{AtomicU16, Ordering};

#[repr(C)]
pub struct Handle<T> {
    pub hdr: cf::Header,
    pub body: *mut T,
}

#[macro_export]
macro_rules! cg_type_id {
    ($slot:expr, $destroy:path, $equal:path, $hash:path, $describe:path) => {{
        static ID: ::std::sync::atomic::AtomicU16 = ::std::sync::atomic::AtomicU16::new(u16::MAX);
        let cur = ID.load(::std::sync::atomic::Ordering::Acquire);
        if cur != u16::MAX {
            cur
        } else {
            let id = $crate::frameworks::corefoundation::cf::register_ext(
                $slot,
                $crate::frameworks::corefoundation::cf::ExtOps {
                    destroy: $destroy,
                    equal: $equal,
                    hash: $hash,
                    describe: $describe,
                },
            );
            ID.store(id, ::std::sync::atomic::Ordering::Release);
            id
        }
    }};
}

pub fn adopt<T>(id: u16, body: T) -> CFTypeRef {
    let body = Box::into_raw(Box::new(body));
    cf::alloc_obj(Handle { hdr: cf::header(id, false, false), body }) as CFTypeRef
}

pub fn body<'a, T>(p: CFTypeRef, id: u16) -> Option<&'a T> {
    if p.is_null() || cf::type_id(p) != id as usize {
        return None;
    }
    let h = unsafe { &*(p as *const Handle<T>) };
    if h.body.is_null() {
        None
    } else {
        Some(unsafe { &*h.body })
    }
}

pub fn free<T>(p: CFTypeRef) {
    if p.is_null() {
        return;
    }
    let h = unsafe { Box::from_raw(p as *mut Handle<T>) };
    if !h.body.is_null() {
        unsafe { drop(Box::from_raw(h.body)) }
    }
}

pub fn retain(p: CFTypeRef) -> CFTypeRef {
    cf::retain(p)
}
pub fn release(p: CFTypeRef) {
    cf::release(p);
}

#[allow(dead_code)]
pub fn ptr_eq(a: CFTypeRef, b: CFTypeRef) -> bool {
    a == b
}
#[allow(dead_code)]
pub fn ptr_hash(p: CFTypeRef) -> u64 {
    p as u64
}
#[allow(dead_code)]
fn _use_atomic() -> AtomicU16 {
    AtomicU16::new(0)
}
#[allow(dead_code)]
fn _use_ops(o: ExtOps) -> ExtOps {
    o
}
#[allow(dead_code)]
fn _ord(o: Ordering) -> Ordering {
    o
}
