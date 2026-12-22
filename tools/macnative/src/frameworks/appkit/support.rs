//! Shared helpers for AppKit classes defined in Rust.

use crate::frameworks::corefoundation::cf::bridge;
use crate::frameworks::coregraphics::cg::geom::{CGPoint, CGRect, CGSize};
use crate::frameworks::objc;
use std::sync::atomic::{AtomicU64, Ordering};

pub type NSPoint = CGPoint;
pub type NSSize = CGSize;
pub type NSRect = CGRect;

pub const fn point(x: f64, y: f64) -> NSPoint {
    NSPoint { x, y }
}
pub const fn size(width: f64, height: f64) -> NSSize {
    NSSize { width, height }
}
pub const fn rect(x: f64, y: f64, w: f64, h: f64) -> NSRect {
    NSRect { origin: point(x, y), size: size(w, h) }
}
pub fn zero_rect() -> NSRect {
    rect(0.0, 0.0, 0.0, 0.0)
}

pub fn read_rect(p: *const NSRect) -> NSRect {
    if p.is_null() { zero_rect() } else { unsafe { *p } }
}
pub fn read_point(p: *const NSPoint) -> NSPoint {
    if p.is_null() { point(0.0, 0.0) } else { unsafe { *p } }
}
pub fn read_size(p: *const NSSize) -> NSSize {
    if p.is_null() { size(0.0, 0.0) } else { unsafe { *p } }
}

pub fn contains(r: NSRect, p: NSPoint) -> bool {
    p.x >= r.origin.x && p.y >= r.origin.y && p.x < r.origin.x + r.size.width && p.y < r.origin.y + r.size.height
}
pub fn rect_eq(a: NSRect, b: NSRect) -> bool {
    a.origin.x == b.origin.x && a.origin.y == b.origin.y && a.size.width == b.size.width && a.size.height == b.size.height
}
pub fn point_eq(a: NSPoint, b: NSPoint) -> bool {
    a.x == b.x && a.y == b.y
}
pub fn size_eq(a: NSSize, b: NSSize) -> bool {
    a.width == b.width && a.height == b.height
}

pub struct Class {
    pub cls: u64,
}

impl Class {
    pub fn new(name: &str, superclass: &str) -> Self {
        let sup = if superclass.is_empty() || superclass == "NSObject" {
            0
        } else {
            objc::class_by_name(superclass)
        };
        Self { cls: objc::define_class(name, sup, 0) }
    }
    pub fn inst(self, name: &str, imp: *const (), types: &str) -> Self {
        objc::add_method(self.cls, name, imp as u64, types, false);
        self
    }
    pub fn meta(self, name: &str, imp: *const (), types: &str) -> Self {
        objc::add_method(self.cls, name, imp as u64, types, true);
        self
    }
}

pub fn class(name: &str) -> u64 {
    objc::class_by_name(name)
}

pub fn yes(v: bool) -> u64 {
    u64::from(v)
}

pub fn ns(s: &str) -> u64 {
    let o = bridge::str_new(s, false) as u64;
    if o != 0 {
        objc::push_autorelease(o);
    }
    o
}

pub fn ns_kept(s: &str) -> u64 {
    bridge::str_new(s, false) as u64
}

pub fn text(obj: u64) -> String {
    bridge::str_text(obj as _).unwrap_or_default()
}

pub fn retain_obj(obj: u64) {
    if obj != 0 {
        unsafe { objc::msg_send(obj, "retain", &[]) };
    }
}
pub fn release_obj(obj: u64) {
    if obj != 0 {
        unsafe { objc::msg_send(obj, "release", &[]) };
    }
}

pub fn responds(obj: u64, sel: &str) -> bool {
    if obj == 0 {
        return false;
    }
    let s = objc::selector(sel);
    unsafe { objc::msg_send(obj, "respondsToSelector:", &[s]) != 0 }
}

pub fn tell(obj: u64, sel: &str, args: &[u64]) {
    if responds(obj, sel) {
        unsafe { objc::msg_send(obj, sel, args) };
    }
}

pub fn empty_array() -> u64 {
    let a = bridge::arr_new(&[], false) as u64;
    objc::push_autorelease(a);
    a
}

pub fn array_of(items: &[u64]) -> u64 {
    let cf: Vec<_> = items.iter().map(|p| *p as bridge::Obj).collect();
    let a = bridge::arr_new(&cf, false) as u64;
    objc::push_autorelease(a);
    a
}

