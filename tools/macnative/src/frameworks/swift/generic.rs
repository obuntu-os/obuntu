//! Generic metadata instantiation, singleton/foreign metadata, struct/class/enum
//! metadata initialization, multi-payload enum tags, opaque type metadata,
//! array value-witness operations, exclusivity tracking, and `swift_once`.

#![allow(non_snake_case, dead_code)]

use super::abi::{self, fatal, rd16, rd32, rd64, rd8, rel, rel_indirectable, wr16, wr32, wr64};
use super::{desc, heap, interop, metadata};
use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Condvar, Mutex, OnceLock};
use std::thread::ThreadId;

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct MetadataDependency {
    pub metadata: u64,
    pub required_state: u64,
}

// ---------------------------------------------------------------- generic & singleton metadata cache

#[derive(Clone, Copy)]
struct MetaEntry {
    md: u64,
    completed: bool,
    owner: ThreadId,
}

struct MetaCacheState {
    generic: HashMap<(u64, Vec<u64>), MetaEntry>,
    singleton: HashMap<u64, MetaEntry>,
    /// Metadata pointers whose completion function is currently running on `owner`.
    completing: HashMap<u64, ThreadId>,
}

fn meta_sync() -> &'static (Mutex<MetaCacheState>, Condvar) {
    static S: OnceLock<(Mutex<MetaCacheState>, Condvar)> = OnceLock::new();
    S.get_or_init(|| {
        (
            Mutex::new(MetaCacheState {
                generic: HashMap::new(),
                singleton: HashMap::new(),
                completing: HashMap::new(),
            }),
            Condvar::new(),
        )
    })
}

fn wait_metadata_complete(md: u64, request: u64) {
    // Request low byte: 0 = Complete, 1 = NonTransitiveComplete, 0x3f = LayoutComplete, 0xff = Abstract.
    // Only Abstract (0xff) allows returning a metadata whose layout/completion hasn't finished yet.
    if md == 0 || (request & 0xff) == 0xff {
        return;
    }
    let me = std::thread::current().id();
    let (mu, cv) = meta_sync();
    let mut g = mu.lock().unwrap();
    while let Some(&owner) = g.completing.get(&md) {
        if owner == me {
            break;
        }
        g = cv.wait(g).unwrap();
    }
}

fn foreign_cache() -> &'static Mutex<HashMap<String, u64>> {
    static C: OnceLock<Mutex<HashMap<String, u64>>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Offset (in bytes from metadata pointer) where generic arguments live for a
/// nominal type metadata.
pub fn generic_args_offset(md: u64) -> usize {
    match metadata::kind(md) {
        metadata::K_STRUCT | metadata::K_ENUM | metadata::K_OPTIONAL => 16,
        metadata::K_CLASS => {
            let d = metadata::class_description(md);
            if d != 0 && !desc::class_has_resilient_superclass(d) {
                let pos = desc::class_positive_size(d) as usize;
                let imm = desc::class_num_immediate_members(d) as usize;
                let nkeys = desc::num_key_arguments(d);
                if pos > imm && pos - imm >= 10 && nkeys <= imm {
                    return (pos - imm) * 8;
                }
            }
            let sup = rd64(md + 8);
            if sup != 0 && metadata::is_swift_class(sup) {
                let csize = rd32(sup + 56) as usize;
                let addr_pt = rd32(sup + 60) as usize;
                if csize > addr_pt && csize - addr_pt >= 80 {
                    return csize - addr_pt;
                }
            }
            80
        }
        _ => 16,
    }
}

/// Pointer to the generic argument array inside an instantiated nominal metadata.
pub fn generic_args_ptr(md: u64) -> u64 {
    md + generic_args_offset(md) as u64
}

/// Return the context descriptor of any nominal type metadata, or 0.
pub fn descriptor_of(md: u64) -> u64 {
    if md == 0 {
        return 0;
    }
    match metadata::kind(md) {
        metadata::K_CLASS => metadata::class_description(md),
        metadata::K_STRUCT | metadata::K_ENUM | metadata::K_OPTIONAL => rd64(md + 8),
        metadata::K_FOREIGN_CLASS | metadata::K_FOREIGN_REF => rd64(md + 8),
        _ => 0,
    }
}

/// Human-readable name for any type metadata (used in errors, Mirror, `String(describing:)`).
/// `type_name` with generic arguments spelled out (`Optional<(Optional<Int>, Any)>`), for
/// diagnostics.
pub fn full_type_name(md: u64) -> String {
    fn go(md: u64, depth: u32) -> String {
        if md < 0x1000 || depth > 6 {
            return type_name(md, true);
        }
        let name = go_inner(md, depth);
        format!("{name}[{}@{md:#x}]", metadata::size_of(md))
    }
    fn go_inner(md: u64, depth: u32) -> String {
        match metadata::kind(md) {
            metadata::K_STRUCT | metadata::K_ENUM | metadata::K_OPTIONAL => {
                let d = rd64(md + 8);
                let n = if d != 0 { desc::num_generic_params(d) } else { 0 };
                let base = type_name(md, true);
                if n == 0 {
                    return base;
                }
                let ga = generic_args_ptr(md);
                let args: Vec<String> = (0..n.min(6)).map(|i| go(rd64(ga + 8 * i as u64), depth + 1)).collect();
                format!("{base}<{}>", args.join(", "))
            }
            metadata::K_TUPLE => {
                let parts: Vec<String> = (0..metadata::tuple_count(md)).map(|i| go(metadata::tuple_elt(md, i).0, depth + 1)).collect();
                format!("({})", parts.join(", "))
            }
            _ => type_name(md, true),
        }
    }
    go(md, 0)
}

