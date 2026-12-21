//! Protocol conformance lookup, witness table instantiation, resilient witness
//! table construction, associated type witnesses, and associated conformance
//! witnesses (Swift 5 Darwin ABI).
//!
//! `ProtocolConformanceDescriptor` layout:
//!   +0  Protocol: RelativeIndirectablePointer<ProtocolDescriptor>
//!   +4  TypeRef: RelativeDirectPointer / RelativeIndirectablePointer (kind in flags bits 3..5)
//!   +8  WitnessTablePattern: RelativeDirectPointer<GenericWitnessTable>
//!   +12 Flags: u32
//!       bits 0..2  unused / reserved
//!       bits 3..5  TypeReferenceKind (0=DirectTypeDesc, 1=IndirectTypeDesc,
//!                  2=DirectObjCClassName, 3=IndirectObjCClass)
//!       bit 6      IsRetroactive
//!       bit 7      IsSynthesizedNonUnique
//!       bits 8..15 NumConditionalRequirements
//!       bit 16     HasResilientWitnesses
//!       bit 17     HasGenericWitnessTable
//!   Trailing objects (in order):
//!     - RetroactiveContext (4 bytes rel_indirectable) if IsRetroactive
//!     - ConditionalRequirements (12 bytes each * NumConditionalRequirements)
//!     - ResilientWitnessesHeader (u32 count + count * { Req: rel_indirectable(4), Impl: rel(4) }) if HasResilientWitnesses
//!     - GenericWitnessTable (u16 witnessTableSizeInWords, u16 witnessTablePrivateSizeInWordsAndRequiresInstantiation,
//!       Instantiator: rel(4), PrivateData: rel(4)) if HasGenericWitnessTable

#![allow(non_snake_case, dead_code)]

use super::abi::{self, rd16, rd32, rd64, rd8, rel, rel_indirectable, wr64};
use super::{desc, generic, metadata, sections};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

pub const TRK_DIRECT_TYPE_DESC: u32 = 0;
pub const TRK_INDIRECT_TYPE_DESC: u32 = 1;
pub const TRK_DIRECT_OBJC_CLASS_NAME: u32 = 2;
pub const TRK_INDIRECT_OBJC_CLASS: u32 = 3;

pub fn conf_protocol(cd: u64) -> u64 {
    rel_indirectable(cd)
}
pub fn conf_flags(cd: u64) -> u32 {
    rd32(cd + 12)
}
pub fn conf_type_ref_kind(cd: u64) -> u32 {
    (conf_flags(cd) >> 3) & 7
}
pub fn conf_is_retroactive(cd: u64) -> bool {
    conf_flags(cd) & (1 << 6) != 0
}
pub fn conf_num_cond_reqs(cd: u64) -> u32 {
    (conf_flags(cd) >> 8) & 0xff
}
pub fn conf_has_resilient_witnesses(cd: u64) -> bool {
    conf_flags(cd) & (1 << 16) != 0
}
pub fn conf_has_generic_wt(cd: u64) -> bool {
    conf_flags(cd) & (1 << 17) != 0
}
pub fn conf_pattern(cd: u64) -> u64 {
    rel(cd + 8)
}

/// Resolve the type descriptor or ObjC class referenced by a conformance descriptor.
pub fn conf_type_ref(cd: u64) -> (u32, u64) {
    let k = conf_type_ref_kind(cd);
    let target = match k {
        TRK_DIRECT_TYPE_DESC => rel(cd + 4),
        TRK_INDIRECT_TYPE_DESC => {
            let p = rel(cd + 4);
            if p != 0 { rd64(p) } else { 0 }
        }
        TRK_DIRECT_OBJC_CLASS_NAME => rel(cd + 4),
        TRK_INDIRECT_OBJC_CLASS => {
            let p = rel(cd + 4);
            if p != 0 { rd64(p) } else { 0 }
        }
        _ => 0,
    };
    (k, target)
}

#[derive(Clone, Debug)]
struct ConformanceTrailing {
    cond_reqs: Vec<desc::Requirement>,
    resilient: Vec<(u64, u64)>, // (requirement_desc, impl)
    generic_wt: Option<(u16, u16, u64, u64)>, // (size_words, priv_words_and_flag, instantiator, priv_data)
}

