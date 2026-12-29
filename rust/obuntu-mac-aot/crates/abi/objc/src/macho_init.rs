//! Mach-O Objective-C 2.0 metadata section scanner & registrar.

use crate::macho_parse::{
    attach_ivars_from_list, attach_properties_from_list, attach_protocols_from_list, in_range,
    parse_method_list, rd_u32, rd_u64, read_cstr, wr_u64, MAX_ENTRIES,
};
use crate::protocol::register_named_protocol;
use crate::runtime::{
    class_add_class_method_with_types, class_replaceMethod, is_known_objc_class,
    lookup_registered_class, objc_allocateClassPair, objc_registerClassPair, ObjcClass,
};
use crate::selector::intern_sel;
use obuntu_abi_darwin::fast::HashMap;
use std::ffi::CString;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{OnceLock, RwLock};

const FAST_DATA_MASK: usize = 0x0000_7fff_ffff_fff8;
const RO_META: u32 = 1;

/// Process-wide map from raw Mach-O `objc_class` / metaclass pointers across ALL loaded images
/// to their canonical realized `ObjcClass*` pointers (fixes cross-framework classrefs & categories).
static HAS_REALIZED_RAW_CLASSES: AtomicBool = AtomicBool::new(false);
static REALIZED_RAW_CLASSES: OnceLock<RwLock<HashMap<usize, usize>>> = OnceLock::new();
static CANON_TO_RAW_CLASSES: OnceLock<RwLock<HashMap<usize, usize>>> = OnceLock::new();

fn global_realized() -> &'static RwLock<HashMap<usize, usize>> {
    REALIZED_RAW_CLASSES.get_or_init(|| RwLock::new(HashMap::default()))
}

fn global_canon_to_raw() -> &'static RwLock<HashMap<usize, usize>> {
    CANON_TO_RAW_CLASSES.get_or_init(|| RwLock::new(HashMap::default()))
}

/// Resolve any raw Mach-O class/metaclass pointer from any previously loaded image to its
/// canonical realized `ObjcClass*` pointer.
#[inline]
pub fn canonical_objc_class(raw_cls: usize) -> Option<usize> {
    if !HAS_REALIZED_RAW_CLASSES.load(Ordering::Acquire) {
        return None;
    }
    global_realized().read().unwrap().get(&raw_cls).copied()
}

/// Reverse-lookup the originating raw Mach-O class address for a realized canonical `ObjcClass*`.
/// Used by `+[NSBundle bundleForClass:]` to map realized classes back to their Mach-O image.
#[inline]
pub fn raw_macho_addr_for_class(canon_cls: usize) -> Option<usize> {
    if !HAS_REALIZED_RAW_CLASSES.load(Ordering::Acquire) {
        return None;
    }
    global_canon_to_raw().read().unwrap().get(&canon_cls).copied()
}

/// Resolve a raw Mach-O class pointer to its canonical realized `ObjcClass*` ONLY when it is a
/// pure Objective-C class (NOT a Swift `@objc` class whose raw Mach-O struct carries its live
/// Swift `ValueWitnessTable` at `-8` and Swift vtable at `+0x50+`).
#[inline]
pub fn canonical_non_swift_objc_class(raw_cls: usize) -> Option<usize> {
    let canon = canonical_objc_class(raw_cls)?;
    if unsafe { (*(canon as *const ObjcClass)).raw_swift_cls } != 0 {
        None
    } else {
        Some(canon)
    }
}

/// Makes objects whose `isa` is `raw` (a static class-shaped symbol) belong to `canon`.
pub(crate) fn map_raw_class(raw: usize, canon: usize) {
    insert_realized_raw(raw, canon);
}

