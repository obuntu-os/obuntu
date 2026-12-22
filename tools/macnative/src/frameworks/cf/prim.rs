//! CFBoolean, CFNull, and CFAllocator.

use super::{alloc_obj, export_cell, header, libc_free, libc_malloc, libc_realloc, CFTypeRef, TYPE_ALLOCATOR, TYPE_BOOLEAN, TYPE_NULL};
use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;

const KIND_DEFAULT: u8 = 0;
const KIND_NULL: u8 = 1;
const KIND_SYSTEM: u8 = 2;
const KIND_MALLOC: u8 = 3;
const KIND_USE_CONTEXT: u8 = 4;
const KIND_CUSTOM: u8 = 5;

/// `CFAllocatorContext` (version 0), as Mac code passes it to `CFAllocatorCreate`.
#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct AllocContext {
    pub version: i64,
    pub info: *mut c_void,
    pub retain: Option<unsafe extern "C" fn(*const c_void) -> *const c_void>,
    pub release: Option<unsafe extern "C" fn(*const c_void)>,
    pub copy_description: Option<unsafe extern "C" fn(*const c_void) -> CFTypeRef>,
    pub allocate: Option<unsafe extern "C" fn(i64, u64, *mut c_void) -> *mut c_void>,
    pub reallocate: Option<unsafe extern "C" fn(*mut c_void, i64, u64, *mut c_void) -> *mut c_void>,
    pub deallocate: Option<unsafe extern "C" fn(*mut c_void, *mut c_void)>,
    pub preferred_size: Option<unsafe extern "C" fn(i64, u64, *mut c_void) -> i64>,
}

#[repr(C)]
struct CustomAlloc {
    _hdr: super::Header,
    kind: u8,
    ctx: AllocContext,
}

fn custom_ctx(a: CFTypeRef) -> Option<AllocContext> {
    if a.is_null() || super::type_id(a) as u16 != TYPE_ALLOCATOR {
        return None;
    }
    let o = unsafe { &*(a as *const AllocObj) };
    (o.kind == KIND_CUSTOM).then(|| unsafe { (*(a as *const CustomAlloc)).ctx })
}

/// Give a no-copy buffer back to the allocator that owns it (`free`, a custom
/// allocator's `deallocate`, or nothing for `kCFAllocatorNull`).
pub(super) fn release_buffer(a: CFTypeRef, p: *mut c_void) {
    if p.is_null() {
        return;
    }
    if let Some(ctx) = custom_ctx(a) {
        if let Some(d) = ctx.deallocate {
            unsafe { d(p, ctx.info) };
        }
        return;
    }
    if frees_with_system_malloc(a) {
        libc_free(p);
    }
}

#[repr(C)]
struct BoolObj {
    _hdr: super::Header,
    value: bool,
}
#[repr(C)]
struct NullObj {
    _hdr: super::Header,
}
#[repr(C)]
struct AllocObj {
    _hdr: super::Header,
    kind: u8,
}

fn immortal_bool(value: bool) -> CFTypeRef {
    alloc_obj(BoolObj { _hdr: header(TYPE_BOOLEAN, true, false), value }) as CFTypeRef
}
fn immortal_null() -> CFTypeRef {
    alloc_obj(NullObj { _hdr: header(TYPE_NULL, true, false) }) as CFTypeRef
}
fn immortal_alloc(kind: u8) -> CFTypeRef {
    alloc_obj(AllocObj { _hdr: header(TYPE_ALLOCATOR, true, false), kind }) as CFTypeRef
}

fn once(slot: &'static OnceLock<usize>, make: fn() -> CFTypeRef) -> CFTypeRef {
    *slot.get_or_init(|| make() as usize) as CFTypeRef
}