fn parse_trailing(cd: u64) -> ConformanceTrailing {
    let mut p = cd + 16;
    if conf_is_retroactive(cd) {
        p += 4;
    }
    let ncond = conf_num_cond_reqs(cd);
    let mut cond_reqs = Vec::with_capacity(ncond as usize);
    for _ in 0..ncond {
        cond_reqs.push(desc::read_requirement(p));
        p += 12;
    }
    let mut resilient = Vec::new();
    if conf_has_resilient_witnesses(cd) {
        let count = rd32(p);
        p += 4;
        for _ in 0..count {
            let req = rel_indirectable(p);
            let imp = rel(p + 4);
            resilient.push((req, imp));
            p += 8;
        }
    }
    let generic_wt = if conf_has_generic_wt(cd) {
        let size_words = rd16(p);
        let priv_flags = rd16(p + 2);
        let instantiator = rel(p + 4);
        let priv_data = rel(p + 8);
        Some((size_words, priv_flags, instantiator, priv_data))
    } else {
        None
    };
    ConformanceTrailing { cond_reqs, resilient, generic_wt }
}

// ---------------------------------------------------------------- protocol helpers (used by metadata.rs)

pub fn protocol_is_objc(p: u64) -> bool {
    if p == 0 {
        return false;
    }
    if p & 1 != 0 {
        return true;
    }
    // Swift ProtocolDescriptor has kind == CK_PROTOCOL (3).
    desc::kind(p) != desc::CK_PROTOCOL
}

pub fn protocol_is_class_bound(p: u64) -> bool {
    if p == 0 {
        return false;
    }
    if protocol_is_objc(p) {
        return true;
    }
    desc::protocol_is_class_bound(p)
}

pub fn is_error_protocol(p: u64) -> bool {
    if p == 0 || protocol_is_objc(p) {
        return false;
    }
    desc::protocol_special(p) == 1 || (desc::name(p) == "Error" && desc::name(desc::module_of(p)) == "Swift")
}

// ---------------------------------------------------------------- witness table cache & instantiation

fn wt_cache() -> &'static Mutex<HashMap<(u64, u64), u64>> {
    static C: OnceLock<Mutex<HashMap<(u64, u64), u64>>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Direct runtime conformance map `(type_metadata, protocol_desc) -> witness_table`
/// for built-in stdlib / overlay / framework conformances.
fn direct_conformances() -> &'static Mutex<HashMap<(u64, u64), u64>> {
    static D: OnceLock<Mutex<HashMap<(u64, u64), u64>>> = OnceLock::new();
    D.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Generic runtime conformance factories `(type_desc, protocol_desc) -> fn(ty_md) -> wt`.
fn generic_factories() -> &'static Mutex<HashMap<(u64, u64), fn(u64) -> u64>> {
    static F: OnceLock<Mutex<HashMap<(u64, u64), fn(u64) -> u64>>> = OnceLock::new();
    F.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn register_direct_conformance(ty: u64, proto: u64, wt: u64) {
    if ty != 0 && proto != 0 && wt != 0 {
        direct_conformances().lock().unwrap().insert((ty, proto), wt);
    }
}

pub fn register_generic_conformance_factory(type_desc: u64, proto: u64, f: fn(u64) -> u64) {
    if type_desc != 0 && proto != 0 {
        generic_factories().lock().unwrap().insert((type_desc, proto), f);
    }
}