pub fn type_name(md: u64, qualified: bool) -> String {
    if md == 0 {
        return "<null>".into();
    }
    match metadata::kind(md) {
        metadata::K_CLASS => {
            let d = metadata::class_description(md);
            if d != 0 {
                if qualified { desc::qualified_name(d) } else { desc::name(d) }
            } else {
                crate::frameworks::objc::class_name_of_class(md)
            }
        }
        metadata::K_OBJC_WRAPPER => {
            let cls = rd64(md + 8);
            crate::frameworks::objc::class_name_of_class(cls)
        }
        metadata::K_STRUCT | metadata::K_ENUM | metadata::K_OPTIONAL => {
            let d = rd64(md + 8);
            if d != 0 {
                if qualified { desc::qualified_name(d) } else { desc::name(d) }
            } else {
                "Struct".into()
            }
        }
        metadata::K_TUPLE => {
            let n = metadata::tuple_count(md);
            let parts: Vec<String> = (0..n).map(|i| type_name(metadata::tuple_elt(md, i).0, qualified)).collect();
            format!("({})", parts.join(", "))
        }
        metadata::K_FUNCTION => "Function".into(),
        metadata::K_METATYPE => format!("{}.Type", type_name(rd64(md + 8), qualified)),
        metadata::K_EXISTENTIAL_METATYPE => format!("{}.Type", type_name(rd64(md + 8), qualified)),
        metadata::K_EXISTENTIAL => {
            let ps = metadata::existential_protocols(md);
            if ps.is_empty() {
                if metadata::existential_is_class_bound(md) { "AnyObject".into() } else { "Any".into() }
            } else {
                ps.iter()
                    .map(|&p| {
                        if p & 1 != 0 {
                            crate::frameworks::objc::protocol_name_of(p & !1)
                        } else {
                            desc::name(p)
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(" & ")
            }
        }
        metadata::K_OPAQUE => "Builtin".into(),
        _ => format!("Type({md:#x})"),
    }
}

/// Canonical metadata of non-generic types whose descriptors this runtime builds itself
/// (stdlib/Foundation/Combine value and class types without a metadata accessor or
/// singleton-initialization record): descriptor -> metadata.
fn descriptor_metadata() -> &'static Mutex<HashMap<u64, u64>> {
    static R: OnceLock<Mutex<HashMap<u64, u64>>> = OnceLock::new();
    R.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn register_descriptor_metadata(description: u64, md: u64) {
    if description != 0 && md != 0 {
        descriptor_metadata().lock().unwrap().insert(description, md);
    }
}

pub fn metadata_for_descriptor(description: u64) -> Option<u64> {
    descriptor_metadata().lock().unwrap().get(&description).copied()
}

/// Instance layout of generic classes implemented by this runtime (Combine subjects, ...):
/// descriptor -> (instance size, heap-object destroy function). Their descriptors carry no
/// field records, so the instantiated metadata gets its instance size and deinit from here.
fn runtime_class_layouts() -> &'static Mutex<HashMap<u64, (u32, u64)>> {
    static R: OnceLock<Mutex<HashMap<u64, (u32, u64)>>> = OnceLock::new();
    R.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn register_runtime_class_layout(description: u64, instance_size: u32, destroy: u64) {
    runtime_class_layouts().lock().unwrap().insert(description, (instance_size, destroy));
}

/// `swift_getGenericMetadata(request, arguments, description) -> MetadataResponse`
pub extern "C" fn swift_getGenericMetadata(request: u64, arguments: u64, description: u64) -> metadata::MetadataResponse {
    let _ = request;
    if description == 0 {
        return metadata::MetadataResponse { value: 0, state: metadata::STATE_COMPLETE };
    }
    let valid_args = arguments >= 0x10000 && arguments < 0x0000_8000_0000_0000;
    if description == super::stdlib::desc_contiguous_array_storage() {
        let elem = if valid_args { rd64(arguments) } else { 0 };
        return metadata::MetadataResponse {
            value: super::stdlib::array_storage_metadata_for(elem),
            state: metadata::STATE_COMPLETE,
        };
    }
    if description == super::stdlib::desc_dictionary_storage() {
        let k = if valid_args { rd64(arguments) } else { 0 };
        let v = if valid_args { rd64(arguments + 8) } else { 0 };
        if (k == 0 || v == 0) && std::env::var_os("OBUNTU_MAC_SWIFT_GUARD").is_some() {
            eprintln!("  [getGenericMetadata _DictionaryStorage] args={arguments:#x} k={k:#x} v={v:#x} lr={}", crate::loader::describe_mac_only(crate::rosetta::current_guest_lr()));
        }
        return metadata::MetadataResponse {
            value: super::stdlib::dict_storage_metadata_for(k, v),
            state: metadata::STATE_COMPLETE,
        };
    }
    if description == super::stdlib::desc_set_storage() {
        let elem = if valid_args { rd64(arguments) } else { 0 };
        return metadata::MetadataResponse {
            value: super::stdlib::set_storage_metadata_for(elem),
            state: metadata::STATE_COMPLETE,
        };
    }
    if description == super::stdlib::desc_managed_buffer() {
        let h = if valid_args { rd64(arguments) } else { 0 };
        let e = if valid_args { rd64(arguments + 8) } else { 0 };
        return super::stdlib::ma_managed_buffer(request, h, e);
    }
    if description == super::combine::desc_publisher_box() {
        let base = if valid_args { rd64(arguments) } else { 0 };
        let base_wt = if valid_args { rd64(arguments + 8) } else { 0 };
        return metadata::MetadataResponse {
            value: super::combine::publisher_box_metadata_for(base, base_wt),
            state: metadata::STATE_COMPLETE,
        };
    }
    if description == super::swiftui::desc_nshosting_view() {
        let content_ty = if valid_args { rd64(arguments) } else { 0 };
        return super::swiftui::ma_nshosting_view(request, content_ty);
    }
    if description == super::swiftui::desc_nshosting_controller() {
        let content_ty = if valid_args { rd64(arguments) } else { 0 };
        return super::swiftui::ma_nshosting_controller(request, content_ty);
    }
    if let Some(md) = super::keypath::metadata_for_descriptor(description, if valid_args { arguments } else { 0 }) {
        return metadata::MetadataResponse { value: md, state: metadata::STATE_COMPLETE };
    }
    let Some(g) = desc::generics(description) else {
        // Non-generic descriptor called through generic entry point.
        return swift_getSingletonMetadata(request, description);
    };
    let n = g.num_key_arguments as usize;
    let args: Vec<u64> = if valid_args {
        (0..n).map(|i| rd64(arguments + 8 * i as u64)).collect()
    } else {
        vec![0; n]
    };
    if std::env::var_os("OBUNTU_MAC_SWIFT_GUARD").is_some() {
        let ntype = g.params.iter().filter(|&&p| p & desc::GP_HAS_KEY != 0).count().min(n);
        if args[..ntype].iter().any(|&a| a == 0) {
            eprintln!(
                "  [getGenericMetadata] {} args={args:x?} has a null type argument lr={}",
                desc::qualified_name(description),
                crate::loader::describe_mac_only(crate::rosetta::current_guest_lr())
            );
        }
    }
    let key = (description, args.clone());
    let want_complete = (request & 0xff) != 0xff;
    let me = std::thread::current().id();
    {
        let (mu, cv) = meta_sync();
        let mut g = mu.lock().unwrap();
        loop {
            if let Some(ent) = g.generic.get(&key).copied() {
                if ent.completed || !want_complete || ent.owner == me {
                    return metadata::MetadataResponse {
                        value: ent.md,
                        state: if ent.completed { metadata::STATE_COMPLETE } else { 0xff },
                    };
                }
                g = cv.wait(g).unwrap();
                continue;
            }
            break;
        }
    }
    // Check canonical prespecializations embedded in the descriptor.
    for pre in desc::prespecializations(description) {
        if pre != 0 {
            let ga = generic_args_ptr(pre);
            let matches = (0..n).all(|i| rd64(ga + 8 * i as u64) == args[i]);
            if matches {
                let (mu, cv) = meta_sync();
                let mut g = mu.lock().unwrap();
                g.generic.entry(key).or_insert(MetaEntry { md: pre, completed: true, owner: me });
                cv.notify_all();
                return metadata::MetadataResponse { value: pre, state: metadata::STATE_COMPLETE };
            }
        }
    }
    let pattern = g.default_pattern;
    if pattern == 0 {
        fatal(&format!("swift_getGenericMetadata: descriptor {} has no pattern", desc::qualified_name(description)));
    }
    let inst_fn = rel(pattern);
    let md = if inst_fn != 0 {
        let f: extern "C" fn(u64, u64, u64) -> u64 =
            unsafe { std::mem::transmute(crate::rosetta::bridge::ensure_host_callable(inst_fn)) };
        f(description, arguments, pattern)
    } else if desc::kind(description) == desc::CK_CLASS {
        let md = swift_allocateGenericClassMetadata(description, arguments, pattern);
        if let Some(&(size, destroy)) = runtime_class_layouts().lock().unwrap().get(&description) {
            wr32(md + 48, size.max(rd32(md + 48)));
            if destroy != 0 {
                wr64(md - 16, destroy);
            }
        }
        md
    } else {
        swift_allocateGenericValueMetadata(description, arguments, pattern, 0)
    };
    let comp_fn = rel(pattern + 4);
    let needs_comp = comp_fn != 0 && md != 0;
    // Publish uniquely per (descriptor, arguments); if another thread beat us, wait for its
    // completion before returning so no caller ever observes an uninitialized VWT/layout.
    {
        let (mu, cv) = meta_sync();
        let mut g = mu.lock().unwrap();
        if let Some(existing) = g.generic.get(&key).copied() {
            let mut cur = existing;
            while !cur.completed && want_complete && cur.owner != me {
                g = cv.wait(g).unwrap();
                if let Some(e) = g.generic.get(&key).copied() {
                    cur = e;
                } else {
                    break;
                }
            }
            return metadata::MetadataResponse {
                value: cur.md,
                state: if cur.completed { metadata::STATE_COMPLETE } else { 0xff },
            };
        }
        g.generic.insert(key.clone(), MetaEntry { md, completed: !needs_comp, owner: me });
        if needs_comp {
            g.completing.insert(md, me);
        }
    }
    // Run completion function if present, then mark complete and wake waiting threads.
    if needs_comp {
        let mut comp_ctx = [0u64; 4];
        let f: extern "C" fn(u64, u64, u64) -> MetadataDependency =
            unsafe { std::mem::transmute(crate::rosetta::bridge::ensure_host_callable(comp_fn)) };
        let mut guard = 0;
        loop {
            let dep = f(md, comp_ctx.as_mut_ptr() as u64, pattern);
            if dep.metadata == 0 || guard > 32 {
                break;
            }
            swift_checkMetadataState(dep.required_state, dep.metadata);
            guard += 1;
        }
        let (mu, cv) = meta_sync();
        let mut g = mu.lock().unwrap();
        if let Some(ent) = g.generic.get_mut(&key) {
            ent.completed = true;
        }
        g.completing.remove(&md);
        cv.notify_all();
    }
    metadata::MetadataResponse { value: md, state: metadata::STATE_COMPLETE }
}

/// `swift_allocateGenericValueMetadata(description, arguments, pattern, extraDataSize) -> metadata`
pub extern "C" fn swift_allocateGenericValueMetadata(description: u64, arguments: u64, pattern: u64, extra_size: usize) -> u64 {
    let flags = rd32(pattern + 8);
    let has_extra = flags & 1 != 0;
    let template_vwt = rel_indirectable(pattern + 12);
    let is_enum = desc::kind(description) == desc::CK_ENUM;
    let vwt_bytes = if is_enum { metadata::ENUM_VWT_SIZE } else { metadata::VWT_SIZE };
    // Allocate a per-specialization copy of the VWT so completion can populate layout fields safely.
    let vwt = if template_vwt != 0 {
        let copy = abi::alloc_permanent(vwt_bytes, 16);
        unsafe { std::ptr::copy_nonoverlapping(template_vwt as *const u8, copy as *mut u8, vwt_bytes) };
        copy
    } else {
        metadata::builtins().i64
    };
    let nkeys = desc::num_key_arguments(description);
    let extra_pattern_end = if has_extra {
        let off_words = rd16(pattern + 16) as usize;
        let size_words = rd16(pattern + 18) as usize;
        (off_words + size_words) * 8
    } else {
        0
    };
    let body_size = (16 + nkeys * 8 + extra_size).max(extra_pattern_end).max(32);
    let full = abi::alloc_permanent(16 + body_size, 16);
    let md = full + 16;
    wr64(full + 8, vwt);
    let k = if is_enum {
        if desc::name(description) == "Optional" && desc::name(desc::module_of(description)) == "Swift" {
            metadata::K_OPTIONAL
        } else {
            metadata::K_ENUM
        }
    } else {
        metadata::K_STRUCT
    };
    wr64(md, k);
    wr64(md + 8, description);
    for i in 0..nkeys {
        wr64(md + 16 + 8 * i as u64, rd64(arguments + 8 * i as u64));
    }
    if has_extra {
        let off_words = rd16(pattern + 16) as usize;
        let size_words = rd16(pattern + 18) as usize;
        let pat_ptr = rel(pattern + 20);
        if pat_ptr != 0 && size_words > 0 {
            unsafe {
                std::ptr::copy_nonoverlapping(
                    pat_ptr as *const u8,
                    (md + off_words as u64 * 8) as *mut u8,
                    size_words * 8,
                );
            }
        }
    }
    md
}

/// Resolve a class's superclass metadata / ObjC class from its descriptor.
fn resolve_class_superclass(description: u64, arguments: u64) -> u64 {
    if desc::class_has_resilient_superclass(description) {
        let ref_val = desc::class_resilient_superclass(description);
        let rkind = desc::class_resilient_superclass_kind(description);
        if ref_val != 0 {
            // Swift ABI TypeReferenceKind:
            //   0 = DirectTypeDescriptor, 1 = IndirectTypeDescriptor,
            //   2 = DirectObjCClassName,  3 = IndirectObjCClass
            match rkind {
                0 | 1 => {
                    let td = if rkind == 1 { rd64(ref_val) } else { ref_val };
                    if td != 0 && desc::generics(td).is_none() {
                        let acc = desc::access_function(td);
                        if acc != 0 {
                            let f: extern "C" fn(u64) -> metadata::MetadataResponse =
                                unsafe { std::mem::transmute(crate::rosetta::bridge::ensure_host_callable(acc)) };
                            let m = f(metadata::STATE_COMPLETE).value;
                            if m != 0 {
                                return m;
                            }
                        }
                        let m = swift_getSingletonMetadata(metadata::STATE_COMPLETE, td).value;
                        if m != 0 {
                            return m;
                        }
                    }
                    // Generic resilient superclasses (e.g. ManagedBuffer<Header, Element>) fall
                    // through to `class_superclass_type` below so their generic arguments are bound.
                }
                2 => {
                    let cname = abi::cstr(ref_val);
                    let cls = crate::frameworks::objc::class_by_name(&cname);
                    if cls != 0 {
                        return cls;
                    }
                }
                3 => {
                    let cls = rd64(ref_val);
                    if cls != 0 {
                        return cls;
                    }
                }
                _ => {}
            }
        }
    }
    let sup_mangled = desc::class_superclass_type(description);
    if sup_mangled != 0 {
        let sup = super::demangle::resolve_mangled_type(sup_mangled, 0, description, arguments);
        if sup != 0 {
            return metadata::class_object_of(sup);
        }
    }
    interop::swift_object_class()
}

fn heap_ro_set() -> &'static Mutex<std::collections::HashSet<u64>> {
    static S: OnceLock<Mutex<std::collections::HashSet<u64>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(std::collections::HashSet::new()))
}

fn note_heap_ro(ro: u64) {
    if ro != 0 {
        heap_ro_set().lock().unwrap().insert(ro);
    }
}

fn is_heap_ro(ro: u64) -> bool {
    ro != 0 && heap_ro_set().lock().unwrap().contains(&ro)
}

/// `swift_allocateGenericClassMetadata(description, arguments, pattern) -> metadata`
pub extern "C" fn swift_allocateGenericClassMetadata(description: u64, arguments: u64, pattern: u64) -> u64 {
    let pflags = rd32(pattern + 8);
    let destroy = rel(pattern + 12);
    let ivar_destroy = rel(pattern + 16);
    let cflags = rd32(pattern + 20);
    let superclass = resolve_class_superclass(description, arguments);
    let sup_is_swift = metadata::is_swift_class(superclass);

    let (sup_neg_words, sup_pos_words) = if sup_is_swift {
        let csize = rd32(superclass + 56) as usize;
        let apt = rd32(superclass + 60) as usize;
        ((apt / 8).max(2), ((csize.saturating_sub(apt)) / 8).max(10))
    } else {
        (2usize, 10usize)
    };

    let nkeys = desc::num_key_arguments(description);
    let imm = desc::class_num_immediate_members(description) as usize;
    let ga_words = if !desc::class_has_resilient_superclass(description) {
        let dpos = desc::class_positive_size(description) as usize;
        if dpos > imm && dpos - imm >= 10 && nkeys <= imm {
            dpos - imm
        } else {
            sup_pos_words
        }
    } else {
        sup_pos_words
    };
    let (neg_words, pos_words) = if !desc::class_has_resilient_superclass(description) {
        let neg = (desc::class_negative_size(description) as usize).max(sup_neg_words).max(2);
        let pos = (desc::class_positive_size(description) as usize)
            .max(ga_words + nkeys)
            .max(sup_pos_words + nkeys + imm)
            .max(10);
        (neg, pos)
    } else if desc::class_immediate_members_negative(description) {
        (sup_neg_words + imm, sup_pos_words + nkeys)
    } else {
        (sup_neg_words, sup_pos_words + nkeys + imm)
    };

    let total_bytes = (neg_words + pos_words) * 8;
    let base = abi::alloc_permanent(total_bytes, 16);
    let md = base + (neg_words * 8) as u64;

    // Copy superclass metadata words (vtable + negative members) when superclass is a Swift class.
    if sup_is_swift {
        let copy_neg = sup_neg_words.min(neg_words) * 8;
        let copy_pos = sup_pos_words.min(pos_words) * 8;
        unsafe {
            std::ptr::copy_nonoverlapping(
                (superclass - copy_neg as u64) as *const u8,
                (md - copy_neg as u64) as *mut u8,
                copy_neg + copy_pos,
            );
        }
    }

    // Header words
    wr64(md - 16, destroy);
    let uses_swift_rc = (cflags & metadata::CF_USES_SWIFT_REFCOUNTING) != 0
        || superclass == interop::swift_object_class()
        || (sup_is_swift && metadata::class_uses_swift_refcounting(superclass));
    wr64(md - 8, if uses_swift_rc { metadata::builtins().native } else { metadata::builtins().unknown });

    // Metaclass: allocate a 40-byte ObjC metaclass pointing to superclass's metaclass.
    let meta = abi::alloc_permanent(40, 16);
    let sup_meta = if superclass != 0 { rd64(superclass) } else { interop::swift_object_metaclass() };
    wr64(meta, interop::swift_object_metaclass());
    wr64(meta + 8, sup_meta);

    // Core ClassMetadata fields (ObjC prefix + Swift suffix)
    wr64(md, meta);
    wr64(md + 8, superclass);
    wr64(md + 16, 0);
    wr64(md + 24, 0);
    // Data word: bit 1 marks Swift 5 class metadata.
    // On Darwin ObjC interop, GenericClassMetadataPattern has:
    //   +24: ClassRODataOffset (u16 words into ExtraData)
    //   +26: MetaclassObjectOffset (u16 words into ExtraData)
    //   +28: MetaclassRODataOffset (u16 words into ExtraData)
    //   +32: ExtraDataPattern (if pflags & 1 != 0): Data (rel32), OffsetInWords (u16), SizeInWords (u16)
    let mut class_ro: u64 = 0;
    let mut meta_ro: u64 = 0;
    if (pflags & 1) != 0 {
        let ro_word_off = rd16(pattern + 24) as usize;
        let meta_ro_word_off = rd16(pattern + 28) as usize;
        let extra_src = rel(pattern + 32);
        let extra_words = rd16(pattern + 38) as usize;
        if extra_src != 0 && extra_words > 0 && extra_words <= 4096 {
            let extra_bytes = extra_words * 8;
            let extra_dst = abi::alloc_permanent(extra_bytes, 16);
            unsafe {
                std::ptr::copy_nonoverlapping(extra_src as *const u8, extra_dst as *mut u8, extra_bytes);
            }
            if ro_word_off * 8 + 72 <= extra_bytes {
                class_ro = extra_dst + (ro_word_off * 8) as u64;
                note_heap_ro(class_ro);
            }
            if meta_ro_word_off > 0 && meta_ro_word_off * 8 + 72 <= extra_bytes {
                meta_ro = extra_dst + (meta_ro_word_off * 8) as u64;
                note_heap_ro(meta_ro);
                wr64(meta + 32, meta_ro);
            }
        }
    }
    wr64(md + 32, (class_ro & !3) | 2);
    let final_flags = if uses_swift_rc { cflags | metadata::CF_USES_SWIFT_REFCOUNTING } else { cflags };
    wr32(md + 40, final_flags);
    wr32(md + 44, 0); // instanceAddressPoint
    let sup_inst_size = if sup_is_swift {
        metadata::class_instance_size(superclass).max(16)
    } else if superclass != 0 {
        crate::frameworks::objc::instance_size(superclass).max(8)
    } else {
        16
    };
    wr32(md + 48, sup_inst_size);
    wr16(md + 52, 7); // instanceAlignMask
    wr16(md + 54, 0);
    wr32(md + 56, total_bytes as u32);
    wr32(md + 60, (neg_words * 8) as u32);
    wr64(md + 64, description);
    wr64(md + 72, ivar_destroy);

    // Copy generic arguments at the compiler-defined offset (guaranteed within `pos_words`).
    let ga_off = ga_words * 8;
    for i in 0..nkeys {
        wr64(md + ga_off as u64 + 8 * i as u64, rd64(arguments + 8 * i as u64));
    }

    // Extra data pattern if present (bit 0).
    let _ = pflags;

    // Install vtable and override table entries from the class descriptor.
    install_class_vtable_and_overrides(md, description);

    let cname = desc::qualified_name(description);
    interop::register_swift_class_with_objc(md, superclass, &cname, sup_inst_size, uses_swift_rc);
    if class_ro != 0 {
        crate::frameworks::objc::attach_ro_methods(md, class_ro, false);
    }
    if meta_ro != 0 {
        crate::frameworks::objc::attach_ro_methods(md, meta_ro, true);
    }
    md
}

fn install_class_vtable_and_overrides(md: u64, description: u64) {
    if description == 0 || desc::kind(description) != desc::CK_CLASS {
        return;
    }
    if let Some((vt_off_words, methods_addr, count)) = desc::class_vtable(description) {
        let base_off = if desc::class_has_resilient_superclass(description) {
            let sup = rd64(md + 8);
            let sup_pos = if metadata::is_swift_class(sup) {
                (rd32(sup + 56).saturating_sub(rd32(sup + 60))) / 8
            } else {
                10
            };
            (sup_pos + vt_off_words) as u64 * 8
        } else {
            vt_off_words as u64 * 8
        };
        for i in 0..count as u64 {
            let imp = desc::method_impl(methods_addr + 8 * i);
            if imp != 0 {
                wr64(md + base_off + 8 * i, imp);
            }
        }
    }
    for (decl_cls_desc, method_desc, imp) in desc::class_overrides(description) {
        if decl_cls_desc == 0 || method_desc == 0 || imp == 0 {
            continue;
        }
        if let Some((vt_off_words, methods_addr, count)) = desc::class_vtable(decl_cls_desc) {
            if method_desc >= methods_addr && method_desc < methods_addr + 8 * count as u64 {
                let idx = (method_desc - methods_addr) / 8;
                wr64(md + (vt_off_words as u64 + idx) * 8, imp);
            }
        }
    }
}

/// `swift_getSingletonMetadata(request, description) -> MetadataResponse`
pub extern "C" fn swift_getSingletonMetadata(request: u64, description: u64) -> metadata::MetadataResponse {
    if description == 0 {
        return metadata::MetadataResponse { value: 0, state: metadata::STATE_COMPLETE };
    }
    let Some((cache, target, comp_fn)) = desc::singleton_init(description) else {
        let value = metadata_for_descriptor(description).unwrap_or(0);
        return metadata::MetadataResponse { value, state: metadata::STATE_COMPLETE };
    };
    if cache != 0 {
        let cur = abi::atomic64(cache).load(Ordering::Acquire);
        if cur != 0 {
            wait_metadata_complete(cur, request);
            return metadata::MetadataResponse { value: cur, state: metadata::STATE_COMPLETE };
        }
    }
    let want_complete = (request & 0xff) != 0xff;
    let me = std::thread::current().id();
    {
        let (mu, cv) = meta_sync();
        let mut g = mu.lock().unwrap();
        loop {
            if let Some(ent) = g.singleton.get(&description).copied() {
                if ent.completed || !want_complete || ent.owner == me {
                    return metadata::MetadataResponse {
                        value: ent.md,
                        state: if ent.completed { metadata::STATE_COMPLETE } else { 0xff },
                    };
                }
                g = cv.wait(g).unwrap();
                continue;
            }
            break;
        }
    }
    let md = if desc::kind(description) == desc::CK_CLASS && desc::class_has_resilient_superclass(description) && target != 0 {
        // ResilientClassMetadataPattern
        let destroy = rel(target + 4);
        let ivar_destroy = rel(target + 8);
        let cflags = rd32(target + 12);
        let superclass = resolve_class_superclass(description, 0);
        let sup_is_swift = metadata::is_swift_class(superclass);
        let (sup_neg, sup_pos) = if sup_is_swift {
            let cs = rd32(superclass + 56) as usize;
            let ap = rd32(superclass + 60) as usize;
            ((ap / 8).max(2), ((cs.saturating_sub(ap)) / 8).max(10))
        } else {
            (2, 10)
        };
        let imm = desc::class_num_immediate_members(description) as usize;
        let (neg, pos) = if desc::class_immediate_members_negative(description) {
            (sup_neg + imm, sup_pos)
        } else {
            (sup_neg, sup_pos + imm)
        };
        let total = (neg + pos) * 8;
        let base = abi::alloc_permanent(total, 16);
        let md = base + (neg * 8) as u64;
        if sup_is_swift {
            let cn = sup_neg.min(neg) * 8;
            let cp = sup_pos.min(pos) * 8;
            unsafe { std::ptr::copy_nonoverlapping((superclass - cn as u64) as *const u8, (md - cn as u64) as *mut u8, cn + cp) };
        }
        wr64(md - 16, destroy);
        let uses_swift_rc = (cflags & metadata::CF_USES_SWIFT_REFCOUNTING) != 0
            || superclass == interop::swift_object_class()
            || (sup_is_swift && metadata::class_uses_swift_refcounting(superclass));
        wr64(md - 8, if uses_swift_rc { metadata::builtins().native } else { metadata::builtins().unknown });
        let meta = abi::alloc_permanent(40, 16);
        wr64(meta, interop::swift_object_metaclass());
        wr64(meta + 8, if superclass != 0 { rd64(superclass) } else { interop::swift_object_metaclass() });
        wr64(md, meta);
        wr64(md + 8, superclass);
        let ro = rel(target + 16);
        wr64(md + 32, (ro & !3) | 2);
        wr32(md + 40, if uses_swift_rc { cflags | metadata::CF_USES_SWIFT_REFCOUNTING } else { cflags });
        wr32(md + 48, if sup_is_swift { metadata::class_instance_size(superclass).max(16) } else { 16 });
        wr16(md + 52, 7);
        wr32(md + 56, total as u32);
        wr32(md + 60, (neg * 8) as u32);
        wr64(md + 64, description);
        wr64(md + 72, ivar_destroy);
        install_class_vtable_and_overrides(md, description);
        interop::register_swift_class_with_objc(md, superclass, &desc::qualified_name(description), rd32(md + 48), uses_swift_rc);
        md
    } else {
        target
    };
    let needs_comp = comp_fn != 0 && md != 0;
    {
        let (mu, cv) = meta_sync();
        let mut g = mu.lock().unwrap();
        if let Some(existing) = g.singleton.get(&description).copied() {
            let mut cur = existing;
            while !cur.completed && want_complete && cur.owner != me {
                g = cv.wait(g).unwrap();
                if let Some(e) = g.singleton.get(&description).copied() {
                    cur = e;
                } else {
                    break;
                }
            }
            return metadata::MetadataResponse {
                value: cur.md,
                state: if cur.completed { metadata::STATE_COMPLETE } else { 0xff },
            };
        }
        g.singleton.insert(description, MetaEntry { md, completed: !needs_comp, owner: me });
        if needs_comp {
            g.completing.insert(md, me);
        }
    }
    if needs_comp {
        let mut comp_ctx = [0u64; 4];
        let f: extern "C" fn(u64, u64, u64) -> MetadataDependency =
            unsafe { std::mem::transmute(crate::rosetta::bridge::ensure_host_callable(comp_fn)) };
        let mut guard = 0;
        loop {
            let dep = f(md, comp_ctx.as_mut_ptr() as u64, 0);
            if dep.metadata == 0 || guard > 32 {
                break;
            }
            swift_checkMetadataState(dep.required_state, dep.metadata);
            guard += 1;
        }
        let (mu, cv) = meta_sync();
        let mut g = mu.lock().unwrap();
        if let Some(ent) = g.singleton.get_mut(&description) {
            ent.completed = true;
        }
        g.completing.remove(&md);
        cv.notify_all();
    }
    // Publish into the fast-path cache ONLY after completion finishes so concurrent readers
    // never observe an uninitialized singleton layout/VWT.
    if cache != 0 && md != 0 {
        abi::atomic64(cache).store(md, Ordering::Release);
    }
    metadata::MetadataResponse { value: md, state: metadata::STATE_COMPLETE }
}

/// `swift_getForeignTypeMetadata(request, nonUnique) -> MetadataResponse`
pub extern "C" fn swift_getForeignTypeMetadata(request: u64, non_unique: u64) -> metadata::MetadataResponse {
    let _ = request;
    if non_unique == 0 {
        return metadata::MetadataResponse { value: 0, state: metadata::STATE_COMPLETE };
    }
    let d = descriptor_of(non_unique);
    let key = if d != 0 {
        let q = desc::qualified_name(d);
        if q.is_empty() { format!("foreign:{non_unique:#x}") } else { q }
    } else {
        format!("foreign:{non_unique:#x}")
    };
    let mut g = foreign_cache().lock().unwrap();
    if let Some(&existing) = g.get(&key) {
        return metadata::MetadataResponse { value: existing, state: metadata::STATE_COMPLETE };
    }
    g.insert(key, non_unique);
    drop(g);
    if d != 0 {
        let comp = desc::foreign_init_completion(d);
        if comp != 0 {
            let f: extern "C" fn(u64) =
                unsafe { std::mem::transmute(crate::rosetta::bridge::ensure_host_callable(comp)) };
            f(non_unique);
        }
    }
    metadata::MetadataResponse { value: non_unique, state: metadata::STATE_COMPLETE }
}

/// `swift_checkMetadataState(request, type) -> MetadataResponse`
pub extern "C" fn swift_checkMetadataState(request: u64, ty: u64) -> metadata::MetadataResponse {
    wait_metadata_complete(ty, request);
    metadata::MetadataResponse { value: ty, state: metadata::STATE_COMPLETE }
}

// ---------------------------------------------------------------- class / struct / enum init

/// `swift_initClassMetadata2(self, flags, numFields, fieldTypes, fieldOffsets) -> MetadataDependency`
pub extern "C" fn swift_initClassMetadata2(
    self_md: u64,
    _flags: u64,
    num_fields: usize,
    field_types: u64,
    field_offsets: u64,
) -> MetadataDependency {
    if self_md == 0 {
        return MetadataDependency { metadata: 0, required_state: 0 };
    }
    let superclass = rd64(self_md + 8);
    if superclass != 0 && metadata::is_swift_class(superclass) {
        let sup_desc = metadata::class_description(superclass);
        if sup_desc != 0 && desc::singleton_init(sup_desc).is_some() {
            // Ensure the superclass's own singleton metadata initialization & completion
            // (field offsets, ivar offset globals, instanceSize) has completed first!
            swift_getSingletonMetadata(0, sup_desc);
        }
    }
    let mut size = if superclass != 0 && metadata::is_swift_class(superclass) {
        metadata::class_instance_size(superclass) as usize
    } else if superclass != 0 {
        crate::frameworks::objc::instance_size(superclass) as usize
    } else {
        16
    };
    if size < 16 && metadata::class_uses_swift_refcounting(self_md) {
        size = 16;
    }
    let mut align_mask = if superclass != 0 && metadata::is_swift_class(superclass) {
        metadata::class_instance_align_mask(superclass) as usize
    } else {
        7usize
    };
    let start_size = size;
    let mut computed_offsets = Vec::with_capacity(num_fields);
    for i in 0..num_fields {
        let tl = rd64(field_types + 8 * i as u64);
        let fsize = rd64(tl) as usize;
        let fam = (rd32(tl + 16) & metadata::F_ALIGN_MASK) as usize;
        let off = (size + fam) & !fam;
        if field_offsets != 0 {
            wr64(field_offsets + 8 * i as u64, off as u64);
        }
        computed_offsets.push(off);
        size = off + fsize;
        align_mask |= fam;
    }
    let aligned_size = ((size + align_mask) & !align_mask).max(16);
    wr32(self_md + 48, aligned_size as u32);
    wr16(self_md + 52, align_mask as u16);
    // Update ObjC class_ro_t instanceStart/instanceSize and ivar offset globals
    // for both Mach-O static classes and heap-allocated generic class metadata.
    let ro = rd64(self_md + 32) & 0x0000_7fff_ffff_fff8;
    if ro >= 4096 && ro < 0x0000_7fff_ffff_0000 {
        let ro_seg = crate::loader::segment_prot(ro);
        let ro_heap = ro_seg.is_none() && is_heap_ro(ro);
        if ro_seg.is_some() || ro_heap {
            if ro_heap || ro_seg.map(|p| p & 2 != 0).unwrap_or(false) {
                wr32(ro + 4, start_size as u32);
                wr32(ro + 8, aligned_size as u32);
            }
            let ivars = rd64(ro + 48);
            if ivars >= 4096
                && ivars < 0x0000_7fff_ffff_0000
                && ivars & 7 == 0
                && (crate::loader::segment_prot(ivars).is_some() || ro_heap)
            {
                let entsize = rd32(ivars) as u64;
                let count = rd32(ivars + 4) as usize;
                if entsize == 32 && count <= 512 {
                    for (i, &off) in computed_offsets.iter().enumerate().take(count) {
                        let off_ptr = rd64(ivars + 8 + i as u64 * 32);
                        if off_ptr >= 4096
                            && off_ptr < 0x0000_7fff_ffff_0000
                            && off_ptr & 3 == 0
                            && crate::loader::segment_prot(off_ptr).map(|p| p & 2 != 0).unwrap_or(false)
                        {
                            wr32(off_ptr, off as u32);
                        }
                    }
                }
            }
        }
    }
    let d = metadata::class_description(self_md);
    install_class_vtable_and_overrides(self_md, d);
    if d != 0 {
        interop::register_swift_class_with_objc(
            self_md,
            superclass,
            &desc::qualified_name(d),
            aligned_size as u32,
            metadata::class_uses_swift_refcounting(self_md),
        );
        if ro >= 0x10000 && ro < 0x0000_7fff_ffff_0000 && crate::loader::segment_prot(ro).is_some() {
            crate::frameworks::objc::attach_ro_methods(self_md, ro, false);
        }
        let raw_meta = rd64(self_md);
        if raw_meta >= 0x10000 && raw_meta < 0x0000_7fff_ffff_0000 && crate::loader::segment_prot(raw_meta).is_some() {
            let meta_ro = rd64(raw_meta + 32) & 0x0000_7fff_ffff_fff8;
            if meta_ro >= 0x10000 && meta_ro < 0x0000_7fff_ffff_0000 && crate::loader::segment_prot(meta_ro).is_some() {
                crate::frameworks::objc::attach_ro_methods(self_md, meta_ro, true);
            }
        }
    }
    MetadataDependency { metadata: 0, required_state: 0 }
}

/// `swift_updateClassMetadata2(self, flags, numFields, fieldTypes, fieldOffsets) -> MetadataDependency`
pub extern "C" fn swift_updateClassMetadata2(
    self_md: u64,
    flags: u64,
    num_fields: usize,
    field_types: u64,
    field_offsets: u64,
) -> MetadataDependency {
    swift_initClassMetadata2(self_md, flags, num_fields, field_types, field_offsets)
}

/// `StructLayoutFlags::IsVWTMutable` / `EnumLayoutFlags::IsVWTMutable`
const LAYOUT_IS_VWT_MUTABLE: u64 = 0x100;

/// `getMutableVWTableForInit`: the compiler-emitted value witness table is updated in place only
/// when the layout flags say it is mutable; otherwise the runtime installs a private copy on the
/// metadata (`self[-1]`) before publishing the computed layout into it.
fn mutable_vwt_for_init(self_md: u64, flags: u64) -> u64 {
    let old = metadata::vwt_of(self_md);
    if old == 0 || flags & LAYOUT_IS_VWT_MUTABLE != 0 {
        return old;
    }
    let is_enum = matches!(metadata::kind(self_md), metadata::K_ENUM | metadata::K_OPTIONAL)
        || rd32(old + metadata::VW_FLAGS) & metadata::F_HAS_ENUM_WITNESSES != 0;
    let size = if is_enum { metadata::ENUM_VWT_SIZE } else { metadata::VWT_SIZE };
    let new = abi::alloc_permanent(size, 16);
    unsafe { std::ptr::copy_nonoverlapping(old as *const u8, new as *mut u8, size) };
    wr64(self_md - 8, new);
    new
}

/// `swift_initStructMetadata(self, flags, numFields, fieldTypes, fieldOffsets)`
pub extern "C" fn swift_initStructMetadata(
    self_md: u64,
    _flags: u64,
    num_fields: usize,
    field_types: u64,
    field_offsets: u64,
) {
    if self_md == 0 {
        return;
    }
    let mut fields = Vec::with_capacity(num_fields);
    for i in 0..num_fields {
        let tl = rd64(field_types + 8 * i as u64);
        fields.push((rd64(tl) as usize, rd32(tl + 16), rd32(tl + 20)));
    }
    let (offs, layout) = metadata::basic_layout(&fields);
    if field_offsets != 0 {
        for (i, &o) in offs.iter().enumerate() {
            wr32(field_offsets + 4 * i as u64, o as u32);
        }
    }
    let vwt = mutable_vwt_for_init(self_md, _flags);
    if vwt != 0 {
        metadata::publish_layout(vwt, &layout, 0);
    }
}

/// `swift_initEnumMetadataSinglePayload(self, flags, payload, emptyCases)`
pub extern "C" fn swift_initEnumMetadataSinglePayload(self_md: u64, _flags: u64, payload_tl: u64, empty_cases: u32) {
    if self_md == 0 {
        return;
    }
    let (psize, pflags, pxi) = if payload_tl != 0 {
        (rd64(payload_tl) as usize, rd32(payload_tl + 16), rd32(payload_tl + 20))
    } else {
        (0, 0, 0)
    };
    let am = (pflags & metadata::F_ALIGN_MASK) as usize;
    let (size, xi) = if empty_cases <= pxi {
        (psize, pxi - empty_cases)
    } else {
        let (_, ntb) = metadata::enum_tag_counts(psize, empty_cases - pxi, 1);
        (psize + ntb, 0)
    };
    let layout = metadata::Layout {
        size,
        align_mask: am,
        pod: pflags & metadata::F_NON_POD == 0,
        bitwise_takable: pflags & metadata::F_NON_BITWISE_TAKABLE == 0,
        copyable: pflags & metadata::F_NON_COPYABLE == 0,
        xi,
    };
    let vwt = mutable_vwt_for_init(self_md, _flags);
    if vwt != 0 {
        metadata::publish_layout(vwt, &layout, metadata::F_HAS_ENUM_WITNESSES);
    }
}

/// `swift_initEnumMetadataMultiPayload(self, flags, numPayloads, payloadTypes)`
pub extern "C" fn swift_initEnumMetadataMultiPayload(self_md: u64, _flags: u64, num_payloads: usize, payload_tls: u64) {
    if self_md == 0 {
        return;
    }
    let mut psize = 0usize;
    let mut am = 0usize;
    let mut pod = true;
    let mut bt = true;
    let mut cp = true;
    for i in 0..num_payloads {
        let tl = rd64(payload_tls + 8 * i as u64);
        let fs = rd64(tl) as usize;
        let ff = rd32(tl + 16);
        psize = psize.max(fs);
        am |= (ff & metadata::F_ALIGN_MASK) as usize;
        pod &= ff & metadata::F_NON_POD == 0;
        bt &= ff & metadata::F_NON_BITWISE_TAKABLE == 0;
        cp &= ff & metadata::F_NON_COPYABLE == 0;
    }
    let d = rd64(self_md + 8);
    let empty_cases = if d != 0 { desc::enum_num_empty_cases(d) } else { 0 };
    let (_, tag_bytes) = metadata::enum_tag_counts(psize, empty_cases, num_payloads as u32);
    if d != 0 {
        let psoff = desc::enum_payload_size_offset(d);
        if psoff != 0 {
            wr64(self_md + psoff as u64 * 8, psize as u64);
        }
    }
    let (num_tags, _) = metadata::enum_tag_counts(psize, empty_cases, num_payloads as u32);
    // Unused values of the extra tag bytes are the enum's extra inhabitants.
    let xi = match tag_bytes {
        0 => 0,
        4 => 0x7fff_ffff,
        n => ((1u32 << (n * 8)) - num_tags).min(0x7fff_ffff),
    };
    let layout = metadata::Layout {
        size: psize + tag_bytes,
        align_mask: am,
        pod,
        bitwise_takable: bt,
        copyable: cp,
        xi,
    };
    let vwt = mutable_vwt_for_init(self_md, _flags);
    if vwt != 0 {
        metadata::publish_layout(vwt, &layout, metadata::F_HAS_ENUM_WITNESSES);
        // The compiler's single-payload tag witnesses for a multi-payload enum only forward to
        // the metadata's own table: the runtime must install the real ones.
        wr64(vwt + metadata::VW_GET_TAG_SP, swift_getMultiPayloadEnumTagSinglePayload as *const () as u64);
        wr64(vwt + metadata::VW_STORE_TAG_SP, swift_storeMultiPayloadEnumTagSinglePayload as *const () as u64);
    }
}

/// Extra-inhabitant tag of a multi-payload enum value: unused extra-tag-byte values, stored
/// as `~(index)` in the tag bytes (Swift's `getMultiPayloadExtraInhabitantTag`).
fn mp_enum_xi_tag(value: u64, enum_md: u64) -> u32 {
    let (psize, tag_bytes, _, _) = mp_enum_params(enum_md);
    if tag_bytes == 0 {
        return 0;
    }
    let raw = metadata::load_le(value + psize as u64, tag_bytes);
    let tag = if tag_bytes >= 4 { raw } else { raw | (!0u32 << (tag_bytes * 8)) };
    let index = !tag;
    if index >= metadata::vwt_xi(metadata::vwt_of(enum_md)) {
        0
    } else {
        index + 1
    }
}

/// `swift_getMultiPayloadEnumTagSinglePayload(value, numExtraCases, enumType) -> u32`
pub extern "C" fn swift_getMultiPayloadEnumTagSinglePayload(value: u64, num_extra_cases: u32, enum_md: u64) -> u32 {
    let vwt = metadata::vwt_of(enum_md);
    let (size, xi) = (metadata::vwt_size(vwt), metadata::vwt_xi(vwt));
    metadata::get_tag_sp_generic(value, num_extra_cases, size, xi, &|v, _| mp_enum_xi_tag(v, enum_md))
}

/// `swift_storeMultiPayloadEnumTagSinglePayload(value, whichCase, numExtraCases, enumType)`
pub extern "C" fn swift_storeMultiPayloadEnumTagSinglePayload(value: u64, which: u32, num_extra_cases: u32, enum_md: u64) {
    let vwt = metadata::vwt_of(enum_md);
    let (size, xi) = (metadata::vwt_size(vwt), metadata::vwt_xi(vwt));
    metadata::store_tag_sp_generic(value, which, num_extra_cases, size, xi, &|v, tag, _| {
        let (psize, tag_bytes, _, _) = mp_enum_params(enum_md);
        if tag_bytes > 0 {
            metadata::store_le(v + psize as u64, !(tag - 1), tag_bytes);
        }
    });
}

fn mp_enum_params(enum_md: u64) -> (usize, usize, u32, u32) {
    let d = rd64(enum_md + 8);
    let npayload = if d != 0 { desc::enum_num_payload_cases(d) } else { 1 };
    let nempty = if d != 0 { desc::enum_num_empty_cases(d) } else { 0 };
    let total_size = metadata::size_of(enum_md);
    let psize = if d != 0 && desc::enum_payload_size_offset(d) != 0 {
        rd64(enum_md + desc::enum_payload_size_offset(d) as u64 * 8) as usize
    } else {
        // Infer payload size from total size and tag counts.
        let mut guess = total_size;
        for tb in [0usize, 1, 2, 4] {
            if total_size >= tb {
                let ps = total_size - tb;
                if metadata::enum_tag_counts(ps, nempty, npayload).1 == tb {
                    guess = ps;
                    break;
                }
            }
        }
        guess
    };
    let (_, tag_bytes) = metadata::enum_tag_counts(psize, nempty, npayload);
    (psize, tag_bytes, npayload, nempty)
}

/// `swift_getEnumCaseMultiPayload(value, enumType) -> u32`
pub extern "C" fn swift_getEnumCaseMultiPayload(value: u64, enum_md: u64) -> u32 {
    let (psize, tag_bytes, npayload, _nempty) = mp_enum_params(enum_md);
    let tag = if tag_bytes > 0 { metadata::load_le(value + psize as u64, tag_bytes) } else { 0 };
    if tag < npayload {
        return tag;
    }
    let extra_tag = tag - npayload;
    let payload_bits = if psize >= 4 {
        metadata::load_le(value, 4)
    } else if psize > 0 {
        let low = metadata::load_le(value, psize);
        (extra_tag << (psize * 8)) | low
    } else {
        extra_tag
    };
    npayload + payload_bits
}

/// `swift_storeEnumTagMultiPayload(value, enumType, whichCase)`
pub extern "C" fn swift_storeEnumTagMultiPayload(value: u64, enum_md: u64, which: u32) {
    let (psize, tag_bytes, npayload, _nempty) = mp_enum_params(enum_md);
    if which < npayload {
        if tag_bytes > 0 {
            metadata::store_le(value + psize as u64, which, tag_bytes);
        }
        return;
    }
    let empty_idx = which - npayload;
    let (tag, payload_val) = if psize >= 4 {
        (npayload, empty_idx)
    } else if psize > 0 {
        let bits = (psize * 8) as u32;
        (npayload + (empty_idx >> bits), empty_idx & ((1u32 << bits) - 1))
    } else {
        (npayload + empty_idx, 0)
    };
    if psize > 0 {
        let n = psize.min(4);
        metadata::store_le(value, payload_val, n);
        for i in n..psize {
            abi::wr8(value + i as u64, 0);
        }
    }
    if tag_bytes > 0 {
        metadata::store_le(value + psize as u64, tag, tag_bytes);
    }
}

/// `swift_getEnumTagSinglePayloadGeneric(value, emptyCases, payloadType, getExtraInhabitantTag) -> u32`
pub extern "C" fn swift_getEnumTagSinglePayloadGeneric(
    value: u64,
    empty_cases: u32,
    payload_md: u64,
    get_xi_fn: u64,
) -> u32 {
    let vwt = metadata::vwt_of(payload_md);
    let size = metadata::vwt_size(vwt);
    let xi = metadata::vwt_xi(vwt);
    metadata::get_tag_sp_generic(value, empty_cases, size, xi, &|v, count| {
        if get_xi_fn != 0 {
            let f: extern "C" fn(u64, u32, u64) -> u32 =
                unsafe { std::mem::transmute(crate::rosetta::bridge::ensure_host_callable(get_xi_fn)) };
            f(v, count, payload_md)
        } else {
            metadata::vwt_get_tag_sp(payload_md, v, count)
        }
    })
}

/// `swift_storeEnumTagSinglePayloadGeneric(value, whichCase, emptyCases, payloadType, storeExtraInhabitantTag)`
pub extern "C" fn swift_storeEnumTagSinglePayloadGeneric(
    value: u64,
    which: u32,
    empty_cases: u32,
    payload_md: u64,
    store_xi_fn: u64,
) {
    let vwt = metadata::vwt_of(payload_md);
    let size = metadata::vwt_size(vwt);
    let xi = metadata::vwt_xi(vwt);
    metadata::store_tag_sp_generic(value, which, empty_cases, size, xi, &|v, tag, count| {
        if store_xi_fn != 0 {
            let f: extern "C" fn(u64, u32, u32, u64) =
                unsafe { std::mem::transmute(crate::rosetta::bridge::ensure_host_callable(store_xi_fn)) };
            f(v, tag, count, payload_md);
        } else {
            metadata::vwt_store_tag_sp(payload_md, v, tag, count);
        }
    });
}

// ---------------------------------------------------------------- dynamic type / opaque types

/// `swift_getDynamicType(value, selfType, existentialMetatype) -> metadata`
pub extern "C" fn swift_getDynamicType(value: u64, self_md: u64, ex_metatype: u8) -> u64 {
    if self_md == 0 {
        return 0;
    }
    match metadata::kind(self_md) {
        metadata::K_CLASS | metadata::K_OBJC_WRAPPER => {
            if value == 0 {
                return self_md;
            }
            let obj = rd64(value);
            if obj == 0 { self_md } else { interop::swift_getObjectType(obj) }
        }
        metadata::K_EXISTENTIAL => {
            if ex_metatype != 0 {
                return self_md;
            }
            match metadata::existential_repr(self_md) {
                metadata::ExRepr::Opaque => {
                    let dyn_ty = rd64(value + 24);
                    if dyn_ty == 0 { self_md } else { dyn_ty }
                }
                metadata::ExRepr::Class => {
                    let obj = rd64(value);
                    if obj == 0 { self_md } else { interop::swift_getObjectType(obj) }
                }
                metadata::ExRepr::Error => {
                    let err = rd64(value);
                    if super::errors::is_native_error_box(err) {
                        super::errors::box_type(err)
                    } else if err != 0 {
                        interop::swift_getObjectType(err)
                    } else {
                        self_md
                    }
                }
            }
        }
        metadata::K_EXISTENTIAL_METATYPE => {
            let inner = rd64(value);
            if inner != 0 { metadata::metatype_metadata(inner) } else { self_md }
        }
        _ => self_md,
    }
}

/// `swift_isClassType(type) -> bool`
pub extern "C" fn swift_isClassType(md: u64) -> bool {
    if md == 0 {
        return false;
    }
    matches!(metadata::kind(md), metadata::K_CLASS | metadata::K_OBJC_WRAPPER | metadata::K_FOREIGN_CLASS)
}

/// Read the underlying mangled type pointer at `index` from an `OpaqueTypeDescriptor`.
fn opaque_underlying_mangled(opaque_desc: u64, index: usize) -> u64 {
    if opaque_desc == 0 {
        return 0;
    }
    let after_gen = match desc::generics(opaque_desc) {
        Some(g) => g.end,
        None => opaque_desc + 8,
    };
    let num_types = (desc::kind_flags(opaque_desc) & 0xffff) as usize;
    if index >= num_types {
        return 0;
    }
    rel(after_gen + 4 * index as u64)
}

/// `swift_getOpaqueTypeMetadata2(request, arguments, descriptor, index) -> MetadataResponse`
pub extern "C" fn swift_getOpaqueTypeMetadata2(
    _request: u64,
    arguments: u64,
    descriptor: u64,
    index: usize,
) -> metadata::MetadataResponse {
    let mangled = opaque_underlying_mangled(descriptor, index);
    let md = if mangled != 0 {
        super::demangle::resolve_mangled_type(mangled, 0, descriptor, arguments)
    } else {
        0
    };
    metadata::MetadataResponse { value: md, state: metadata::STATE_COMPLETE }
}

/// `swift_getOpaqueTypeConformance2(arguments, descriptor, index) -> witnessTable`
pub extern "C" fn swift_getOpaqueTypeConformance2(arguments: u64, descriptor: u64, index: usize) -> u64 {
    if descriptor == 0 {
        return 0;
    }
    let after_gen = match desc::generics(descriptor) {
        Some(g) => g.end,
        None => descriptor + 8,
    };
    let num_types = (desc::kind_flags(descriptor) & 0xffff) as usize;
    // Per Darwin Swift 5 ABI, `index` indexes directly into the underlying type-argument
    // table starting at `after_gen` (0 = underlying type, 1.. = underlying conformances).
    // For synthetic 1-entry descriptors (`index >= num_types`), fall back to `slot[index]`.
    let slot_idx = if index < num_types || num_types <= 1 { index } else { num_types.saturating_sub(1) };
    let target = rel(after_gen + 4 * slot_idx as u64);
    if target == 0 {
        return 0;
    }
    // `0xff 0x09 <rel32>` (direct) / `0xff 0x0a <rel32>` (indirect) witness-table accessor function:
    // `extern "C" fn(arguments: *const u64) -> *const WitnessTable`.
    let b0 = super::abi::rd8(target);
    let b1 = super::abi::rd8(target + 1);
    if b0 == 0xff && (b1 == 0x09 || b1 == 0x0a) {
        let func = if b1 == 0x09 { rel(target + 2) } else { super::abi::rel_indirectable(target + 2) };
        if func != 0 {
            let f: extern "C" fn(u64) -> u64 =
                unsafe { std::mem::transmute(crate::rosetta::bridge::ensure_host_callable(func)) };
            return f(arguments);
        }
        return 0;
    }
    // Direct conformance descriptor fallback (e.g. synthetic opaque descriptors).
    let ty = swift_getOpaqueTypeMetadata2(0, arguments, descriptor, 0).value;
    if ty != 0 {
        return super::conformance::swift_getWitnessTable(target, ty, arguments);
    }
    0
}

pub extern "C" fn swift_getOpaqueTypeConformance(arguments: u64, descriptor: u64, index: usize) -> u64 {
    swift_getOpaqueTypeConformance2(arguments, descriptor, index)
}

/// `swift_lookUpClassMethod(metadata, method, description) -> imp`
pub extern "C" fn swift_lookUpClassMethod(md: u64, method_desc: u64, description: u64) -> u64 {
    if md == 0 || method_desc == 0 || description == 0 {
        return 0;
    }
    if let Some((vt_off, methods_addr, count)) = desc::class_vtable(description) {
        if method_desc >= methods_addr && method_desc < methods_addr + 8 * count as u64 {
            let idx = (method_desc - methods_addr) / 8;
            let base_off = if desc::class_has_resilient_superclass(description) {
                let sup = rd64(md + 8);
                let sup_pos = if metadata::is_swift_class(sup) {
                    (rd32(sup + 56).saturating_sub(rd32(sup + 60))) / 8
                } else {
                    10
                };
                (sup_pos + vt_off) as u64 * 8
            } else {
                vt_off as u64 * 8
            };
            let slot = rd64(md + base_off + 8 * idx);
            if slot != 0 {
                return slot;
            }
        }
    }
    desc::method_impl(method_desc)
}

// ---------------------------------------------------------------- array value witness ops

pub extern "C" fn swift_arrayDestroy(begin: u64, count: usize, ty: u64) {
    if count == 0 || ty == 0 {
        return;
    }
    let vwt = metadata::vwt_of(ty);
    if metadata::is_pod(vwt) {
        return;
    }
    let stride = metadata::vwt_stride(vwt) as u64;
    for i in 0..count as u64 {
        metadata::vwt_destroy(ty, begin + i * stride);
    }
}

pub extern "C" fn swift_arrayInitWithCopy(dst: u64, src: u64, count: usize, ty: u64) {
    if count == 0 || ty == 0 {
        return;
    }
    let vwt = metadata::vwt_of(ty);
    let stride = metadata::vwt_stride(vwt);
    if metadata::is_pod(vwt) {
        unsafe { std::ptr::copy_nonoverlapping(src as *const u8, dst as *mut u8, count * stride) };
        return;
    }
    for i in 0..count as u64 {
        metadata::vwt_init_with_copy(ty, dst + i * stride as u64, src + i * stride as u64);
    }
}

pub extern "C" fn swift_arrayInitWithTakeFrontToBack(dst: u64, src: u64, count: usize, ty: u64) {
    if count == 0 || ty == 0 || dst == src {
        return;
    }
    let vwt = metadata::vwt_of(ty);
    let stride = metadata::vwt_stride(vwt);
    if metadata::is_bitwise_takable(vwt) {
        unsafe { std::ptr::copy(src as *const u8, dst as *mut u8, count * stride) };
        return;
    }
    for i in 0..count as u64 {
        metadata::vwt_init_with_take(ty, dst + i * stride as u64, src + i * stride as u64);
    }
}

pub extern "C" fn swift_arrayInitWithTakeBackToFront(dst: u64, src: u64, count: usize, ty: u64) {
    if count == 0 || ty == 0 || dst == src {
        return;
    }
    let vwt = metadata::vwt_of(ty);
    let stride = metadata::vwt_stride(vwt);
    if metadata::is_bitwise_takable(vwt) {
        unsafe { std::ptr::copy(src as *const u8, dst as *mut u8, count * stride) };
        return;
    }
    for i in (0..count as u64).rev() {
        metadata::vwt_init_with_take(ty, dst + i * stride as u64, src + i * stride as u64);
    }
}

pub extern "C" fn swift_arrayAssignWithCopyFrontToBack(dst: u64, src: u64, count: usize, ty: u64) {
    if count == 0 || ty == 0 || dst == src {
        return;
    }
    let vwt = metadata::vwt_of(ty);
    let stride = metadata::vwt_stride(vwt);
    if metadata::is_pod(vwt) {
        unsafe { std::ptr::copy(src as *const u8, dst as *mut u8, count * stride) };
        return;
    }
    for i in 0..count as u64 {
        metadata::vwt_assign_with_copy(ty, dst + i * stride as u64, src + i * stride as u64);
    }
}

pub extern "C" fn swift_arrayAssignWithCopyBackToFront(dst: u64, src: u64, count: usize, ty: u64) {
    if count == 0 || ty == 0 || dst == src {
        return;
    }
    let vwt = metadata::vwt_of(ty);
    let stride = metadata::vwt_stride(vwt);
    if metadata::is_pod(vwt) {
        unsafe { std::ptr::copy(src as *const u8, dst as *mut u8, count * stride) };
        return;
    }
    for i in (0..count as u64).rev() {
        metadata::vwt_assign_with_copy(ty, dst + i * stride as u64, src + i * stride as u64);
    }
}

pub extern "C" fn swift_arrayAssignWithTake(dst: u64, src: u64, count: usize, ty: u64) {
    if count == 0 || ty == 0 || dst == src {
        return;
    }
    let vwt = metadata::vwt_of(ty);
    let stride = metadata::vwt_stride(vwt) as u64;
    for i in 0..count as u64 {
        metadata::vwt_assign_with_take(ty, dst + i * stride, src + i * stride);
    }
}

// ---------------------------------------------------------------- exclusivity, swift_once, misc runtime

#[derive(Default)]
struct AccessState {
    readers: u32,
    writers: u32,
}

fn access_table() -> &'static Mutex<HashMap<u64, AccessState>> {
    static T: OnceLock<Mutex<HashMap<u64, AccessState>>> = OnceLock::new();
    T.get_or_init(|| Mutex::new(HashMap::new()))
}

