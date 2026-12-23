//! Objective-C 2.0 class/metaclass registry, tagged pointers, and IMP lookup.

pub use crate::dispatch::{
    objc_alloc, objc_alloc_init, objc_autorelease, objc_autoreleasePoolPop,
    objc_autoreleasePoolPush, objc_msgSend, objc_msgSendSuper, objc_msgSendSuper2, objc_opt_class,
    objc_opt_isKindOfClass, objc_opt_respondsToSelector, objc_release, objc_retain,
};

use crate::ivar::{ObjcIvar, ObjcProperty};
use crate::protocol::class_conformsToProtocol;
use crate::selector::intern_sel;
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr};
use std::sync::{Mutex, OnceLock, RwLock};

#[repr(C)]
pub struct ObjcClass {
    pub isa: *const ObjcClass,
    pub superclass: *const ObjcClass,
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
    let table = SIDE_TABLE.get_or_init(|| std::array::from_fn(|_| Mutex::new(HashMap::new())));
    &table[(addr >> 4) & (SIDE_TABLE_SHARDS - 1)]
}

#[inline]
fn is_valid_obj_addr(obj: *const c_void) -> bool {
    let addr = obj as usize;
    addr >= 0x1000 && addr < 0x0000_8000_0000_0000 && (addr & 7) == 0 && !is_tagged_pointer(obj)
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

/// Returns `true` if `obj` is a live (non-deallocating) runtime-managed Objective-C instance
/// OR an object whose `isa` points to a known registered Objective-C class.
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
    is_known_objc_class(isa) || crate::macho_init::canonical_objc_class(isa).is_some()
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

struct ClassRegistry {
    by_name: HashMap<String, usize>,
    known_ptrs: std::collections::HashSet<usize>,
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
            name,
            instance_size,
            is_meta,
            raw_swift_cls: 0,
            methods: RwLock::new(HashMap::new()),
            method_types: RwLock::new(HashMap::new()),
            ivars: RwLock::new(Vec::new()),
            protocols: RwLock::new(Vec::new()),
            properties: RwLock::new(Vec::new()),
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
            m.insert(intern_sel("retain") as usize, objc_retain as *const () as usize);
            m.insert(intern_sel("release") as usize, objc_release as *const () as usize);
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
            cm.insert(intern_sel("initialize") as usize, nsobject_dealloc as *const () as usize);
            cm.insert(intern_sel("load") as usize, nsobject_dealloc as *const () as usize);
            cm.insert(intern_sel("class") as usize, nsobject_init as *const () as usize);
            cm.insert(intern_sel("superclass") as usize, nsobject_cls_superclass as *const () as usize);
            cm.insert(intern_sel("isSubclassOfClass:") as usize, nsobject_is_subclass_of as *const () as usize);
            cm.insert(intern_sel("instancesRespondToSelector:") as usize, nsobject_instances_respond as *const () as usize);
            cm.insert(intern_sel("instanceMethodForSelector:") as usize, nsobject_instance_method_for_selector as *const () as usize);
            cm.insert(intern_sel("conformsToProtocol:") as usize, nsobject_cls_conforms_to as *const () as usize);
        }
        let mut by_name = HashMap::new();
        by_name.insert("NSObject".into(), ns_obj as usize);
        let mut known_ptrs = std::collections::HashSet::new();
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

pub fn ns_object_class() -> *const ObjcClass {
    registry().read().unwrap().ns_object as *const ObjcClass
}

pub fn ns_object_metaclass() -> *const ObjcClass {
    registry().read().unwrap().ns_object_meta as *const ObjcClass
}

extern "C" fn nsobject_alloc(cls: *const ObjcClass, _sel: *const c_char) -> *mut c_void {
    class_createInstance(cls, 0)
}
extern "C" fn nsobject_alloc_with_zone(cls: *const ObjcClass, _sel: *const c_char, _zone: *mut c_void) -> *mut c_void {
    class_createInstance(cls, 0)
}
/// `-copy` and `-mutableCopy` ask the class, which implements the methods taking a zone.
extern "C" fn nsobject_copy(obj: *mut c_void, _sel: *const c_char) -> *mut c_void {
    objc_msgSend(obj, intern_sel("copyWithZone:"), 0, 0, 0, 0)
}
extern "C" fn nsobject_mutable_copy(obj: *mut c_void, _sel: *const c_char) -> *mut c_void {
    objc_msgSend(obj, intern_sel("mutableCopyWithZone:"), 0, 0, 0, 0)
}
/// Objects that cannot change are their own copies.
extern "C" fn nsobject_copy_with_zone(obj: *mut c_void, _sel: *const c_char, _zone: *mut c_void) -> *mut c_void {
    objc_retain(obj)
}
extern "C" fn nsobject_init(obj: *mut c_void, _sel: *const c_char) -> *mut c_void { obj }
extern "C" fn nsobject_awake_from_nib(_obj: *mut c_void, _sel: *const c_char) {}
pub(crate) extern "C" fn nsobject_dealloc(_obj: *mut c_void, _sel: *const c_char) {}
pub(crate) extern "C" fn nsobject_new(cls: *const ObjcClass, _sel: *const c_char) -> *mut c_void {
    let inst = class_createInstance(cls, 0);
    objc_msgSend(inst, intern_sel("init"), 0, 0, 0, 0)
}
extern "C" fn nsobject_hash(obj: *const c_void, _sel: *const c_char) -> usize { obj as usize }
extern "C" fn nsobject_is_equal(obj: *const c_void, _sel: *const c_char, other: *const c_void) -> bool { obj == other }
extern "C" fn nsobject_superclass(obj: *const c_void, _sel: *const c_char) -> *const ObjcClass { class_getSuperclass(object_getClass(obj)) }
extern "C" fn nsobject_cls_superclass(cls: *const ObjcClass, _sel: *const c_char) -> *const ObjcClass { class_getSuperclass(cls) }
extern "C" fn nsobject_is_kind_of(obj: *const c_void, _sel: *const c_char, cls: *const ObjcClass) -> bool { objc_opt_isKindOfClass(obj, cls) }
extern "C" fn nsobject_is_member_of(obj: *const c_void, _sel: *const c_char, cls: *const ObjcClass) -> bool { !obj.is_null() && object_getClass(obj) == cls }
/// `-methodForSelector:`: the receiver's implementation (class methods for a class receiver).
extern "C" fn nsobject_method_for_selector(obj: *const c_void, _sel: *const c_char, query: *const c_char) -> *mut c_void {
    if query.is_null() {
        return std::ptr::null_mut();
    }
    crate::runtime::class_getMethodImplementation(object_getClass(obj), query) as *mut c_void
}

/// `+instanceMethodForSelector:`: the implementation instances of the receiver use.
extern "C" fn nsobject_instance_method_for_selector(cls: *const c_void, _sel: *const c_char, query: *const c_char) -> *mut c_void {
    if query.is_null() {
        return std::ptr::null_mut();
    }
    crate::runtime::class_getMethodImplementation(cls as *const ObjcClass, query) as *mut c_void
}

pub(crate) extern "C" fn nsobject_responds_to(obj: *const c_void, _sel: *const c_char, query: *const c_char) -> bool {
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
extern "C" fn nsobject_instances_respond(cls: *const ObjcClass, _sel: *const c_char, query: *const c_char) -> bool {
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
extern "C" fn nsobject_conforms_to(obj: *const c_void, _sel: *const c_char, proto: *const crate::protocol::ObjcProtocol) -> bool { class_conformsToProtocol(object_getClass(obj), proto) }
extern "C" fn nsobject_cls_conforms_to(cls: *const ObjcClass, _sel: *const c_char, proto: *const crate::protocol::ObjcProtocol) -> bool { class_conformsToProtocol(cls, proto) }
extern "C" fn nsobject_is_subclass_of(cls: *const ObjcClass, _sel: *const c_char, target: *const ObjcClass) -> bool {
    let mut cur = cls;
    let mut depth = 0;
    while !cur.is_null() && depth < 64 {
        if cur == target { return true; }
        cur = unsafe { (*cur).superclass };
        depth += 1;
    }
    false
}

pub extern "C" fn objc_getClass(name: *const c_char) -> *const ObjcClass {
    if name.is_null() { return std::ptr::null(); }
    let s = unsafe { CStr::from_ptr(name).to_string_lossy() };
    registry().read().unwrap().by_name.get(s.as_ref()).copied().unwrap_or(0) as *const ObjcClass
}

pub extern "C" fn objc_getMetaClass(name: *const c_char) -> *const ObjcClass {
    let cls = objc_getClass(name);
    if cls.is_null() { std::ptr::null() } else { unsafe { (*cls).isa } }
}

pub extern "C" fn objc_allocateClassPair(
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

pub extern "C" fn class_addMethod(cls: *mut ObjcClass, sel: *const c_char, imp: *const c_void, types: *const c_char) -> bool {
    if cls.is_null() || sel.is_null() || imp.is_null() { return false; }
    let key = sel as usize;
    {
        let mut methods = unsafe { (*cls).methods.write().unwrap() };
        if methods.contains_key(&key) { return false; }
        methods.insert(key, imp as usize);
    }
    store_method_type(cls, key, types);
    true
}

pub extern "C" fn class_replaceMethod(cls: *mut ObjcClass, sel: *const c_char, imp: *const c_void, types: *const c_char) -> *const c_void {
    if cls.is_null() || sel.is_null() || imp.is_null() { return std::ptr::null(); }
    let key = sel as usize;
    let prev = {
        let mut methods = unsafe { (*cls).methods.write().unwrap() };
        methods.insert(key, imp as usize).unwrap_or(0) as *const c_void
    };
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
    if !is_known_objc_class(cls as usize) { 0 } else { unsafe { (*cls).instance_size } }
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
    let size = unsafe { (*cls).instance_size.max(std::mem::size_of::<ObjcObject>()) + extra_bytes };
    // Keep 16-byte alignment + 16-byte tail slack inside the raw heap allocation while `cls.instance_size` stays exact.
    let alloc_size = (size.max(16).saturating_add(16) + 15) & !15;
    extern "C" { fn calloc(nmemb: usize, size: usize) -> *mut c_void; }
    let ptr = unsafe { calloc(1, alloc_size) } as *mut u8;
    if ptr.is_null() { return std::ptr::null_mut(); }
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
                extern "C" { fn free(ptr: *mut c_void); }
                unsafe { free(obj); }
            }
        }
    }
    std::ptr::null_mut()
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
    // Recognize CoreFoundation toll-free bridged objects (`CF_MAGIC = 0x43464f424a303031` and `CF_EXT_MAGIC = 0x4346455854303032`)
    let word0 = isa as usize as u64;
    let word1 = unsafe { *((addr + 8) as *const u64) };
    if word0 == 0x4346_4f42_4a30_3031 {
        let type_id = (word1 & 0xffff_ffff) as u32;
        let cname: Option<&[u8]> = match type_id {
            7 => Some(b"NSString\0"),
            20 => Some(b"NSData\0"),
            _ => None,
        };
        if let Some(n) = cname {
            let c = objc_getClass(n.as_ptr() as *const c_char);
            if !c.is_null() {
                return c;
            }
        }
    }
    if word0 == 0x4346_4558_5430_3032 {
        let kind = (word1 & 0xffff_ffff) as u32;
        let cname: Option<&[u8]> = match kind {
            1 => Some(b"NSArray\0"),
            2 => Some(b"NSDictionary\0"),
            3 | 7 => Some(b"NSNumber\0"),
            4 => Some(b"NSURL\0"),
            5 => Some(b"NSBundle\0"),
            6 => Some(b"NSRunLoop\0"),
            8 => Some(b"NSLocale\0"),
            _ => None,
        };
        if let Some(n) = cname {
            let c = objc_getClass(n.as_ptr() as *const c_char);
            if !c.is_null() {
                return c;
            }
        }
    }
    // Recognize Mach-O `__DATA,__cfstring` constant NSString literals (`flags` at +8 = 0x7c8 / 0x7d0 / 0x7c0)
    if (word1 & 0xffff_ff00) == 0x700 {
        let ns_str = objc_getClass(b"NSString\0".as_ptr() as *const c_char);
        if !ns_str.is_null() {
            return ns_str;
        }
    }
    std::ptr::null()
}

pub extern "C" fn class_getMethodImplementation(cls: *const ObjcClass, sel: *const c_char) -> *const c_void {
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

pub extern "C" fn class_respondsToSelector(cls: *const ObjcClass, sel: *const c_char) -> bool {
    !class_getMethodImplementation(cls, sel).is_null()
}
