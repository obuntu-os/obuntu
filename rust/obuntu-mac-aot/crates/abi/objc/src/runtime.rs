//! Objective-C 2.0 class/metaclass registry, tagged pointers, and IMP lookup.

pub use crate::dispatch::{
    objc_alloc, objc_alloc_init, objc_autorelease, objc_autoreleasePoolPop,
    objc_autoreleasePoolPush, objc_msgSend, objc_msgSendSuper, objc_msgSendSuper2, objc_opt_class,
    objc_opt_isKindOfClass, objc_opt_respondsToSelector, objc_release, objc_retain,
    objc_try_retain,
};

use crate::ivar::{ObjcIvar, ObjcProperty};
use crate::selector::intern_sel;
use obuntu_abi_darwin::fast::HashMap;
use std::ffi::{c_char, c_void, CStr};
use std::sync::{Mutex, OnceLock, RwLock};

#[repr(C)]
pub struct ObjcClass {
    pub isa: *const ObjcClass,
    pub superclass: *const ObjcClass,
    /// Darwin `objc_class` cache (16 bytes at +0x10..+0x20) and `class_data_bits_t` (+0x20).
    /// Kept zero on pure ObjC classes so `libswiftCore`'s `isTypeMetadata()` (`bits & 0x3`) is
    /// guaranteed false and never mistakes Rust `String` length bytes for Swift class flags.
    pub _darwin_cache: [usize; 2],
    pub _darwin_data: usize,
    pub name: String,
    pub instance_size: usize,
    pub is_meta: bool,
    /// For Swift `@objc` classes realized from Mach-O (`FAST_IS_SWIFT_LEGACY | FAST_IS_SWIFT_STABLE`),
    /// preserves the raw Mach-O class metadata address (which carries the Swift vtable at `+0x50+`).
    pub raw_swift_cls: usize,
    pub methods: RwLock<HashMap<usize, usize>>,
    pub method_types: RwLock<HashMap<usize, usize>>,
    pub ivars: RwLock<Vec<Box<ObjcIvar>>>,
    pub protocols: RwLock<Vec<usize>>,
    pub properties: RwLock<Vec<Box<ObjcProperty>>>,
    /// Whether it was told to set itself up.
    pub ready: crate::cache::Ready,
}

unsafe impl Send for ObjcClass {}
unsafe impl Sync for ObjcClass {}

/// Exact Apple 64-bit Objective-C object header: 8 bytes (`isa` pointer only).
/// Reference counts and lifecycle flags live in the 64-shard `SIDE_TABLE` so guest ivars
/// starting at `+0x08` / `+0x10` match Clang/Swift offsets byte-for-byte.
#[repr(C)]
pub struct ObjcObject {
    pub isa: *const ObjcClass,
}

#[repr(C)]
pub struct ObjcSuper {
    pub receiver: *mut c_void,
    pub super_class: *const ObjcClass,
}

const SIDE_TABLE_SHARDS: usize = 64;
pub(crate) const FLAG_ALLOCATED: u8 = 1 << 0;
const FLAG_CONSTRUCTED: u8 = 1 << 1;
const FLAG_DEALLOCATING: u8 = 1 << 2;
pub(crate) const FLAG_IMMORTAL: u8 = 1 << 3;
const IMMORTAL_REFCOUNT: isize = 1 << 30;

#[derive(Clone, Copy)]
struct ObjMeta {
    refcount: isize,
    flags: u8,
}

static SIDE_TABLE: OnceLock<[Mutex<HashMap<usize, ObjMeta>>; SIDE_TABLE_SHARDS]> = OnceLock::new();

#[inline]
fn side_shard(addr: usize) -> &'static Mutex<HashMap<usize, ObjMeta>> {
    let table = SIDE_TABLE.get_or_init(|| std::array::from_fn(|_| Mutex::new(HashMap::default())));
    &table[(addr >> 4) & (SIDE_TABLE_SHARDS - 1)]
}

#[inline]
fn is_valid_obj_addr(obj: *const c_void) -> bool {
    let addr = obj as usize;
    addr >= 0x1000 && addr < 0x0000_8000_0000_0000 && (addr & 7) == 0 && !is_tagged_pointer(obj)
}

static CF_ISA_BASE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static CF_ISA_EXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static CF_ISA_CONST_STR: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Register the live ISA pointers used by `obuntu-abi-darwin` CoreFoundation objects so
/// `object_getClass` / `is_objc_instance` recognize toll-free bridged CF objects cleanly.
pub fn register_cf_isa(base: usize, ext: usize) {
    CF_ISA_BASE.store(base, std::sync::atomic::Ordering::Release);
    CF_ISA_EXT.store(ext, std::sync::atomic::Ordering::Release);
}

/// Register the address of `___CFConstantStringClassReference` so Mach-O `__cfstring` literals
/// are recognized as toll-free bridged `NSString` instances everywhere.
pub fn register_cf_const_str_isa(addr: usize) {
    CF_ISA_CONST_STR.store(addr, std::sync::atomic::Ordering::Release);
}

#[inline]
pub fn is_cf_const_str_isa(word0: u64) -> bool {
    let cstr = CF_ISA_CONST_STR.load(std::sync::atomic::Ordering::Relaxed) as u64;
    cstr != 0 && word0 == cstr
}

#[inline]
pub fn is_cf_isa_word(word0: u64) -> Option<bool> {
    let base = CF_ISA_BASE.load(std::sync::atomic::Ordering::Relaxed) as u64;
    let ext = CF_ISA_EXT.load(std::sync::atomic::Ordering::Relaxed) as u64;
    if word0 == 0x4346_4f42_4a30_3031 || (base != 0 && word0 == base) {
        Some(true)
    } else if word0 == 0x4346_4558_5430_3032 || (ext != 0 && word0 == ext) {
        Some(false)
    } else {
        None
    }
}

/// Check if an Objective-C `id` is an arm64/x86_64 tagged pointer (MSB or LSB set).
#[inline]
pub fn is_tagged_pointer(obj: *const c_void) -> bool {
    let v = obj as usize;
    (v & 1) != 0 || (v >> 63) != 0
}

/// Pin an Objective-C instance as immortal in the `SideTable` (without modifying object bytes)
/// so ARC/Swift `objc_release` calls can never free process-lifetime singletons.
#[inline]
pub fn pin_objc_immortal(obj: *mut c_void) -> *mut c_void {
    if is_valid_obj_addr(obj) {
        let addr = obj as usize;
        let mut shard = side_shard(addr).lock().unwrap();
        if let Some(meta) = shard.get_mut(&addr) {
            meta.flags |= FLAG_IMMORTAL;
            meta.refcount = IMMORTAL_REFCOUNT;
        } else {
            shard.insert(addr, ObjMeta { refcount: IMMORTAL_REFCOUNT, flags: FLAG_IMMORTAL });
        }
    }
    obj
}