/// `swift_beginAccess(pointer, buffer, flags, pc)`: dynamic exclusivity enforcement.
/// `flags`: bit 0 = modify (1) vs read (0); bit 5 (0x20) = tracking.
pub extern "C" fn swift_beginAccess(ptr: u64, buffer: u64, flags: usize, _pc: u64) {
    if buffer == 0 {
        return;
    }
    let is_modify = flags & 1 != 0;
    let is_tracking = flags & 0x20 != 0;
    wr64(buffer, ptr);
    wr64(buffer + 8, flags as u64);
    wr64(buffer + 16, 0);
    if !is_tracking || ptr == 0 {
        return;
    }
    let mut g = access_table().lock().unwrap();
    let e = g.entry(ptr).or_default();
    if is_modify {
        e.writers += 1;
    } else {
        e.readers += 1;
    }
}

/// `swift_endAccess(buffer)`
pub extern "C" fn swift_endAccess(buffer: u64) {
    if buffer == 0 {
        return;
    }
    let ptr = rd64(buffer);
    let flags = rd64(buffer + 8) as usize;
    let is_modify = flags & 1 != 0;
    let is_tracking = flags & 0x20 != 0;
    if !is_tracking || ptr == 0 {
        return;
    }
    let mut g = access_table().lock().unwrap();
    if let Some(e) = g.get_mut(&ptr) {
        if is_modify {
            e.writers = e.writers.saturating_sub(1);
        } else {
            e.readers = e.readers.saturating_sub(1);
        }
        if e.readers == 0 && e.writers == 0 {
            g.remove(&ptr);
        }
    }
}

