//! Conformances the runtime defines: a descriptor code can import (`…Mc`), and witness tables
//! built from it for each conforming type.
//!
//! A conformance belongs to a type descriptor, so it covers every instance of a generic type;
//! a conditional one says which instances really conform.

use crate::rt::{descriptor_of, kind, rd32, rd64, rel, rel_indirectable};
use crate::{arena, gtype, metadata};
use obuntu_abi_darwin::fast::HashMap;
use std::sync::{Mutex, OnceLock};

/// Whether an instance of the type conforms.
pub type Condition = fn(ty: u64) -> bool;
/// The witnesses for a conforming type: `(slot, witness)`.
pub type Witnesses = fn(ty: u64) -> Vec<(usize, u64)>;

#[derive(Clone, Copy)]
struct Conformance {
    descriptor: u64,
    protocol: u64,
    condition: Option<Condition>,
    /// The types of a table made in steps, there before the rest is asked for.
    first: Option<Witnesses>,
    witnesses: Witnesses,
}

#[derive(Default)]
struct Registry {
    /// By (type descriptor, protocol).
    by_type: HashMap<(u64, u64), Conformance>,
    by_descriptor: HashMap<u64, Conformance>,
    /// Of C types, by (name, protocol): every image has its own descriptor of them.
    by_c_name: HashMap<(String, u64), Conformance>,
    /// By (conformance descriptor, type).
    tables: HashMap<(u64, u64), u64>,
    /// Tables among them whose rest is still being found.
    unfinished: obuntu_abi_darwin::fast::HashSet<u64>,
    /// Conformance descriptors already registered with Apple's `libswiftCore.dylib`.
    registered_ext: obuntu_abi_darwin::fast::HashSet<u64>,
}

fn registry() -> &'static Mutex<Registry> {
    static R: OnceLock<Mutex<Registry>> = OnceLock::new();
    R.get_or_init(|| {
        metadata::register_host_conformance_lookup(|ty, proto| lookup(ty as u64, proto as u64).map(|t| t as usize));
        Mutex::new(Registry::default())
    })
}

/// Defines the conformance of the types `type_descriptor` describes to `protocol`; returns its
/// conformance descriptor. An Objective-C class is its own descriptor here.
pub fn define(type_descriptor: u64, protocol: u64, condition: Option<Condition>, witnesses: Witnesses) -> u64 {
    define_all(type_descriptor, protocol, condition, None, None, witnesses)
}
/// The same for conformances that need each other, as a collection and its iterator do: the
/// witnesses `first` gives can be used while `rest` is being worked out.
pub fn define_in_steps(type_descriptor: u64, protocol: u64, first: Witnesses, rest: Witnesses) -> u64 {
    define_all(type_descriptor, protocol, None, Some(first), None, rest)
}
extern "C" fn host_generic_conformance_instantiator(
    wt: *mut u64,
    ty: u64,
    _inst_args: *const std::ffi::c_void,
    descriptor: u64,
) {
    let Some(c) = registry().lock().unwrap().by_descriptor.get(&descriptor).copied() else {
        return;
    };
    let len = metadata::witness_table_words(c.protocol as usize).max(1);
    if let Some(built) = table(&c, ty) {
        unsafe {
            std::ptr::copy_nonoverlapping(built as *const u64, wt, len);
        }
    }
}

fn is_swift_nominal_descriptor(td: u64) -> bool {
    if td < 0x1000 || obuntu_abi_objc::runtime::is_known_objc_class(td as usize) {
        return false;
    }
    matches!(rd32(td) & 0x1f, 16 | 17 | 18)
}

fn is_objc_class_descriptor(td: u64) -> bool {
    td >= 0x1000 && obuntu_abi_objc::runtime::is_known_objc_class(td as usize)
}

