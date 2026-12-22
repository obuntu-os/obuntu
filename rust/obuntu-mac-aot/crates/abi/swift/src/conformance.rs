//! Conformances the runtime defines: a descriptor code can import (`…Mc`), and witness tables
//! built from it for each conforming type.
//!
//! A conformance belongs to a type descriptor, so it covers every instance of a generic type;
//! a conditional one says which instances really conform.

use crate::rt::{descriptor_of, kind, rd64};
use crate::{arena, metadata};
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
    witnesses: Witnesses,
}

#[derive(Default)]
struct Registry {
    /// By (type descriptor, protocol).
    by_type: HashMap<(u64, u64), Conformance>,
    by_descriptor: HashMap<u64, Conformance>,
    /// By (conformance descriptor, type).
    tables: HashMap<(u64, u64), u64>,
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
    let c = Conformance { descriptor, protocol, condition, witnesses };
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
    if let Some(&t) = registry().lock().unwrap().tables.get(&(c.descriptor, ty)) {
        return Some(t);
    }
    if c.condition.is_some_and(|holds| !holds(ty)) {
        return None;
    }
    let mut words = vec![0u64; metadata::witness_table_words(c.protocol as usize)];
    words[0] = c.descriptor;
    for (slot, w) in (c.witnesses)(ty) {
        words[slot] = w;
    }
    let new = Box::leak(words.into_boxed_slice()).as_ptr() as u64;
    Some(*registry().lock().unwrap().tables.entry((c.descriptor, ty)).or_insert(new))
}

fn lookup(ty: u64, protocol: u64) -> Option<u64> {
    let find = |d: u64| registry().lock().unwrap().by_type.get(&(d, protocol)).copied();
    if kind(ty) == metadata::KIND_OBJC_CLASS_WRAPPER {
        let mut class = rd64(ty + 8);
        while class != 0 {
            if let Some(c) = find(class) {
                return table(&c, ty);
            }
            class = obuntu_abi_objc::runtime::class_getSuperclass(class as *const _) as u64;
        }
        return None;
    }
    let mut t = ty;
    loop {
        let d = descriptor_of(t);
        if d == 0 {
            return None;
        }
        if let Some(c) = find(d) {
            return table(&c, t);
        }
        // A class inherits conformances.
        if kind(t) != metadata::KIND_CLASS && kind(t) < 0x1000 || rd64(t + 0x20) & 3 == 0 {
            return None;
        }
        t = rd64(t + 8);
        if t < 0x1000 {
            return None;
        }
    }
}