/// Returns the current retain count stored in the `SideTable` for a runtime-managed instance,
/// or `0` for unknown / non-managed pointers.
#[inline]
pub fn objc_retain_count(obj: *const c_void) -> isize {
    if !is_valid_obj_addr(obj) {
        return 0;
    }
    let addr = obj as usize;
    side_shard(addr)
        .lock()
        .unwrap()
        .get(&addr)
        .map(|m| m.refcount)
        .unwrap_or(0)
}

/// Returns `true` if `obj` is a runtime-managed instance tracked in the `SideTable`
/// (created via `class_createInstance` or `objc_constructInstance`, including while inside `dealloc`).
/// Static Clang literals (`NSConstantArray`, `NSConstantDictionary`, `__cfstring`, etc.) return `false`.
#[inline]
pub fn is_objc_instance(obj: *const c_void) -> bool {
    if !is_valid_obj_addr(obj) {
        return false;
    }
    let addr = obj as usize;
    side_shard(addr).lock().unwrap().contains_key(&addr)
}

/// Returns `true` if `obj` is a CoreFoundation toll-free bridged object (`CFString`, `CFArray`, etc.).
#[inline]
pub fn is_cf_bridged_object(obj: *const c_void) -> bool {
    if !is_valid_obj_addr(obj) {
        return false;
    }
    let word0 = unsafe { *(obj as *const u64) };
    is_cf_isa_word(word0).is_some() || is_cf_const_str_isa(word0)
}

/// Returns `true` if `obj` is a live (non-deallocating) runtime-managed Objective-C instance,
/// a toll-free bridged CoreFoundation object, OR an object whose `isa` points to a known
/// registered Objective-C class.
#[inline]
pub fn is_objc_object(obj: *const c_void) -> bool {
    if !is_valid_obj_addr(obj) {
        return false;
    }
    let addr = obj as usize;
    if let Some(meta) = side_shard(addr).lock().unwrap().get(&addr).copied() {
        return (meta.flags & FLAG_DEALLOCATING) == 0;
    }
    let isa = unsafe { (*(obj as *const ObjcObject)).isa } as usize;
    is_known_objc_class(isa)
        || crate::macho_init::canonical_objc_class(isa).is_some()
        || is_cf_isa_word(isa as u64).is_some()
        || is_cf_const_str_isa(isa as u64)
}

/// Returns `true` if `obj` is in the `SideTable` and currently marked `FLAG_DEALLOCATING`.
#[inline]
pub fn is_objc_deallocating(obj: *const c_void) -> bool {
    if !is_valid_obj_addr(obj) {
        return false;
    }
    let addr = obj as usize;
    side_shard(addr)
        .lock()
        .unwrap()
        .get(&addr)
        .is_some_and(|m| (m.flags & FLAG_DEALLOCATING) != 0)
}

#[inline]
pub(crate) fn side_table_retain(obj: *mut c_void) {
    if !is_valid_obj_addr(obj) {
        return;
    }
    let addr = obj as usize;
    let mut shard = side_shard(addr).lock().unwrap();
    if let Some(meta) = shard.get_mut(&addr) {
        if (meta.flags & (FLAG_DEALLOCATING | FLAG_IMMORTAL)) == 0 {
            meta.refcount = meta.refcount.saturating_add(1);
        }
    }
}

/// Atomically retains `obj` in the `SideTable` only if it is NOT deallocating.
/// Returns `Some(true)` if retained/immortal, `Some(false)` if already `FLAG_DEALLOCATING`,
/// or `None` if `obj` is not tracked in the side table (e.g., static literal or class object).
#[inline]
pub(crate) fn side_table_try_retain(obj: *mut c_void) -> Option<bool> {
    if !is_valid_obj_addr(obj) {
        return None;
    }
    let addr = obj as usize;
    let mut shard = side_shard(addr).lock().unwrap();
    let meta = shard.get_mut(&addr)?;
    if (meta.flags & FLAG_DEALLOCATING) != 0 {
        return Some(false);
    }
    if (meta.flags & FLAG_IMMORTAL) == 0 {
        meta.refcount = meta.refcount.saturating_add(1);
    }
    Some(true)
}

#[inline]
pub(crate) fn side_table_can_autorelease(obj: *const c_void) -> bool {
    if !is_valid_obj_addr(obj) {
        return false;
    }
    let addr = obj as usize;
    side_shard(addr)
        .lock()
        .unwrap()
        .get(&addr)
        .is_some_and(|meta| (meta.flags & (FLAG_DEALLOCATING | FLAG_IMMORTAL)) == 0)
}

/// Decrements refcount for `obj`. Returns `Some(should_free)` iff the refcount reached `0`
/// and the caller must run `dealloc`, remove the side-table entry, clear `isa`, and optionally `free()`.
#[inline]
pub(crate) fn side_table_begin_release(obj: *mut c_void) -> Option<bool> {
    if !is_valid_obj_addr(obj) {
        return None;
    }
    let addr = obj as usize;
    let mut shard = side_shard(addr).lock().unwrap();
    let meta = shard.get_mut(&addr)?;
    if (meta.flags & (FLAG_DEALLOCATING | FLAG_IMMORTAL)) != 0 {
        return None;
    }
    if meta.refcount <= 1 {
        meta.refcount = 0;
        meta.flags |= FLAG_DEALLOCATING;
        Some((meta.flags & FLAG_ALLOCATED) != 0)
    } else {
        meta.refcount -= 1;
        None
    }
}

#[inline]
pub(crate) fn side_table_remove(obj: *const c_void) -> Option<u8> {
    if !is_valid_obj_addr(obj) {
        return None;
    }
    let addr = obj as usize;
    side_shard(addr).lock().unwrap().remove(&addr).map(|m| m.flags)
}

/// Removes `obj` from the side table only if it is still marked `FLAG_DEALLOCATING`
/// (preventing removal of a freshly allocated object that reused the same address
/// after a custom `dealloc` freed caller-managed storage).
#[inline]
pub(crate) fn side_table_remove_deallocating(obj: *const c_void) -> bool {
    if !is_valid_obj_addr(obj) {
        return false;
    }
    let addr = obj as usize;
    let mut shard = side_shard(addr).lock().unwrap();
    if shard.get(&addr).is_some_and(|m| (m.flags & FLAG_DEALLOCATING) != 0) {
        shard.remove(&addr);
        true
    } else {
        false
    }
}

struct ClassRegistry {
    by_name: HashMap<String, usize>,
    known_ptrs: obuntu_abi_darwin::fast::HashSet<usize>,
    ns_object: usize,
    ns_object_meta: usize,
}

static REGISTRY: OnceLock<RwLock<ClassRegistry>> = OnceLock::new();

pub fn is_known_objc_class(ptr: usize) -> bool {
    if ptr < 0x1000 || (ptr & 7) != 0 {
        return false;
    }
    registry().read().unwrap().known_ptrs.contains(&ptr)
}

