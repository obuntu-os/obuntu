//! Protocols the runtime defines, from tables: requirements in witness-table order, their
//! descriptors, dispatch thunks and default implementations.

use crate::metadata::*;
use crate::rt::*;
use std::collections::HashMap;

pub const BASE: u32 = REQ_BASE_PROTOCOL;
pub const TYPE: u32 = REQ_ASSOCIATED_TYPE;
pub const CONFORMS: u32 = REQ_ASSOCIATED_CONFORMANCE;
pub const METHOD: u32 = REQ_METHOD | REQ_INSTANCE;
pub const GETTER: u32 = REQ_GETTER | REQ_INSTANCE;
pub const STATIC_GETTER: u32 = REQ_GETTER;
pub const INIT: u32 = REQ_INIT;
/// An async requirement: its witnesses are function pointers.
pub const ASYNC: u32 = METHOD | REQ_ASYNC;

/// `(descriptor symbol, kind, the thunk's witness table argument or -1)`.
pub type Requirement = (&'static str, u32, i32);

pub struct Protocol {
    pub name: &'static str,
    /// Mangled name after `_$s`, as its symbols spell it.
    pub stem: &'static str,
    /// The same as types that mention it spell it.
    pub key: &'static str,
    pub class_bound: bool,
    pub associated: &'static [&'static str],
    pub requirements: &'static [Requirement],
}

pub struct Table {
    defined: &'static [Protocol],
    protocols: HashMap<&'static str, u64>,
    /// Requirement symbol → its descriptor and slot.
    requirements: HashMap<&'static str, (u64, usize)>,
}

impl Table {
    /// Defines `protocols`; `default_for` gives what a conformance that leaves a requirement
    /// out gets (0: it must not).
    pub fn new(protocols: &'static [Protocol], default_for: impl Fn(&str) -> usize) -> Table {
        let mut t = Table { defined: protocols, protocols: HashMap::new(), requirements: HashMap::new() };
        for p in protocols {
            let requirements: Vec<(u32, usize)> = p.requirements.iter().map(|r| (r.1, default_for(r.0))).collect();
            let (proto, addresses) = alloc_protocol_with_requirements(p.name, &requirements, p.associated);
            if p.class_bound {
                wr32(proto as u64, rd32(proto as u64) & !(1 << 16));
            }
            register_known_protocol(p.key, proto);
            t.protocols.insert(p.name, proto as u64);
            for (i, (r, &a)) in p.requirements.iter().zip(&addresses).enumerate() {
                t.requirements.insert(r.0, (a as u64, i + 1));
            }
        }
        t
    }
    /// Which protocol associated conformance `sym` is to.
    pub fn set_target(&self, sym: &str, protocol: u64) {
        set_associated_conformance_protocol(self.requirements[sym].0 as usize, protocol as *const ProtocolDescriptor);
    }

    pub fn protocol(&self, name: &str) -> u64 {
        self.protocols[name]
    }
    pub fn slot(&self, sym: &str) -> usize {
        self.requirements[sym].1
    }
    /// The witness for requirement `sym` in witness table `wt`.
    pub fn witness(&self, wt: u64, sym: &str) -> u64 {
        let w = if wt < 0x1000 { 0 } else { rd64(wt + 8 * self.slot(sym) as u64) };
        if w < 0x1000 {
            fatal(&format!("witness table {wt:#x} does not implement {sym}"));
        }
        w
    }
    /// Associated type `sym` of `ty`, whose conformance is `wt`.
    pub fn associated(&self, ty: u64, wt: u64, sym: &str) -> u64 {
        let (requirement, slot) = self.requirements[sym];
        let base = requirement - 8 * slot as u64;
        swift_getAssociatedTypeWitness(0, wt as _, ty as _, base as _, requirement as _).value as u64
    }
    /// Witness table of the associated conformance `sym`, for its associated type `of`.
    pub fn associated_conformance(&self, ty: u64, wt: u64, of: u64, sym: &str) -> u64 {
        let (requirement, slot) = self.requirements[sym];
        let base = requirement - 8 * slot as u64;
        swift_getAssociatedConformanceWitness(wt as _, ty as _, of as _, base as _, requirement as _) as u64
    }

    /// The descriptors, and the thunks of the requirements that are not async.
    pub fn register_symbols(&self, syms: &mut HashMap<&'static str, usize>) {
        for p in self.defined {
            syms.insert(format!("_$s{}Mp", p.stem).leak(), self.protocols[p.name] as usize);
            if let Some(first) = p.requirements.first() {
                syms.insert(format!("_$s{}TL", p.stem).leak(), self.requirements[first.0].0 as usize - 8);
            }
            for &(sym, kind, argument) in p.requirements {
                let (descriptor, slot) = self.requirements[sym];
                syms.insert(sym, descriptor as usize);
                if argument >= 0 && kind != ASYNC {
                    let thunk = crate::dispatch_thunks::thunk(argument as usize, slot);
                    syms.insert(format!("{}Tj", sym.strip_suffix("Tq").unwrap()).leak(), thunk);
                }
            }
        }
    }
}
