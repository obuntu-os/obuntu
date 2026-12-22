//! CoreFoundation runtime: object header, retain/release, and symbol lookup.
//!
//! Every heap object is `{ isa: u64, cfinfo: AtomicU64, ... }`. `cfinfo` holds
//! flags in bits 0..7 (bit 0 immortal, bit 1 mutable), the type id in bits 8..23,
//! and the retain count in bits 24.. . `isa` is 0 until Foundation registers a
//! toll-free class with [`set_toll_free_class`].

pub(crate) mod array;
pub(crate) mod bundle;
pub(crate) mod charset;
pub(crate) mod network;
pub mod bridge;
pub mod sec_bridge;
pub(crate) mod data;
mod date;
pub(crate) mod dict;
mod foreign;
mod error;
pub mod external;
mod locale;
mod machport;
mod notify;
pub(crate) mod number;
pub(crate) mod plist;
pub use plist::top_string as plist_top_string;
mod prefs;
mod prim;
mod runloop;
pub use runloop::{main_running as runloop_main_running, wake_main as wake_main_runloop};
mod set;
pub mod string;
pub(crate) mod url;
mod uuid;

use std::cell::RefCell;
use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering};

pub const FLAG_IMMORTAL: u64 = 1 << 0;
pub const FLAG_MUTABLE: u64 = 1 << 1;
const TYPE_SHIFT: u32 = 8;
const CF_MAGIC_MASK: u64 = (0x3f << 2) | (0xff << 24);
const CF_MAGIC_VAL: u64 = (0x2d << 2) | (0xcf << 24);
const RC_SHIFT: u32 = 32;
const RC_ONE: u64 = 1 << RC_SHIFT;

pub const TYPE_ALLOCATOR: u16 = 1;
pub const TYPE_NULL: u16 = 2;
pub const TYPE_BOOLEAN: u16 = 3;
pub const TYPE_NUMBER: u16 = 4;
pub const TYPE_DATA: u16 = 5;
pub const TYPE_DATE: u16 = 6;
/// 7 matches the type id baked into compiler constant-string flags (0x7c8 >> 8).
pub const TYPE_STRING: u16 = 7;
pub const TYPE_ARRAY: u16 = 8;
pub const TYPE_DICTIONARY: u16 = 9;
pub const TYPE_SET: u16 = 10;
pub const TYPE_URL: u16 = 11;
pub const TYPE_BUNDLE: u16 = 12;
pub const TYPE_UUID: u16 = 13;
pub const TYPE_ERROR: u16 = 14;
pub const TYPE_LOCALE: u16 = 15;
pub const TYPE_TIMEZONE: u16 = 16;
pub const TYPE_RUNLOOP: u16 = 17;
pub const TYPE_RL_SOURCE: u16 = 18;
pub const TYPE_RL_TIMER: u16 = 19;
pub const TYPE_RL_OBSERVER: u16 = 20;
pub const TYPE_NOTIFICATION: u16 = 21;
/// First type id reserved for framework objects (SecKey, IOSurface, …).
pub const TYPE_EXT_BASE: u16 = 22;
const TYPE_MAX: u16 = 48;
/// CFMachPort: outside both the Security/IOKit range (22..=48) and the CG/CT range (64..=127).
pub const TYPE_MACH_PORT: u16 = 50;
pub const TYPE_FILE_DESCRIPTOR: u16 = 51;
/// Extension types registered through [`register_ext`]; kept clear of the Security/IOKit
/// external range (TYPE_EXT_BASE..=TYPE_MAX). Slots (0-based from TYPE_EXT_LO) are owned
/// per framework group so parallel work never collides:
///   0..=63     CoreGraphics / CoreText
///   64..=127   AppKit (+ NSImage/NSColor/NSFont-backed CF objects)
///   128..=191  WebKit replacement (WKWebView over BiDi) + JavaScriptCore (QuickJS)
///   192..=255  Audio / video (CoreAudio, AudioToolbox, AVFoundation, CoreMedia, VideoToolbox)
///   256..=319  System services (SystemConfiguration, LaunchServices, DiskArbitration,
///              Carbon/HIToolbox/TIS, ApplicationServices/AX, printing)
///   320..=383  Chromium-support sweep (CFMessagePort, CFStream, CFSocket, …)
///   384..=447  QuartzCore / Metal / CoreVideo / IOSurface extras
///   448..=959  unassigned
pub const TYPE_EXT_LO: u16 = 64;
pub const TYPE_EXT_HI: u16 = 1023;