pub fn all_registered_classes() -> Vec<*const ObjcClass> {
    registry()
        .read()
        .unwrap()
        .by_name
        .values()
        .map(|&p| p as *const ObjcClass)
        .collect()
}

/// Swift 5/6 ValueWitnessTable for an 8-byte Objective-C object reference stored at `cls[-1]`
/// so Swift existential projection (`___swift_project_boxed_opaque_existential_1`) and dynamic
/// copies work directly on any `ObjcClass*` pointer without a separate wrapper.
#[repr(C)]
struct ObjcSwiftVwt {
    initialize_buffer_with_copy_of_buffer: extern "C" fn(*mut c_void, *mut c_void, *const c_void) -> *mut c_void,
    destroy: extern "C" fn(*mut c_void, *const c_void),
    initialize_with_copy: extern "C" fn(*mut c_void, *mut c_void, *const c_void) -> *mut c_void,
    assign_with_copy: extern "C" fn(*mut c_void, *mut c_void, *const c_void) -> *mut c_void,
    initialize_with_take: extern "C" fn(*mut c_void, *mut c_void, *const c_void) -> *mut c_void,
    assign_with_take: extern "C" fn(*mut c_void, *mut c_void, *const c_void) -> *mut c_void,
    get_enum_tag_single_payload: extern "C" fn(*const c_void, u32, *const c_void) -> u32,
    store_enum_tag_single_payload: extern "C" fn(*mut c_void, u32, u32, *const c_void),
    size: usize,
    stride: usize,
    flags: u32,
    extra_inhabitant_count: u32,
}

extern "C" fn objc_vwt_init_copy(dst: *mut c_void, src: *mut c_void, _m: *const c_void) -> *mut c_void {
    if !dst.is_null() && !src.is_null() {
        let obj = unsafe { *(src as *const *mut c_void) };
        objc_retain(obj);
        unsafe { *(dst as *mut *mut c_void) = obj; }
    }
    dst
}
extern "C" fn objc_vwt_destroy(obj_slot: *mut c_void, _m: *const c_void) {
    if !obj_slot.is_null() {
        let obj = unsafe { *(obj_slot as *const *mut c_void) };
        objc_release(obj);
    }
}
extern "C" fn objc_vwt_assign_copy(dst: *mut c_void, src: *mut c_void, _m: *const c_void) -> *mut c_void {
    if !dst.is_null() && !src.is_null() {
        let new_obj = unsafe { *(src as *const *mut c_void) };
        let old_obj = unsafe { *(dst as *const *mut c_void) };
        objc_retain(new_obj);
        unsafe { *(dst as *mut *mut c_void) = new_obj; }
        objc_release(old_obj);
    }
    dst
}
extern "C" fn objc_vwt_init_take(dst: *mut c_void, src: *mut c_void, _m: *const c_void) -> *mut c_void {
    if !dst.is_null() && !src.is_null() {
        unsafe { *(dst as *mut usize) = *(src as *const usize); }
    }
    dst
}
extern "C" fn objc_vwt_assign_take(dst: *mut c_void, src: *mut c_void, _m: *const c_void) -> *mut c_void {
    if !dst.is_null() && !src.is_null() {
        let old_obj = unsafe { *(dst as *const *mut c_void) };
        unsafe { *(dst as *mut usize) = *(src as *const usize); }
        objc_release(old_obj);
    }
    dst
}
extern "C" fn objc_vwt_get_tag(val: *const c_void, empty_cases: u32, _m: *const c_void) -> u32 {
    if val.is_null() || empty_cases == 0 { return 0; }
    let raw = unsafe { *(val as *const usize) };
    if raw == 0 { 1 } else { 0 }
}
extern "C" fn objc_vwt_store_tag(val: *mut c_void, which: u32, _empty_cases: u32, _m: *const c_void) {
    if !val.is_null() && which > 0 {
        unsafe { *(val as *mut usize) = 0; }
    }
}

static OBJC_SWIFT_VWT: ObjcSwiftVwt = ObjcSwiftVwt {
    initialize_buffer_with_copy_of_buffer: objc_vwt_init_copy,
    destroy: objc_vwt_destroy,
    initialize_with_copy: objc_vwt_init_copy,
    assign_with_copy: objc_vwt_assign_copy,
    initialize_with_take: objc_vwt_init_take,
    assign_with_take: objc_vwt_assign_take,
    get_enum_tag_single_payload: objc_vwt_get_tag,
    store_enum_tag_single_payload: objc_vwt_store_tag,
    size: 8,
    stride: 8,
    flags: 7, // alignmentMask = 7 (8-byte aligned), inline (bit 17 clear)
    extra_inhabitant_count: 0x7fff_ffff,
};

#[repr(C)]
struct ObjcClassWithVwt {
    swift_vwt: *const ObjcSwiftVwt,
    cls: ObjcClass,
}

fn new_class_box(
    isa: *const ObjcClass,
    superclass: *const ObjcClass,
    name: String,
    instance_size: usize,
    is_meta: bool,
) -> *mut ObjcClass {
    let raw = Box::into_raw(Box::new(ObjcClassWithVwt {
        swift_vwt: &OBJC_SWIFT_VWT as *const ObjcSwiftVwt,
        cls: ObjcClass {
            isa,
            superclass,
            _darwin_cache: [0; 2],
            _darwin_data: 0,
            name,
            instance_size,
            is_meta,
            raw_swift_cls: 0,
            methods: RwLock::new(HashMap::default()),
            method_types: RwLock::new(HashMap::default()),
            ivars: RwLock::new(Vec::new()),
            protocols: RwLock::new(Vec::new()),
            properties: RwLock::new(Vec::new()),
            ready: Default::default(),
        },
    }));
    unsafe { std::ptr::addr_of_mut!((*raw).cls) }
}