/// `swift_getWitnessTable(conformance, type, instantiationArgs) -> witnessTable`
pub extern "C" fn swift_getWitnessTable(cd: u64, ty: u64, inst_args: u64) -> u64 {
    if cd == 0 {
        return 0;
    }
    let key = (cd, ty);
    if let Some(&cached) = wt_cache().lock().unwrap().get(&key) {
        return cached;
    }
    let trailing = parse_trailing(cd);
    let pattern = conf_pattern(cd);
    let proto = conf_protocol(cd);

    // Non-generic, non-resilient conformance: the pattern IS the static witness table.
    if !conf_has_resilient_witnesses(cd) && !conf_has_generic_wt(cd) {
        if pattern != 0 {
            wt_cache().lock().unwrap().insert(key, pattern);
        }
        return pattern;
    }

    let (pattern_words, mut priv_words, instantiator) = match trailing.generic_wt {
        Some((sz, pf, inst, _)) => (sz as usize, (pf >> 1) as usize, inst),
        None => {
            let nreq = if proto != 0 && desc::kind(proto) == desc::CK_PROTOCOL {
                desc::protocol_num_requirements(proto) as usize
            } else {
                0
            };
            (1 + nreq, 0, 0)
        }
    };
    let num_cond_key_args = trailing
        .cond_reqs
        .iter()
        .filter(|r| r.kind() == desc::RK_PROTOCOL && r.has_key_argument())
        .count();
    priv_words = priv_words.max(num_cond_key_args);
    let nreq = if proto != 0 && desc::kind(proto) == desc::CK_PROTOCOL {
        desc::protocol_num_requirements(proto) as usize
    } else {
        0
    };
    let wt_size_words = pattern_words.max(1 + nreq);

    // Witness table layout: [private data (-priv_words .. 0)] [descriptor @ 0] [requirements @ 1..wt_size_words]
    let total_words = priv_words + wt_size_words;
    let alloc = abi::alloc_permanent(total_words * 8, 16);
    let wt = alloc + (priv_words * 8) as u64;

    // Copy pattern words (starting at word 0 = conformance descriptor), clamped to pattern's actual size.
    if pattern != 0 && pattern_words > 0 {
        let copy_words = pattern_words.min(wt_size_words);
        unsafe { std::ptr::copy_nonoverlapping(pattern as *const u8, wt as *mut u8, copy_words * 8) };
    }
    wr64(wt, cd);

    // Populate conditional conformance witness tables in negative private slots:
    // Swift 5 Darwin ABI stores instantiationArgs[i] at wt[-1 - i].
    if num_cond_key_args > 0 {
        if inst_args != 0 {
            for i in 0..num_cond_key_args {
                wr64(wt - 8 * (1 + i as u64), rd64(inst_args + 8 * i as u64));
            }
        } else if ty != 0 {
            let td = generic::descriptor_of(ty);
            let ga = if td != 0 { generic::generic_args_ptr(ty) } else { 0 };
            let mut idx = 0u64;
            for req in &trailing.cond_reqs {
                if req.kind() == desc::RK_PROTOCOL && req.has_key_argument() {
                    let subject = super::demangle::resolve_mangled_type(req.param, 0, td, ga);
                    let (req_proto, is_objc) = req.protocol();
                    let cwt = if subject != 0 && !is_objc {
                        swift_conformsToProtocol2(subject, req_proto)
                    } else {
                        0
                    };
                    wr64(wt - 8 * (1 + idx), cwt);
                    idx += 1;
                }
            }
        }
    }

    // Fill protocol requirements from default implementations, then override with resilient witnesses.
    if proto != 0 && desc::kind(proto) == desc::CK_PROTOCOL {
        let reqs_start = desc::protocol_requirements_start(proto);
        for i in 0..nreq as u64 {
            let req = reqs_start + 8 * i;
            let slot = wt + 8 * (1 + i);
            if rd64(slot) == 0 {
                let mut def = desc::requirement_default_impl(req);
                if def == 0 {
                    def = super::protocols::default_witness(req);
                }
                if def != 0 {
                    wr64(slot, def);
                }
            }
            for &(r_req, r_imp) in &trailing.resilient {
                if r_req == req && r_imp != 0 {
                    wr64(slot, r_imp);
                    break;
                }
            }
        }
    }

    // Cache before calling instantiator (recursive conformances).
    wt_cache().lock().unwrap().insert(key, wt);

    if instantiator != 0 {
        let f: extern "C" fn(u64, u64, u64) =
            unsafe { std::mem::transmute(crate::rosetta::bridge::ensure_host_callable(instantiator)) };
        f(wt, ty, inst_args);
    }
    wt
}