/// A Mach-O data symbol that is a pointer cell (NSString *, NSApp, …).
pub fn string_cell(text: &str) -> u64 {
    let obj = bridge::str_immortal(text);
    let cell: &'static AtomicU64 = Box::leak(Box::new(AtomicU64::new(obj as u64)));
    cell as *const AtomicU64 as u64
}

pub fn post_notification(name: &str, object: u64) {
    let center = class("NSNotificationCenter");
    if center == 0 {
        return;
    }
    let c = unsafe { objc::msg_send(center, "defaultCenter", &[]) };
    let n = ns(name);
    unsafe { objc::msg_send(c, "postNotificationName:object:", &[n, object]) };
}

pub unsafe extern "C" fn init_self(this: u64, _: u64) -> u64 {
    this
}
pub unsafe extern "C" fn ret_self(this: u64, _: u64, _: u64) -> u64 {
    this
}
pub unsafe extern "C" fn ret_zero(_: u64, _: u64) -> u64 {
    0
}
pub unsafe extern "C" fn ret_yes(_: u64, _: u64) -> u64 {
    1
}
pub unsafe extern "C" fn ret_no(_: u64, _: u64) -> u64 {
    0
}
pub unsafe extern "C" fn nop(_: u64, _: u64) {}
pub unsafe extern "C" fn nop1(_: u64, _: u64, _: u64) {}

pub fn bundle_id() -> String {
    bridge::bundle_identifier_string().unwrap_or_else(|| "obuntu.mac.unknown".into())
}

/// `cell` holds an object pointer. Returns the address of the cell (the exported symbol).
pub fn export_cell(cell: &'static AtomicU64, obj: u64) -> u64 {
    cell.store(obj, Ordering::SeqCst);
    cell as *const AtomicU64 as u64
}

// ---------------------------------------------------------------------------
// Typed message sends. `objc::msg_send` only passes integer arguments; AppKit
// methods take NSRect/NSPoint/NSSize/CGFloat by value (SysV: 32-byte structs on
// the stack, 16-byte {double,double} in xmm0/xmm1, doubles in xmm registers).
// These transmute objc_msgSend to the real signature so overrides in Mac code
// receive the right registers.

fn msg_addr() -> u64 {
    static A: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *A.get_or_init(|| objc::resolve("_objc_msgSend").unwrap_or(0))
}
fn stret_addr() -> u64 {
    static A: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *A.get_or_init(|| objc::resolve("_objc_msgSend_stret").unwrap_or(0))
}