fn registry() -> &'static RwLock<ClassRegistry> {
    REGISTRY.get_or_init(|| {
        let ns_obj = new_class_box(
            std::ptr::null(),
            std::ptr::null(),
            "NSObject".into(),
            std::mem::size_of::<ObjcObject>(),
            false,
        );
        let ns_meta = new_class_box(
            std::ptr::null(),
            ns_obj,
            "NSObject".into(),
            std::mem::size_of::<ObjcClass>(),
            true,
        );
        unsafe {
            (*ns_obj).isa = ns_meta;
            (*ns_meta).isa = ns_meta;
            let mut m = (*ns_obj).methods.write().unwrap();
            m.insert(intern_sel("init") as usize, nsobject_init as *const () as usize);
            m.insert(intern_sel("retain") as usize, crate::dispatch::nsobject_retain as *const () as usize);
            m.insert(intern_sel("release") as usize, crate::dispatch::nsobject_release as *const () as usize);
            m.insert(intern_sel("autorelease") as usize, objc_autorelease as *const () as usize);
            m.insert(intern_sel("dealloc") as usize, nsobject_dealloc as *const () as usize);
            m.insert(intern_sel("class") as usize, objc_opt_class as *const () as usize);
            m.insert(intern_sel("superclass") as usize, nsobject_superclass as *const () as usize);
            m.insert(intern_sel("self") as usize, nsobject_init as *const () as usize);
            m.insert(intern_sel("hash") as usize, nsobject_hash as *const () as usize);
            m.insert(intern_sel("isEqual:") as usize, nsobject_is_equal as *const () as usize);
            m.insert(intern_sel("isKindOfClass:") as usize, nsobject_is_kind_of as *const () as usize);
            m.insert(intern_sel("isMemberOfClass:") as usize, nsobject_is_member_of as *const () as usize);
            m.insert(intern_sel("respondsToSelector:") as usize, nsobject_responds_to as *const () as usize);
            // NSObject (NSNibAwaking): subclasses call `[super awakeFromNib]`; the root does nothing.
            m.insert(intern_sel("awakeFromNib") as usize, nsobject_awake_from_nib as *const () as usize);
            m.insert(intern_sel("conformsToProtocol:") as usize, nsobject_conforms_to as *const () as usize);
            m.insert(intern_sel("copy") as usize, nsobject_copy as *const () as usize);
            m.insert(intern_sel("methodForSelector:") as usize, nsobject_method_for_selector as *const () as usize);
            m.insert(intern_sel("mutableCopy") as usize, nsobject_mutable_copy as *const () as usize);
            m.insert(intern_sel("copyWithZone:") as usize, nsobject_copy_with_zone as *const () as usize);
            m.insert(intern_sel("mutableCopyWithZone:") as usize, nsobject_copy_with_zone as *const () as usize);

            let mut cm = (*ns_meta).methods.write().unwrap();
            cm.insert(intern_sel("alloc") as usize, nsobject_alloc as *const () as usize);
            cm.insert(intern_sel("allocWithZone:") as usize, nsobject_alloc_with_zone as *const () as usize);
            cm.insert(intern_sel("new") as usize, nsobject_new as *const () as usize);
            cm.insert(intern_sel("initialize") as usize, nsobject_initialize as *const () as usize);
            cm.insert(intern_sel("load") as usize, nsobject_dealloc as *const () as usize);
            cm.insert(intern_sel("class") as usize, nsobject_init as *const () as usize);
            cm.insert(intern_sel("superclass") as usize, nsobject_cls_superclass as *const () as usize);
            cm.insert(intern_sel("isSubclassOfClass:") as usize, nsobject_is_subclass_of as *const () as usize);
            cm.insert(intern_sel("instancesRespondToSelector:") as usize, nsobject_instances_respond as *const () as usize);
            cm.insert(intern_sel("instanceMethodForSelector:") as usize, nsobject_instance_method_for_selector as *const () as usize);
            cm.insert(intern_sel("conformsToProtocol:") as usize, nsobject_cls_conforms_to as *const () as usize);
        }
        let mut by_name = HashMap::default();
        by_name.insert("NSObject".into(), ns_obj as usize);
        let mut known_ptrs = std::collections::HashSet::default();
        known_ptrs.insert(ns_obj as usize);
        known_ptrs.insert(ns_meta as usize);
        RwLock::new(ClassRegistry {
            by_name,
            known_ptrs,
            ns_object: ns_obj as usize,
            ns_object_meta: ns_meta as usize,
        })
    })
}

/// The root class has nothing to set up.
pub(crate) extern "C-unwind" fn nsobject_initialize(_: *mut c_void, _: *const c_char) {}

pub fn ns_object_class() -> *const ObjcClass {
    registry().read().unwrap().ns_object as *const ObjcClass
}

pub fn ns_object_metaclass() -> *const ObjcClass {
    registry().read().unwrap().ns_object_meta as *const ObjcClass
}

extern "C-unwind" fn nsobject_alloc(cls: *const ObjcClass, _sel: *const c_char) -> *mut c_void {
    class_createInstance(cls, 0)
}
extern "C-unwind" fn nsobject_alloc_with_zone(cls: *const ObjcClass, _sel: *const c_char, _zone: *mut c_void) -> *mut c_void {
    class_createInstance(cls, 0)
}
/// `-copy` and `-mutableCopy` ask the class, which implements the methods taking a zone.
extern "C-unwind" fn nsobject_copy(obj: *mut c_void, _sel: *const c_char) -> *mut c_void {
    objc_msgSend(obj, intern_sel("copyWithZone:"), 0, 0, 0, 0)
}
extern "C-unwind" fn nsobject_mutable_copy(obj: *mut c_void, _sel: *const c_char) -> *mut c_void {
    objc_msgSend(obj, intern_sel("mutableCopyWithZone:"), 0, 0, 0, 0)
}
/// Objects that cannot change are their own copies.
extern "C-unwind" fn nsobject_copy_with_zone(obj: *mut c_void, _sel: *const c_char, _zone: *mut c_void) -> *mut c_void {
    objc_retain(obj)
}
extern "C-unwind" fn nsobject_init(obj: *mut c_void, _sel: *const c_char) -> *mut c_void { obj }
extern "C-unwind" fn nsobject_awake_from_nib(_obj: *mut c_void, _sel: *const c_char) {}
pub(crate) extern "C-unwind" fn nsobject_dealloc(_obj: *mut c_void, _sel: *const c_char) {}
pub(crate) extern "C-unwind" fn nsobject_new(cls: *const ObjcClass, _sel: *const c_char) -> *mut c_void {
    let inst = class_createInstance(cls, 0);
    objc_msgSend(inst, intern_sel("init"), 0, 0, 0, 0)
}
extern "C-unwind" fn nsobject_hash(obj: *const c_void, _sel: *const c_char) -> usize { obj as usize }
extern "C-unwind" fn nsobject_is_equal(obj: *const c_void, _sel: *const c_char, other: *const c_void) -> bool { obj == other }
extern "C-unwind" fn nsobject_superclass(obj: *const c_void, _sel: *const c_char) -> *const ObjcClass { class_getSuperclass(object_getClass(obj)) }
extern "C-unwind" fn nsobject_cls_superclass(cls: *const ObjcClass, _sel: *const c_char) -> *const ObjcClass { class_getSuperclass(cls) }
extern "C-unwind" fn nsobject_is_kind_of(obj: *const c_void, _sel: *const c_char, cls: *const ObjcClass) -> bool { objc_opt_isKindOfClass(obj, cls) }
extern "C-unwind" fn nsobject_is_member_of(obj: *const c_void, _sel: *const c_char, cls: *const ObjcClass) -> bool { !obj.is_null() && object_getClass(obj) == cls }
/// `-methodForSelector:`: the receiver's implementation (class methods for a class receiver).
extern "C-unwind" fn nsobject_method_for_selector(obj: *const c_void, _sel: *const c_char, query: *const c_char) -> *mut c_void {
    if query.is_null() {
        return std::ptr::null_mut();
    }
    crate::runtime::class_getMethodImplementation(object_getClass(obj), query) as *mut c_void
}

