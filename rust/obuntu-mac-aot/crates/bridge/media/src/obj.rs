//! CoreMedia and VideoToolbox objects: Objective-C instances (so ARC, `NSArray` and block
//! captures manage them) that the CoreFoundation entry points also recognise, with CM
//! attachments.

use crate::cv;
use obuntu_abi_foundation::init_foundation_classes;
use obuntu_abi_foundation::payload::{alloc_with_payload, define_class, get_class, payload_ref};
use obuntu_abi_objc::runtime::{is_objc_instance, objc_release, objc_retain, objc_retain_count, ObjcClass};
use obuntu_bridge_audio::cf::{self, CFTypeRef};
use std::any::Any;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};

/// The media object types, in `CFTypeID` order.
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(usize)]
pub enum Kind {
    BlockBuffer,
    FormatDescription,
    SampleBuffer,
    Clock,
    Timebase,
    SimpleQueue,
    DecompressionSession,
    CompressionSession,
    PixelTransferSession,
    MemoryPool,
    PixelRotationSession,
    MultiPassStorage,
}

const NAMES: [&str; 12] = [
    "CMBlockBuffer", "CMFormatDescription", "CMSampleBuffer", "CMClock", "CMTimebase", "CMSimpleQueue",
    "VTDecompressionSession", "VTCompressionSession", "VTPixelTransferSession",
    "CMMemoryPool", "VTPixelRotationSession", "VTMultiPassStorage",
];
/// First `CFTypeID` of this module's types, clear of CoreFoundation's own small numbers.
const FIRST_TYPE_ID: usize = 0x4d00;

impl Kind {
    pub fn type_id(self) -> usize {
        FIRST_TYPE_ID + self as usize
    }
}

struct Media {
    body: Box<dyn Any + Send + Sync>,
    attachments: Mutex<Vec<Attachment>>,
}

struct Attachment {
    key: String,
    value: usize,
    mode: u32,
}

impl Drop for Attachment {
    fn drop(&mut self) {
        cf::release(self.value as CFTypeRef);
    }
}

pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn classes() -> &'static [usize; NAMES.len()] {
    static CLASSES: OnceLock<[usize; NAMES.len()]> = OnceLock::new();
    CLASSES.get_or_init(|| {
        init_foundation_classes();
        let root = get_class("NSObject");
        NAMES.map(|n| define_class::<Media>(n, root) as usize)
    })
}

pub fn new<T: Any + Send + Sync>(kind: Kind, v: T) -> CFTypeRef {
    let cls = classes()[kind as usize] as *const ObjcClass;
    alloc_with_payload(cls, Media { body: Box::new(v), attachments: Mutex::new(Vec::new()) })
}

fn media<'a>(p: CFTypeRef) -> Option<&'a Media> {
    kind_of(p)?;
    unsafe { payload_ref::<Media>(p) }
}

/// The Rust state of a media object of type `T`.
pub fn get<'a, T: Any>(p: CFTypeRef) -> Option<&'a T> {
    media(p)?.body.downcast_ref::<T>()
}

/// Which media type `p` is, if any: cheap enough for every `CFRetain`.
fn kind_of(p: CFTypeRef) -> Option<usize> {
    let addr = p as usize;
    if addr < 0x1000 || addr & 7 != 0 || addr >> 47 != 0 {
        return None;
    }
    let isa = unsafe { *(p as *const usize) };
    classes().iter().position(|c| *c == isa)
}

pub fn is_null_allocator(a: CFTypeRef) -> bool {
    !a.is_null() && a == obuntu_abi_darwin::cf_extra::K_CF_ALLOCATOR_NULL.0
}

// --- CoreFoundation's generic entry points ---

/// The CoreFoundation functions these wrap, for every other kind of object.
static NEXT: [AtomicUsize; 4] = [const { AtomicUsize::new(0) }; 4];
const RETAIN: usize = 0;
const RELEASE: usize = 1;
const TYPE_ID: usize = 2;
const RETAIN_COUNT: usize = 3;

fn next(which: usize, p: CFTypeRef) -> usize {
    let f = NEXT[which].load(Ordering::Relaxed);
    if f == 0 {
        return 0;
    }
    let f: extern "C" fn(CFTypeRef) -> usize = unsafe { std::mem::transmute(f) };
    f(p)
}

extern "C" fn cf_retain(p: CFTypeRef) -> usize {
    if kind_of(p).is_some() { objc_retain(p as *mut c_void) as usize } else { next(RETAIN, p) }
}
extern "C" fn cf_release(p: CFTypeRef) {
    if kind_of(p).is_some() {
        objc_release(p as *mut c_void);
    } else {
        next(RELEASE, p);
    }
}
extern "C" fn cf_get_type_id(p: CFTypeRef) -> usize {
    kind_of(p).map_or_else(|| next(TYPE_ID, p), |k| FIRST_TYPE_ID + k)
}
extern "C" fn cf_get_retain_count(p: CFTypeRef) -> usize {
    if kind_of(p).is_some() { objc_retain_count(p) as usize } else { next(RETAIN_COUNT, p) }
}

// --- attachments ---

/// Attachments of `target` are kept by the object itself, or by CoreVideo for its buffers.
fn attachments<'a>(target: CFTypeRef) -> Option<MutexGuard<'a, Vec<Attachment>>> {
    media(target).map(|m| lock(&m.attachments))
}