/// Registers an alias pointer (such as a Swift `KIND_OBJC_CLASS_WRAPPER` metadata box)
/// so ObjC runtime entry points (`objc_allocWithZone`, `class_createInstance`,
/// `objc_msgSendSuper2`, `objc_msgSend`, ...) resolve it to its canonical `ObjcClass*`.
pub fn register_class_alias(alias: usize, cls: usize) {
    if alias == 0 || cls == 0 {
        return;
    }
    let resolved = canonical_objc_class(cls).unwrap_or(cls);
    if is_known_objc_class(resolved) {
        global_realized().write().unwrap().insert(alias, resolved);
        HAS_REALIZED_RAW_CLASSES.store(true, Ordering::Release);
    }
}

fn insert_realized_raw(raw: usize, canon: usize) {
    global_realized().write().unwrap().insert(raw, canon);
    global_canon_to_raw().write().unwrap().entry(canon).or_insert(raw);
    HAS_REALIZED_RAW_CLASSES.store(true, Ordering::Release);
    crate::cache::forget();
}

/// Associate a host-allocated Darwin `TargetClassMetadata` (such as a generic `NSHostingView<T>`
/// or `NSHostingController<T>`) with its canonical `ObjcClass*`.
pub fn register_swift_class_alias(raw_swift: usize, canon_objc: usize) {
    insert_realized_raw(raw_swift, canon_objc);
}