/// Check whether conformance descriptor `cd` matches concrete type metadata `ty`,
/// and if so verify conditional requirements and return the instantiated witness table.
fn try_match_conformance(cd: u64, ty: u64) -> Option<u64> {
    let (trk, target) = conf_type_ref(cd);
    if target == 0 {
        return None;
    }
    let matched = match trk {
        TRK_DIRECT_TYPE_DESC | TRK_INDIRECT_TYPE_DESC => {
            let td = generic::descriptor_of(ty);
            if td != 0 && (td == target || (!desc::name(td).is_empty() && desc::qualified_name(td) == desc::qualified_name(target))) {
                true
            } else if metadata::is_class_kind(ty) {
                // Class inheritance: check superclasses!
                let mut cur = rd64(ty + 8);
                let mut hit = false;
                for _ in 0..64 {
                    if cur == 0 {
                        break;
                    }
                    let ctd = metadata::class_description(cur);
                    if ctd == target {
                        hit = true;
                        break;
                    }
                    cur = rd64(cur + 8);
                }
                hit
            } else {
                false
            }
        }
        TRK_DIRECT_OBJC_CLASS_NAME => {
            let cname = abi::cstr(target);
            let cls = metadata::class_object_of(ty);
            if cls != 0 {
                let want = crate::frameworks::objc::class_by_name(&cname);
                want != 0 && super::interop::is_subclass_of(cls, want)
            } else {
                false
            }
        }
        TRK_INDIRECT_OBJC_CLASS => {
            let cls = metadata::class_object_of(ty);
            cls != 0 && super::interop::is_subclass_of(cls, target)
        }
        _ => false,
    };
    if !matched {
        return None;
    }

    let trailing = parse_trailing(cd);
    let mut inst_args: Vec<u64> = Vec::new();
    if !trailing.cond_reqs.is_empty() {
        let td = generic::descriptor_of(ty);
        let ga = if td != 0 { generic::generic_args_ptr(ty) } else { 0 };
        for req in &trailing.cond_reqs {
            let subject = super::demangle::resolve_mangled_type(req.param, 0, td, ga);
            if std::env::var_os("OBUNTU_MAC_SWIFT_GUARD").is_some() && (subject == 0 || td == 0) {
                let p = conf_protocol(cd);
                eprintln!(
                    "  [conformance] conditional requirement of {} : {} (kind {}) td={td:#x} -> subject {subject:#x}",
                    generic::type_name(ty, true),
                    if p != 0 { desc::qualified_name(p) } else { "?".into() },
                    req.kind()
                );
            }
            if subject == 0 {
                return None;
            }
            match req.kind() {
                desc::RK_PROTOCOL => {
                    let (req_proto, is_objc) = req.protocol();
                    if is_objc {
                        let cls = metadata::class_object_of(subject);
                        if cls == 0 || !crate::frameworks::objc::class_conforms_to_protocol(cls, req_proto) {
                            return None;
                        }
                    } else {
                        let wt = swift_conformsToProtocol2(subject, req_proto);
                        if wt == 0 {
                            if std::env::var_os("OBUNTU_MAC_SWIFT_GUARD").is_some() {
                                let p = conf_protocol(cd);
                                eprintln!(
                                    "  [conformance] cond req FAILED: {} : {} needs {} : {}",
                                    generic::type_name(ty, true),
                                    if p != 0 { desc::qualified_name(p) } else { "?".into() },
                                    generic::type_name(subject, true),
                                    if req_proto != 0 { desc::qualified_name(req_proto) } else { "?".into() },
                                );
                            }
                            return None;
                        }
                        if req.has_key_argument() {
                            inst_args.push(wt);
                        }
                    }
                }
                desc::RK_SAME_TYPE => {
                    let other = super::demangle::resolve_mangled_type(req.content, 0, td, ga);
                    if other == 0 || subject != other {
                        return None;
                    }
                }
                desc::RK_BASE_CLASS => {
                    let base = super::demangle::resolve_mangled_type(req.content, 0, td, ga);
                    let sc = metadata::class_object_of(subject);
                    let bc = metadata::class_object_of(base);
                    if sc == 0 || bc == 0 || !super::interop::is_subclass_of(sc, bc) {
                        return None;
                    }
                }
                _ => {}
            }
        }
    }
    let inst_ptr = if inst_args.is_empty() { 0 } else { inst_args.as_ptr() as u64 };
    let wt = swift_getWitnessTable(cd, ty, inst_ptr);
    if wt != 0 { Some(wt) } else { None }
}