/// `swift_once(predicate, fn, context)`: Darwin `dispatch_once` semantics where
/// `*predicate == -1` means done, `0` means uninitialized, `1` means in progress.
pub extern "C" fn swift_once(predicate: u64, func: u64, context: u64) {
    if predicate == 0 || func == 0 {
        return;
    }
    let atom = unsafe { &*(predicate as *const AtomicI64) };
    if atom.load(Ordering::Acquire) == -1 {
        return;
    }
    loop {
        match atom.compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => {
                let f: extern "C" fn(u64) =
                    unsafe { std::mem::transmute(crate::rosetta::bridge::ensure_host_callable(func)) };
                f(context);
                atom.store(-1, Ordering::Release);
                return;
            }
            Err(-1) => return,
            Err(_) => std::thread::yield_now(),
        }
    }
}

/// `swift_coroFrameAlloc(size) -> ptr`
pub extern "C" fn swift_coroFrameAlloc(size: usize) -> u64 {
    heap::swift_slowAlloc(size.max(16), 15)
}

pub extern "C" fn swift_deletedMethodError() -> ! {
    fatal("Fatal error: call of deleted method")
}

/// Async deleted method error descriptor (for `swift_deletedAsyncMethodErrorTu`).
#[repr(C)]
pub struct AsyncFuncPtr {
    pub fn_off: i32,
    pub frame_size: u32,
}