/// `[recv sel:rect]`
pub unsafe fn send_r(recv: u64, sel: &str, r: NSRect) -> u64 {
    if recv == 0 { return 0; }
    let f: extern "C" fn(u64, u64, NSRect) -> u64 = unsafe { std::mem::transmute(msg_addr()) };
    f(recv, objc::selector(sel), r)
}
/// `[recv sel:rect obj:o]`
pub unsafe fn send_r_o(recv: u64, sel: &str, r: NSRect, o: u64) -> u64 {
    if recv == 0 { return 0; }
    let f: extern "C" fn(u64, u64, NSRect, u64) -> u64 = unsafe { std::mem::transmute(msg_addr()) };
    f(recv, objc::selector(sel), r, o)
}
/// Struct-returning `[recv sel]` → NSRect.
pub unsafe fn get_r(recv: u64, sel: &str) -> NSRect {
    if recv == 0 { return zero_rect(); }
    let f: extern "C" fn(u64, u64) -> NSRect = unsafe { std::mem::transmute(stret_addr()) };
    f(recv, objc::selector(sel))
}
/// `[recv sel:rect obj:o]` → NSRect.
pub unsafe fn get_r_r_o(recv: u64, sel: &str, r: NSRect, o: u64) -> NSRect {
    if recv == 0 { return zero_rect(); }
    let f: extern "C" fn(u64, u64, NSRect, u64) -> NSRect = unsafe { std::mem::transmute(stret_addr()) };
    f(recv, objc::selector(sel), r, o)
}
pub unsafe fn get_p(recv: u64, sel: &str) -> NSPoint {
    if recv == 0 { return point(0.0, 0.0); }
    let f: extern "C" fn(u64, u64) -> NSPoint = unsafe { std::mem::transmute(msg_addr()) };
    f(recv, objc::selector(sel))
}
pub unsafe fn get_s(recv: u64, sel: &str) -> NSSize {
    if recv == 0 { return size(0.0, 0.0); }
    let f: extern "C" fn(u64, u64) -> NSSize = unsafe { std::mem::transmute(msg_addr()) };
    f(recv, objc::selector(sel))
}
pub unsafe fn get_f(recv: u64, sel: &str) -> f64 {
    if recv == 0 { return 0.0; }
    let f: extern "C" fn(u64, u64) -> f64 = unsafe { std::mem::transmute(msg_addr()) };
    f(recv, objc::selector(sel))
}
pub unsafe fn send_p(recv: u64, sel: &str, p: NSPoint) -> u64 {
    if recv == 0 { return 0; }
    let f: extern "C" fn(u64, u64, NSPoint) -> u64 = unsafe { std::mem::transmute(msg_addr()) };
    f(recv, objc::selector(sel), p)
}
pub unsafe fn send_p_o(recv: u64, sel: &str, p: NSPoint, o: u64) -> NSPoint {
    if recv == 0 { return p; }
    let f: extern "C" fn(u64, u64, NSPoint, u64) -> NSPoint = unsafe { std::mem::transmute(msg_addr()) };
    f(recv, objc::selector(sel), p, o)
}
pub unsafe fn send_s(recv: u64, sel: &str, s: NSSize) -> u64 {
    if recv == 0 { return 0; }
    let f: extern "C" fn(u64, u64, NSSize) -> u64 = unsafe { std::mem::transmute(msg_addr()) };
    f(recv, objc::selector(sel), s)
}
pub unsafe fn send_f(recv: u64, sel: &str, v: f64) -> u64 {
    if recv == 0 { return 0; }
    let f: extern "C" fn(u64, u64, f64) -> u64 = unsafe { std::mem::transmute(msg_addr()) };
    f(recv, objc::selector(sel), v)
}

// ---------------------------------------------------------------------------
// Per-object state. Every AppKit root class reserves one pointer slot right
// after `isa` (offset 8). It holds a `Box<Box<dyn Any>>`, created on first use,
// so state survives any init path (initWithCoder:, alloc without init, …) and
// is freed by the root class's -dealloc. Mac subclasses' ivars start after the
// slot (the runtime slides them).

pub const SLOT_OFF: u64 = 8;

type AnyBox = Box<dyn std::any::Any>;

static ROOTS: std::sync::Mutex<Vec<u64>> = std::sync::Mutex::new(Vec::new());

fn superclass_fn() -> extern "C" fn(u64) -> u64 {
    static A: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    let a = *A.get_or_init(|| objc::resolve("_class_getSuperclass").unwrap_or(0));
    unsafe { std::mem::transmute(a) }
}

/// True when `obj`'s class descends from a slot-owning AppKit root.
pub fn has_slot(obj: u64) -> bool {
    if obj == 0 || obj & 1 != 0 {
        return false;
    }
    let cls = objc::object_get_class(obj);
    if cls == 0 {
        return false;
    }
    thread_local! {
        static CACHE: std::cell::RefCell<std::collections::HashMap<u64, bool>> = std::cell::RefCell::new(std::collections::HashMap::new());
    }
    if let Some(v) = CACHE.with(|c| c.borrow().get(&cls).copied()) {
        return v;
    }
    let roots = ROOTS.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let mut c = cls;
    let mut found = false;
    for _ in 0..64 {
        if c == 0 {
            break;
        }
        if roots.contains(&c) {
            found = true;
            break;
        }
        c = superclass_fn()(c);
    }
    CACHE.with(|cc| cc.borrow_mut().insert(cls, found));
    found
}

static ST_MAP: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<u64, usize>>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));

/// Mutable state of type `T` for `obj`, created with `Default` on first use.
/// Stored in a side table keyed by `obj` so it never collides with Swift refCounts
/// or subclass ivars at offset +8.
pub fn st<T: Default + 'static>(obj: u64) -> Option<&'static mut T> {
    if !has_slot(obj) {
        return None;
    }
    let ptr = {
        let mut g = ST_MAP.lock().unwrap_or_else(|e| e.into_inner());
        *g.entry(obj).or_insert_with(|| {
            let b: AnyBox = Box::new(T::default());
            Box::into_raw(Box::new(b)) as usize
        })
    } as *mut AnyBox;
    unsafe { (*ptr).downcast_mut::<T>() }
}