fn define_all(
    type_descriptor: u64,
    protocol: u64,
    condition: Option<Condition>,
    first: Option<Witnesses>,
    retroactive_module: Option<&str>,
    witnesses: Witnesses,
) -> u64 {
    if let Some(c) = registry().lock().unwrap().by_type.get(&(type_descriptor, protocol)) {
        return c.descriptor;
    }
    let is_objc = is_objc_class_descriptor(type_descriptor);
    let is_swift_generic = is_swift_nominal_descriptor(type_descriptor) && (rd32(type_descriptor) & 0x80) != 0;
    let desc_size = if is_swift_generic {
        28
    } else if retroactive_module.is_some() {
        20
    } else {
        16
    };
    let descriptor = arena::alloc(desc_size, 8);
    arena::set_rel_indirect(descriptor, protocol);
    let mut flags: u32;
    if is_objc {
        let cname_ptr = obuntu_abi_objc::runtime::class_getName(type_descriptor as *const _);
        let cname = if !cname_ptr.is_null() {
            unsafe { std::ffi::CStr::from_ptr(cname_ptr) }.to_str().unwrap_or("NSObject")
        } else {
            "NSObject"
        };
        arena::set_rel(descriptor + 4, arena::cstr(cname));
        flags = 2 << 3; // DirectObjCClassName
    } else {
        let slot = arena::alloc(8, 8);
        crate::rt::wr64(slot, type_descriptor);
        arena::set_rel(descriptor + 4, slot);
        flags = 1 << 3; // IndirectTypeDescriptor
    }
    if !is_swift_generic {
        if let Some(mod_name) = retroactive_module {
            flags |= 0x40; // ConformanceFlags::IsRetroactiveMask
            arena::set_rel(descriptor + 16, gtype::module_descriptor(mod_name));
        }
    }
    if is_swift_generic {
        flags |= 0x0002_0000; // HasGenericWitnessTable
        let len = metadata::witness_table_words(protocol as usize).clamp(1, 256);
        let pattern = arena::alloc(len * 8, 8);
        crate::rt::wr64(pattern, descriptor);
        arena::set_rel(descriptor + 8, pattern);
        crate::rt::wr16(descriptor + 16, len as u16);
        crate::rt::wr16(descriptor + 18, 1); // 0 private words, bit 0 = RequiresInstantiation
        #[cfg(target_arch = "x86_64")]
        {
            let tramp = arena::alloc_exec(22, 16);
            let target = host_generic_conformance_instantiator as *const () as usize as u64;
            let mut code = [0u8; 22];
            // movabs $descriptor, %rcx (10 bytes)
            code[0..2].copy_from_slice(&[0x48, 0xb9]);
            code[2..10].copy_from_slice(&descriptor.to_le_bytes());
            // movabs $target, %rax     (10 bytes)
            code[10..12].copy_from_slice(&[0x48, 0xb8]);
            code[12..20].copy_from_slice(&target.to_le_bytes());
            // jmp *%rax                (2 bytes)
            code[20..22].copy_from_slice(&[0xff, 0xe0]);
            unsafe {
                std::ptr::copy_nonoverlapping(code.as_ptr(), tramp as *mut u8, code.len());
            }
            arena::set_rel(descriptor + 20, tramp);
        }
        arena::set_rel(descriptor + 24, arena::alloc(128, 8)); // 16-pointer PrivateData cache
    }
    crate::rt::wr32(descriptor + 12, flags);
    let c = Conformance { descriptor, protocol, condition, first, witnesses };
    let mut r = registry().lock().unwrap();
    r.by_type.insert((type_descriptor, protocol), c);
    r.by_descriptor.insert(descriptor, c);
    drop(r);
    metadata::register_host_conformance(descriptor as usize, |d, ty| {
        let c = registry().lock().unwrap().by_descriptor.get(&(d as u64)).copied()?;
        table(&c, ty as u64).map(|t| t as usize)
    });
    if crate::stdlib::external_stdlib().string_meta != 0 {
        attach_one(type_descriptor, &c);
        register_external_conformances(&[(type_descriptor, c)]);
    }
    descriptor
}

fn attach_one(type_descriptor: u64, c: &Conformance) {
    if c.condition.is_some() {
        return;
    }
    if is_objc_class_descriptor(type_descriptor) {
        let ty = metadata::swift_getObjCClassMetadata(type_descriptor as *const _) as u64;
        if let Some(wt) = table(c, ty) {
            arena::set_rel(c.descriptor + 8, wt);
        }
        return;
    }
    if !is_swift_nominal_descriptor(type_descriptor) || (rd32(type_descriptor) & 0x80) != 0 {
        return;
    }
    let ty = match metadata::meta_for_descriptor(type_descriptor as usize) {
        Some(m) => m as u64,
        None if (rd32(type_descriptor) & 0x40) == 0 => {
            // Foreign (non-unique) C struct descriptor (e.g. `__C.CGRect`): materialize a
            // minimal stand-in struct metadata so `table(c, ty)` can build the concrete
            // witness table (including inherited `Equatable` for `Hashable`).
            let words = arena::alloc(24, 8);
            crate::rt::wr64(words + 8, metadata::KIND_STRUCT as u64);
            crate::rt::wr64(words + 16, type_descriptor);
            words + 8
        }
        None => return,
    };
    if let Some(wt) = table(c, ty) {
        arena::set_rel(c.descriptor + 8, wt);
    }
}

