//! Conformances the runtime defines: a descriptor code can import (`…Mc`), and witness tables
//! built from it for each conforming type.
//!
//! A conformance belongs to a type descriptor, so it covers every instance of a generic type;
//! a conditional one says which instances really conform.

use crate::rt::{descriptor_of, kind, rd32, rd64, rel, rel_indirectable};
use crate::{arena, gtype, metadata};
use std::collections::HashMap;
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
    unfinished: std::collections::HashSet<u64>,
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
    define_all(type_descriptor, protocol, condition, None, witnesses)
}
/// The same for conformances that need each other, as a collection and its iterator do: the
/// witnesses `first` gives can be used while `rest` is being worked out.
pub fn define_in_steps(type_descriptor: u64, protocol: u64, first: Witnesses, rest: Witnesses) -> u64 {
    define_all(type_descriptor, protocol, None, Some(first), rest)
}
fn define_all(type_descriptor: u64, protocol: u64, condition: Option<Condition>, first: Option<Witnesses>, witnesses: Witnesses) -> u64 {
    if let Some(c) = registry().lock().unwrap().by_type.get(&(type_descriptor, protocol)) {
        return c.descriptor;
    }
    // Protocol, type reference (through a pointer), no witness table pattern, flags.
    let descriptor = arena::alloc(16, 8);
    arena::set_rel_indirect(descriptor, protocol);
    let slot = arena::alloc(8, 8);
    crate::rt::wr64(slot, type_descriptor);
    arena::set_rel(descriptor + 4, slot);
    crate::rt::wr32(descriptor + 12, 1 << 3);
    let c = Conformance { descriptor, protocol, condition, first, witnesses };
    let mut r = registry().lock().unwrap();
    r.by_type.insert((type_descriptor, protocol), c);
    r.by_descriptor.insert(descriptor, c);
    drop(r);
    metadata::register_host_conformance(descriptor as usize, |d, ty| {
        let c = registry().lock().unwrap().by_descriptor.get(&(d as u64)).copied()?;
        table(&c, ty as u64).map(|t| t as usize)
    });
    descriptor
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
    let mut words = vec![0u64; metadata::witness_table_words(c.protocol as usize)];
    words[0] = c.descriptor;
    for (slot, w) in (c.witnesses)(ty) {
        words[slot] = w;
    }
    let new = Box::leak(words.into_boxed_slice()).as_ptr() as u64;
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
    let new = Box::leak(vec![0u64; metadata::witness_table_words(c.protocol as usize)].into_boxed_slice()).as_ptr() as u64;
    let put = |(slot, w): (usize, u64)| crate::rt::wr64(new + 8 * slot as u64, w);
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
    if let Some(c) = registry().lock().unwrap().by_c_name.get(&(name.to_owned(), protocol)) {
        return c.descriptor;
    }
    let stand_in = gtype::plain_descriptor(gtype::module_descriptor("__C"), name, false);
    let descriptor = define(stand_in, protocol, None, witnesses);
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