pub fn set_attachment(target: CFTypeRef, key: &str, value: CFTypeRef, mode: u32) {
    if value.is_null() {
        return remove_attachment(target, key);
    }
    let Some(mut list) = attachments(target) else {
        return cv::set_attachment(target, key, value, mode);
    };
    let new = Attachment { key: key.to_string(), value: cf::retain(value) as usize, mode };
    let old = match list.iter_mut().find(|a| a.key == key) {
        Some(slot) => Some(std::mem::replace(slot, new)),
        None => {
            list.push(new);
            None
        }
    };
    drop(list);
    drop(old);
}
/// The attachment (borrowed) and its propagation mode.
pub fn get_attachment(target: CFTypeRef, key: &str) -> Option<(CFTypeRef, u32)> {
    match attachments(target) {
        Some(list) => list.iter().find(|a| a.key == key).map(|a| (a.value as CFTypeRef, a.mode)),
        None => cv::get_attachment(target, key),
    }
}
pub fn remove_attachment(target: CFTypeRef, key: &str) {
    match attachments(target) {
        Some(mut list) => {
            let old = list.iter().position(|a| a.key == key).map(|i| list.remove(i));
            drop(list);
            drop(old);
        }
        None => cv::remove_attachment(target, key),
    }
}
fn all_attachments(target: CFTypeRef) -> Vec<(String, CFTypeRef, u32)> {
    attachments(target).map(|l| l.iter().map(|a| (a.key.clone(), a.value as CFTypeRef, a.mode)).collect()).unwrap_or_default()
}

pub extern "C" fn CMSetAttachment(target: CFTypeRef, key: CFTypeRef, value: CFTypeRef, mode: u32) {
    if let Some(k) = cf::str_text(key) {
        set_attachment(target, &k, value, mode);
    }
}
pub extern "C" fn CMGetAttachment(target: CFTypeRef, key: CFTypeRef, mode_out: *mut u32) -> CFTypeRef {
    let Some((v, mode)) = cf::str_text(key).and_then(|k| get_attachment(target, &k)) else { return std::ptr::null() };
    if !mode_out.is_null() {
        unsafe { *mode_out = mode };
    }
    v
}
pub extern "C" fn CMRemoveAttachment(target: CFTypeRef, key: CFTypeRef) {
    if let Some(k) = cf::str_text(key) {
        remove_attachment(target, &k);
    }
}
pub extern "C" fn CMRemoveAllAttachments(target: CFTypeRef) {
    let old = attachments(target).map(|mut l| std::mem::take(&mut *l));
    drop(old);
}
pub extern "C" fn CMCopyDictionaryOfAttachments(_a: CFTypeRef, target: CFTypeRef, mode: u32) -> CFTypeRef {
    let all: Vec<_> = all_attachments(target).into_iter().filter(|a| a.2 == mode).collect();
    if all.is_empty() {
        return std::ptr::null();
    }
    cf::dict_owned(all.iter().map(|(k, v, _)| (k.as_str(), cf::retain(*v))).collect())
}
pub extern "C" fn CMSetAttachments(target: CFTypeRef, dict: CFTypeRef, mode: u32) {
    for (k, v) in cf::dict_pairs(dict) {
        if let Some(k) = cf::str_text(k) {
            set_attachment(target, &k, v, mode);
        }
    }
}
/// kCMAttachmentMode_ShouldPropagate
pub const PROPAGATE: u32 = 1;
pub extern "C" fn CMPropagateAttachments(src: CFTypeRef, dst: CFTypeRef) {
    for (k, v, m) in all_attachments(src) {
        if m == PROPAGATE {
            set_attachment(dst, &k, v, m);
        }
    }
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    classes();
    let wrappers = [
        ("_CFRetain", cf_retain as *const () as usize),
        ("_CFRelease", cf_release as *const () as usize),
        ("_CFGetTypeID", cf_get_type_id as *const () as usize),
        ("_CFGetRetainCount", cf_get_retain_count as *const () as usize),
    ];
    for (i, (name, wrapper)) in wrappers.into_iter().enumerate() {
        if let Some(&prev) = syms.get(name).filter(|p| **p != wrapper) {
            NEXT[i].store(prev, Ordering::Relaxed);
            syms.insert(name, wrapper);
        }
    }
    let entries: &[(&'static str, *const ())] = &[
        ("_CMSetAttachment", CMSetAttachment as *const ()),
        ("_CMGetAttachment", CMGetAttachment as *const ()),
        ("_CMRemoveAttachment", CMRemoveAttachment as *const ()),
        ("_CMRemoveAllAttachments", CMRemoveAllAttachments as *const ()),
        ("_CMCopyDictionaryOfAttachments", CMCopyDictionaryOfAttachments as *const ()),
        ("_CMSetAttachments", CMSetAttachments as *const ()),
        ("_CMPropagateAttachments", CMPropagateAttachments as *const ()),
    ];
    syms.extend(entries.iter().map(|&(name, f)| (name, f as usize)));
}

/// Whether `p` is an Objective-C object other than a media object (an `NSError`, a layer...).
pub fn is_other_object(p: CFTypeRef) -> bool {
    kind_of(p).is_none() && is_objc_instance(p)
}

/// Gives `dst` the same attachments as `src`, whatever their propagation mode.
pub fn copy_attachments(src: CFTypeRef, dst: CFTypeRef) {
    for (k, v, m) in all_attachments(src) {
        set_attachment(dst, &k, v, m);
    }
}