/// Existing state only (no creation).
pub fn st_get<T: 'static>(obj: u64) -> Option<&'static mut T> {
    if !has_slot(obj) {
        return None;
    }
    let ptr = ST_MAP.lock().unwrap_or_else(|e| e.into_inner()).get(&obj).copied()? as *mut AnyBox;
    if ptr.is_null() {
        return None;
    }
    unsafe { (*ptr).downcast_mut::<T>() }
}

pub fn st_free(obj: u64) {
    if obj == 0 {
        return;
    }
    if let Some(p) = ST_MAP.lock().unwrap_or_else(|e| e.into_inner()).remove(&obj) {
        if p != 0 {
            unsafe { drop(Box::from_raw(p as *mut AnyBox)) };
        }
    }
}

/// -dealloc for slot-owning root classes.
pub unsafe extern "C" fn slot_dealloc(this: u64, sel: u64) {
    st_free(this);
    // NSObject's -dealloc frees the instance. (call_super_dealloc starts from the
    // object's own class, which recurses when a Mac subclass sits in between.)
    let imp = unsafe { objc::obuntu_objc_lookup(objc::nsobject(), sel) };
    if imp != 0 {
        let f: extern "C" fn(u64, u64) = unsafe { std::mem::transmute(imp) };
        f(this, sel);
    }
}

/// Root class with a state slot.
pub fn root(name: &str) -> Class {
    root_under(name, 0)
}

/// Slot-owning class whose superclass has no ivars (instance size 8, e.g. NSObject, NSCoder).
pub fn root_under(name: &str, superclass: u64) -> Class {
    let c = Class { cls: objc::define_class(name, superclass, 8) };
    ROOTS.lock().unwrap_or_else(|e| e.into_inner()).push(c.cls);
    c.inst("dealloc", slot_dealloc as *const (), "v@:")
}

/// Subclass of an existing class.
pub fn sub(name: &str, superclass: &str) -> Class {
    Class { cls: objc::define_class(name, class(superclass), 0) }
}

/// NSNotification with this name/object (autoreleased).
pub fn make_note(name: &str, object: u64) -> u64 {
    let c = class("NSNotification");
    if c == 0 {
        return object;
    }
    unsafe { objc::msg_send(c, "notificationWithName:object:", &[ns(name), object]) }
}

/// Post `name` and tell `delegate` (`delegate_sel` with the notification) first.
pub fn notify(delegate: u64, delegate_sel: &str, name: &str, object: u64) {
    if delegate != 0 && responds(delegate, delegate_sel) {
        let n = make_note(name, object);
        unsafe { objc::msg_send(delegate, delegate_sel, &[n]) };
    }
    post_notification(name, object);
}

pub fn debug() -> bool {
    static D: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *D.get_or_init(|| std::env::var_os("OBUNTU_MAC_DEBUG").is_some())
}

pub fn sel_name(sel: u64) -> String {
    if sel == 0 {
        return String::new();
    }
    unsafe { std::ffi::CStr::from_ptr(sel as *const i8) }.to_string_lossy().into_owned()
}

pub fn class_name(obj: u64) -> String {
    objc::class_name_of_object(obj)
}

pub fn is_kind(obj: u64, cls_name: &str) -> bool {
    let c = class(cls_name);
    obj != 0 && c != 0 && unsafe { objc::msg_send(obj, "isKindOfClass:", &[c]) } != 0
}

pub fn now() -> f64 {
    let mut ts = [0i64; 2];
    extern "C" {
        fn clock_gettime(id: i32, ts: *mut i64) -> i32;
    }
    unsafe { clock_gettime(1, ts.as_mut_ptr()) };
    ts[0] as f64 + ts[1] as f64 * 1e-9
}

/// State of type `T`, creating it only when `obj` is an instance of `cls_name`
/// (so a stray call on another object never claims its slot).
pub fn st_of<T: Default + 'static>(obj: u64, cls_name: &str) -> Option<&'static mut T> {
    if !has_slot(obj) {
        return None;
    }
    if let Some(s) = st_get::<T>(obj) {
        return Some(s);
    }
    if ST_MAP.lock().unwrap_or_else(|e| e.into_inner()).contains_key(&obj) {
        return None;
    }
    if !is_kind(obj, cls_name) {
        return None;
    }
    st::<T>(obj)
}