pub fn deleted_async_method_error_tu() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| {
        let a = super::arena::alloc(8, 8);
        super::arena::set_rel(a, swift_deletedMethodError as *const () as u64);
        wr32(a + 4, 32);
        a
    })
}

pub extern "C" fn swift_runtimeSupportsNoncopyableTypes() -> u8 {
    1
}

/// `swift_getFunctionReplacement(OrigFnPtr, CurrFn) -> fn`
pub extern "C" fn swift_getFunctionReplacement(orig_fn_ptr: u64, curr_fn: u64) -> u64 {
    if orig_fn_ptr != 0 {
        let target = rd64(orig_fn_ptr);
        if target != 0 {
            return target;
        }
    }
    curr_fn
}

/// `swift_stdlib_random(buf, nbytes)`: fills `buf` with cryptographically strong random bytes.
pub extern "C" fn swift_stdlib_random(buf: u64, nbytes: usize) {
    if buf == 0 || nbytes == 0 {
        return;
    }
    let slice = unsafe { std::slice::from_raw_parts_mut(buf as *mut u8, nbytes) };
    if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
        use std::io::Read;
        if f.read_exact(slice).is_ok() {
            return;
        }
    }
    // Fallback PRNG only if /dev/urandom is unavailable
    let mut s = 0x9e37_79b9_7f4a_7c15u64 ^ (buf.wrapping_mul(0xbf58_476d_1ce4_e5b9));
    for b in slice.iter_mut() {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        *b = s as u8;
    }
}

/// `swift_reportError` / `_swift_stdlib_reportUnimplementedInitializer`
pub extern "C" fn swift_stdlib_reportUnimplementedInitializer(
    class_name: u64,
    class_len: i32,
    init_name: u64,
    init_len: i32,
    file: u64,
    file_len: i32,
    line: u32,
    _flags: u32,
) -> ! {
    let cn = if class_name != 0 && class_len > 0 {
        String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(class_name as *const u8, class_len as usize) }).into_owned()
    } else {
        "<class>".into()
    };
    let iname = if init_name != 0 && init_len > 0 {
        String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(init_name as *const u8, init_len as usize) }).into_owned()
    } else {
        "init".into()
    };
    let fl = if file != 0 && file_len > 0 {
        String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(file as *const u8, file_len as usize) }).into_owned()
    } else {
        "<file>".into()
    };
    fatal(&format!("{fl}:{line}: Fatal error: Use of unimplemented initializer '{iname}' for class '{cn}'"));
}

/// Helper for `rd8` export use
pub fn _touch_rd8(p: u64) -> u8 {
    rd8(p)
}
