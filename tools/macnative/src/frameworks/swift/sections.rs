//! Per-image registration of Swift 5 Mach-O metadata sections:
//!   - `__swift5_types` / `__swift5_types2`: nominal type descriptors
//!   - `__swift5_protos`: protocol descriptors
//!   - `__swift5_proto`: protocol conformance descriptors
//!   - `__swift5_assocty`: associated type descriptors
//!   - `__swift5_fieldmd`: field descriptors
//!   - `__swift5_mpenum`: multi-payload enum descriptors
//!
//! Both Mach-O images (via `map_image`) and runtime-synthesized stdlib /
//! overlay / framework records register into the same index tables so
//! `swift_conformsToProtocol`, `swift_getTypeByMangledName*`, and dynamic casts
//! work identically on compiled Swift code and Obuntu's built-in Swift types.

#![allow(dead_code)]

use super::abi::{rd32, rel};
use super::desc;
use crate::frameworks::objc::Section;
use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};

#[derive(Default)]
pub struct Registry {
    pub images: HashSet<String>,
    /// All registered nominal type descriptors (addresses).
    pub types: Vec<u64>,
    /// Qualified name ("Module.Type" or "Module.Outer.Inner") -> list of type descriptors.
    pub types_by_qname: HashMap<String, Vec<u64>>,
    /// (module_name, type_name) -> list of type descriptors (fast lookup for demangler).
    pub types_by_mod_name: HashMap<(String, String), Vec<u64>>,
    /// All registered protocol descriptors.
    pub protocols: Vec<u64>,
    /// (module_name, proto_name) -> protocol descriptor.
    pub protocols_by_mod_name: HashMap<(String, String), u64>,
    /// Protocol conformance descriptors indexed by protocol descriptor address.
    pub conformances_by_proto: HashMap<u64, Vec<u64>>,
    /// All conformance descriptors (for ObjC / indirect / retroactive scans).
    pub all_conformances: Vec<u64>,
    /// Field descriptors by address.
    pub field_descriptors: Vec<u64>,
    /// Associated type descriptors by address.
    pub assoc_type_descriptors: Vec<u64>,
    /// Multi-payload enum descriptors: mangled_type_name_ptr -> descriptor.
    pub mpenum_descriptors: Vec<u64>,
}

pub fn registry() -> &'static Mutex<Registry> {
    static R: OnceLock<Mutex<Registry>> = OnceLock::new();
    R.get_or_init(|| Mutex::new(Registry::default()))
}

/// Register one nominal type descriptor (`CK_CLASS | CK_STRUCT | CK_ENUM`).
pub fn register_type_descriptor(d: u64) {
    if d == 0 {
        return;
    }
    let mut g = registry().lock().unwrap();
    insert_type(&mut g, d);
}

fn insert_type(g: &mut Registry, d: u64) {
    if d == 0 {
        return;
    }
    g.types.push(d);
    let tname = desc::name(d);
    let m = desc::module_of(d);
    let mname = if m != 0 { desc::name(m) } else { String::new() };
    if !tname.is_empty() {
        g.types_by_mod_name.entry((mname.clone(), tname.clone())).or_default().push(d);
    }
    // Build a simple parent-chain qualified name without calling the demangler
    // (avoiding lock recursion during image loading).
    let mut parts = Vec::new();
    let mut c = d;
    let mut guard = 0;
    while c != 0 && guard < 32 {
        match desc::kind(c) {
            desc::CK_MODULE | desc::CK_CLASS | desc::CK_STRUCT | desc::CK_ENUM | desc::CK_PROTOCOL => {
                let n = desc::name(c);
                if !n.is_empty() {
                    parts.push(n);
                }
            }
            _ => {}
        }
        c = desc::parent(c);
        guard += 1;
    }
    parts.reverse();
    if !parts.is_empty() {
        g.types_by_qname.entry(parts.join(".")).or_default().push(d);
    }
}

/// Register one protocol descriptor (`CK_PROTOCOL`).
pub fn register_protocol_descriptor(p: u64) {
    if p == 0 {
        return;
    }
    let mut g = registry().lock().unwrap();
    insert_protocol(&mut g, p);
}

fn insert_protocol(g: &mut Registry, p: u64) {
    if p == 0 {
        return;
    }
    g.protocols.push(p);
    let pname = desc::name(p);
    let m = desc::module_of(p);
    let mname = if m != 0 { desc::name(m) } else { String::new() };
    if !pname.is_empty() {
        g.protocols_by_mod_name.entry((mname, pname)).or_insert(p);
    }
}

/// Register one protocol conformance descriptor.
pub fn register_conformance_descriptor(cd: u64) {
    if cd == 0 {
        return;
    }
    let mut g = registry().lock().unwrap();
    insert_conformance(&mut g, cd);
}

fn insert_conformance(g: &mut Registry, cd: u64) {
    if cd == 0 {
        return;
    }
    let proto = super::abi::rel_indirectable(cd);
    g.all_conformances.push(cd);
    if proto != 0 {
        g.conformances_by_proto.entry(proto).or_default().push(cd);
    }
}

/// Scan a Mach-O section of 32-bit relative pointers (each 4 bytes).
fn scan_rel32_list(addr: u64, size: u64, mut f: impl FnMut(u64)) {
    if addr == 0 || size < 4 {
        return;
    }
    let n = (size / 4).min(500_000);
    for i in 0..n {
        let slot = addr + i * 4;
        let target = rel(slot);
        if target != 0 {
            f(target);
        }
    }
}