/// `+instanceMethodForSelector:`: the implementation instances of the receiver use.
extern "C-unwind" fn nsobject_instance_method_for_selector(cls: *const c_void, _sel: *const c_char, query: *const c_char) -> *mut c_void {
    if query.is_null() {
        return std::ptr::null_mut();
    }
    crate::runtime::class_getMethodImplementation(cls as *const ObjcClass, query) as *mut c_void
}

pub(crate) extern "C-unwind" fn nsobject_responds_to(obj: *const c_void, _sel: *const c_char, query: *const c_char) -> bool {
    let cls = object_getClass(obj);
    let ok = class_respondsToSelector(cls, query);
    static TRACE: OnceLock<bool> = OnceLock::new();
    if *TRACE.get_or_init(|| std::env::var_os("OBUNTU_MAC_TRACE_RESPONDS").is_some()) {
        let cname = if cls.is_null() { "nil" } else { unsafe { (*cls).name.as_str() } };
        let qname = if query.is_null() { "nil" } else { unsafe { CStr::from_ptr(query).to_str().unwrap_or("?") } };
        eprintln!("[objc-responds] [{cname} respondsToSelector:@selector({qname})] -> {ok}");
    }
    ok
}
extern "C-unwind" fn nsobject_instances_respond(cls: *const ObjcClass, _sel: *const c_char, query: *const c_char) -> bool {
    let ok = class_respondsToSelector(cls, query);
    static TRACE: OnceLock<bool> = OnceLock::new();
    if *TRACE.get_or_init(|| std::env::var_os("OBUNTU_MAC_TRACE_RESPONDS").is_some()) {
        let canon = canonicalize_class_ptr(cls);
        let cname = if canon.is_null() { "nil" } else { unsafe { (*canon).name.as_str() } };
        let qname = if query.is_null() { "nil" } else { unsafe { CStr::from_ptr(query).to_str().unwrap_or("?") } };
        eprintln!("[objc-responds] [{cname} instancesRespondToSelector:@selector({qname})] -> {ok}");
    }
    ok
}
extern "C-unwind" fn nsobject_conforms_to(obj: *const c_void, _sel: *const c_char, proto: *const crate::protocol::ObjcProtocol) -> bool { crate::protocol::class_keeps_to(object_getClass(obj), proto) }
extern "C-unwind" fn nsobject_cls_conforms_to(cls: *const ObjcClass, _sel: *const c_char, proto: *const crate::protocol::ObjcProtocol) -> bool { crate::protocol::class_keeps_to(cls, proto) }
extern "C-unwind" fn nsobject_is_subclass_of(cls: *const ObjcClass, _sel: *const c_char, target: *const ObjcClass) -> bool {
    let mut cur = cls;
    let mut depth = 0;
    while !cur.is_null() && depth < 64 {
        if cur == target { return true; }
        cur = unsafe { (*cur).superclass };
        depth += 1;
    }
    false
}

static HOOK_GET_CLASS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static HOOK_GET_IMAGE_NAME: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static HOOK_LAZY_CLASS_NAMER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

extern "C" fn default_hook_get_class(_name: *const c_char, _out: *mut *const ObjcClass) -> bool {
    false
}
extern "C" fn default_hook_get_image_name(_cls: *const ObjcClass, _out: *mut *const c_char) -> bool {
    false
}
extern "C" fn default_hook_lazy_class_namer(_cls: *const ObjcClass) -> *const c_char {
    std::ptr::null()
}

pub extern "C" fn objc_setHook_getClass(new_val: *const c_void, out_old: *mut *const c_void) {
    let prev = HOOK_GET_CLASS.swap(new_val as usize, std::sync::atomic::Ordering::AcqRel);
    if !out_old.is_null() {
        let old_fn = if prev != 0 { prev } else { default_hook_get_class as *const () as usize };
        unsafe { *out_old = old_fn as *const c_void; }
    }
}

pub extern "C" fn objc_setHook_getImageName(new_val: *const c_void, out_old: *mut *const c_void) {
    let prev = HOOK_GET_IMAGE_NAME.swap(new_val as usize, std::sync::atomic::Ordering::AcqRel);
    if !out_old.is_null() {
        let old_fn = if prev != 0 { prev } else { default_hook_get_image_name as *const () as usize };
        unsafe { *out_old = old_fn as *const c_void; }
    }
}

pub extern "C" fn objc_setHook_lazyClassNamer(new_val: *const c_void, out_old: *mut *const c_void) {
    let prev = HOOK_LAZY_CLASS_NAMER.swap(new_val as usize, std::sync::atomic::Ordering::AcqRel);
    if !out_old.is_null() {
        let old_fn = if prev != 0 { prev } else { default_hook_lazy_class_namer as *const () as usize };
        unsafe { *out_old = old_fn as *const c_void; }
    }
}

pub extern "C" fn class_setSuperclass(cls: *mut ObjcClass, new_super: *const ObjcClass) -> *const ObjcClass {
    if cls.is_null() {
        return std::ptr::null();
    }
    let canon = crate::macho_init::canonical_objc_class(cls as usize)
        .map(|p| p as *mut ObjcClass)
        .unwrap_or(cls);
    let old = unsafe { (*canon).superclass };
    unsafe { (*canon).superclass = new_super; }
    crate::cache::forget();
    old
}

pub extern "C" fn objc_rootAutorelease(obj: *mut c_void) -> *mut c_void {
    objc_autorelease(obj)
}

/// Look up a class in the ObjC registry without invoking `HOOK_GET_CLASS`
/// (which calls back into `libswiftCore`'s `getObjCClassByMangledName` and would
/// self-deadlock if called while Swift is realizing that class's metadata).
pub(crate) fn lookup_registered_class(name: &str) -> *const ObjcClass {
    registry().read().unwrap().by_name.get(name).copied().unwrap_or(0) as *const ObjcClass
}

pub extern "C" fn objc_getClass(name: *const c_char) -> *const ObjcClass {
    if name.is_null() { return std::ptr::null(); }
    let s = unsafe { CStr::from_ptr(name).to_string_lossy() };
    let found = lookup_registered_class(s.as_ref());
    if !found.is_null() {
        return found;
    }
    let hook = HOOK_GET_CLASS.load(std::sync::atomic::Ordering::Acquire);
    if hook != 0 {
        std::thread_local! {
            static IN_HOOK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        }
        let entered = IN_HOOK.with(|c| {
            if c.get() {
                false
            } else {
                c.set(true);
                true
            }
        });
        if entered {
            let mut out_cls: *const ObjcClass = std::ptr::null();
            let ok = obuntu_abi_darwin::guest_call::call_c(
                hook,
                &[name as u64, (&mut out_cls as *mut *const ObjcClass) as u64],
            );
            IN_HOOK.with(|c| c.set(false));
            if (ok & 0xff) != 0 && !out_cls.is_null() {
                return out_cls;
            }
        }
    }
    std::ptr::null()
}