fn register_external_conformances(entries: &[(u64, Conformance)]) {
    let reg_fn = crate::stdlib::external_stdlib().register_conformances;
    if reg_fn == 0 {
        return;
    }
    let mut to_register = Vec::new();
    {
        let mut r = registry().lock().unwrap();
        for &(td, c) in entries {
            if c.condition.is_some() || (!is_swift_nominal_descriptor(td) && !is_objc_class_descriptor(td)) {
                continue;
            }
            if rd32(c.descriptor + 8) == 0 {
                continue;
            }
            if r.registered_ext.insert(c.descriptor) {
                to_register.push(c.descriptor);
            }
        }
    }
    if to_register.is_empty() {
        return;
    }
    let rec_buf = arena::alloc(to_register.len() * 4, 4);
    for (i, &desc) in to_register.iter().enumerate() {
        arena::set_rel(rec_buf + (i * 4) as u64, desc);
    }
    #[cfg(target_arch = "x86_64")]
    {
        let f: extern "C" fn(*const i32, *const i32) = unsafe { std::mem::transmute(reg_fn as usize) };
        let begin = rec_buf as *const i32;
        let end = unsafe { begin.add(to_register.len()) };
        f(begin, end);
    }
}

/// Remaps host-defined conformance descriptors from our built-in protocol descriptors to
/// Apple's `libswiftCore.dylib` canonical protocol descriptors, populates `WitnessTablePattern`
/// (`descriptor + 8`) on every concrete Swift and ObjC class conformance, updates generic
/// witness table sizes, and registers all unconditional host conformances with
/// `libswiftCore.dylib` via `_swift_registerProtocolConformances`.
pub fn adopt_external_protocols_and_register(remap: &std::collections::HashMap<u64, u64>, type_remap: &std::collections::HashMap<u64, u64>) {
    let mut to_redefine: Vec<(u64, u64, Option<Condition>, Option<Witnesses>, Witnesses)> = Vec::new();
    let entries: Vec<(u64, Conformance)> = {
        let mut r = registry().lock().unwrap();
        if !remap.is_empty() || !type_remap.is_empty() {
            let old_by_type = std::mem::take(&mut r.by_type);
            for ((td, proto), mut c) in old_by_type {
                let target_proto = remap.get(&proto).copied().unwrap_or(proto);
                if target_proto != proto {
                    c.protocol = target_proto;
                    arena::set_rel_indirect(c.descriptor, target_proto);
                    if (rd32(c.descriptor + 12) & 0x0002_0000) != 0 {
                        let len = metadata::witness_table_words(target_proto as usize).clamp(1, 256);
                        let pattern = arena::alloc(len * 8, 8);
                        crate::rt::wr64(pattern, c.descriptor);
                        arena::set_rel(c.descriptor + 8, pattern);
                        crate::rt::wr16(c.descriptor + 16, len as u16);
                    }
                    r.by_descriptor.insert(c.descriptor, c);
                }
                if let Some(&ext_td) = type_remap.get(&td) {
                    // Re-define on the canonical external type descriptor (e.g. `libswiftCore.dylib`'s
                    // generic `_$sSqMn` for `Optional`) so generic witness table flags match.
                    to_redefine.push((ext_td, target_proto, c.condition, c.first, c.witnesses));
                }
                r.by_type.insert((td, target_proto), c);
            }
            if !remap.is_empty() {
                let old_c = std::mem::take(&mut r.by_c_name);
                for ((name, proto), mut c) in old_c {
                    if let Some(&ext_proto) = remap.get(&proto) {
                        c.protocol = ext_proto;
                        r.by_c_name.insert((name, ext_proto), c);
                    } else {
                        r.by_c_name.insert((name, proto), c);
                    }
                }
            }
            // Rebuild witness tables against the newly adopted protocol layouts.
            r.tables.clear();
        }
        r.by_type.iter().map(|(&(td, _), &c)| (td, c)).collect()
    };
    for &(td, ref c) in &entries {
        attach_one(td, c);
    }
    register_external_conformances(&entries);
    for (ext_td, proto, cond, first, witnesses) in to_redefine {
        let _ = define_all(ext_td, proto, cond, first, None, witnesses);
    }
}

/// The witness table of conformance `c` for `ty`.
fn table(c: &Conformance, ty: u64) -> Option<u64> {
    {
        let r = registry().lock().unwrap();
        if let Some(&t) = r.tables.get(&(c.descriptor, ty)).filter(|t| !r.unfinished.contains(t)) {
            return Some(t);
        }
    }
    if c.condition.is_some_and(|holds| !holds(ty)) {
        return None;
    }
    if let Some(first) = c.first {
        return Some(table_in_steps(c, ty, first));
    }
    let len = metadata::witness_table_words(c.protocol as usize);
    let new = arena::alloc(len * 8, 8);
    crate::rt::wr64(new, c.descriptor);
    for (slot, w) in (c.witnesses)(ty) {
        if slot < len {
            crate::rt::wr64(new + 8 * slot as u64, w);
        }
    }
    Some(*registry().lock().unwrap().tables.entry((c.descriptor, ty)).or_insert(new))
}