/// Register all `__swift5_*` sections of one loaded Mach-O image.
/// Called by the loader right after fixups (before initializers run).
pub fn map_image(path: &str, sects: &[Section]) {
    let mut g = registry().lock().unwrap();
    if !g.images.insert(path.to_string()) {
        return;
    }
    let mut n_types = 0usize;
    let mut n_protos = 0usize;
    let mut n_conf = 0usize;
    for s in sects {
        match s.sect.as_str() {
            "__swift5_types" | "__swift5_types2" => {
                scan_rel32_list(s.addr, s.size, |d| {
                    insert_type(&mut g, d);
                    n_types += 1;
                });
            }
            "__swift5_protos" => {
                scan_rel32_list(s.addr, s.size, |p| {
                    insert_protocol(&mut g, p);
                    n_protos += 1;
                });
            }
            "__swift5_proto" => {
                scan_rel32_list(s.addr, s.size, |cd| {
                    insert_conformance(&mut g, cd);
                    n_conf += 1;
                });
            }
            "__swift5_fieldmd" => {
                // Variable-length FieldDescriptor stream
                let mut cur = s.addr;
                let end = s.addr + s.size;
                while cur + 16 <= end {
                    let rsize = super::abi::rd16(cur + 10) as u64;
                    let count = rd32(cur + 12) as u64;
                    g.field_descriptors.push(cur);
                    let step = 16 + count * rsize.max(12);
                    if step == 0 || cur + step > end {
                        break;
                    }
                    cur += step;
                }
            }
            "__swift5_assocty" => {
                // AssociatedTypeDescriptor: ConformingTypeName(4), ProtocolTypeName(4),
                // NumAssociatedTypes(4), AssociatedTypeRecordSize(4), records...
                let mut cur = s.addr;
                let end = s.addr + s.size;
                while cur + 16 <= end {
                    let count = rd32(cur + 8) as u64;
                    let rsize = rd32(cur + 12) as u64;
                    g.assoc_type_descriptors.push(cur);
                    let step = 16 + count * rsize.max(8);
                    if step == 0 || cur + step > end {
                        break;
                    }
                    cur += step;
                }
            }
            "__swift5_mpenum" => {
                // MultiPayloadEnumDescriptor: TypeName(4), ContentsSizeFlags(4), PayloadSizeMask...
                let mut cur = s.addr;
                let end = s.addr + s.size;
                while cur + 8 <= end {
                    let size_flags = rd32(cur + 4) as u64;
                    let size_words = size_flags & 0xffff;
                    g.mpenum_descriptors.push(cur);
                    let step = 4 + size_words * 4;
                    if step < 8 || cur + step > end {
                        break;
                    }
                    cur += step;
                }
            }
            _ => {}
        }
    }
    if std::env::var_os("OBUNTU_MAC_DEBUG").is_some() && (n_types + n_protos + n_conf > 0) {
        eprintln!("obuntu-mac: swift image {path}: {n_types} types, {n_protos} protocols, {n_conf} conformances");
    }
}

/// Find nominal type descriptors matching `(module, name)`.
pub fn find_types(module: &str, name: &str) -> Vec<u64> {
    let g = registry().lock().unwrap();
    if let Some(v) = g.types_by_mod_name.get(&(module.to_string(), name.to_string())) {
        return v.clone();
    }
    if module.is_empty() {
        let mut out = Vec::new();
        for ((_, n), v) in &g.types_by_mod_name {
            if n == name {
                out.extend_from_slice(v);
            }
        }
        return out;
    }
    Vec::new()
}

/// Find a protocol descriptor matching `(module, name)`.
pub fn find_protocol(module: &str, name: &str) -> Option<u64> {
    let g = registry().lock().unwrap();
    if let Some(&p) = g.protocols_by_mod_name.get(&(module.to_string(), name.to_string())) {
        return Some(p);
    }
    if module.is_empty() {
        for ((_, n), &p) in &g.protocols_by_mod_name {
            if n == name {
                return Some(p);
            }
        }
    }
    None
}

/// Snapshot all conformance descriptors targeting `proto` (plus all conformances
/// whose protocol pointer might have resolved after registration).
pub fn conformances_for_protocol(proto: u64) -> Vec<u64> {
    let g = registry().lock().unwrap();
    let mut out = g.conformances_by_proto.get(&proto).cloned().unwrap_or_default();
    if out.is_empty() {
        // Fallback scan by protocol name in case two protocol descriptors exist
        // (e.g. a runtime-synthesized stdlib descriptor vs an image's copy).
        let target_name = desc::name(proto);
        let target_mod = desc::module_of(proto);
        let target_mname = if target_mod != 0 { desc::name(target_mod) } else { String::new() };
        if !target_name.is_empty() {
            for (&p, list) in &g.conformances_by_proto {
                if p != proto && desc::name(p) == target_name {
                    let pm = desc::module_of(p);
                    let pmn = if pm != 0 { desc::name(pm) } else { String::new() };
                    if pmn == target_mname || target_mname.is_empty() || pmn.is_empty() {
                        out.extend_from_slice(list);
                    }
                }
            }
        }
    }
    out
}
