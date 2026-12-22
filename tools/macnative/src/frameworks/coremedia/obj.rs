//! Shared plumbing for CoreMedia's CF-typed objects, and CF-attachments (CMSetAttachment & co.).
//! CF extension slots used by av: 192 CMBlockBuffer, 193 CMFormatDescription, 194 CMSampleBuffer,
//! 195 CMClock, 196 CMTimebase, 197 CMSimpleQueue, 198 VTDecompressionSession, 199 VTCompressionSession,
//! 200 VTPixelTransferSession, 201..=209 AVFoundation / MediaPlayer / ScreenCaptureKit helpers.

#![allow(dead_code)]

use crate::frameworks::corefoundation::cf::{self, bridge, CFTypeRef};
use std::collections::HashMap;
use std::sync::Mutex;

#[repr(C)]
pub struct Obj<T> {
    pub hdr: cf::Header,
    pub v: T,
}

pub fn new<T>(id: u16, v: T) -> CFTypeRef {
    cf::alloc_obj(Obj { hdr: cf::header(id, false, false), v }) as CFTypeRef
}

pub fn get<'a, T>(p: CFTypeRef, id: u16) -> Option<&'a T> {
    if p.is_null() || cf::type_id(p) != id as usize {
        return None;
    }
    Some(unsafe { &(*(p as *const Obj<T>)).v })
}

/// # Safety
/// `p` must be an object created by [`new`] for `T`.
pub unsafe fn free<T>(p: CFTypeRef) {
    clear_attachments(p);
    drop(Box::from_raw(p as *mut Obj<T>));
}

pub fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn ptr_equal(a: CFTypeRef, b: CFTypeRef) -> bool {
    a == b
}
pub fn ptr_hash(p: CFTypeRef) -> u64 {
    p as u64
}

/// True for kCFAllocatorNull (memory the caller keeps owning).
pub fn is_null_allocator(a: CFTypeRef) -> bool {
    let cell = cf::resolve("_kCFAllocatorNull");
    match cell {
        Some(c) => unsafe { *(c as *const u64) == a as u64 && !a.is_null() },
        None => false,
    }
}
pub fn is_use_context_allocator(a: CFTypeRef) -> bool {
    let cell = cf::resolve("_kCFAllocatorUseContext");
    match cell {
        Some(c) => unsafe { *(c as *const u64) == a as u64 && !a.is_null() },
        None => false,
    }
}

// ----------------------------------------------------------------- attachments

#[derive(Clone, Copy)]
struct Ptr(CFTypeRef);
unsafe impl Send for Ptr {}
type Att = Vec<(String, Ptr, u32)>;
static ATTACH: Mutex<Option<HashMap<usize, Att>>> = Mutex::new(None);

pub fn set_attachment(target: CFTypeRef, key: &str, value: CFTypeRef, mode: u32) {
    if target.is_null() {
        return;
    }
    cf::retain(value);
    let mut g = lock(&ATTACH);
    let m = g.get_or_insert_with(HashMap::new).entry(target as usize).or_default();
    if let Some(e) = m.iter_mut().find(|(k, _, _)| k == key) {
        cf::release(e.1 .0);
        e.1 = Ptr(value);
        e.2 = mode;
    } else {
        m.push((key.to_string(), Ptr(value), mode));
    }
}
pub fn get_attachment(target: CFTypeRef, key: &str) -> Option<(CFTypeRef, u32)> {
    let g = lock(&ATTACH);
    g.as_ref()?.get(&(target as usize))?.iter().find(|(k, _, _)| k == key).map(|(_, v, m)| (v.0, *m))
}
pub fn remove_attachment(target: CFTypeRef, key: &str) {
    let mut g = lock(&ATTACH);
    if let Some(m) = g.as_mut().and_then(|m| m.get_mut(&(target as usize))) {
        if let Some(i) = m.iter().position(|(k, _, _)| k == key) {
            let (_, v, _) = m.remove(i);
            cf::release(v.0);
        }
    }
}
pub fn all_attachments(target: CFTypeRef) -> Vec<(String, CFTypeRef, u32)> {
    lock(&ATTACH).as_ref().and_then(|m| m.get(&(target as usize)).cloned()).unwrap_or_default().into_iter().map(|(k, v, m)| (k, v.0, m)).collect()
}
pub fn clear_attachments(target: CFTypeRef) {
    let removed = lock(&ATTACH).as_mut().and_then(|m| m.remove(&(target as usize)));
    for (_, v, _) in removed.unwrap_or_default() {
        cf::release(v.0);
    }
}

pub extern "C" fn CMSetAttachment(target: CFTypeRef, key: CFTypeRef, value: CFTypeRef, mode: u32) {
    if let Some(k) = bridge::str_text(key) {
        set_attachment(target, &k, value, mode);
    }
}
pub extern "C" fn CMGetAttachment(target: CFTypeRef, key: CFTypeRef, mode_out: *mut u32) -> CFTypeRef {
    let Some(k) = bridge::str_text(key) else { return std::ptr::null() };
    match get_attachment(target, &k) {
        Some((v, m)) => {
            if !mode_out.is_null() {
                unsafe { *mode_out = m };
            }
            v
        }
        None => std::ptr::null(),
    }
}
pub extern "C" fn CMRemoveAttachment(target: CFTypeRef, key: CFTypeRef) {
    if let Some(k) = bridge::str_text(key) {
        remove_attachment(target, &k);
    }
}
pub extern "C" fn CMRemoveAllAttachments(target: CFTypeRef) {
    clear_attachments(target);
}
pub extern "C" fn CMCopyDictionaryOfAttachments(_a: CFTypeRef, target: CFTypeRef, _mode: u32) -> CFTypeRef {
    let all = all_attachments(target);
    if all.is_empty() {
        return std::ptr::null();
    }
    let ks: Vec<CFTypeRef> = all.iter().map(|(k, _, _)| bridge::str_new(k, false)).collect();
    let vs: Vec<CFTypeRef> = all.iter().map(|(_, v, _)| *v).collect();
    let d = bridge::dict_from(&ks, &vs, false);
    for k in ks {
        cf::release(k);
    }
    d
}
pub extern "C" fn CMSetAttachments(target: CFTypeRef, dict: CFTypeRef, mode: u32) {
    for (k, v) in bridge::dict_pairs(dict) {
        if let Some(ks) = bridge::str_text(k) {
            set_attachment(target, &ks, v, mode);
        }
    }
}
pub extern "C" fn CMPropagateAttachments(src: CFTypeRef, dst: CFTypeRef) {
    for (k, v, m) in all_attachments(src) {
        if m != 0 {
            set_attachment(dst, &k, v, m);
        }
    }
}