pub type CFTypeRef = *const c_void;
pub type CFIndex = i64;
pub type Boolean = u8;

#[repr(C)]
pub struct Header {
    pub isa: u64,
    pub cfinfo: AtomicU64,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CFRange {
    pub location: CFIndex,
    pub length: CFIndex,
}

pub const NOT_FOUND: CFIndex = -1;

extern "C" {
    fn malloc(n: usize) -> *mut c_void;
    fn realloc(p: *mut c_void, n: usize) -> *mut c_void;
    fn free(p: *mut c_void);
}

pub(crate) fn libc_malloc(n: usize) -> *mut c_void {
    crate::libsystem::mac_malloc(n)
}
pub(super) fn libc_realloc(p: *mut c_void, n: usize) -> *mut c_void {
    crate::libsystem::mac_realloc(p, n)
}
pub(crate) fn libc_free(p: *mut c_void) {
    if !p.is_null() {
        crate::libsystem::mac_free(p)
    }
}

/// Objective-C class stamped into `isa` for a toll-free type. Index 0 is unused.
static TOLL_FREE: [AtomicU64; 32] = [const { AtomicU64::new(0) }; 32];
static TOLL_FREE_MUTABLE: [AtomicU64; 32] = [const { AtomicU64::new(0) }; 32];

/// Register the Objective-C class that should answer messages for this CoreFoundation type.
/// `mutable` is the class used when the object is created mutable (`NSMutableString` and the like).
pub fn set_toll_free_class(type_id: u16, class: u64, mutable_class: u64) {
    if (type_id as usize) < TOLL_FREE.len() {
        if class != 0 {
            TOLL_FREE[type_id as usize].store(class, Ordering::Release);
            // Retroactively stamp static immortal singletons that may have been initialized
            // during Mach-O symbol binding before Foundation registered toll-free classes.
            unsafe {
                if type_id == TYPE_BOOLEAN {
                    *(prim::true_obj() as *mut u64) = class;
                    *(prim::false_obj() as *mut u64) = class;
                } else if type_id == TYPE_NULL {
                    *(prim::null_obj() as *mut u64) = class;
                }
            }
        }
        if mutable_class != 0 {
            TOLL_FREE_MUTABLE[type_id as usize].store(mutable_class, Ordering::Release);
        }
    }
}

pub fn toll_free_class(type_id: u16, mutable: bool) -> u64 {
    if (type_id as usize) >= TOLL_FREE.len() {
        return 0;
    }
    if mutable {
        let m = TOLL_FREE_MUTABLE[type_id as usize].load(Ordering::Acquire);
        if m != 0 {
            return m;
        }
    }
    TOLL_FREE[type_id as usize].load(Ordering::Acquire)
}

pub(crate) fn header(type_id: u16, immortal: bool, mutable: bool) -> Header {
    let flags = u64::from(immortal) | (u64::from(mutable) << 1);
    let rc = if immortal { 0 } else { 1 };
    Header {
        isa: toll_free_class(type_id, mutable),
        cfinfo: AtomicU64::new(flags | CF_MAGIC_VAL | ((type_id as u64) << TYPE_SHIFT) | (rc << RC_SHIFT)),
    }
}

fn is_tagged(p: CFTypeRef) -> bool {
    (p as usize) & 1 != 0
}

fn is_toll_free_isa(isa: u64) -> bool {
    if isa == 0 {
        return false;
    }
    for slot in &TOLL_FREE {
        if slot.load(Ordering::Relaxed) == isa {
            return true;
        }
    }
    for slot in &TOLL_FREE_MUTABLE {
        if slot.load(Ordering::Relaxed) == isa {
            return true;
        }
    }
    false
}

pub(crate) fn alloc_obj<T>(v: T) -> *mut T {
    Box::into_raw(Box::new(v))
}

fn info_word(p: *const c_void) -> u64 {
    unsafe { (*(p as *const Header)).cfinfo.load(Ordering::Relaxed) }
}

fn our_type(w: u64) -> Option<u16> {
    if (w & CF_MAGIC_MASK) != CF_MAGIC_VAL {
        return None;
    }
    let tid = ((w >> TYPE_SHIFT) & 0xffff) as u16;
    if tid == 0 || (tid > TYPE_MAX && tid != TYPE_MACH_PORT && tid != TYPE_FILE_DESCRIPTOR && !ext_range(tid)) {
        return None;
    }
    Some(tid)
}

fn ext_range(tid: u16) -> bool {
    (TYPE_EXT_LO..=TYPE_EXT_HI).contains(&tid)
}

/// Drop / equality hooks for a framework type that lives in the CF header layout.
#[derive(Clone, Copy)]
pub struct ExtOps {
    pub destroy: fn(CFTypeRef),
    pub equal: fn(CFTypeRef, CFTypeRef) -> bool,
    pub hash: fn(CFTypeRef) -> u64,
    pub describe: fn(CFTypeRef) -> String,
}

const EXT_N: usize = (TYPE_EXT_HI - TYPE_EXT_LO + 1) as usize;
static EXT: std::sync::Mutex<[Option<ExtOps>; EXT_N]> = std::sync::Mutex::new([None; EXT_N]);

/// Register `slot` (0-based from [`TYPE_EXT_LO`]). Returns the CF type id.
pub fn register_ext(slot: u16, ops: ExtOps) -> u16 {
    let id = TYPE_EXT_LO.saturating_add(slot);
    if !ext_range(id) {
        return 0;
    }
    let mut g = EXT.lock().unwrap_or_else(|e| e.into_inner());
    g[(id - TYPE_EXT_LO) as usize] = Some(ops);
    id
}

fn ext_get(id: u16) -> Option<ExtOps> {
    if !ext_range(id) {
        return None;
    }
    let g = EXT.lock().unwrap_or_else(|e| e.into_inner());
    g[(id - TYPE_EXT_LO) as usize]
}

/// Type id of a live object. Constant CFStrings report the string type id.
pub fn type_id(p: CFTypeRef) -> usize {
    let a = p as usize;
    if a < 0x1000_0000 || a >= 0x0000_8000_0000_0000 || is_tagged(p) {
        return 0;
    }
    if string::is_const_string(p) {
        return TYPE_STRING as usize;
    }
    our_type(info_word(p)).unwrap_or(0) as usize
}

pub(super) fn is_mutable(p: CFTypeRef) -> bool {
    !p.is_null() && !is_tagged(p) && !string::is_const_string(p) && our_type(info_word(p)).is_some() && info_word(p) & FLAG_MUTABLE != 0
}

pub(super) fn is_immortal(p: CFTypeRef) -> bool {
    if p.is_null() || is_tagged(p) {
        return false;
    }
    if string::is_const_string(p) {
        return true;
    }
    let w = info_word(p);
    our_type(w).is_some() && w & FLAG_IMMORTAL != 0
}

/// Makes one of CF's own objects immortal: retain and release no longer change it, so it can
/// stand for a process-wide constant such as `__NSDictionary0__struct`.
pub fn make_immortal(p: CFTypeRef) -> CFTypeRef {
    if p.is_null() || is_tagged(p) || string::is_const_string(p) || our_type(info_word(p)).is_none() {
        return p;
    }
    let h = unsafe { &*(p as *const Header) };
    h.cfinfo.fetch_or(FLAG_IMMORTAL, Ordering::AcqRel);
    p
}

/// Retain. Null and immortal objects (constants, constant strings) are unchanged.
/// Pure Objective-C objects stored in CF/NS collections delegate to `objc_retain`.
pub fn retain(p: CFTypeRef) -> CFTypeRef {
    if p.is_null() || is_tagged(p) || string::is_const_string(p) {
        return p;
    }
    let h = unsafe { &*(p as *const Header) };
    let w = h.cfinfo.load(Ordering::Relaxed);
    if our_type(w).is_none() {
        let isa = h.isa;
        if !is_toll_free_isa(isa) && crate::frameworks::objc::class_is_registered(isa) {
            return crate::frameworks::objc::retain_object(p as u64) as CFTypeRef;
        }
        return p;
    }
    if w & FLAG_IMMORTAL != 0 {
        return p;
    }
    h.cfinfo.fetch_add(RC_ONE, Ordering::Relaxed);
    p
}

/// Atomically retain `p` only if its retain count is still non-zero (or immortal).
/// Returns `None` if the object is already mid-teardown (`rc == 0`), preventing
/// lookup-table resurrection races.
pub fn try_retain(p: CFTypeRef) -> Option<CFTypeRef> {
    if p.is_null() {
        return None;
    }
    if is_tagged(p) || string::is_const_string(p) {
        return Some(p);
    }
    let h = unsafe { &*(p as *const Header) };
    loop {
        let w = h.cfinfo.load(Ordering::Acquire);
        if our_type(w).is_none() {
            return Some(retain(p));
        }
        if w & FLAG_IMMORTAL != 0 {
            return Some(p);
        }
        let rc = w >> RC_SHIFT;
        if rc == 0 {
            return None;
        }
        if h.cfinfo.compare_exchange_weak(w, w + RC_ONE, Ordering::AcqRel, Ordering::Acquire).is_ok() {
            return Some(p);
        }
    }
}

/// Release. The object is freed when the retain count drops to zero.
/// Pure Objective-C objects stored in CF/NS collections delegate to `objc_release`.
pub fn release(p: CFTypeRef) {
    if p.is_null() || is_tagged(p) || string::is_const_string(p) {
        return;
    }
    let h = unsafe { &*(p as *const Header) };
    loop {
        let w = h.cfinfo.load(Ordering::Acquire);
        if our_type(w).is_none() {
            let isa = h.isa;
            if !is_toll_free_isa(isa) && crate::frameworks::objc::class_is_registered(isa) {
                crate::frameworks::objc::release_object(p as u64);
            }
            return;
        }
        if w & FLAG_IMMORTAL != 0 {
            return;
        }
        let rc = w >> RC_SHIFT;
        if rc == 0 {
            return;
        }
        let next = if rc == 1 { w & (RC_ONE - 1) } else { w - RC_ONE };
        if h.cfinfo.compare_exchange(w, next, Ordering::AcqRel, Ordering::Acquire).is_ok() {
            if rc == 1 {
                destroy(p);
            }
            return;
        }
    }
}

fn destroy(p: CFTypeRef) {
    let tid = type_id(p) as u16;
    if ext_range(tid) {
        if let Some(op) = ext_get(tid) {
            (op.destroy)(p);
        }
        return;
    }
    match tid {
        TYPE_ALLOCATOR | TYPE_NULL | TYPE_BOOLEAN => prim::destroy(p),
        TYPE_NUMBER => number::destroy(p),
        TYPE_DATA => data::destroy(p),
        TYPE_DATE => date::destroy(p),
        TYPE_STRING => string::destroy(p),
        TYPE_ARRAY => array::destroy(p),
        TYPE_DICTIONARY => dict::destroy(p),
        TYPE_SET => set::destroy(p),
        TYPE_URL => url::destroy(p),
        TYPE_BUNDLE => bundle::destroy(p),
        TYPE_UUID => uuid::destroy(p),
        TYPE_ERROR => error::destroy(p),
        TYPE_LOCALE | TYPE_TIMEZONE => locale::destroy(p),
        TYPE_RUNLOOP | TYPE_RL_SOURCE | TYPE_RL_TIMER | TYPE_RL_OBSERVER | TYPE_FILE_DESCRIPTOR => runloop::destroy(p),
        TYPE_NOTIFICATION => notify::destroy(p),
        TYPE_MACH_PORT => machport::destroy(p),
        tid if tid >= TYPE_EXT_BASE && tid <= TYPE_MAX => external::destroy(p),
        _ => {}
    }
}

pub(super) fn retain_count(p: CFTypeRef) -> CFIndex {
    if p.is_null() {
        return 0;
    }
    if is_immortal(p) {
        return CFIndex::MAX;
    }
    (info_word(p) >> RC_SHIFT) as CFIndex
}

pub fn equal(a: CFTypeRef, b: CFTypeRef) -> bool {
    if a == b {
        return true;
    }
    if a.is_null() || b.is_null() {
        return false;
    }
    let ta = literal_type_id(a);
    let tb = literal_type_id(b);
    if ta == 0 || ta != tb {
        return false;
    }
    if ext_range(ta as u16) {
        return ext_get(ta as u16).map(|o| (o.equal)(a, b)).unwrap_or(false);
    }
    match ta as u16 {
        TYPE_STRING => string::equal(a, b),
        TYPE_NUMBER => number::equal(a, b),
        TYPE_BOOLEAN => prim::bool_value(a) == prim::bool_value(b),
        TYPE_DATA => data::equal(a, b),
        TYPE_ARRAY => array::equal(a, b),
        TYPE_DICTIONARY => dict::equal(a, b),
        TYPE_SET => set::equal(a, b),
        TYPE_DATE => date::equal(a, b),
        TYPE_URL => url::equal(a, b),
        TYPE_UUID => uuid::equal(a, b),
        TYPE_NULL => true,
        TYPE_ERROR => error::equal(a, b),
        _ => false,
    }
}

pub(super) fn hash_bytes(data: &[u8]) -> u64 {
    let mut h = 0xcbf29ce484222325u64;
    for &b in data {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

pub fn hash(p: CFTypeRef) -> u64 {
    hash_obj(p)
}

pub(super) fn hash_obj(p: CFTypeRef) -> u64 {
    if p.is_null() {
        return 0;
    }
    match literal_type_id(p) as u16 {
        TYPE_STRING => string::hash(p),
        TYPE_NUMBER => number::hash(p),
        TYPE_BOOLEAN => u64::from(prim::bool_value(p)),
        TYPE_DATA => data::hash(p),
        TYPE_ARRAY => array::hash(p),
        TYPE_DICTIONARY => dict::hash(p),
        TYPE_SET => set::hash(p),
        TYPE_DATE => date::hash(p),
        TYPE_URL => url::hash(p),
        TYPE_UUID => uuid::hash(p),
        TYPE_NULL => 0,
        tid if ext_range(tid) => ext_get(tid).map(|o| (o.hash)(p)).unwrap_or(p as u64),
        _ => p as u64,
    }
}

pub(super) fn mix(h: u64, v: u64) -> u64 {
    h.wrapping_mul(0x100000001b3) ^ v
}

pub fn describe(p: CFTypeRef) -> String {
    describe_depth(p, 0)
}

pub(super) fn describe_depth(p: CFTypeRef, depth: u32) -> String {
    if p.is_null() {
        return "(null)".into();
    }
    if depth > 8 {
        return "...".into();
    }
    match literal_type_id(p) as u16 {
        TYPE_STRING => string::describe(p),
        TYPE_NUMBER => number::describe(p),
        TYPE_BOOLEAN => {
            if prim::bool_value(p) {
                "true".into()
            } else {
                "false".into()
            }
        }
        TYPE_DATA => data::describe(p),
        TYPE_ARRAY => array::describe(p, depth),
        TYPE_DICTIONARY => dict::describe(p, depth),
        TYPE_SET => set::describe(p, depth),
        TYPE_DATE => date::describe(p),
        TYPE_URL => url::describe(p),
        TYPE_UUID => uuid::describe(p),
        TYPE_NULL => "null".into(),
        TYPE_ERROR => error::describe(p),
        TYPE_BUNDLE => bundle::describe(p),
        TYPE_LOCALE => locale::describe_locale(p),
        TYPE_TIMEZONE => locale::describe_tz(p),
        tid if ext_range(tid) => ext_get(tid).map(|o| (o.describe)(p)).unwrap_or_else(|| format!("<CFType {:p}>", p)),
        tid if tid >= TYPE_EXT_BASE && tid <= TYPE_MAX => external::describe(p),
        _ => format!("<CFType {:p}>", p),
    }
}

/// Text inserted by the `%@` format specifier. Strings contribute their characters.
pub(super) fn format_object(p: CFTypeRef) -> String {
    if p.is_null() {
        return "(null)".into();
    }
    if type_id(p) == TYPE_STRING as usize {
        return string::to_string(p).unwrap_or_default();
    }
    describe(p)
}

thread_local! {
    static AUTORELEASE: RefCell<Vec<CFTypeRef>> = const { RefCell::new(Vec::new()) };
}

pub(super) fn drain_autorelease() {
    let pending = AUTORELEASE.with(|p| std::mem::take(&mut *p.borrow_mut()));
    for obj in pending {
        release(obj);
    }
}

/// A static pointer cell. Mach-O binds of `const CFTypeRef kCF…` receive the address
/// of the cell; the running program then loads the object pointer stored inside it.
pub(super) fn export_cell(cell: &'static AtomicU64, obj: CFTypeRef) -> u64 {
    cell.store(obj as u64, Ordering::Release);
    cell as *const AtomicU64 as u64
}

pub(super) fn load_cell(cell: &'static AtomicU64) -> CFTypeRef {
    cell.load(Ordering::Acquire) as CFTypeRef
}

/// Resolve a Mach-O symbol name (leading underscore included, as the loader presents it).
pub fn resolve(name: &str) -> Option<u64> {
    let n = name.strip_prefix('_').unwrap_or(name);
    lookup(n)
}

fn lookup(n: &str) -> Option<u64> {
    match n {
        "CFRetain" => Some(cf_retain as u64),
        "CFRelease" => Some(cf_release as u64),
        "CFAutorelease" => Some(cf_autorelease as u64),
        "CFGetRetainCount" => Some(cf_get_retain_count as u64),
        "CFGetTypeID" => Some(cf_get_type_id as u64),
        "CFEqual" => Some(cf_equal as u64),
        "CFHash" => Some(cf_hash as u64),
        "CFCopyDescription" => Some(cf_copy_description as u64),
        "CFCopyTypeIDDescription" => Some(cf_copy_type_id_description as u64),
        "CFMakeCollectable" => Some(cf_make_collectable as u64),
        "CFGetAllocator" => Some(cf_get_allocator as u64),
        "CFShow" => Some(cf_show as u64),
        _ => None,
    }
    .or_else(|| string::lookup(n))
    .or_else(|| prim::lookup(n))
    .or_else(|| number::lookup(n))
    .or_else(|| data::lookup(n))
    .or_else(|| array::lookup(n))
    .or_else(|| dict::lookup(n))
    .or_else(|| set::lookup(n))
    .or_else(|| date::lookup(n))
    .or_else(|| url::lookup(n))
    .or_else(|| plist::lookup(n))
    .or_else(|| bundle::lookup(n))
    .or_else(|| prefs::lookup(n))
    .or_else(|| runloop::lookup(n))
    .or_else(|| machport::lookup(n))
    .or_else(|| notify::lookup(n))
    .or_else(|| uuid::lookup(n))
    .or_else(|| locale::lookup(n))
    .or_else(|| error::lookup(n))
    .or_else(|| charset::lookup(n))
    .or_else(|| network::lookup(n))
}

pub(super) unsafe extern "C" fn cf_retain(p: CFTypeRef) -> CFTypeRef {
    retain(p)
}
pub(super) unsafe extern "C" fn cf_release(p: CFTypeRef) {
    release(p)
}
pub(super) unsafe extern "C" fn cf_autorelease(p: CFTypeRef) -> CFTypeRef {
    if !p.is_null() && !is_immortal(p) {
        AUTORELEASE.with(|pool| pool.borrow_mut().push(p));
    }
    p
}
pub(super) unsafe extern "C" fn cf_get_retain_count(p: CFTypeRef) -> CFIndex {
    retain_count(p)
}
pub(super) unsafe extern "C" fn cf_get_type_id(p: CFTypeRef) -> usize {
    bridged_type_id(p)
}

/// `type_id`, plus the CF type of an NSArray / NSDictionary that keeps its own storage (constant
/// literals, program subclasses): what `CFGetTypeID` answers for them on macOS.
pub(crate) fn bridged_type_id(p: CFTypeRef) -> usize {
    match type_id(p) {
        0 => foreign::bridged_type(p) as usize,
        t => t,
    }
}

/// `type_id`, plus constant `@[...]` / `@{...}` literals; never sends a message, so hashing,
/// equality and descriptions of arbitrary objects stay cheap.
fn literal_type_id(p: CFTypeRef) -> usize {
    match type_id(p) {
        0 => foreign::literal_type(p) as usize,
        t => t,
    }
}
pub(super) unsafe extern "C" fn cf_equal(a: CFTypeRef, b: CFTypeRef) -> Boolean {
    u8::from(equal(a, b))
}
pub(super) unsafe extern "C" fn cf_hash(p: CFTypeRef) -> u64 {
    hash_obj(p)
}
pub(super) unsafe extern "C" fn cf_copy_description(p: CFTypeRef) -> CFTypeRef {
    string::from_str(&describe(p))
}
pub(super) unsafe extern "C" fn cf_copy_type_id_description(tid: usize) -> CFTypeRef {
    let name = match tid as u16 {
        TYPE_ALLOCATOR => "CFAllocator",
        TYPE_NULL => "CFNull",
        TYPE_BOOLEAN => "CFBoolean",
        TYPE_NUMBER => "CFNumber",
        TYPE_DATA => "CFData",
        TYPE_DATE => "CFDate",
        TYPE_STRING => "CFString",
        TYPE_ARRAY => "CFArray",
        TYPE_DICTIONARY => "CFDictionary",
        TYPE_SET => "CFSet",
        TYPE_URL => "CFURL",
        TYPE_BUNDLE => "CFBundle",
        TYPE_UUID => "CFUUID",
        TYPE_ERROR => "CFError",
        TYPE_LOCALE => "CFLocale",
        TYPE_TIMEZONE => "CFTimeZone",
        TYPE_RUNLOOP => "CFRunLoop",
        TYPE_RL_SOURCE => "CFRunLoopSource",
        TYPE_RL_TIMER => "CFRunLoopTimer",
        TYPE_RL_OBSERVER => "CFRunLoopObserver",
        TYPE_NOTIFICATION => "CFNotificationCenter",
        TYPE_MACH_PORT => "CFMachPort",
        TYPE_FILE_DESCRIPTOR => "CFFileDescriptor",
        _ => "CFType",
    };
    string::from_str(name)
}
pub(super) unsafe extern "C" fn cf_make_collectable(p: CFTypeRef) -> CFTypeRef {
    p
}
pub(super) unsafe extern "C" fn cf_get_allocator(p: CFTypeRef) -> CFTypeRef {
    if p.is_null() {
        std::ptr::null()
    } else {
        prim::default_obj()
    }
}
pub(super) unsafe extern "C" fn cf_show(p: CFTypeRef) {
    eprintln!("{}", describe(p));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_layout_and_retain() {
        assert_eq!(std::mem::size_of::<Header>(), 16);
        let s = string::from_str("hi");
        let isa = unsafe { *(s as *const u64) };
        let info = unsafe { *(s as *const u64).add(1) };
        assert!(isa == 0 || isa == toll_free_class(TYPE_STRING, false));
        assert_eq!((info >> 8) & 0xffff, TYPE_STRING as u64);
        assert_eq!(retain_count(s), 1);
        retain(s);
        assert_eq!(retain_count(s), 2);
        release(s);
        assert_eq!(retain_count(s), 1);
        assert!(equal(s, string::from_str("hi")));
        assert!(!equal(s, string::from_str("no")));
        assert_eq!(type_id(s), string::cf_type_id());
        assert!(resolve("_CFRetain").is_some());
        assert!(resolve("_CFRelease").is_some());
        assert!(resolve("_CFEqual").is_some());
        release(s);
    }
}