pub extern "C" fn objc_getMetaClass(name: *const c_char) -> *const ObjcClass {
    let cls = objc_getClass(name);
    if cls.is_null() { std::ptr::null() } else { unsafe { (*cls).isa } }
}

pub extern "C-unwind" fn objc_allocateClassPair(
    superclass: *const ObjcClass,
    name: *const c_char,
    extra_bytes: usize,
) -> *mut ObjcClass {
    let cname = if name.is_null() {
        "AnonymousClass".to_owned()
    } else {
        unsafe { CStr::from_ptr(name).to_string_lossy().into_owned() }
    };
    let (root_obj, root_meta) = {
        let reg = registry().read().unwrap();
        (reg.ns_object as *const ObjcClass, reg.ns_object_meta as *const ObjcClass)
    };
    let sup = if superclass.is_null() { root_obj } else { superclass };
    let sup_meta = if sup.is_null() { root_meta } else { unsafe { (*sup).isa } };
    let base_size = if sup.is_null() {
        std::mem::size_of::<ObjcObject>()
    } else {
        unsafe { (*sup).instance_size }
    };
    let meta = new_class_box(root_meta, sup_meta, cname.clone(), std::mem::size_of::<ObjcClass>(), true);
    let cls = new_class_box(meta, sup, cname, base_size + extra_bytes, false);
    if let Ok(mut reg) = registry().write() {
        reg.known_ptrs.insert(meta as usize);
        reg.known_ptrs.insert(cls as usize);
    }
    cls
}

/// A class with no superclass, whose class methods fall back to its instance ones.
pub fn objc_allocateRootClass(name: *const c_char) -> *mut ObjcClass {
    let name = unsafe { CStr::from_ptr(name).to_string_lossy().into_owned() };
    let meta = new_class_box(ns_object_metaclass(), std::ptr::null(), name.clone(), std::mem::size_of::<ObjcClass>(), true);
    let cls = new_class_box(meta, std::ptr::null(), name, std::mem::size_of::<ObjcObject>(), false);
    unsafe { (*meta).superclass = cls };
    if let Ok(mut reg) = registry().write() {
        reg.known_ptrs.extend([meta as usize, cls as usize]);
    }
    cls
}

pub extern "C" fn objc_registerClassPair(cls: *mut ObjcClass) {
    if cls.is_null() { return; }
    let name = unsafe { (*cls).name.clone() };
    registry().write().unwrap().by_name.insert(name, cls as usize);
}

/// Takes a class away again. Its memory stays, for what still points to it.
pub extern "C" fn objc_disposeClassPair(cls: *mut ObjcClass) {
    if !is_known_objc_class(cls as usize) {
        return;
    }
    let (name, meta) = unsafe { ((*cls).name.clone(), (*cls).isa as usize) };
    let mut r = registry().write().unwrap_or_else(|e| e.into_inner());
    if r.by_name.get(&name) == Some(&(cls as usize)) {
        r.by_name.remove(&name);
    }
    r.known_ptrs.remove(&(cls as usize));
    r.known_ptrs.remove(&meta);
    crate::cache::forget();
}

fn store_method_type(cls: *mut ObjcClass, sel_key: usize, types: *const c_char) {
    if types.is_null() {
        return;
    }
    let s = unsafe { CStr::from_ptr(types) };
    if s.to_bytes().is_empty() {
        return;
    }
    let interned = crate::selector::sel_registerName(types) as usize;
    if interned != 0 {
        unsafe {
            (*cls).method_types.write().unwrap().insert(sel_key, interned);
        }
    }
}

pub extern "C-unwind" fn class_addMethod(cls: *mut ObjcClass, sel: *const c_char, imp: *const c_void, types: *const c_char) -> bool {
    if cls.is_null() || sel.is_null() || imp.is_null() { return false; }
    let key = sel as usize;
    {
        let mut methods = unsafe { (*cls).methods.write().unwrap() };
        if methods.contains_key(&key) { return false; }
        methods.insert(key, imp as usize);
    }
    crate::cache::forget();
    store_method_type(cls, key, types);
    true
}

pub extern "C-unwind" fn class_replaceMethod(cls: *mut ObjcClass, sel: *const c_char, imp: *const c_void, types: *const c_char) -> *const c_void {
    if cls.is_null() || sel.is_null() || imp.is_null() { return std::ptr::null(); }
    let key = sel as usize;
    let prev = {
        let mut methods = unsafe { (*cls).methods.write().unwrap() };
        methods.insert(key, imp as usize).unwrap_or(0) as *const c_void
    };
    crate::cache::forget();
    store_method_type(cls, key, types);
    prev
}

pub fn class_add_class_method_with_types(
    cls: *mut ObjcClass,
    sel: *const c_char,
    imp: *const c_void,
    types: *const c_char,
) -> bool {
    if cls.is_null() { return false; }
    let meta = unsafe { (*cls).isa as *mut ObjcClass };
    class_addMethod(meta, sel, imp, types)
}

pub fn class_add_class_method(cls: *mut ObjcClass, sel: *const c_char, imp: *const c_void) -> bool {
    class_add_class_method_with_types(cls, sel, imp, std::ptr::null())
}

/// Canonicalize a class pointer that may be either a known realized `ObjcClass*`
/// or a raw Mach-O / Swift class metadata pointer registered in `macho_init`.
#[inline]
pub fn canonicalize_class_ptr(cls: *const ObjcClass) -> *const ObjcClass {
    let addr = cls as usize;
    if addr < 0x1000 || (addr & 7) != 0 {
        return std::ptr::null();
    }
    if is_known_objc_class(addr) {
        return cls;
    }
    if let Some(canon) = crate::macho_init::canonical_objc_class(addr) {
        if is_known_objc_class(canon) {
            return canon as *const ObjcClass;
        }
    }
    std::ptr::null()
}

pub extern "C" fn class_getName(cls: *const ObjcClass) -> *const c_char {
    let canon = canonicalize_class_ptr(cls);
    if canon.is_null() { b"nil\0".as_ptr() as *const c_char } else { intern_sel(unsafe { &(*canon).name }) }
}

pub extern "C" fn object_getClassName(obj: *const c_void) -> *const c_char {
    class_getName(object_getClass(obj))
}
/// The room asked for behind an object's own variables.
pub extern "C" fn object_getIndexedIvars(obj: *mut c_void) -> *mut c_void {
    let size = class_getInstanceSize(object_getClass(obj));
    if obj.is_null() || size == 0 { std::ptr::null_mut() } else { (obj as usize + size.next_multiple_of(8)) as *mut c_void }
}