/// `swift_conformsToProtocol2(type, protocol) -> witnessTable`
pub extern "C" fn swift_conformsToProtocol2(ty: u64, proto: u64) -> u64 {
    if ty == 0 || proto == 0 {
        return 0;
    }
    // Ensure built-in direct conformances & generic conformance factories are registered before lookup.
    super::stdlib::register_builtin_conformances();
    if let Some(&wt) = direct_conformances().lock().unwrap().get(&(ty, proto)) {
        return wt;
    }
    // Check generic conformance factories registered for built-in generic types (Array, Dictionary, Optional, etc.).
    let td = generic::descriptor_of(ty);
    if td != 0 {
        let factory = generic_factories().lock().unwrap().get(&(td, proto)).copied();
        if let Some(f) = factory {
            let wt = f(ty);
            if wt != 0 {
                direct_conformances().lock().unwrap().insert((ty, proto), wt);
                return wt;
            }
        }
    }
    // Search all Mach-O + runtime conformance descriptors targeting `proto`.
    for cd in sections::conformances_for_protocol(proto) {
        if let Some(wt) = try_match_conformance(cd, ty) {
            direct_conformances().lock().unwrap().insert((ty, proto), wt);
            return wt;
        }
    }
    0
}

pub extern "C" fn swift_conformsToProtocol(ty: u64, proto: u64) -> u64 {
    swift_conformsToProtocol2(ty, proto)
}

// ---------------------------------------------------------------- associated types & conformances

/// `swift_getAssociatedTypeWitness(request, wtable, conformingType, reqBase, assocType)`
/// Witness table slot stores either:
/// - low bit 0: direct metadata pointer
/// - low bit 1: relative-mangled-name / metadata access function (bit 0 set -> ptr & !1 is mangled type name or accessor)
pub extern "C" fn swift_getAssociatedTypeWitness(
    request: u64,
    wtable: u64,
    conforming_type: u64,
    req_base: u64,
    assoc_type: u64,
) -> metadata::MetadataResponse {
    let r = associated_type_witness(request, wtable, conforming_type, req_base, assoc_type);
    if r.value == 0 && std::env::var_os("OBUNTU_MAC_SWIFT_GUARD").is_some() {
        let tn = if conforming_type != 0 { generic::type_name(conforming_type, true) } else { "0".into() };
        let slot = if wtable != 0 && assoc_type >= req_base { rd64(wtable + (assoc_type - req_base)) } else { 0 };
        let cd = if wtable != 0 { rd64(wtable) } else { 0 };
        eprintln!(
            "  [assocTypeWitness] null: type={tn} wtable={wtable:#x} cd={cd:#x} index={} slot={slot:#x} lr={}",
            (assoc_type.wrapping_sub(req_base)) / 8,
            crate::loader::describe_mac_only(crate::rosetta::current_guest_lr())
        );
    }
    r
}

fn resolve_builtin_assoc_type(conforming_type: u64, req_base: u64, assoc_type: u64) -> u64 {
    if conforming_type == 0 || req_base == 0 || assoc_type < req_base {
        return 0;
    }
    let index = (assoc_type - req_base) / 8;
    // Synthesized protocol requirement slot metadata (e.g. Combine Publisher operators).
    if let Some((proto_stem, assoc_name)) = super::meta_synth::req_slot_info(assoc_type) {
        if proto_stem.contains("7Combine9Publisher") || proto_stem.contains("7Combine7Subject") {
            let md = super::combine::resolve_publisher_assoc(conforming_type, &assoc_name);
            if md != 0 {
                return md;
            }
        }
        if proto_stem.contains("Sci") || proto_stem.contains("AsyncSequence") {
            if assoc_name == "Element" {
                let md = super::concurrency::resolve_async_seq_element(conforming_type);
                if md != 0 { return md; }
            } else if assoc_name == "AsyncIterator" {
                let md = super::concurrency::resolve_async_seq_iterator(conforming_type);
                if md != 0 { return md; }
            }
        }
    }
    // Real _Concurrency AsyncSequence / AsyncIteratorProtocol requirements.
    let sci_base = desc::protocol_requirements_base(super::concurrency::proto_async_sequence());
    let sciter_base = desc::protocol_requirements_base(super::concurrency::proto_async_iterator());
    if req_base == sci_base || req_base == sciter_base {
        if index == 1 {
            return super::concurrency::resolve_async_seq_element(conforming_type);
        } else if req_base == sci_base && index == 2 {
            return super::concurrency::resolve_async_seq_iterator(conforming_type);
        }
    }
    // Real Combine Publisher / Subject requirements.
    let pub_base = desc::protocol_requirements_base(super::combine::proto_publisher());
    let subj_base = desc::protocol_requirements_base(super::combine::proto_subject());
    if req_base == pub_base || req_base == subj_base {
        let assoc = if index == 1 { "Output" } else if index == 2 { "Failure" } else { "" };
        if !assoc.is_empty() {
            return super::combine::resolve_publisher_assoc(conforming_type, assoc);
        }
    }
    0
}