#[derive(Debug, Clone)]
pub struct MachoSection {
    pub segname: String,
    pub sectname: String,
    pub addr: usize,
    pub size: usize,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct MachoObjcInitReport {
    pub selrefs_interned: usize,
    pub protocols_registered: usize,
    pub classes_registered: usize,
    pub classrefs_resolved: usize,
    pub categories_attached: usize,
}

fn realize_macho_class(
    raw_cls: usize,
    lo: usize,
    hi: usize,
    realized: &mut HashMap<usize, *mut ObjcClass>,
) -> Option<*mut ObjcClass> {
    if let Some(&existing) = realized.get(&raw_cls) {
        return Some(existing);
    }
    if let Some(canon) = canonical_objc_class(raw_cls) {
        let p = canon as *mut ObjcClass;
        realized.insert(raw_cls, p);
        return Some(p);
    }
    if !in_range(raw_cls, 40, lo, hi) {
        return None;
    }
    let raw_data = rd_u64(raw_cls + 32);
    let ro = raw_data & FAST_DATA_MASK;
    if !in_range(ro, 72, lo, hi) || (rd_u32(ro) & RO_META) != 0 {
        return None;
    }
    let name = read_cstr(rd_u64(ro + 24), lo, hi)?;
    crate::introspection::record_image_class(lo, hi, &name);
    let raw_super = rd_u64(raw_cls + 8);
    let super_cls: *const ObjcClass = if raw_super != 0 && raw_super != raw_cls {
        if let Some(&sc) = realized.get(&raw_super) {
            sc as *const ObjcClass
        } else if let Some(sc) = canonical_objc_class(raw_super) {
            sc as *const ObjcClass
        } else if in_range(raw_super, 40, lo, hi) {
            realize_macho_class(raw_super, lo, hi, realized)
                .map(|p| p as *const ObjcClass)
                .unwrap_or(std::ptr::null())
        } else if is_known_objc_class(raw_super) {
            raw_super as *const ObjcClass
        } else {
            std::ptr::null()
        }
    } else {
        std::ptr::null()
    };

    let cname = CString::new(name.as_str()).ok()?;
    let existing = lookup_registered_class(&name);
    let cls = if !existing.is_null() {
        existing as *mut ObjcClass
    } else {
        let c = objc_allocateClassPair(super_cls, cname.as_ptr(), 0);
        objc_registerClassPair(c);
        c
    };
    if !existing.is_null() && !super_cls.is_null() && super_cls != existing {
        // Avoid introducing cycles; only upgrade placeholder NSObject superclass if real super is known.
        let cur_sup = unsafe { (*cls).superclass };
        if cur_sup == crate::runtime::ns_object_class() && super_cls != crate::runtime::ns_object_class() {
            let mut walk = super_cls;
            let mut creates_cycle = false;
            for _ in 0..64 {
                if walk.is_null() { break; }
                if walk == cls as *const ObjcClass {
                    creates_cycle = true;
                    break;
                }
                walk = crate::runtime::class_getSuperclass(walk);
            }
            if !creates_cycle {
                unsafe { (*cls).superclass = super_cls; }
                crate::cache::forget();
            }
        }
    }
    realized.insert(raw_cls, cls);
    insert_realized_raw(raw_cls, cls as usize);
    if (raw_data & 0x3) != 0 {
        // Swift `@objc` class: keep raw Mach-O class metadata address so Swift vtable dispatch works!
        unsafe { (*cls).raw_swift_cls = raw_cls; }
    }

    for (sel, types, imp) in parse_method_list(rd_u64(ro + 32), lo, hi) {
        class_replaceMethod(cls, sel, imp, types);
    }
    attach_protocols_from_list(cls, rd_u64(ro + 40), lo, hi);
    let ro_start = rd_u32(ro + 4) as usize;
    let ro_size = rd_u32(ro + 8) as usize;
    let min_base = std::mem::size_of::<crate::runtime::ObjcObject>();
    let super_size = if !super_cls.is_null() {
        unsafe { (*super_cls).instance_size }.max(min_base)
    } else {
        // Root classes (`NSObject`, `Swift._SwiftObject`) own offset 0 (`isa`) and have
        // `ro_start == 0`; never slide them by `min_base` or every Swift class shifts +8!
        0
    };
    let ivar_slide = if super_size > ro_start { (super_size - ro_start + 7) & !7 } else { 0 };
    if ivar_slide > 0 && in_range(ro, 12, lo, hi) && (rd_u32(ro) & 1) == 0 {
        // Keep `ro->instanceStart` / `ro->instanceSize` in sync with our superclass size so
        // `libswiftCore.dylib`'s `_swift_updateClassMetadataImpl` starts resilient field layout
        // after `superclass->instance_size` instead of at offset 0 (`self->isa`).
        unsafe {
            *((ro + 4) as *mut u32) = (ro_start + ivar_slide) as u32;
            *((ro + 8) as *mut u32) = (ro_size.saturating_add(ivar_slide)) as u32;
        }
    }
    let max_ivar_end = attach_ivars_from_list(cls, rd_u64(ro + 48), lo, hi, ivar_slide);
    let swift_meta_size = if (raw_data & 0x3) != 0 && in_range(raw_cls, 0x34, lo, hi) {
        let s = rd_u32(raw_cls + 0x30) as usize;
        if s <= 65536 { s.saturating_add(ivar_slide) } else { 0 }
    } else {
        0
    };
    let computed_size = super_size
        .max(min_base)
        .max(ro_size.saturating_add(ivar_slide))
        .max(max_ivar_end)
        .max(swift_meta_size);
    unsafe {
        (*cls).instance_size = (*cls).instance_size.max(computed_size);
    }
    attach_properties_from_list(cls, rd_u64(ro + 64), lo, hi);

    let raw_meta = rd_u64(raw_cls);
    if raw_meta != 0 && raw_meta != raw_cls && in_range(raw_meta, 40, lo, hi) {
        let canon_meta = crate::runtime::object_getClass(cls as *const std::ffi::c_void) as usize;
        if canon_meta != 0 {
            insert_realized_raw(raw_meta, canon_meta);
        }
        let meta_ro = rd_u64(raw_meta + 32) & FAST_DATA_MASK;
        if in_range(meta_ro, 40, lo, hi) {
            for (sel, types, imp) in parse_method_list(rd_u64(meta_ro + 32), lo, hi) {
                class_add_class_method_with_types(cls, sel, imp, types);
            }
        }
    }
    Some(cls)
}

/// Realizes a heap-allocated generic Swift subclass of an Objective-C class so `objc_alloc` /
/// `class_createInstance` and Objective-C dispatch recognize it as a distinct ObjC class whose
/// `raw_swift_cls` points back to `raw_cls`.
pub fn realize_dynamic_swift_objc_class(
    raw_cls: usize,
    raw_super: usize,
    ro: usize,
    instance_size: usize,
) -> Option<*mut ObjcClass> {
    if raw_cls < 0x10000 || raw_cls >= 0x0000_8000_0000_0000 {
        return None;
    }
    if let Some(canon) = canonical_objc_class(raw_cls) {
        let cls = canon as *mut ObjcClass;
        let aligned = (instance_size.saturating_add(16) + 15) & !15;
        unsafe {
            if (*cls).instance_size < aligned {
                (*cls).instance_size = aligned;
            }
        }
        return Some(cls);
    }
    let super_cls: *const ObjcClass = if let Some(sc) = canonical_objc_class(raw_super) {
        sc as *const ObjcClass
    } else if is_known_objc_class(raw_super) {
        raw_super as *const ObjcClass
    } else {
        return None;
    };
    const USER_LO: usize = 0x10000;
    const USER_HI: usize = 0x0000_8000_0000_0000;
    let valid_ro = in_range(ro, 72, USER_LO, USER_HI) && (rd_u32(ro) & RO_META) == 0;
    let base_name = if valid_ro {
        read_cstr(rd_u64(ro + 24), USER_LO, USER_HI)
    } else {
        None
    };
    // Distinct generic specializations share the pattern's `ro->name`; give each instantiation
    // a unique runtime class name so `raw_swift_cls` and `instance_size` never collide.
    let unique_name = match base_name {
        Some(n) => format!("{n}@{raw_cls:#x}"),
        None => format!("_SwiftGenericObjC_{raw_cls:#x}"),
    };
    let cname = CString::new(unique_name).ok()?;
    let cls = objc_allocateClassPair(super_cls, cname.as_ptr(), 0);
    if cls.is_null() {
        return None;
    }
    objc_registerClassPair(cls);
    insert_realized_raw(raw_cls, cls as usize);
    let min_base = std::mem::size_of::<crate::runtime::ObjcObject>();
    let super_size = unsafe { (*super_cls).instance_size }.max(min_base);
    let aligned = (instance_size.saturating_add(16) + 15) & !15;
    unsafe {
        (*cls).raw_swift_cls = raw_cls;
        (*cls).instance_size = (*cls).instance_size.max(super_size).max(aligned);
    }
    if valid_ro {
        for (sel, types, imp) in parse_method_list(rd_u64(ro + 32), USER_LO, USER_HI) {
            class_replaceMethod(cls, sel, imp, types);
        }
        attach_protocols_from_list(cls, rd_u64(ro + 40), USER_LO, USER_HI);
        attach_properties_from_list(cls, rd_u64(ro + 64), USER_LO, USER_HI);
    }
    // Give the raw Swift metadata record its Objective-C metaclass `isa` when currently 0.
    let meta_cls = crate::runtime::object_getClass(cls as *const std::ffi::c_void) as usize;
    if meta_cls != 0 && rd_u64(raw_cls) == 0 {
        wr_u64(raw_cls, meta_cls);
    }
    Some(cls)
}

/// Scan and register ObjC2 Mach-O sections in `[image_lo, image_hi)`.
pub fn register_macho_objc_sections(
    image_lo: usize,
    image_hi: usize,
    sections: &[MachoSection],
) -> MachoObjcInitReport {
    let mut report = MachoObjcInitReport::default();
    let find = |name: &str| sections.iter().find(|s| s.sectname == name);

    if let Some(sec) = find("__objc_selrefs") {
        for i in 0..(sec.size / 8).min(MAX_ENTRIES) {
            let slot = sec.addr + i * 8;
            if let Some(name) = read_cstr(rd_u64(slot), image_lo, image_hi) {
                wr_u64(slot, intern_sel(&name) as usize);
                report.selrefs_interned += 1;
            }
        }
    }

    if let Some(sec) = find("__objc_protolist") {
        for i in 0..(sec.size / 8).min(MAX_ENTRIES) {
            let proto_ptr = rd_u64(sec.addr + i * 8);
            if in_range(proto_ptr, 16, image_lo, image_hi) {
                if let Some(name) = read_cstr(rd_u64(proto_ptr + 8), image_lo, image_hi) {
                    let canon = register_named_protocol(&name);
                    crate::macho_parse::fill_protocol(unsafe { &*canon }, proto_ptr, image_lo, image_hi);
                    report.protocols_registered += 1;
                }
            }
        }
    }

    if let Some(sec) = find("__objc_protorefs") {
        for i in 0..(sec.size / 8).min(MAX_ENTRIES) {
            let slot = sec.addr + i * 8;
            let raw_proto = rd_u64(slot);
            if in_range(raw_proto, 16, image_lo, image_hi) {
                if let Some(name) = read_cstr(rd_u64(raw_proto + 8), image_lo, image_hi) {
                    let canon = register_named_protocol(&name);
                    wr_u64(slot, canon as usize);
                }
            }
        }
    }

    let mut realized: HashMap<usize, *mut ObjcClass> = HashMap::default();
    for sec_name in ["__objc_classlist", "__objc_nlclslist"] {
        if let Some(sec) = find(sec_name) {
            for i in 0..(sec.size / 8).min(MAX_ENTRIES) {
                let raw_cls = rd_u64(sec.addr + i * 8);
                if raw_cls != 0 && !realized.contains_key(&raw_cls) {
                    if realize_macho_class(raw_cls, image_lo, image_hi, &mut realized).is_some() {
                        report.classes_registered += 1;
                    }
                }
            }
        }
    }

    for sec_name in ["__objc_classrefs", "__objc_superrefs"] {
        if let Some(sec) = find(sec_name) {
            for i in 0..(sec.size / 8).min(MAX_ENTRIES) {
                let slot = sec.addr + i * 8;
                let raw_cls = rd_u64(slot);
                if raw_cls == 0 { continue; }
                if let Some(&canon) = realized.get(&raw_cls) {
                    if unsafe { (*canon).raw_swift_cls } == 0 {
                        wr_u64(slot, canon as usize);
                    }
                    report.classrefs_resolved += 1;
                } else if let Some(canon) = canonical_non_swift_objc_class(raw_cls) {
                    wr_u64(slot, canon);
                    report.classrefs_resolved += 1;
                } else if let Some(canon) = realize_macho_class(raw_cls, image_lo, image_hi, &mut realized) {
                    if unsafe { (*canon).raw_swift_cls } == 0 {
                        wr_u64(slot, canon as usize);
                    }
                    report.classes_registered += 1;
                    report.classrefs_resolved += 1;
                }
            }
        }
    }

    for sec_name in ["__objc_catlist", "__objc_nlcatlist"] {
        if let Some(sec) = find(sec_name) {
            for i in 0..(sec.size / 8).min(MAX_ENTRIES) {
                let cat = rd_u64(sec.addr + i * 8);
                if !in_range(cat, 48, image_lo, image_hi) { continue; }
                let raw_cls = rd_u64(cat + 8);
                let target_cls = if let Some(&c) = realized.get(&raw_cls) {
                    c
                } else if let Some(c) = canonical_objc_class(raw_cls) {
                    c as *mut ObjcClass
                } else if let Some(c) = realize_macho_class(raw_cls, image_lo, image_hi, &mut realized) {
                    c
                } else if is_known_objc_class(raw_cls) {
                    raw_cls as *mut ObjcClass
                } else {
                    continue;
                };
                for (sel, types, imp) in parse_method_list(rd_u64(cat + 16), image_lo, image_hi) {
                    class_replaceMethod(target_cls, sel, imp, types);
                }
                for (sel, types, imp) in parse_method_list(rd_u64(cat + 24), image_lo, image_hi) {
                    class_add_class_method_with_types(target_cls, sel, imp, types);
                }
                attach_protocols_from_list(target_cls, rd_u64(cat + 32), image_lo, image_hi);
                attach_properties_from_list(target_cls, rd_u64(cat + 40), image_lo, image_hi);
                report.categories_attached += 1;
            }
        }
    }

    report
}

const USER_ADDR_LO: usize = 0x1000;
const USER_ADDR_HI: usize = 0x0000_7fff_ffff_f000;

/// Realize a dynamically or statically allocated Swift ObjC-compatible class structure
/// (`objc_readClassPair` / `_objc_realizeClassFromSwift`) and return the raw Swift class pointer
/// so Swift retains its metadata header, value witness table (`-8`), and vtable (`+0x50+`).
fn realize_swift_class_pair(raw_cls: usize) -> *mut std::ffi::c_void {
    if raw_cls < USER_ADDR_LO || raw_cls >= USER_ADDR_HI {
        return raw_cls as *mut std::ffi::c_void;
    }
    if let Some(canon_addr) = canonical_objc_class(raw_cls) {
        // `libswiftCore.dylib` invokes `_objc_realizeClassFromSwift` after `_swift_updateClassMetadata2`
        // finishes computing resilient field offsets and `InstanceSize`. Sync the canonical ObjC class's
        // `instance_size` and ivar table with the updated Mach-O `class_ro_t` and Swift metadata.
        let raw_data = rd_u64(raw_cls + 32);
        let ro = raw_data & FAST_DATA_MASK;
        if in_range(ro, 72, USER_ADDR_LO, USER_ADDR_HI) {
            let canon_cls = canon_addr as *mut ObjcClass;
            let super_cls = unsafe { (*canon_cls).superclass };
            let min_base = std::mem::size_of::<crate::runtime::ObjcObject>();
            let super_size = if !super_cls.is_null() {
                unsafe { (*super_cls).instance_size }.max(min_base)
            } else {
                0
            };
            let ro_start = rd_u32(ro + 4) as usize;
            let ro_size = rd_u32(ro + 8) as usize;
            let ivar_slide = if super_size > ro_start { (super_size - ro_start + 7) & !7 } else { 0 };
            if ivar_slide > 0 && (rd_u32(ro) & 1) == 0 {
                unsafe {
                    *((ro + 4) as *mut u32) = (ro_start + ivar_slide) as u32;
                    *((ro + 8) as *mut u32) = (ro_size.saturating_add(ivar_slide)) as u32;
                }
            }
            let max_ivar_end = attach_ivars_from_list(canon_cls, rd_u64(ro + 48), USER_ADDR_LO, USER_ADDR_HI, ivar_slide);
            let swift_meta_size = rd_u32(raw_cls + 0x30) as usize;
            let swift_sz = if swift_meta_size <= 65536 { swift_meta_size.saturating_add(ivar_slide) } else { 0 };
            let computed_size = super_size
                .max(min_base)
                .max(ro_size.saturating_add(ivar_slide))
                .max(max_ivar_end)
                .max(swift_sz);
            unsafe {
                (*canon_cls).instance_size = (*canon_cls).instance_size.max(computed_size);
            }
        }
        return raw_cls as *mut std::ffi::c_void;
    }
    let raw_data = rd_u64(raw_cls + 32);
    let ro = raw_data & FAST_DATA_MASK;
    if !in_range(ro, 72, USER_ADDR_LO, USER_ADDR_HI) {
        return raw_cls as *mut std::ffi::c_void;
    }
    let name = read_cstr(rd_u64(ro + 24), USER_ADDR_LO, USER_ADDR_HI)
        .unwrap_or_else(|| format!("_SwiftClass_{raw_cls:x}"));
    let raw_super = rd_u64(raw_cls + 8);
    let super_cls: *const ObjcClass = if raw_super >= USER_ADDR_LO && raw_super != raw_cls {
        if let Some(sc) = canonical_objc_class(raw_super) {
            sc as *const ObjcClass
        } else if is_known_objc_class(raw_super) {
            raw_super as *const ObjcClass
        } else {
            std::ptr::null()
        }
    } else {
        std::ptr::null()
    };
    let Ok(cname) = CString::new(name.as_str()) else {
        return raw_cls as *mut std::ffi::c_void;
    };
    let existing = lookup_registered_class(&name);
    let cls = if !existing.is_null() {
        existing as *mut ObjcClass
    } else {
        let c = objc_allocateClassPair(super_cls, cname.as_ptr(), 0);
        objc_registerClassPair(c);
        c
    };
    insert_realized_raw(raw_cls, cls as usize);
    unsafe {
        (*cls).raw_swift_cls = raw_cls;
    }
    let ro_start = rd_u32(ro + 4) as usize;
    let ro_size = rd_u32(ro + 8) as usize;
    let min_base = std::mem::size_of::<crate::runtime::ObjcObject>();
    let super_size = if !super_cls.is_null() {
        unsafe { (*super_cls).instance_size }.max(min_base)
    } else {
        0
    };
    let ivar_slide = if super_size > ro_start { (super_size - ro_start + 7) & !7 } else { 0 };
    if ivar_slide > 0 && (rd_u32(ro) & 1) == 0 {
        unsafe {
            *((ro + 4) as *mut u32) = (ro_start + ivar_slide) as u32;
            *((ro + 8) as *mut u32) = (ro_size.saturating_add(ivar_slide)) as u32;
        }
    }
    for (sel, types, imp) in parse_method_list(rd_u64(ro + 32), USER_ADDR_LO, USER_ADDR_HI) {
        class_replaceMethod(cls, sel, imp, types);
    }
    attach_protocols_from_list(cls, rd_u64(ro + 40), USER_ADDR_LO, USER_ADDR_HI);
    let max_ivar_end = attach_ivars_from_list(cls, rd_u64(ro + 48), USER_ADDR_LO, USER_ADDR_HI, ivar_slide);
    let swift_meta_size = rd_u32(raw_cls + 0x30) as usize;
    let swift_sz = if swift_meta_size <= 65536 { swift_meta_size.saturating_add(ivar_slide) } else { 0 };
    let computed_size = super_size
        .max(min_base)
        .max(ro_size.saturating_add(ivar_slide))
        .max(max_ivar_end)
        .max(swift_sz);
    unsafe {
        (*cls).instance_size = (*cls).instance_size.max(computed_size);
    }
    attach_properties_from_list(cls, rd_u64(ro + 64), USER_ADDR_LO, USER_ADDR_HI);

    let raw_meta = rd_u64(raw_cls);
    if raw_meta >= USER_ADDR_LO && raw_meta < USER_ADDR_HI && raw_meta != raw_cls {
        let canon_meta = crate::runtime::object_getClass(cls as *const std::ffi::c_void) as usize;
        if canon_meta != 0 {
            insert_realized_raw(raw_meta, canon_meta);
        }
        let meta_ro = rd_u64(raw_meta + 32) & FAST_DATA_MASK;
        if in_range(meta_ro, 40, USER_ADDR_LO, USER_ADDR_HI) {
            for (sel, types, imp) in parse_method_list(rd_u64(meta_ro + 32), USER_ADDR_LO, USER_ADDR_HI) {
                class_add_class_method_with_types(cls, sel, imp, types);
            }
        }
    }
    raw_cls as *mut std::ffi::c_void
}

pub extern "C" fn objc_readClassPair(cls: *mut std::ffi::c_void, _info: *const std::ffi::c_void) -> *mut std::ffi::c_void {
    realize_swift_class_pair(cls as usize)
}

pub extern "C" fn objc_realizeClassFromSwift(cls: *mut std::ffi::c_void, _prev: *mut std::ffi::c_void) -> *mut std::ffi::c_void {
    realize_swift_class_pair(cls as usize)
}