pub extern "C" fn class_getSuperclass(cls: *const ObjcClass) -> *const ObjcClass {
    let addr = cls as usize;
    if addr < 0x1000 || (addr & 7) != 0 {
        return std::ptr::null();
    }
    let canon = canonicalize_class_ptr(cls);
    if !canon.is_null() {
        let sup = unsafe { (*canon).superclass };
        if sup.is_null() {
            return std::ptr::null();
        }
        let canon_sup = canonicalize_class_ptr(sup);
        return if canon_sup.is_null() { sup } else { canon_sup };
    }
    // Fallback for dynamically allocated Swift class metadata whose `+0x08` slot holds its superclass pointer.
    let raw_sup = unsafe { *(addr as *const usize).add(1) } as *const ObjcClass;
    canonicalize_class_ptr(raw_sup)
}

pub extern "C" fn class_isMetaClass(cls: *const ObjcClass) -> bool {
    let canon = canonicalize_class_ptr(cls);
    !canon.is_null() && unsafe { (*canon).is_meta }
}

pub extern "C" fn class_getInstanceSize(cls: *const ObjcClass) -> usize {
    let cls = crate::macho_init::canonical_objc_class(cls as usize)
        .map(|c| c as *const ObjcClass)
        .unwrap_or(cls);
    if is_known_objc_class(cls as usize) {
        return unsafe { (*cls).instance_size };
    }
    // Swift generic class metadata allocated by `libswiftCore.dylib` isn't in `known_ptrs`,
    // but carries `FAST_IS_SWIFT_LEGACY | FAST_IS_SWIFT_STABLE` (`bits & 3 != 0`) at `+0x20`
    // and its Darwin `InstanceSize` (u32) at `+0x30`. Returning 0 here caused
    // `_swift_initClassMetadataImpl` to recompute subclass ivar offsets and fault writing
    // into read-only `__TEXT,__const`.
    let addr = cls as usize;
    if addr >= 0x1000 && addr < 0x0000_8000_0000_0000 && (addr & 7) == 0 {
        let bits = unsafe { *((addr + 0x20) as *const usize) };
        if (bits & 3) != 0 {
            let sz = unsafe { *((addr + 0x30) as *const u32) } as usize;
            if sz > 0 && sz < 0x100_0000 {
                return sz;
            }
        }
    }
    0
}

pub extern "C" fn class_createInstance(cls: *const ObjcClass, extra_bytes: usize) -> *mut c_void {
    let cls = crate::macho_init::canonical_objc_class(cls as usize)
        .map(|c| c as *const ObjcClass)
        .unwrap_or(cls);
    if !is_known_objc_class(cls as usize) {
        if std::env::var_os("OBUNTU_MAC_TRACE_UNRECOGNIZED").is_some() && !cls.is_null() {
            let isa = unsafe { *(cls as *const usize) };
            let isa_known = is_known_objc_class(isa);
            eprintln!("[objc] cannot instantiate unknown class {cls:p} (isa {isa:#x} known={isa_known}); recent sends: {:?}", crate::dispatch::recent_objc_sends(3));
        }
        return std::ptr::null_mut();
    }
    crate::cache::initialize_class(cls);
    let size = unsafe { (*cls).instance_size.max(std::mem::size_of::<ObjcObject>()) + extra_bytes };
    // Keep 16-byte alignment + 16-byte tail slack inside the raw heap allocation while `cls.instance_size` stays exact.
    let alloc_size = (size.max(16).saturating_add(16) + 15) & !15;
    extern "C" { fn calloc(nmemb: usize, size: usize) -> *mut c_void; }
    let ptr = unsafe { calloc(1, obuntu_abi_darwin::marks::room(alloc_size)) } as *mut u8;
    if ptr.is_null() { return std::ptr::null_mut(); }
    obuntu_abi_darwin::marks::put(ptr as usize, alloc_size, "an objc object");
    // Whatever was here before is not.
    obuntu_abi_darwin::counted::leave(ptr.cast());
    unsafe {
        let obj = &mut *(ptr as *mut ObjcObject);
        let raw_swift = (*cls).raw_swift_cls;
        obj.isa = if raw_swift != 0 { raw_swift as *const ObjcClass } else { cls };
    }
    side_shard(ptr as usize)
        .lock()
        .unwrap()
        .insert(ptr as usize, ObjMeta { refcount: 1, flags: FLAG_ALLOCATED });
    // ObjC++ `.cxx_construct`: construct C++ ivars superclass-first (exact Apple libobjc behavior).
    let sel_ctor = intern_sel(".cxx_construct");
    let sel_key = sel_ctor as usize;
    let mut ctors: Vec<usize> = Vec::new();
    let mut cur = cls;
    let mut depth = 0;
    while is_known_objc_class(cur as usize) && depth < 64 {
        if let Some(&imp) = unsafe { (*cur).methods.read().unwrap().get(&sel_key) } {
            if imp != 0 { ctors.push(imp); }
        }
        cur = unsafe { (*cur).superclass };
        depth += 1;
    }
    let inst = ptr as *mut c_void;
    for imp in ctors.into_iter().rev() {
        let _ = crate::dispatch::dispatch_imp(imp as *const c_void, inst, sel_ctor, 0, 0, 0, 0);
    }
    inst
}

pub extern "C" fn objc_destructInstance(obj: *mut c_void) -> *mut c_void {
    if !is_objc_instance(obj) { return obj; }
    let sel_dtor = intern_sel(".cxx_destruct");
    let sel_key = sel_dtor as usize;
    let mut cur = object_getClass(obj);
    let mut depth = 0;
    while is_known_objc_class(cur as usize) && depth < 64 {
        if let Some(&imp) = unsafe { (*cur).methods.read().unwrap().get(&sel_key) } {
            if imp != 0 {
                let _ = crate::dispatch::dispatch_imp(imp as *const c_void, obj, sel_dtor, 0, 0, 0, 0);
            }
        }
        cur = unsafe { (*cur).superclass };
        depth += 1;
    }
    crate::assoc::objc_removeAssociatedObjects(obj);
    crate::weak::clear_weak_refs_for(obj);
    obj
}

pub extern "C" fn objc_constructInstance(cls: *const ObjcClass, bytes: *mut c_void) -> *mut c_void {
    let cls = canonicalize_class_ptr(cls);
    if cls.is_null() || bytes.is_null() { return std::ptr::null_mut(); }
    unsafe {
        let obj = &mut *(bytes as *mut ObjcObject);
        obj.isa = cls;
    }
    side_shard(bytes as usize)
        .lock()
        .unwrap()
        .insert(bytes as usize, ObjMeta { refcount: 1, flags: FLAG_CONSTRUCTED });
    bytes
}

pub extern "C" fn object_dispose(obj: *mut c_void) -> *mut c_void {
    if !is_objc_instance(obj) {
        return std::ptr::null_mut();
    }
    objc_destructInstance(obj);
    if let Some(flags) = side_table_remove(obj) {
        if (flags & FLAG_IMMORTAL) == 0 {
            unsafe { (*(obj as *mut ObjcObject)).isa = std::ptr::null(); }
            if (flags & FLAG_ALLOCATED) != 0 {
                obuntu_abi_darwin::marks::free(obj as usize);
            }
        }
    }
    std::ptr::null_mut()
}