fn associated_type_witness(
    request: u64,
    wtable: u64,
    conforming_type: u64,
    req_base: u64,
    assoc_type: u64,
) -> metadata::MetadataResponse {
    if req_base == 0 || assoc_type < req_base {
        return metadata::MetadataResponse { value: 0, state: metadata::STATE_COMPLETE };
    }
    if wtable == 0 {
        let md = resolve_builtin_assoc_type(conforming_type, req_base, assoc_type);
        return metadata::MetadataResponse { value: md, state: metadata::STATE_COMPLETE };
    }
    // `req_base` is one descriptor before the first requirement, as word 0 of a table is its header
    let slot_addr = wtable + (assoc_type - req_base);
    let raw = abi::atomic64(slot_addr).load(std::sync::atomic::Ordering::Acquire);
    if raw == 0 {
        let md = resolve_builtin_assoc_type(conforming_type, req_base, assoc_type);
        return metadata::MetadataResponse { value: md, state: metadata::STATE_COMPLETE };
    }
    if raw & 1 == 0 {
        // Already a concrete metadata pointer!
        return metadata::MetadataResponse { value: raw, state: metadata::STATE_COMPLETE };
    }
    // Bit 0 set: mangled type name (2-byte aligned in `__swift5_typeref`, so bit 1 is an address bit!).
    let ptr = raw & !1;
    let td = generic::descriptor_of(conforming_type);
    let ga = if td != 0 { generic::generic_args_ptr(conforming_type) } else { 0 };
    let md = super::demangle::resolve_mangled_type(ptr, 0, td, ga);
    if md != 0 {
        abi::atomic64(slot_addr).store(md, std::sync::atomic::Ordering::Release);
    }
    metadata::MetadataResponse { value: md, state: metadata::STATE_COMPLETE }
}