pub(super) fn true_obj() -> CFTypeRef {
    static S: OnceLock<usize> = OnceLock::new();
    once(&S, || immortal_bool(true))
}
pub(super) fn false_obj() -> CFTypeRef {
    static S: OnceLock<usize> = OnceLock::new();
    once(&S, || immortal_bool(false))
}
pub(super) fn null_obj() -> CFTypeRef {
    static S: OnceLock<usize> = OnceLock::new();
    once(&S, || immortal_null())
}
pub(super) fn default_obj() -> CFTypeRef {
    static S: OnceLock<usize> = OnceLock::new();
    once(&S, || immortal_alloc(KIND_DEFAULT))
}
pub(super) fn null_alloc_obj() -> CFTypeRef {
    static S: OnceLock<usize> = OnceLock::new();
    once(&S, || immortal_alloc(KIND_NULL))
}
fn system_obj() -> CFTypeRef {
    static S: OnceLock<usize> = OnceLock::new();
    once(&S, || immortal_alloc(KIND_SYSTEM))
}
fn malloc_obj() -> CFTypeRef {
    static S: OnceLock<usize> = OnceLock::new();
    once(&S, || immortal_alloc(KIND_MALLOC))
}
fn use_context_obj() -> CFTypeRef {
    static S: OnceLock<usize> = OnceLock::new();
    once(&S, || immortal_alloc(KIND_USE_CONTEXT))
}

static CUSTOM_DEFAULT: AtomicU64 = AtomicU64::new(0);

pub(super) fn current_default() -> CFTypeRef {
    let c = CUSTOM_DEFAULT.load(Ordering::Acquire);
    if c == 0 {
        default_obj()
    } else {
        c as CFTypeRef
    }
}

pub(super) fn is_null_allocator(a: CFTypeRef) -> bool {
    !a.is_null() && a == null_alloc_obj()
}

/// True when a no-copy deallocator should release the buffer with `free`.
/// `NULL` means the default allocator. `kCFAllocatorNull` does not free.
pub(super) fn frees_with_system_malloc(a: CFTypeRef) -> bool {
    if is_null_allocator(a) {
        return false;
    }
    a.is_null() || a == default_obj() || a == system_obj() || a == malloc_obj() || a == current_default()
}

pub(super) fn bool_value(p: CFTypeRef) -> bool {
    if p.is_null() {
        return false;
    }
    if p == true_obj() {
        return true;
    }
    if p == false_obj() {
        return false;
    }
    unsafe { (*(p as *const BoolObj)).value }
}

pub(super) fn destroy(p: CFTypeRef) {
    match super::type_id(p) as u16 {
        TYPE_BOOLEAN => unsafe { drop(Box::from_raw(p as *mut BoolObj)) },
        TYPE_NULL => unsafe { drop(Box::from_raw(p as *mut NullObj)) },
        _ => {
            if let Some(ctx) = custom_ctx(p) {
                if let Some(r) = ctx.release {
                    unsafe { r(ctx.info) };
                }
                unsafe { drop(Box::from_raw(p as *mut CustomAlloc)) };
            } else {
                unsafe { drop(Box::from_raw(p as *mut AllocObj)) }
            }
        }
    }
}

fn cell(slot: &'static AtomicU64, obj: CFTypeRef) -> u64 {
    export_cell(slot, obj)
}