fn ensure_dispatch_class(name: &str) -> *const ObjcClass {
    let existing = lookup_registered_class(name);
    if !existing.is_null() {
        return existing;
    }
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let existing = lookup_registered_class(name);
    if !existing.is_null() {
        return existing;
    }
    let ensure_parent = |parent_name: &str, super_cls: *const ObjcClass| -> *const ObjcClass {
        let p = lookup_registered_class(parent_name);
        if !p.is_null() {
            return p;
        }
        let Ok(cname) = std::ffi::CString::new(parent_name) else {
            return super_cls;
        };
        let c = objc_allocateClassPair(super_cls, cname.as_ptr(), 0);
        if c.is_null() {
            return lookup_registered_class(parent_name);
        }
        objc_registerClassPair(c);
        c
    };
    let os_obj = ensure_parent("OS_object", ns_object_class());
    let super_cls = if name == "OS_object" {
        return os_obj;
    } else if name == "OS_dispatch_object" || name == "OS_os_log" {
        os_obj
    } else {
        ensure_parent("OS_dispatch_object", os_obj)
    };
    ensure_parent(name, super_cls)
}

pub extern "C" fn object_getClass(obj: *const c_void) -> *const ObjcClass {
    let addr = obj as usize;
    if addr < 0x1000 || (addr & 7) != 0 || is_tagged_pointer(obj) {
        return std::ptr::null();
    }
    let isa = unsafe { (*(obj as *const ObjcObject)).isa };
    if is_known_objc_class(isa as usize) {
        return isa;
    }
    // Swift/ObjC guest code can pass a raw Mach-O class pointer directly (e.g. Swift type metadata
    // address in `__DATA,__objc_data`) or an instance whose `isa` is a raw Mach-O class pointer.
    if let Some(canon_cls) = crate::macho_init::canonical_objc_class(addr) {
        let meta = unsafe { (*(canon_cls as *const ObjcObject)).isa };
        if is_known_objc_class(meta as usize) {
            return meta;
        }
    }
    if let Some(canon_isa) = crate::macho_init::canonical_objc_class(isa as usize) {
        if is_known_objc_class(canon_isa) {
            return canon_isa as *const ObjcClass;
        }
    }
    if let Some(cls_name) = obuntu_abi_darwin::sync::dispatch_object_class_name(obj) {
        return ensure_dispatch_class(cls_name);
    }
    // Recognize CoreFoundation toll-free bridged objects (valid dummy ISA headers registered by darwin).
    let word0 = isa as usize as u64;
    if is_cf_const_str_isa(word0) {
        let cls = objc_getClass(c"NSString".as_ptr());
        if !cls.is_null() {
            return cls;
        }
    }
    let word1 = unsafe { *((addr + 8) as *const u64) };
    if let Some(is_base) = is_cf_isa_word(word0) {
        // The kind, and whether it can be changed.
        let name = match (is_base, word1 as u32, word1 >> 32 != 0) {
            (true, 7, false) => c"NSString",
            (true, 7, true) => c"NSMutableString",
            (true, 20, false) => c"NSData",
            (true, 20, true) => c"NSMutableData",
            (false, 1, false) => c"NSArray",
            (false, 1, true) => c"NSMutableArray",
            (false, 2, false) => c"NSDictionary",
            (false, 2, true) => c"NSMutableDictionary",
            (false, 3 | 7, _) => c"NSNumber",
            (false, 4, _) => c"NSURL",
            (false, 5, _) => c"NSBundle",
            (false, 6, _) => c"NSRunLoop",
            (false, 8, _) => c"NSLocale",
            (false, 9, _) => c"NSError",
            (false, 11, _) => c"NSTimeZone",
            (false, 13, false) => c"NSSet",
            (false, 13, true) => c"NSMutableSet",
            (false, 27, _) => c"NSDate",
            (false, 28, _) => c"NSCharacterSet",
            _ => return std::ptr::null(),
        };
        return objc_getClass(name.as_ptr());
    }
    // Recognize Mach-O `__DATA,__cfstring` constant NSString literals (`flags` at +8 = 0x7c8 / 0x7d0 / 0x7c0)
    if (word1 & 0xffff_ff00) == 0x700 {
        let ns_str = objc_getClass(b"NSString\0".as_ptr() as *const c_char);
        if !ns_str.is_null() {
            return ns_str;
        }
    }
    // Swift runtime dynamically allocated class metadata (not yet registered via objc_readClassPair):
    // `isa` at +0 is the raw metaclass pointer and `data` at +32 has FAST_IS_SWIFT_{LEGACY,STABLE}.
    let isa_addr = isa as usize;
    if isa_addr >= 0x10000 && (isa_addr & 7) == 0 && (isa_addr >> 48) == 0 {
        let data_bits = unsafe { *((addr + 32) as *const usize) };
        if (data_bits & 0x3) != 0 && (data_bits & !0x7) >= 0x10000 {
            return isa;
        }
    }
    std::ptr::null()
}

pub extern "C-unwind" fn class_getMethodImplementation(cls: *const ObjcClass, sel: *const c_char) -> *const c_void {
    if let Some(imp) = crate::cache::recall(cls as usize, sel as usize) {
        return imp;
    }
    let now = crate::cache::age();
    let imp = find_method_implementation(cls, sel);
    // One that is not set up yet has to come by the longer way, once.
    if !imp.is_null() && crate::cache::is_ready(cls) {
        crate::cache::remember(cls as usize, sel as usize, now, imp);
    }
    imp
}
fn find_method_implementation(cls: *const ObjcClass, sel: *const c_char) -> *const c_void {
    let start = canonicalize_class_ptr(cls);
    if start.is_null() || sel.is_null() { return std::ptr::null(); }
    let sel_key = sel as usize;
    let mut cur = start;
    let mut depth = 0;
    while !cur.is_null() && depth < 64 {
        let methods = unsafe { (*cur).methods.read().unwrap() };
        if let Some(&imp) = methods.get(&sel_key) { return imp as *const c_void; }
        let next = canonicalize_class_ptr(unsafe { (*cur).superclass });
        if next == cur { break; }
        cur = next;
        depth += 1;
    }
    // Fallback: canonicalize un-interned C-string selector pointers once
    let canon = crate::selector::sel_registerName(sel) as usize;
    if canon != sel_key {
        let mut cur = start;
        let mut depth = 0;
        while !cur.is_null() && depth < 64 {
            let methods = unsafe { (*cur).methods.read().unwrap() };
            if let Some(&imp) = methods.get(&canon) { return imp as *const c_void; }
            let next = canonicalize_class_ptr(unsafe { (*cur).superclass });
            if next == cur { break; }
            cur = next;
            depth += 1;
        }
    }
    std::ptr::null()
}

pub extern "C-unwind" fn class_respondsToSelector(cls: *const ObjcClass, sel: *const c_char) -> bool {
    !class_getMethodImplementation(cls, sel).is_null()
}