/// `swift_getAssociatedConformanceWitness(wtable, conformingType, assocType, reqBase, assocConformance)`
pub extern "C" fn swift_getAssociatedConformanceWitness(
    wtable: u64,
    conforming_type: u64,
    assoc_type: u64,
    req_base: u64,
    assoc_conf: u64,
) -> u64 {
    if wtable == 0 || req_base == 0 || assoc_conf < req_base {
        return 0;
    }
    let slot_addr = wtable + (assoc_conf - req_base);
    let raw = abi::atomic64(slot_addr).load(std::sync::atomic::Ordering::Acquire);
    if raw == 0 {
        if assoc_type != 0 {
            if let Some((proto_stem, _)) = super::meta_synth::req_slot_info(assoc_conf) {
                if proto_stem.contains("7Combine9Publisher") || proto_stem.contains("7Combine7Subject") {
                    let wt = swift_conformsToProtocol(assoc_type, super::stdlib::proto_error());
                    if wt != 0 {
                        return wt;
                    }
                    return super::stdlib::never_error_wt();
                }
            }
        }
        return 0;
    }
    if raw & 1 == 0 {
        // Direct witness table or accessor function (bit 0 clear in resilient tables is a function pointer
        // `extern "C" fn(assocType, conformingType, wtable) -> wt` when it points into executable text,
        // or a witness table when it points into data!).
        if crate::rosetta::is_guest_code(raw) || crate::loader::segment_prot(raw).map(|p| p & 4 != 0).unwrap_or(false) {
            let f: extern "C" fn(u64, u64, u64) -> u64 =
                unsafe { std::mem::transmute(crate::rosetta::bridge::ensure_host_callable(raw)) };
            return f(assoc_type, conforming_type, wtable);
        }
        return raw;
    }
    // Low bit set: a symbolic reference `FF 07 <rel32>` (in context, "associated conformance
    // access function"), whose function makes the table; the result replaces the slot.
    let mut name = raw & !1;
    if rd8(name) == 0xff {
        name += 1;
    }
    if rd8(name) != 7 {
        abi::fatal(&format!("unknown associated conformance reference kind {:#x}", rd8(name)));
    }
    let func = rel(name + 1);
    let f: extern "C" fn(u64, u64, u64) -> u64 =
        unsafe { std::mem::transmute(crate::rosetta::bridge::ensure_host_callable(func)) };
    let wt = f(assoc_type, conforming_type, wtable);
    if wt != 0 {
        abi::atomic64(slot_addr).store(wt, std::sync::atomic::Ordering::Release);
    }
    wt
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::{arena, stdlib};

    extern "C" fn dummy_resilient_encode_impl() {}

    #[test]
    fn conditional_conformance_populates_negative_private_witness_slot() {
        super::super::ensure();
        let proto = stdlib::proto_encodable();
        let req_desc = desc::protocol_requirements_start(proto);

        // Generic 2-param struct `TestTagged<Tag, RawValue>`
        let td = stdlib::make_generic_value_desc(
            "TestTaggedMod",
            "TestTagged",
            false,
            2,
            metadata::builtins().i64,
            0,
        );

        // Mangled param name for generic param (depth 0, index 1): `q_` + NUL
        let param_mangled = arena::cstr("q_");

        // Build ProtocolConformanceDescriptor with:
        //   flags: TRK_DIRECT_TYPE_DESC (0), NumConditionalRequirements = 1,
        //          HasResilientWitnesses (1<<16), HasGenericWitnessTable (1<<17)
        //   trailing:
        //     +16: ConditionalRequirement (12 bytes): flags=RK_PROTOCOL|0x80(hasKeyArg), param=rel("q_"), proto=rel(proto)
        //     +28: ResilientWitnesses: count=1 (4), { req=rel(req_desc), impl=rel(dummy_impl) } (8)
        //     +40: GenericWitnessTable: sz=0 (2), priv_flags=(1<<1)|1=3 (2), inst=0 (4), pdata=0 (4)
        let cd = arena::alloc(64, 8);
        arena::set_rel(cd, proto);
        arena::set_rel(cd + 4, td);
        arena::set_rel(cd + 8, 0);
        abi::wr32(cd + 12, (1u32 << 8) | (1u32 << 16) | (1u32 << 17));
        // Conditional requirement: RawValue (q_) : Swift.Encodable (key arg)
        abi::wr32(cd + 16, desc::RK_PROTOCOL | 0x80);
        arena::set_rel(cd + 20, param_mangled);
        arena::set_rel(cd + 24, proto);
        // Resilient witnesses (1 entry)
        abi::wr32(cd + 28, 1);
        arena::set_rel(cd + 32, req_desc);
        let imp_addr = dummy_resilient_encode_impl as *const () as u64;
        // Put imp_addr via trampoline/direct if within rel32, or test private slot with imp=0
        let off = (imp_addr as i64) - ((cd + 36) as i64);
        if off >= i32::MIN as i64 && off <= i32::MAX as i64 {
            arena::set_rel(cd + 36, imp_addr);
        }
        // GenericWitnessTable: sz=0, priv=1, reqInst=1, instantiator=0
        abi::wr16(cd + 40, 0);
        abi::wr16(cd + 42, (1 << 1) | 1);
        abi::wr32(cd + 44, 0);
        abi::wr32(cd + 48, 0);

        sections::register_conformance_descriptor(cd);

        // Instantiate `TestTagged<Int, String>` -> satisfies `RawValue: Encodable`
        let args_ok = [stdlib::md_int(), stdlib::md_string()];
        let ty_ok = generic::swift_getGenericMetadata(0, args_ok.as_ptr() as u64, td).value;
        let wt = swift_conformsToProtocol2(ty_ok, proto);
        assert_ne!(wt, 0);
        assert_eq!(rd64(wt), cd);
        // Critical Darwin ABI invariant: conditional witness table is at wt[-1] (wt - 8)
        let str_enc_wt = swift_conformsToProtocol2(stdlib::md_string(), proto);
        assert_ne!(str_enc_wt, 0);
        assert_eq!(rd64(wt - 8), str_enc_wt);

        // Instantiate `TestTagged<Int, ObjectIdentifier>` -> fails `RawValue: Encodable`
        let args_fail = [stdlib::md_int(), stdlib::md_object_identifier()];
        let ty_fail = generic::swift_getGenericMetadata(0, args_fail.as_ptr() as u64, td).value;
        assert_eq!(swift_conformsToProtocol2(ty_fail, proto), 0);
    }
}