pub(super) fn lookup(n: &str) -> Option<u64> {
    match n {
        "kCFBooleanTrue" => {
            static C: AtomicU64 = AtomicU64::new(0);
            Some(cell(&C, true_obj()))
        }
        // `__kCFBooleanTrue`/`__kCFBooleanFalse` are the static __CFBoolean structs themselves
        // (unlike `kCFBooleanTrue` which is a `const CFBooleanRef` pointer cell).
        "__kCFBooleanTrue" => Some(true_obj() as u64),
        "kCFBooleanFalse" => {
            static C: AtomicU64 = AtomicU64::new(0);
            Some(cell(&C, false_obj()))
        }
        "__kCFBooleanFalse" => Some(false_obj() as u64),
        "kCFNull" => {
            static C: AtomicU64 = AtomicU64::new(0);
            Some(cell(&C, null_obj()))
        }
        "kCFAllocatorDefault" => {
            static C: AtomicU64 = AtomicU64::new(0);
            Some(cell(&C, default_obj()))
        }
        "kCFAllocatorSystemDefault" => {
            static C: AtomicU64 = AtomicU64::new(0);
            Some(cell(&C, system_obj()))
        }
        "kCFAllocatorMalloc" => {
            static C: AtomicU64 = AtomicU64::new(0);
            Some(cell(&C, malloc_obj()))
        }
        "kCFAllocatorMallocZone" => {
            static C: AtomicU64 = AtomicU64::new(0);
            Some(cell(&C, malloc_obj()))
        }
        "kCFAllocatorNull" => {
            static C: AtomicU64 = AtomicU64::new(0);
            Some(cell(&C, null_alloc_obj()))
        }
        "kCFAllocatorUseContext" => {
            static C: AtomicU64 = AtomicU64::new(0);
            Some(cell(&C, use_context_obj()))
        }
        "CFBooleanGetTypeID" => Some(cf_boolean_get_type_id as u64),
        "CFBooleanGetValue" => Some(cf_boolean_get_value as u64),
        "CFNullGetTypeID" => Some(cf_null_get_type_id as u64),
        "CFAllocatorGetTypeID" => Some(cf_allocator_get_type_id as u64),
        "CFAllocatorGetDefault" => Some(cf_allocator_get_default as u64),
        "CFAllocatorSetDefault" => Some(cf_allocator_set_default as u64),
        "CFAllocatorAllocate" => Some(cf_allocator_allocate as u64),
        "CFAllocatorDeallocate" => Some(cf_allocator_deallocate as u64),
        "CFAllocatorReallocate" => Some(cf_allocator_reallocate as u64),
        "CFAllocatorGetPreferredSizeForSize" => Some(cf_allocator_preferred as u64),
        "CFAllocatorCreate" => Some(cf_allocator_create as u64),
        "CFAllocatorGetContext" => Some(cf_allocator_get_context as u64),
        _ => None,
    }
}