thread_local!(static MAKING: std::cell::Cell<usize> = const { std::cell::Cell::new(0) });
/// One thread makes such tables at a time, and only it sees them unfinished.
fn table_in_steps(c: &Conformance, ty: u64, first: Witnesses) -> u64 {
    static MAKER: Mutex<()> = Mutex::new(());
    let _turn = (MAKING.get() == 0).then(|| MAKER.lock().unwrap());
    let key = (c.descriptor, ty);
    if let Some(&t) = registry().lock().unwrap().tables.get(&key) {
        return t;
    }
    let len = metadata::witness_table_words(c.protocol as usize);
    let new = arena::alloc(len * 8, 8);
    let put = |(slot, w): (usize, u64)| {
        if slot < len {
            crate::rt::wr64(new + 8 * slot as u64, w);
        }
    };
    put((0, c.descriptor));
    first(ty).into_iter().for_each(put);
    {
        let mut r = registry().lock().unwrap();
        r.tables.insert(key, new);
        r.unfinished.insert(new);
    }
    MAKING.set(MAKING.get() + 1);
    (c.witnesses)(ty).into_iter().for_each(put);
    MAKING.set(MAKING.get() - 1);
    registry().lock().unwrap().unfinished.remove(&new);
    new
}

/// Defines the conformance of the C type called `name`; returns its descriptor.
pub fn define_for_c_type(name: &str, protocol: u64, witnesses: Witnesses) -> u64 {
    define_for_c_type_in(name, protocol, None, witnesses)
}

/// Defines a (possibly retroactive) conformance of the foreign C struct `name` in module `__C`.
pub fn define_for_c_type_in(name: &str, protocol: u64, retroactive_module: Option<&str>, witnesses: Witnesses) -> u64 {
    if let Some(c) = registry().lock().unwrap().by_c_name.get(&(name.to_owned(), protocol)) {
        return c.descriptor;
    }
    let stand_in = gtype::foreign_struct_descriptor(gtype::module_descriptor("__C"), name);
    let descriptor = define_all(stand_in, protocol, None, None, retroactive_module, witnesses);
    let mut r = registry().lock().unwrap();
    let c = r.by_descriptor[&descriptor];
    r.by_c_name.insert((name.to_owned(), protocol), c);
    descriptor
}

/// The name of a C type, given its descriptor.
pub fn c_type_name(descriptor: u64) -> Option<String> {
    let parent = rel_indirectable(descriptor + 4);
    // The parent is the module `__C`.
    (parent >= 0x1000 && rd32(parent) & 0x1f == 0).then_some(())?;
    let module = rel(parent + 8);
    let is_c = module != 0 && unsafe { std::ffi::CStr::from_ptr(module as *const std::ffi::c_char) } == c"__C";
    if is_c { crate::type_names::descriptor_name(descriptor as usize) } else { None }
}

fn lookup(ty: u64, protocol: u64) -> Option<u64> {
    let find = |d: u64| registry().lock().unwrap().by_type.get(&(d, protocol)).copied();
    let is_swift_class = |t: u64| (kind(t) == metadata::KIND_CLASS || kind(t) > 0xffff) && rd64(t + 0x20) & 3 != 0;
    let mut t = ty;
    // A class inherits conformances; above its Swift ancestors are Objective-C ones.
    while is_swift_class(t) {
        if let Some(c) = find(descriptor_of(t)) {
            return table(&c, t);
        }
        let class = t;
        t = rd64(t + 8);
        if t < 0x1000 {
            return None;
        }
        if !metadata::is_valid_user_ptr(t as usize, 8) {
            let what = format!("{} ({class:#x}) has {t:#x} for a superclass", crate::rt::type_name(class));
            metadata::report_type_error("a class was used before it was set up", &what);
            return None;
        }
    }
    let objc = if kind(t) == metadata::KIND_OBJC_CLASS_WRAPPER {
        rd64(t + 8)
    } else if kind(t) > 0xffff {
        t
    } else {
        0
    };
    if objc != 0 {
        let mut class = objc;
        while class != 0 {
            if let Some(c) = find(class) {
                return table(&c, ty);
            }
            class = obuntu_abi_objc::runtime::class_getSuperclass(class as *const _) as u64;
        }
        return None;
    }
    let d = descriptor_of(t);
    if d == 0 {
        return None;
    }
    if let Some(c) = find(d) {
        return table(&c, t);
    }
    if registry().lock().unwrap().by_c_name.is_empty() {
        return None;
    }
    let name = c_type_name(d)?;
    let c = registry().lock().unwrap().by_c_name.get(&(name, protocol)).copied()?;
    table(&c, t)
}