pub(super) unsafe extern "C" fn cf_boolean_get_type_id() -> usize {
    TYPE_BOOLEAN as usize
}
pub(super) unsafe extern "C" fn cf_boolean_get_value(b: CFTypeRef) -> u8 {
    u8::from(bool_value(b))
}
pub(super) unsafe extern "C" fn cf_null_get_type_id() -> usize {
    TYPE_NULL as usize
}
pub(super) unsafe extern "C" fn cf_allocator_get_type_id() -> usize {
    TYPE_ALLOCATOR as usize
}
pub(super) unsafe extern "C" fn cf_allocator_get_default() -> CFTypeRef {
    current_default()
}
pub(super) unsafe extern "C" fn cf_allocator_set_default(a: CFTypeRef) {
    let v = if a.is_null() { 0 } else { a as u64 };
    CUSTOM_DEFAULT.store(v, Ordering::Release);
}
/// `CFAllocatorCreate(allocator, context)`. `kCFAllocatorUseContext` as the first
/// argument means the allocator object itself lives in memory from the context; we
/// always keep it on our heap, which is indistinguishable to the caller.
pub(super) unsafe extern "C" fn cf_allocator_create(_a: CFTypeRef, ctx: *const AllocContext) -> CFTypeRef {
    if ctx.is_null() {
        return std::ptr::null();
    }
    let mut c = unsafe { *ctx };
    if let Some(r) = c.retain {
        c.info = unsafe { r(c.info) } as *mut c_void;
    }
    alloc_obj(CustomAlloc { _hdr: header(TYPE_ALLOCATOR, false, false), kind: KIND_CUSTOM, ctx: c }) as CFTypeRef
}
pub(super) unsafe extern "C" fn cf_allocator_get_context(a: CFTypeRef, out: *mut AllocContext) {
    if out.is_null() {
        return;
    }
    let a = if a.is_null() { current_default() } else { a };
    if let Some(c) = custom_ctx(a) {
        unsafe { *out = c };
        return;
    }
    unsafe {
        *out = AllocContext {
            version: 0,
            info: std::ptr::null_mut(),
            retain: None,
            release: None,
            copy_description: None,
            allocate: Some(sys_allocate),
            reallocate: Some(sys_reallocate),
            deallocate: Some(sys_deallocate),
            preferred_size: None,
        }
    };
}
unsafe extern "C" fn sys_allocate(size: i64, _hint: u64, _info: *mut c_void) -> *mut c_void {
    if size <= 0 {
        return std::ptr::null_mut();
    }
    libc_malloc(size as usize)
}
unsafe extern "C" fn sys_reallocate(p: *mut c_void, size: i64, _hint: u64, _info: *mut c_void) -> *mut c_void {
    if size <= 0 {
        return std::ptr::null_mut();
    }
    libc_realloc(p, size as usize)
}
unsafe extern "C" fn sys_deallocate(p: *mut c_void, _info: *mut c_void) {
    libc_free(p)
}
pub(super) unsafe extern "C" fn cf_allocator_allocate(a: CFTypeRef, size: i64, hint: usize) -> *mut c_void {
    if is_null_allocator(a) || size <= 0 {
        return std::ptr::null_mut();
    }
    let a = if a.is_null() { current_default() } else { a };
    if let Some(c) = custom_ctx(a) {
        return match c.allocate {
            Some(f) => unsafe { f(size, hint as u64, c.info) },
            None => std::ptr::null_mut(),
        };
    }
    libc_malloc(size as usize)
}
pub(super) unsafe extern "C" fn cf_allocator_deallocate(a: CFTypeRef, p: *mut c_void) {
    if is_null_allocator(a) {
        return;
    }
    let a = if a.is_null() { current_default() } else { a };
    if let Some(c) = custom_ctx(a) {
        if let (Some(f), false) = (c.deallocate, p.is_null()) {
            unsafe { f(p, c.info) };
        }
        return;
    }
    libc_free(p);
}
pub(super) unsafe extern "C" fn cf_allocator_reallocate(a: CFTypeRef, p: *mut c_void, size: i64, hint: usize) -> *mut c_void {
    if is_null_allocator(a) {
        return std::ptr::null_mut();
    }
    let a = if a.is_null() { current_default() } else { a };
    if let Some(c) = custom_ctx(a) {
        if p.is_null() {
            return unsafe { cf_allocator_allocate(a, size, hint) };
        }
        if size <= 0 {
            unsafe { cf_allocator_deallocate(a, p) };
            return std::ptr::null_mut();
        }
        return match c.reallocate {
            Some(f) => unsafe { f(p, size, hint as u64, c.info) },
            None => std::ptr::null_mut(),
        };
    }
    if size <= 0 {
        libc_free(p);
        return std::ptr::null_mut();
    }
    if p.is_null() {
        libc_malloc(size as usize)
    } else {
        libc_realloc(p, size as usize)
    }
}
pub(super) unsafe extern "C" fn cf_allocator_preferred(_a: CFTypeRef, size: i64, _hint: usize) -> i64 {
    size.max(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boolean_null_allocator() {
        assert_ne!(true_obj(), false_obj());
        assert_eq!(unsafe { cf_boolean_get_value(true_obj()) }, 1);
        assert_eq!(unsafe { cf_boolean_get_value(false_obj()) }, 0);
        assert_eq!(super::super::type_id(null_obj()) as u16, TYPE_NULL);
        let addr = super::super::resolve("_kCFBooleanTrue").unwrap();
        let obj = unsafe { *(addr as *const CFTypeRef) };
        assert_eq!(obj, true_obj());
        let addr2 = super::super::resolve("___kCFBooleanTrue").unwrap();
        assert_eq!(addr2, true_obj() as u64);
        assert_ne!(addr, addr2);
        let p = unsafe { cf_allocator_allocate(std::ptr::null(), 32, 0) };
        assert!(!p.is_null());
        unsafe { cf_allocator_deallocate(std::ptr::null(), p) };
        assert!(unsafe { cf_allocator_allocate(null_alloc_obj(), 8, 0) }.is_null());
        let def = super::super::resolve("_kCFAllocatorDefault").unwrap();
        assert_eq!(unsafe { *(def as *const CFTypeRef) }, default_obj());
        let kn = super::super::resolve("_kCFNull").unwrap();
        assert_eq!(unsafe { *(kn as *const CFTypeRef) }, null_obj());
    }
}
