//! Decoding: the runtime's decoder for JSON and property lists, the containers apps read
//! through, and how standard types decode themselves.
//!
//! `KeyedDecodingContainer<K>` is a reference to a [`Keyed`]: one of the runtime's own places
//! in a document, or a container type of the app's, asked through its witness table.

use super::errors::{self, TYPE_MISMATCH, VALUE_NOT_FOUND};
use super::path::{Item, Path};
use super::protocols::{self, *};
use super::value::Value;
use crate::metadata::{self, MetadataResponse, KIND_OPTIONAL};
use crate::rt::*;
use crate::stdlib::{self, stdlib_types, SwiftString};
use crate::swiftcc::{SwiftFrame, SwiftReturn};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};

/// A Swift error object, thrown.
type Thrown = u64;

#[derive(Clone, Copy, PartialEq, Default)]
pub enum Dates {
    #[default]
    Deferred,
    Seconds,
    Milliseconds,
    Iso8601,
    /// With an `NSDateFormatter`.
    Formatted(u64),
    /// A closure: its function and context.
    Custom(u64, u64),
}

#[derive(Clone, Copy, PartialEq, Default)]
pub enum Keys {
    #[default]
    AsWritten,
    SnakeCase,
}

#[derive(Clone, Default)]
pub struct Settings {
    pub dates: Dates,
    pub keys: Keys,
    /// `[CodingUserInfoKey: Any]` storage, kept by the coder.
    pub user_info: u64,
    pub is_plist: bool,
}

/// A place in a document.
#[derive(Clone)]
struct Node {
    document: Arc<(Value, Settings)>,
    /// Points into `document`.
    at: *const Value,
    path: Path,
}
unsafe impl Send for Node {}
unsafe impl Sync for Node {}

impl Node {
    fn value(&self) -> &Value {
        unsafe { &*self.at }
    }
    fn settings(&self) -> &Settings {
        &self.document.1
    }
    fn child(&self, at: &Value, item: Item) -> Node {
        Node { document: self.document.clone(), at, path: self.path.then(item) }
    }
    fn mismatch(&self, ty: u64, wanted: &str) -> Thrown {
        let found = self.value();
        if *found == Value::Null {
            let what = format!("Cannot get value of type {wanted} -- found null value instead");
            return errors::about_type(VALUE_NOT_FOUND, ty, &self.path, &what);
        }
        errors::about_type(TYPE_MISMATCH, ty, &self.path, &format!("Expected to decode {wanted} but found {} instead.", found.kind()))
    }
    fn find(&self, key: &Item) -> Option<Node> {
        let Value::Object(o) = self.value() else { return None };
        let camel = self.settings().keys == Keys::SnakeCase;
        let v = o.iter().find(|(k, _)| if camel { from_snake_case(k) == key.text } else { *k == key.text });
        v.map(|(_, v)| self.child(v, key.clone()))
    }
}

/// `one_two` as `oneTwo`; underscores at either end stay.
pub fn from_snake_case(s: &str) -> String {
    let core = s.trim_matches('_');
    if core.is_empty() || !core.contains('_') {
        return s.to_owned();
    }
    let start = s.len() - s.trim_start_matches('_').len();
    let end = s.trim_end_matches('_').len();
    let mut words = core.split('_').filter(|w| !w.is_empty());
    let mut out = s[..start].to_owned();
    out.push_str(&words.next().unwrap_or_default().to_lowercase());
    for w in words {
        let mut c = w.chars();
        out.extend(c.next().into_iter().flat_map(char::to_uppercase));
        out.push_str(&c.as_str().to_lowercase());
    }
    out + &s[end..]
}

// --- Values in registers ---

#[derive(Clone, Copy)]
enum Scalar {
    Int(i64),
    Float(f64),
    String(SwiftString),
}

/// Reads `node` as primitive `n`.
fn read(node: &Node, n: usize) -> Result<Scalar, Thrown> {
    let ty = prim_type(n);
    match (PRIMS[n].1, node.value()) {
        (Prim::Bool, Value::Bool(b)) => Ok(Scalar::Int(*b as i64)),
        (Prim::Bool, _) => Err(node.mismatch(ty, "Bool")),
        (Prim::String, Value::String(s)) => Ok(Scalar::String(SwiftString::from_bytes(s.as_bytes()))),
        (Prim::String, _) => Err(node.mismatch(ty, "String")),
        (Prim::Double | Prim::Float, Value::Number(t)) => {
            let v: f64 = t.parse().unwrap_or(f64::INFINITY);
            let fits = v.is_finite() && (PRIMS[n].1 == Prim::Double || (v as f32).is_finite());
            if fits { Ok(Scalar::Float(v)) } else { Err(errors::corrupted(&node.path, &format!("Number {t} is not representable in Swift."))) }
        }
        (Prim::Int(size, signed), Value::Number(t)) => {
            let whole = t.parse::<i128>().ok().or_else(|| t.parse::<f64>().ok().filter(|v| v.fract() == 0.0 && v.abs() < 1e19).map(|v| v as i128));
            let bits = 8 * size as u32;
            let fits = |v: &i128| if signed { *v >= -(1i128 << (bits - 1)) && *v < 1i128 << (bits - 1) } else { *v >= 0 && *v < 1i128 << bits };
            whole.filter(fits).map(|v| Scalar::Int(v as i64)).ok_or_else(|| errors::corrupted(&node.path, &format!("Parsed JSON number <{t}> does not fit in {}.", type_name(ty))))
        }
        _ => Err(node.mismatch(ty, &type_name(ty))),
    }
}

fn give(f: &mut SwiftFrame, n: usize, v: Scalar) {
    match v {
        Scalar::Int(i) => f.ret1(i as u64),
        Scalar::Float(d) if PRIMS[n].1 == Prim::Float => f.fret[0] = (d as f32).to_bits() as u64,
        Scalar::Float(d) => f.ret_f64(&[d]),
        Scalar::String(s) => f.ret2(s.count_and_flags, s.object),
    }
}
/// The registers of an optional: an 8-byte value has its `nil` flag in a register of its own,
/// a smaller one just after its bytes. `Bool` and `String` have spare values for it.
fn give_optional(f: &mut SwiftFrame, n: usize, v: Option<Scalar>) {
    let size = match PRIMS[n].1 {
        Prim::Bool => return f.ret1(match v { Some(Scalar::Int(i)) => i as u64, _ => 2 }),
        Prim::String => return match v { Some(Scalar::String(s)) => f.ret2(s.count_and_flags, s.object), _ => f.ret2(0, 0) },
        Prim::Double => 8,
        Prim::Float => 4,
        Prim::Int(size, _) => size,
    };
    let bits = match v {
        Some(Scalar::Int(i)) => i as u64,
        Some(Scalar::Float(d)) if size == 4 => (d as f32).to_bits() as u64,
        Some(Scalar::Float(d)) => d.to_bits(),
        _ => 0,
    };
    if size == 8 {
        f.ret2(bits, v.is_none() as u64);
    } else {
        let mask = (1u64 << (8 * size)) - 1;
        f.ret1(bits & mask | (v.is_none() as u64) << (8 * size));
    }
}
fn store(n: usize, v: Scalar, out: u64) {
    match (v, PRIMS[n].1) {
        (Scalar::String(s), _) => {
            wr64(out, s.count_and_flags);
            wr64(out + 8, s.object);
        }
        (Scalar::Float(d), Prim::Float) => wr32(out, (d as f32).to_bits()),
        (Scalar::Float(d), _) => wr64(out, d.to_bits()),
        (Scalar::Int(i), Prim::Int(8, _)) => wr64(out, i as u64),
        (Scalar::Int(i), Prim::Int(4, _)) => wr32(out, i as u32),
        (Scalar::Int(i), Prim::Int(2, _)) => wr16(out, i as u16),
        (Scalar::Int(i), _) => wr8(out, i as u8),
    }
}
/// What a witness that returns primitive `n` left in the registers.
fn returned(n: usize, r: &SwiftReturn) -> Scalar {
    match PRIMS[n].1 {
        Prim::String => Scalar::String(SwiftString { count_and_flags: r.ints[0], object: r.ints[1] }),
        Prim::Double => Scalar::Float(r.fps[0]),
        Prim::Float => Scalar::Float(f32::from_bits(r.fps[0].to_bits() as u32) as f64),
        Prim::Bool => Scalar::Int((r.ints[0] & 1) as i64),
        Prim::Int(..) => Scalar::Int(r.ints[0] as i64),
    }
}
fn prim_index(ty: u64) -> Option<usize> {
    // `CGFloat` is written as the double it is.
    let ty = if is(ty, "12CoreGraphics7CGFloatV") { prim_type(2) } else { ty };
    (0..PRIMS.len()).find(|&n| prim_type(n) == ty)
}

// --- The runtime's decoder ---

/// The runtime's `Decoder`, and its unkeyed and single-value containers.
struct Host {
    node: Node,
    index: AtomicUsize,
}

fn host_class() -> &'static BoxClass<Host> {
    static C: OnceLock<BoxClass<Host>> = OnceLock::new();
    C.get_or_init(|| BoxClass::new("_DocumentDecoder"))
}

/// The type all three are values of, and its tables for `Decoder`, `UnkeyedDecodingContainer`
/// and `SingleValueDecodingContainer`.
fn host_type() -> &'static (u64, [u64; 3]) {
    static T: OnceLock<(u64, [u64; 3])> = OnceLock::new();
    T.get_or_init(|| {
        let md = reference_struct("_DocumentDecoder", "10Foundation16_DocumentDecoderV");
        let d = descriptor_of(md);
        let protos = [decoder(), unkeyed_decoding(), single_value_decoding()];
        let descs = protos.map(|p| p.current_descriptor());
        crate::conformance::define(d, descs[0], None, |_| slots(decoder()));
        crate::conformance::define(d, descs[1], None, |_| slots(unkeyed_decoding()));
        crate::conformance::define(d, descs[2], None, |_| slots(single_value_decoding()));
        (md, descs.map(|pd| conforms(md, pd)))
    })
}

fn slots(p: &Proto) -> Vec<(usize, u64)> {
    p.names().filter_map(|(name, slot)| host_witness(name).map(|w| (slot, w as u64))).collect()
}

fn host_witness(name: &str) -> Option<usize> {
    let at = |list: [usize; 14], of: fn(&str) -> String| PRIMS.iter().position(|(t, _)| of(t) == name).map(|n| list[n]);
    if let Some(e) = at(host_read_entries(), decode_name).or_else(|| at(host_read_if_present_entries(), decode_if_present_name)) {
        return Some(e);
    }
    Some(match name {
        CODING_PATH => crate::swift_entry_addr!(obuntu_codable_host_path),
        "8userInfoSDys010CodingUserC3KeyVypGvg" => crate::swift_entry_addr!(obuntu_codable_host_user_info),
        n if n.starts_with("9container7keyedBy") => crate::swift_entry_addr!(obuntu_codable_host_keyed),
        n if n.starts_with("16unkeyedContainer") => crate::swift_entry_addr!(obuntu_codable_host_unkeyed),
        n if n.starts_with("20singleValueContainer") => crate::swift_entry_addr!(obuntu_codable_host_single),
        "5countSiSgvg" => crate::swift_entry_addr!(obuntu_codable_host_count),
        "7isAtEndSbvg" => crate::swift_entry_addr!(obuntu_codable_host_at_end),
        "12currentIndexSivg" => crate::swift_entry_addr!(obuntu_codable_host_index),
        "9decodeNilSbyKF" => crate::swift_entry_addr!(obuntu_codable_host_next_nil),
        "9decodeNilSbyF" => crate::swift_entry_addr!(obuntu_codable_host_nil),
        DECODE_ANY => crate::swift_entry_addr!(obuntu_codable_host_any),
        DECODE_ANY_IF_PRESENT => crate::swift_entry_addr!(obuntu_codable_host_any_if_present),
        n if n.starts_with("06nestedC07keyedBy") => crate::swift_entry_addr!(obuntu_codable_host_nested_keyed),
        n if n.starts_with("06nestedaC0") => crate::swift_entry_addr!(obuntu_codable_host_nested_unkeyed),
        n if n.starts_with("12superDecoder") => crate::swift_entry_addr!(obuntu_codable_host_super),
        _ => return None,
    })
}

/// Which of [`host_type`]'s tables an existential gets.
const AS_DECODER: usize = 0;
const AS_UNKEYED: usize = 1;
const AS_SINGLE: usize = 2;

fn put_host(out: u64, node: Node, table: usize) {
    let (md, tables) = host_type();
    wr64(out, host_class().make(Host { node, index: AtomicUsize::new(0) }));
    wr64(out + 24, *md);
    wr64(out + 32, tables[table]);
}

fn host(f: &SwiftFrame) -> &'static Host {
    host_class().get(rd64(f.self_)).unwrap_or_else(|| fatal("a decoder lost its document"))
}

/// Whether the type is read by looking at the value itself, not by position in an array.
fn is_single(f: &SwiftFrame, table_at: usize) -> bool {
    f.arg(table_at) == host_type().1[AS_SINGLE]
}

/// The element an unkeyed container is at; `advance` moves past it once it has been read.
fn element(h: &Host, ty: u64) -> Result<Node, Thrown> {
    let i = h.index.load(Ordering::Relaxed);
    match h.node.value() {
        Value::Array(a) if i < a.len() => Ok(h.node.child(&a[i], Item::index(i))),
        _ => Err(errors::about_type(VALUE_NOT_FOUND, ty, &h.node.path.then(Item::index(i)), "Unkeyed container is at end.")),
    }
}
fn advance(h: &Host) {
    h.index.fetch_add(1, Ordering::Relaxed);
}

/// Finishes a throwing function: what it threw, or nothing.
fn finish(f: &mut SwiftFrame, r: Result<(), Thrown>) {
    f.error = r.err().unwrap_or(0);
}

extern "C" fn host_read<const N: usize>(f: &mut SwiftFrame) {
    let h = host(f);
    let single = is_single(f, 1);
    let r = if single { read(&h.node, N) } else { element(h, prim_type(N)).and_then(|e| read(&e, N)) };
    let r = r.map(|v| {
        if !single {
            advance(h);
        }
        give(f, N, v);
    });
    finish(f, r);
}
extern "C" fn host_read_if_present<const N: usize>(f: &mut SwiftFrame) {
    let h = host(f);
    let r = match element(h, prim_type(N)) {
        Err(at_end) => {
            stdlib::swift_errorRelease(at_end as *mut _);
            Ok(None)
        }
        Ok(e) if *e.value() == Value::Null => Ok(None).inspect(|_| advance(h)),
        Ok(e) => read(&e, N).map(Some).inspect(|_| advance(h)),
    };
    let r = r.map(|v| give_optional(f, N, v));
    finish(f, r);
}
extern "C" fn host_path(f: &mut SwiftFrame) {
    f.ret1(host(f).node.path.to_swift());
}
extern "C" fn host_user_info(f: &mut SwiftFrame) {
    f.ret1(user_info(host(f).node.settings().user_info));
}
pub fn user_info(kept: u64) -> u64 {
    if kept == 0 { stdlib::empty_dictionary_singleton_ptr() as u64 } else { retain(kept) }
}
/// `container(keyedBy:)`: `(K.Type, K, K: CodingKey, ...)`.
extern "C" fn host_keyed(f: &mut SwiftFrame) {
    let r = put_keyed_container(f.indirect, &host(f).node, f.arg(1), f.arg(2));
    finish(f, r);
}
fn keyed(node: &Node) -> Result<u64, Thrown> {
    match node.value() {
        Value::Object(_) => Ok(keyed_class().make(Keyed::Own(node.clone()))),
        _ => Err(node.mismatch(dictionary_type(), "Dictionary<String, Any>")),
    }
}
fn put_keyed_container(out: u64, node: &Node, k: u64, k_wt: u64) -> Result<(), Thrown> {
    let raw = keyed(node)?;
    let ext_init = stdlib::external_stdlib().keyed_dec_init;
    if ext_init != 0 {
        let c_md = crate::gtype::access(host_keyed_descriptor(), [k as usize, k_wt as usize, 0]).value as u64;
        let c_wt = conforms(c_md, keyed_decoding().current_descriptor());
        let mut raw_val = raw;
        call(ext_init, 0, out, &[&mut raw_val as *mut u64 as u64, k, c_md, c_wt]);
    } else {
        wr64(out, raw);
    }
    Ok(())
}
fn dictionary_type() -> u64 {
    let st = stdlib_types();
    let s = string_meta() as *const c_void;
    stdlib::ma_dict(0, s, st.t_any.meta, hashable_string() as usize).value as u64
}
fn hashable_string() -> u64 {
    crate::hash_table::hashable(string_meta())
}
fn unkeyed(node: &Node, out: u64) -> Result<(), Thrown> {
    match node.value() {
        Value::Array(_) => {
            put_host(out, node.clone(), AS_UNKEYED);
            Ok(())
        }
        _ => Err(node.mismatch(array_of(stdlib_types().t_any.meta as u64), "Array<Any>")),
    }
}
extern "C" fn host_unkeyed(f: &mut SwiftFrame) {
    let r = unkeyed(&host(f).node, f.indirect);
    finish(f, r);
}
extern "C" fn host_single(f: &mut SwiftFrame) {
    put_host(f.indirect, host(f).node.clone(), AS_SINGLE);
    f.error = 0;
}
fn length(h: &Host) -> usize {
    match h.node.value() {
        Value::Array(a) => a.len(),
        _ => 0,
    }
}
extern "C" fn host_count(f: &mut SwiftFrame) {
    f.ret2(length(host(f)) as u64, 0);
}
extern "C" fn host_at_end(f: &mut SwiftFrame) {
    let h = host(f);
    f.ret1((h.index.load(Ordering::Relaxed) >= length(h)) as u64);
}
extern "C" fn host_index(f: &mut SwiftFrame) {
    f.ret1(host(f).index.load(Ordering::Relaxed) as u64);
}
extern "C" fn host_nil(f: &mut SwiftFrame) {
    f.ret1((*host(f).node.value() == Value::Null) as u64);
}
/// `decodeNil()` of an unkeyed container moves on only when there was a null.
extern "C" fn host_next_nil(f: &mut SwiftFrame) {
    let h = host(f);
    let r = element(h, stdlib_types().t_any.meta as u64).map(|e| {
        let null = *e.value() == Value::Null;
        if null {
            advance(h);
        }
        f.ret1(null as u64);
    });
    finish(f, r);
}
/// `decode(_:)`: `(T.Type, T, T: Decodable, Self, table)`.
extern "C" fn host_any(f: &mut SwiftFrame) {
    let (h, ty, table) = (host(f), f.arg(1), f.arg(2));
    let single = is_single(f, 4);
    let node = if single { Ok(h.node.clone()) } else { element(h, ty) };
    let r = node.and_then(|n| decode_into(&n, ty, table, f.indirect)).inspect(|_| if !single { advance(h) });
    finish(f, r);
}
extern "C" fn host_any_if_present(f: &mut SwiftFrame) {
    let (h, ty, table) = (host(f), f.arg(1), f.arg(2));
    let r = match element(h, ty) {
        Err(at_end) => {
            stdlib::swift_errorRelease(at_end as *mut _);
            Ok(false)
        }
        Ok(e) if *e.value() == Value::Null => Ok(false).inspect(|_| advance(h)),
        Ok(e) => decode_into(&e, ty, table, f.indirect).map(|()| true).inspect(|_| advance(h)),
    };
    let r = r.map(|some| store_nil(ty, f.indirect, !some));
    finish(f, r);
}
extern "C" fn host_nested_keyed(f: &mut SwiftFrame) {
    let h = host(f);
    let r = element(h, dictionary_type()).and_then(|e| put_keyed_container(f.indirect, &e, f.arg(1), f.arg(2))).inspect(|_| advance(h));
    finish(f, r);
}
extern "C" fn host_nested_unkeyed(f: &mut SwiftFrame) {
    let h = host(f);
    let r = element(h, stdlib_types().t_any.meta as u64).and_then(|e| unkeyed(&e, f.indirect)).inspect(|_| advance(h));
    finish(f, r);
}
extern "C" fn host_super(f: &mut SwiftFrame) {
    let h = host(f);
    let r = element(h, stdlib_types().t_any.meta as u64).map(|e| {
        advance(h);
        put_host(f.indirect, e, AS_DECODER);
    });
    finish(f, r);
}

// --- Decoding any type ---

/// Decodes the value at `node` as `ty`, by itself or through `ty: Decodable`, into `out`.
fn decode_into(node: &Node, ty: u64, table: u64, out: u64) -> Result<(), Thrown> {
    if let Some(r) = standard(node, ty, out) {
        return r;
    }
    let existential = alloc(40, 7);
    put_host(existential, node.clone(), AS_DECODER);
    let r = init_from(ty, table, existential, out);
    dealloc(existential);
    r
}

/// `T.init(from:)`, which takes over the decoder at `decoder`.
fn init_from(ty: u64, table: u64, decoder: u64, out: u64) -> Result<(), Thrown> {
    let table = if table < 0x1000 { conforms(ty, decodable().current_descriptor()) } else { table };
    if table == 0 {
        fatal(&format!("{} is not decodable", type_name(ty)));
    }
    let init = decodable().witness(table, "4fromxs7Decoder_p_tKcfC");
    match call(init, ty, out, &[decoder, ty, table]).error {
        0 => Ok(()),
        e => Err(e),
    }
}

/// Types whose own `init(from:)` would do nothing but this. None for the others.
fn standard(node: &Node, ty: u64, out: u64) -> Option<Result<(), Thrown>> {
    if let Some(n) = prim_index(ty) {
        return Some(read(node, n).map(|v| store(n, v, out)));
    }
    if kind(ty) == KIND_OPTIONAL {
        let wrapped = metadata::optional_elem_meta(ty as *const c_void) as u64;
        if *node.value() == Value::Null {
            store_nil(wrapped, out, true);
            return Some(Ok(()));
        }
        return Some(decode_into(node, wrapped, 0, out).map(|()| store_nil(wrapped, out, false)));
    }
    let d = descriptor_of(ty);
    if is_array_desc(d) {
        return Some(array(node, ty, out));
    }
    if is_set_desc(d) {
        return Some(set(node, ty, out));
    }
    if is_dict_desc(d) {
        return dictionary(node, ty, out);
    }
    foundation(node, ty, out)
}

fn array(node: &Node, ty: u64, out: u64) -> Result<(), Thrown> {
    let of = generic_arg(ty, 0);
    let Value::Array(items) = node.value() else { return Err(node.mismatch(ty, &type_name(ty))) };
    let a = stdlib::swift_allocate_uninitialized_array(items.len(), of as *const c_void);
    let (storage, stride) = (a.array_storage as u64, stride_of(of) as u64);
    let table = if standard_type(of) { 0 } else { conforms(of, decodable().current_descriptor()) };
    for (i, v) in items.iter().enumerate() {
        if let Err(e) = decode_into(&node.child(v, Item::index(i)), of, table, a.elem_ptr as u64 + i as u64 * stride) {
            // Only the elements made so far are there to be destroyed.
            wr64(storage + 16, i as u64);
            release(storage);
            return Err(e);
        }
    }
    wr64(out, storage);
    Ok(())
}
fn standard_type(ty: u64) -> bool {
    prim_index(ty).is_some()
}

fn set(node: &Node, ty: u64, out: u64) -> Result<(), Thrown> {
    let of = generic_arg(ty, 0);
    let Value::Array(items) = node.value() else { return Err(node.mismatch(ty, &type_name(ty))) };
    let table = crate::hash_table::Table::new(of, 0, crate::hash_table::hashable(of), items.len());
    let room = alloc(size_of(of).max(1), align_mask_of(of));
    for (i, v) in items.iter().enumerate() {
        if let Err(e) = decode_into(&node.child(v, Item::index(i)), of, 0, room) {
            dealloc(room);
            release(table.storage);
            return Err(e);
        }
        if !table.insert(room, 0) {
            destroy(of, room);
        }
    }
    dealloc(room);
    wr64(out, table.storage);
    Ok(())
}

/// Dictionaries by text or whole number are objects; by anything else, arrays of keys and
/// values in turn.
fn dictionary(node: &Node, ty: u64, out: u64) -> Option<Result<(), Thrown>> {
    let (k, v) = (generic_arg(ty, 0), generic_arg(ty, 1));
    let by_text = is_string_meta(k);
    let by_int = is_int_meta(k);
    let mut pairs: Vec<(Node, Node)> = Vec::new();
    match node.value() {
        Value::Object(o) if by_text || by_int => {
            let table = crate::hash_table::Table::new(k, v, crate::hash_table::hashable(k), o.len());
            let room = alloc(size_of(v).max(16), align_mask_of(v).max(7));
            for (key, value) in o {
                let here = node.child(value, Item::named(key));
                let mut words = [0u64; 2];
                if by_text {
                    let s = SwiftString::from_bytes(key.as_bytes());
                    words = [s.count_and_flags, s.object];
                } else if let Ok(i) = key.parse::<i64>() {
                    words[0] = i as u64;
                } else {
                    dealloc(room);
                    release(table.storage);
                    return Some(Err(errors::about_type(TYPE_MISMATCH, k, &here.path, "Expected Int key but found String key instead.")));
                }
                if let Err(e) = decode_into(&here, v, 0, room) {
                    destroy(k, words.as_ptr() as u64);
                    dealloc(room);
                    release(table.storage);
                    return Some(Err(e));
                }
                if !table.insert(words.as_ptr() as u64, room) {
                    destroy(k, words.as_ptr() as u64);
                    destroy(v, room);
                }
            }
            dealloc(room);
            wr64(out, table.storage);
            return Some(Ok(()));
        }
        Value::Array(a) if !by_text && !by_int => {
            if a.len() % 2 != 0 {
                return Some(Err(errors::corrupted(&node.path, "Expected collection of key-value pairs; encountered odd-length array instead.")));
            }
            for (i, c) in a.chunks(2).enumerate() {
                pairs.push((node.child(&c[0], Item::index(2 * i)), node.child(&c[1], Item::index(2 * i + 1))));
            }
        }
        _ => return Some(Err(node.mismatch(ty, if by_text || by_int { "Dictionary<String, Any>" } else { "Array<Any>" }))),
    }
    let table = crate::hash_table::Table::new(k, v, crate::hash_table::hashable(k), pairs.len());
    let (key, value) = (alloc(size_of(k).max(1), align_mask_of(k)), alloc(size_of(v).max(1), align_mask_of(v)));
    let mut r = Ok(());
    for (a, b) in &pairs {
        r = decode_into(a, k, 0, key).and_then(|()| decode_into(b, v, 0, value).inspect_err(|_| destroy(k, key)));
        if r.is_err() {
            break;
        }
        if !table.insert(key, value) {
            destroy(k, key);
            destroy(v, value);
        }
    }
    dealloc(key);
    dealloc(value);
    Some(match r {
        Ok(()) => {
            wr64(out, table.storage);
            Ok(())
        }
        Err(e) => {
            release(table.storage);
            Err(e)
        }
    })
}

fn is(ty: u64, name: &str) -> bool {
    metadata::lookup_known_mangled_type(name).is_some_and(|t| t as u64 == ty)
}

/// Foundation's values, which documents write as text or numbers.
fn foundation(node: &Node, ty: u64, out: u64) -> Option<Result<(), Thrown>> {
    let text = || match node.value() {
        Value::String(s) => Ok(s.as_str()),
        _ => Err(node.mismatch(ty, "String")),
    };
    Some(if is(ty, "10Foundation4DateV") {
        return date(node, ty, out);
    } else if is(ty, "10Foundation3URLV") {
        text().and_then(|s| {
            let u = crate::foundation_overlay::swift_url_init_string(SwiftString::from_bytes(s.as_bytes()));
            if u.is_null() {
                return Err(errors::corrupted(&node.path, "Invalid URL string."));
            }
            wr64(out, u.nsurl as u64);
            Ok(())
        })
    } else if is(ty, "10Foundation4UUIDV") {
        text().and_then(|s| {
            let hex: String = s.chars().filter(|c| *c != '-').collect();
            let shape = s.len() == 36 && [8, 13, 18, 23].iter().all(|&i| s.as_bytes()[i] == b'-') && hex.len() == 32;
            let Some(v) = u128::from_str_radix(&hex, 16).ok().filter(|_| shape) else {
                return Err(errors::corrupted(&node.path, "Attempted to decode UUID from invalid UUID string."));
            };
            let b = v.to_be_bytes();
            unsafe { std::ptr::copy_nonoverlapping(b.as_ptr(), out as *mut u8, 16) };
            Ok(())
        })
    } else if is(ty, "10Foundation4DataV") {
        let bytes = match node.value() {
            Value::Data(d) => Ok(d.clone()),
            _ => text().and_then(|s| crate::data_overlay::base64_decode(s).ok_or_else(|| errors::corrupted(&node.path, "Encountered Data is not valid Base64."))),
        };
        bytes.map(|b| {
            let d = crate::data_overlay::SwiftData::from_bytes(&b);
            wr64(out, d.w0);
            wr64(out + 8, d.w1);
        })
    } else if protocols::is_decimal(ty) {
        let dec = match node.value() {
            Value::Number(s) | Value::String(s) => crate::foundation_overlay::SwiftDecimal::from_decimal_str(s)
                .ok_or_else(|| errors::corrupted(&node.path, "Invalid Decimal value.")),
            _ => Err(node.mismatch(ty, "Decimal")),
        };
        dec.map(|d| unsafe { *(out as *mut crate::foundation_overlay::SwiftDecimal) = d })
    } else if let Some(pairs) = protocols::geometry(ty) {
        match pairs {
            1 => pair(node, ty, out),
            _ => two(node, ty).and_then(|items| (0..2).try_for_each(|i| pair(&items[i], ty, out + 16 * i as u64))),
        }
    } else {
        return None;
    })
}

/// The two values of an array, for a part of `ty`.
fn two(node: &Node, ty: u64) -> Result<[Node; 2], Thrown> {
    match node.value() {
        Value::Array(items) if items.len() >= 2 => Ok([0, 1].map(|i| node.child(&items[i], Item::index(i)))),
        Value::Array(_) => Err(errors::corrupted(&node.path, "Unkeyed container is at end.")),
        _ => Err(node.mismatch(ty, "Array<Any>")),
    }
}
fn pair(node: &Node, ty: u64, out: u64) -> Result<(), Thrown> {
    let items = two(node, ty)?;
    (0..2).try_for_each(|i| decode_into(&items[i], prim_type(2), 0, out + 8 * i as u64))
}

/// Seconds between 1970 and 2001, from which `Date` counts.
const REFERENCE: f64 = 978_307_200.0;

fn date(node: &Node, ty: u64, out: u64) -> Option<Result<(), Thrown>> {
    let number = || match node.value() {
        Value::Number(t) => Ok(t.parse::<f64>().unwrap_or(0.0)),
        _ => Err(node.mismatch(prim_type(2), "Double")),
    };
    let text = || match node.value() {
        Value::String(s) => Ok(s.as_str()),
        _ => Err(node.mismatch(ty, "String")),
    };
    let seconds = match node.settings().dates {
        _ if node.settings().is_plist => match node.value() {
            Value::Date(d) => Ok(*d),
            Value::String(s) if super::dates::parse(s).is_some() => Ok(super::dates::parse(s).unwrap_or(0.0) - REFERENCE),
            _ => Err(node.mismatch(ty, "Date")),
        },
        Dates::Deferred => number(),
        Dates::Seconds => number().map(|s| s - REFERENCE),
        Dates::Milliseconds => number().map(|s| s / 1000.0 - REFERENCE),
        Dates::Iso8601 => text().and_then(|s| {
            super::dates::parse(s).map(|s| s - REFERENCE).ok_or_else(|| errors::corrupted(&node.path, "Expected date string to be ISO8601-formatted."))
        }),
        Dates::Formatted(formatter) => text().and_then(|s| {
            super::dates::from_formatter(formatter, s).ok_or_else(|| errors::corrupted(&node.path, "Date string does not match format expected by formatter."))
        }),
        Dates::Custom(function, context) => {
            let decoder = alloc(40, 7);
            put_host(decoder, node.clone(), AS_DECODER);
            let e = call(function, context, out, &[decoder]).error;
            protocols::close(decoder);
            dealloc(decoder);
            return Some(if e == 0 { Ok(()) } else { Err(e) });
        }
    };
    Some(seconds.map(|s| wr64(out, s.to_bits())))
}

// --- Standard types given a decoder ---

/// `init(from:)` of every standard type: `(decoder, Self, table)`, owning the decoder.
extern "C" fn standard_init(f: &mut SwiftFrame) {
    let (decoder_at, ty) = (f.arg(0), f.arg(1));
    let (value, md, table) = protocols::open(decoder_at);
    let r = if md == host_type().0 {
        let h = host_class().get(rd64(value)).unwrap_or_else(|| fatal("a decoder lost its document"));
        standard(&h.node, ty, f.indirect).unwrap_or_else(|| fatal(&format!("{} is not a standard decodable type", type_name(ty))))
    } else {
        through_app(value, md, table, ty, f.indirect)
    };
    protocols::close(decoder_at);
    finish(f, r);
}

/// `Optional.init(from:)` called directly: `(decoder, Wrapped, Wrapped: Decodable)`.
extern "C" fn optional_init(f: &mut SwiftFrame) {
    f.gpr[1] = optional_of(f.arg(1));
    standard_init(f);
}
crate::swift_entry!(obuntu_codable_optional_init, optional_init);

/// Runs `f` on the container `name` of an app's decoder gives, which lasts for the call.
fn with_container(decoder_: (u64, u64, u64), name: &str, f: impl FnOnce(u64, u64, u64) -> Result<(), Thrown>) -> Result<(), Thrown> {
    let (value, md, table) = decoder_;
    let c = alloc(40, 7);
    let e = call(decoder().witness(table, name), value, c, &[md, table]).error;
    if e != 0 {
        dealloc(c);
        return Err(e);
    }
    let (v, t, w) = protocols::open(c);
    let r = f(v, t, w);
    protocols::close(c);
    dealloc(c);
    r
}

/// Decodes a standard type from a decoder of the app's own.
fn through_app(value: u64, md: u64, table: u64, ty: u64, out: u64) -> Result<(), Thrown> {
    let single = "20singleValueContainers06Singlec8DecodingD0_pyKF";
    if let Some(n) = prim_index(ty) {
        return with_container((value, md, table), single, |v, t, w| {
            let r = call(single_value_decoding().witness(w, &decode_name(PRIMS[n].0)), v, 0, &[t, w]);
            if r.error != 0 {
                return Err(r.error);
            }
            store(n, returned(n, &r), out);
            Ok(())
        });
    }
    if kind(ty) == KIND_OPTIONAL {
        let wrapped = metadata::optional_elem_meta(ty as *const c_void) as u64;
        return with_container((value, md, table), single, |v, t, w| {
            let nil = call(single_value_decoding().witness(w, "9decodeNilSbyF"), v, 0, &[t, w]).ints[0] & 1 != 0;
            if !nil {
                let inner = conforms(wrapped, decodable().current_descriptor());
                let e = call(single_value_decoding().witness(w, DECODE_ANY), v, out, &[wrapped, wrapped, inner, t, w]).error;
                if e != 0 {
                    return Err(e);
                }
            }
            store_nil(wrapped, out, nil);
            Ok(())
        });
    }
    if protocols::is_decimal(ty) {
        return with_container((value, md, table), single, |v, t, w| {
            let r = call(single_value_decoding().witness(w, &decode_name("Sd")), v, 0, &[t, w]);
            if r.error != 0 {
                return Err(r.error);
            }
            let d = crate::foundation_overlay::SwiftDecimal::from_f64(r.fps[0]);
            unsafe { *(out as *mut crate::foundation_overlay::SwiftDecimal) = d };
            Ok(())
        });
    }
    if is_array_desc(descriptor_of(ty)) {
        let of = generic_arg(ty, 0);
        let inner = conforms(of, decodable().current_descriptor());
        let mut items: Vec<u64> = Vec::new();
        let r = with_container((value, md, table), "16unkeyedContainers015UnkeyedDecodingC0_pyKF", |v, t, w| {
            let p = unkeyed_decoding();
            while call(p.witness(w, "7isAtEndSbvg"), v, 0, &[t, w]).ints[0] & 1 == 0 {
                let room = alloc(size_of(of).max(1), align_mask_of(of));
                let e = call(p.witness(w, DECODE_ANY), v, room, &[of, of, inner, t, w]).error;
                if e != 0 {
                    dealloc(room);
                    return Err(e);
                }
                items.push(room);
            }
            Ok(())
        });
        let a = r.is_ok().then(|| stdlib::swift_allocate_uninitialized_array(items.len(), of as *const c_void));
        for (i, &room) in items.iter().enumerate() {
            match &a {
                Some(a) => init_take(of, a.elem_ptr as u64 + (i * stride_of(of)) as u64, room),
                None => destroy(of, room),
            }
            dealloc(room);
        }
        if let Some(a) = a {
            wr64(out, a.array_storage as u64);
        }
        return r;
    }
    fatal(&format!("decoding {} from a decoder of the app's own is not supported", type_name(ty)))
}

/// `init(from:)` of a `RawRepresentable` whose raw value is primitive `N`:
/// `(decoder, Self, Self: Decodable, Self: RawRepresentable)`.
extern "C" fn raw_init<const N: usize>(f: &mut SwiftFrame) {
    let (decoder_at, ty, raw_table) = (f.arg(0), f.arg(1), f.arg(3));
    let raw = alloc(16, 7);
    let (value, md, table) = protocols::open(decoder_at);
    let own = (md == host_type().0).then(|| host_class().get(rd64(value))).flatten();
    let mut r = match own {
        Some(h) => read(&h.node, N).map(|v| store(N, v, raw)),
        None => through_app(value, md, table, prim_type(N), raw),
    };
    if r.is_ok() {
        // `init(rawValue:)` takes the raw value by address and gives an optional.
        let of = optional_of(ty);
        let made = alloc(size_of(of).max(1), align_mask_of(of));
        call(crate::stdlib_collections::raw_value_init(raw_table), ty, made, &[raw, ty, raw_table]);
        if is_nil(ty, made) {
            let path = own.map(|h| h.node.path.clone()).unwrap_or_default();
            r = Err(errors::corrupted(&path, &format!("Cannot initialize {} from invalid {} value", type_name(ty), type_name(prim_type(N)))));
        } else {
            init_take(ty, f.indirect, made);
        }
        dealloc(made);
    }
    dealloc(raw);
    protocols::close(decoder_at);
    finish(f, r);
}

// --- KeyedDecodingContainer ---

enum Keyed {
    Own(Node),
    /// A container of the app's: its type, `KeyedDecodingContainerProtocol` table and value.
    App(u64, u64, u64),
}
impl Drop for Keyed {
    fn drop(&mut self) {
        if let Keyed::App(ty, _, value) = *self {
            destroy(ty, value);
            dealloc(value);
        }
    }
}

fn keyed_class() -> &'static BoxClass<Keyed> {
    static C: OnceLock<BoxClass<Keyed>> = OnceLock::new();
    C.get_or_init(|| BoxClass::new("_KeyedDecodingContainerBox"))
}

fn keyed_descriptor() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| {
        fn build(desc: *const c_void, key: &[usize]) -> *const c_void {
            let mut words = [0; 4];
            words[..key.len()].copy_from_slice(key);
            metadata::alloc_type_metadata_with_vwt_args(metadata::make_class_existential_vwt(8), metadata::KIND_STRUCT, desc, words)
        }
        let d = crate::gtype::struct_descriptor(crate::gtype::module_descriptor("Swift"), "KeyedDecodingContainer", 1, &[(0, coding_key().descriptor)], 0, build);
        metadata::register_host_generic_name("s22KeyedDecodingContainerV", d as *const c_void);
        d
    })
}
extern "C" fn keyed_accessor(_request: usize, key: usize, table: usize) -> MetadataResponse {
    crate::gtype::access(keyed_descriptor(), [key, table, 0])
}

fn keyed_self(f: &SwiftFrame) -> &'static Keyed {
    keyed_class().get(rd64(f.self_)).unwrap_or_else(|| fatal("a keyed container lost its contents"))
}
/// `K` and `K: CodingKey` of the `KeyedDecodingContainer<K>` type `md`.
fn key_of(md: u64) -> (u64, u64) {
    (generic_arg(md, 0), generic_arg(md, 1))
}
/// The value for the app's key at `key`.
fn lookup(node: &Node, key: u64, md: u64) -> Result<Node, Thrown> {
    let (k, table) = key_of(md);
    node.find(&Item::of_key(key, k, table)).ok_or_else(|| errors::missing_key(key, k, table, &node.path))
}
fn lookup_if_present(node: &Node, key: u64, md: u64) -> Option<Node> {
    let (k, table) = key_of(md);
    node.find(&Item::of_key(key, k, table)).filter(|n| *n.value() != Value::Null)
}
/// Passes a call on to the app's container, returning just what it does.
fn pass_on(f: &mut SwiftFrame, name: &str, ty: u64, table: u64, value: u64, args: &[u64]) {
    let mut all = args.to_vec();
    all.extend([ty, table]);
    let r = call(keyed_decoding().witness(table, name), value, f.indirect, &all);
    f.ret4(r.ints[0], r.ints[1], r.ints[2], r.ints[3]);
    f.ret_f64(&r.fps);
    f.error = r.error;
}

/// `decode(_:forKey:)` of primitive `N`: `(key, KeyedDecodingContainer<K>)`.
extern "C" fn keyed_read<const N: usize>(f: &mut SwiftFrame) {
    let key = f.arg(0);
    match keyed_self(f) {
        Keyed::Own(node) => {
            let r = lookup(node, key, f.arg(1)).and_then(|n| read(&n, N)).map(|v| give(f, N, v));
            finish(f, r);
        }
        &Keyed::App(ty, table, value) => pass_on(f, &keyed_decode_name(PRIMS[N].0, "_0G0QztKF"), ty, table, value, &[key]),
    }
}
extern "C" fn keyed_read_if_present<const N: usize>(f: &mut SwiftFrame) {
    let key = f.arg(0);
    match keyed_self(f) {
        Keyed::Own(node) => {
            let r = lookup_if_present(node, key, f.arg(1)).map(|n| read(&n, N)).transpose().map(|v| give_optional(f, N, v));
            finish(f, r);
        }
        &Keyed::App(ty, table, value) => pass_on(f, &keyed_decode_if_present_name(PRIMS[N].0, "_0I0QztKF"), ty, table, value, &[key]),
    }
}
/// `decode(_:forKey:)`: `(T.Type, key, KeyedDecodingContainer<K>, T, T: Decodable)`.
extern "C" fn keyed_any(f: &mut SwiftFrame) {
    let (key, ty, table) = (f.arg(1), f.arg(3), f.arg(4));
    match keyed_self(f) {
        Keyed::Own(node) => {
            let r = lookup(node, key, f.arg(2)).and_then(|n| decode_into(&n, ty, table, f.indirect));
            finish(f, r);
        }
        &Keyed::App(c, w, value) => pass_on(f, KEYED_DECODE_ANY, c, w, value, &[ty, key, ty, table]),
    }
}
extern "C" fn keyed_any_if_present(f: &mut SwiftFrame) {
    let (key, ty, table) = (f.arg(1), f.arg(3), f.arg(4));
    match keyed_self(f) {
        Keyed::Own(node) => {
            let found = lookup_if_present(node, key, f.arg(2));
            let some = found.is_some();
            let r = found.map_or(Ok(()), |n| decode_into(&n, ty, table, f.indirect)).map(|()| store_nil(ty, f.indirect, !some));
            finish(f, r);
        }
        &Keyed::App(c, w, value) => pass_on(f, KEYED_DECODE_ANY_IF_PRESENT, c, w, value, &[ty, key, ty, table]),
    }
}
/// `KeyedDecodingContainer<K>.init<C: KeyedDecodingContainerProtocol>(_ container: C) where C.Key == K`:
/// `(container, K, C, C: KeyedDecodingContainerProtocol)` — Swift omits `K: CodingKey`
/// because `C: KeyedDecodingContainerProtocol` already implies `C.Key == K: CodingKey`.
extern "C" fn keyed_init(f: &mut SwiftFrame) {
    let (from, ty, table) = (f.arg(0), f.arg(2), f.arg(3));
    let value = alloc(size_of(ty).max(1), align_mask_of(ty));
    init_take(ty, value, from);
    wr64(f.indirect, keyed_class().make(Keyed::App(ty, table, value)));
}
extern "C" fn keyed_path(f: &mut SwiftFrame) {
    match keyed_self(f) {
        Keyed::Own(node) => f.ret1(node.path.to_swift()),
        &Keyed::App(ty, table, value) => pass_on(f, CODING_PATH, ty, table, value, &[]),
    }
}
/// The document's keys that `K` knows.
extern "C" fn keyed_all_keys(f: &mut SwiftFrame) {
    let node = match keyed_self(f) {
        Keyed::Own(node) => node,
        &Keyed::App(ty, table, value) => return pass_on(f, "7allKeysSay3KeyQzGvg", ty, table, value, &[]),
    };
    let (k, table) = key_of(f.arg(0));
    let Value::Object(o) = node.value() else { return f.ret1(stdlib::empty_array_storage_ptr() as u64) };
    let init = coding_key().witness(table, KEY_FROM_STRING);
    let of = optional_of(k);
    let mut keys = Vec::new();
    for (name, _) in o {
        let name = if node.settings().keys == Keys::SnakeCase { from_snake_case(name) } else { name.clone() };
        let s = SwiftString::from_bytes(name.as_bytes());
        let room = alloc(size_of(of).max(1), align_mask_of(of));
        call(init, k, room, &[s.count_and_flags, s.object, k, table]);
        if is_nil(k, room) { dealloc(room) } else { keys.push(room) }
    }
    let a = stdlib::swift_allocate_uninitialized_array(keys.len(), k as *const c_void);
    for (i, room) in keys.into_iter().enumerate() {
        init_take(k, a.elem_ptr as u64 + (i * stride_of(k)) as u64, room);
        dealloc(room);
    }
    f.ret1(a.array_storage as u64);
}
extern "C" fn keyed_contains(f: &mut SwiftFrame) {
    let key = f.arg(0);
    match keyed_self(f) {
        Keyed::Own(node) => {
            let (k, table) = key_of(f.arg(1));
            f.ret1(node.find(&Item::of_key(key, k, table)).is_some() as u64);
        }
        &Keyed::App(ty, table, value) => pass_on(f, "8containsySb3KeyQzF", ty, table, value, &[key]),
    }
}
extern "C" fn keyed_nil(f: &mut SwiftFrame) {
    let key = f.arg(0);
    match keyed_self(f) {
        Keyed::Own(node) => {
            let r = lookup(node, key, f.arg(1)).map(|n| f.ret1((*n.value() == Value::Null) as u64));
            finish(f, r);
        }
        &Keyed::App(ty, table, value) => pass_on(f, "9decodeNil6forKeySb0H0Qz_tKF", ty, table, value, &[key]),
    }
}
fn host_keyed_descriptor() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| {
        fn build(desc: *const c_void, key: &[usize]) -> *const c_void {
            let mut words = [0; 4];
            words[..key.len()].copy_from_slice(key);
            metadata::alloc_type_metadata_with_vwt_args(metadata::make_class_existential_vwt(8), metadata::KIND_STRUCT, desc, words)
        }
        let d = crate::gtype::struct_descriptor(
            crate::gtype::module_descriptor("Foundation"),
            "_HostKeyedDecodingContainer",
            1,
            &[(0, coding_key().current_descriptor())],
            0,
            build,
        );
        crate::conformance::define(d, keyed_decoding().current_descriptor(), None, |ty| {
            let p = keyed_decoding();
            let mut out = vec![
                (p.slot("_$ss30KeyedDecodingContainerProtocolP3KeyAB_s06CodingE0Tn"), generic_arg(ty, 1)),
                (p.slot("_$s3Keys30KeyedDecodingContainerProtocolPTl"), generic_arg(ty, 0)),
            ];
            for (name, slot) in p.names() {
                if let Some(w) = host_keyed_witness(name) {
                    out.push((slot, w as u64));
                }
            }
            out
        });
        d
    })
}

fn host_keyed_witness(name: &str) -> Option<usize> {
    if let Some(n) = PRIMS.iter().position(|(t, _)| keyed_decode_name(t, "_0G0QztKF") == name) {
        return Some(keyed_read_entries()[n]);
    }
    if let Some(n) = PRIMS.iter().position(|(t, _)| keyed_decode_if_present_name(t, "_0I0QztKF") == name) {
        return Some(keyed_read_if_present_entries()[n]);
    }
    if name.contains("Int128V") {
        return Some(wide_default());
    }
    Some(match name {
        CODING_PATH => crate::swift_entry_addr!(obuntu_codable_keyed_path),
        "7allKeysSay3KeyQzGvg" => crate::swift_entry_addr!(obuntu_codable_keyed_all_keys),
        "8containsySb3KeyQzF" => crate::swift_entry_addr!(obuntu_codable_keyed_contains),
        "9decodeNil6forKeySb0H0Qz_tKF" => crate::swift_entry_addr!(obuntu_codable_keyed_nil),
        KEYED_DECODE_ANY => crate::swift_entry_addr!(obuntu_codable_proto_keyed_any),
        KEYED_DECODE_ANY_IF_PRESENT => crate::swift_entry_addr!(obuntu_codable_proto_keyed_any_if_present),
        "06nestedC07keyedBy6forKeys0abC0Vyqd__Gqd__m_0I0QztKs06CodingI0Rd__lF" => crate::swift_entry_addr!(obuntu_codable_proto_keyed_nested),
        "013nestedUnkeyedC06forKeys0fbC0_p0H0Qz_tKF" => crate::swift_entry_addr!(obuntu_codable_keyed_nested_unkeyed),
        "12superDecoders0F0_pyKF" => crate::swift_entry_addr!(obuntu_codable_proto_keyed_super_default),
        "12superDecoder6forKeys0F0_p0H0Qz_tKF" => crate::swift_entry_addr!(obuntu_codable_keyed_super),
        _ => return None,
    })
}

/// Protocol witness `decode(_:forKey:)`: `(T.Type, key, T, T: Decodable, Self, Self_wt)`.
extern "C" fn proto_keyed_any(f: &mut SwiftFrame) {
    let (key, ty, table, self_md) = (f.arg(1), f.arg(2), f.arg(3), f.arg(4));
    match keyed_self(f) {
        Keyed::Own(node) => {
            let r = lookup(node, key, self_md).and_then(|n| decode_into(&n, ty, table, f.indirect));
            finish(f, r);
        }
        &Keyed::App(c, w, value) => pass_on(f, KEYED_DECODE_ANY, c, w, value, &[ty, key, ty, table]),
    }
}
/// Protocol witness `decodeIfPresent(_:forKey:)`: `(T.Type, key, T, T: Decodable, Self, Self_wt)`.
extern "C" fn proto_keyed_any_if_present(f: &mut SwiftFrame) {
    let (key, ty, table, self_md) = (f.arg(1), f.arg(2), f.arg(3), f.arg(4));
    match keyed_self(f) {
        Keyed::Own(node) => {
            let found = lookup_if_present(node, key, self_md);
            let some = found.is_some();
            let r = found.map_or(Ok(()), |n| decode_into(&n, ty, table, f.indirect)).map(|()| store_nil(ty, f.indirect, !some));
            finish(f, r);
        }
        &Keyed::App(c, w, value) => pass_on(f, KEYED_DECODE_ANY_IF_PRESENT, c, w, value, &[ty, key, ty, table]),
    }
}
/// Protocol witness `nestedContainer(keyedBy:forKey:)`: `(N.Type, key, N, N: CodingKey, Self, Self_wt)`.
extern "C" fn proto_keyed_nested(f: &mut SwiftFrame) {
    let (key, n, n_table, self_md) = (f.arg(1), f.arg(2), f.arg(3), f.arg(4));
    match keyed_self(f) {
        Keyed::Own(node) => {
            let r = lookup(node, key, self_md).and_then(|child| put_keyed_container(f.indirect, &child, n, n_table));
            finish(f, r);
        }
        &Keyed::App(ty, table, value) => {
            pass_on(f, "06nestedC07keyedBy6forKeys0abC0Vyqd__Gqd__m_0I0QztKs06CodingI0Rd__lF", ty, table, value, &[n, key, n, n_table]);
        }
    }
}
/// Protocol witness `superDecoder()`: `(Self, Self_wt)`.
extern "C" fn proto_keyed_super_default(f: &mut SwiftFrame) {
    match keyed_self(f) {
        Keyed::Own(node) => {
            let target = node.find(&Item::named("super")).unwrap_or_else(|| node.clone());
            put_host(f.indirect, target, AS_DECODER);
            f.error = 0;
        }
        &Keyed::App(ty, table, value) => pass_on(f, "12superDecoders0F0_pyKF", ty, table, value, &[]),
    }
}

/// `nestedContainer(keyedBy:forKey:)`: `(N.Type, key, KeyedDecodingContainer<K>, N, N: CodingKey)`.
extern "C" fn keyed_nested(f: &mut SwiftFrame) {
    let key = f.arg(1);
    match keyed_self(f) {
        Keyed::Own(node) => {
            let r = lookup(node, key, f.arg(2)).and_then(|n| put_keyed_container(f.indirect, &n, f.arg(3), f.arg(4)));
            finish(f, r);
        }
        &Keyed::App(ty, table, value) => {
            let (n, n_table) = (f.arg(3), f.arg(4));
            pass_on(f, "06nestedC07keyedBy6forKeys0abC0Vyqd__Gqd__m_0I0QztKs06CodingI0Rd__lF", ty, table, value, &[n, key, n, n_table]);
        }
    }
}
extern "C" fn keyed_nested_unkeyed(f: &mut SwiftFrame) {
    let key = f.arg(0);
    match keyed_self(f) {
        Keyed::Own(node) => {
            let r = lookup(node, key, f.arg(1)).and_then(|n| unkeyed(&n, f.indirect));
            finish(f, r);
        }
        &Keyed::App(ty, table, value) => pass_on(f, "013nestedUnkeyedC06forKeys0fbC0_p0H0Qz_tKF", ty, table, value, &[key]),
    }
}
extern "C" fn keyed_super(f: &mut SwiftFrame) {
    let key = f.arg(0);
    match keyed_self(f) {
        Keyed::Own(node) => {
            let r = lookup(node, key, f.arg(1)).map(|n| put_host(f.indirect, n, AS_DECODER));
            finish(f, r);
        }
        &Keyed::App(ty, table, value) => pass_on(f, "12superDecoder6forKeys0F0_p0H0Qz_tKF", ty, table, value, &[key]),
    }
}

// --- What app containers leave to the defaults ---

/// `decodeIfPresent(_:forKey:)` in terms of the rest: `(key, Self, table)`.
extern "C" fn default_keyed_if_present<const N: usize>(f: &mut SwiftFrame) {
    let (key, ty, table) = (f.arg(0), f.arg(1), f.arg(2));
    let r = default_present(f.self_, key, ty, table).and_then(|some| {
        if !some {
            return Ok(None);
        }
        let r = call(keyed_decoding().witness(table, &keyed_decode_name(PRIMS[N].0, "_0G0QztKF")), f.self_, 0, &[key, ty, table]);
        if r.error == 0 { Ok(Some(returned(N, &r))) } else { Err(r.error) }
    });
    let r = r.map(|v| give_optional(f, N, v));
    finish(f, r);
}
fn default_present(value: u64, key: u64, ty: u64, table: u64) -> Result<bool, Thrown> {
    let p = keyed_decoding();
    if call(p.witness(table, "8containsySb3KeyQzF"), value, 0, &[key, ty, table]).ints[0] & 1 == 0 {
        return Ok(false);
    }
    let r = call(p.witness(table, "9decodeNil6forKeySb0H0Qz_tKF"), value, 0, &[key, ty, table]);
    if r.error == 0 { Ok(r.ints[0] & 1 == 0) } else { Err(r.error) }
}
/// Witness (`EXT == false`): `(T.Type, key, T, T: Decodable, Self, table)`.
/// Extension (`PsE`, `EXT == true`): `(T.Type, key, Self, T, table, T: Decodable)`.
extern "C" fn default_keyed_any_if_present<const EXT: bool>(f: &mut SwiftFrame) {
    let key = f.arg(1);
    let (t, t_table, ty, table) = if EXT {
        (f.arg(3), f.arg(5), f.arg(2), f.arg(4))
    } else {
        (f.arg(2), f.arg(3), f.arg(4), f.arg(5))
    };
    let r = default_present(f.self_, key, ty, table).and_then(|some| {
        if some {
            let e = call(keyed_decoding().witness(table, KEYED_DECODE_ANY), f.self_, f.indirect, &[t, key, t, t_table, ty, table]).error;
            if e != 0 {
                return Err(e);
            }
        }
        store_nil(t, f.indirect, !some);
        Ok(())
    });
    finish(f, r);
}
fn default_next(value: u64, ty: u64, table: u64) -> Result<bool, Thrown> {
    let p = unkeyed_decoding();
    if call(p.witness(table, "7isAtEndSbvg"), value, 0, &[ty, table]).ints[0] & 1 != 0 {
        return Ok(false);
    }
    let r = call(p.witness(table, "9decodeNilSbyKF"), value, 0, &[ty, table]);
    if r.error == 0 { Ok(r.ints[0] & 1 == 0) } else { Err(r.error) }
}
extern "C" fn default_unkeyed_if_present<const N: usize>(f: &mut SwiftFrame) {
    let (ty, table) = (f.arg(0), f.arg(1));
    let r = default_next(f.self_, ty, table).and_then(|some| {
        if !some {
            return Ok(None);
        }
        let r = call(unkeyed_decoding().witness(table, &decode_name(PRIMS[N].0)), f.self_, 0, &[ty, table]);
        if r.error == 0 { Ok(Some(returned(N, &r))) } else { Err(r.error) }
    });
    let r = r.map(|v| give_optional(f, N, v));
    finish(f, r);
}
/// Witness (`EXT == false`): `(T.Type, T, T: Decodable, Self, table)`.
/// Extension (`PsE`, `EXT == true`): `(T.Type, Self, T, table, T: Decodable)`.
extern "C" fn default_unkeyed_any_if_present<const EXT: bool>(f: &mut SwiftFrame) {
    let (t, t_table, ty, table) = if EXT {
        (f.arg(2), f.arg(4), f.arg(1), f.arg(3))
    } else {
        (f.arg(1), f.arg(2), f.arg(3), f.arg(4))
    };
    let r = default_next(f.self_, ty, table).and_then(|some| {
        if some {
            let e = call(unkeyed_decoding().witness(table, DECODE_ANY), f.self_, f.indirect, &[t, t, t_table, ty, table]).error;
            if e != 0 {
                return Err(e);
            }
        }
        store_nil(t, f.indirect, !some);
        Ok(())
    });
    finish(f, r);
}
/// The standard library's own versions for 128-bit integers.
extern "C" fn no_wide_integers(_: &mut SwiftFrame) {
    fatal("this container has no implementation for 128-bit integers");
}
pub fn wide_default() -> usize {
    crate::swift_entry_addr!(obuntu_codable_no_wide)
}

fn default_for(name: &str, list: fn() -> [usize; 14], of: impl Fn(&str) -> String, generic: (&str, usize)) -> usize {
    if name == generic.0 {
        return generic.1;
    }
    if name.contains("Int128V") {
        return wide_default();
    }
    PRIMS.iter().position(|(t, _)| of(t) == name).map_or(0, |n| list()[n])
}
pub fn unkeyed_default(name: &str) -> usize {
    default_for(name, default_unkeyed_if_present_entries, decode_if_present_name, (DECODE_ANY_IF_PRESENT, crate::swift_entry_addr!(obuntu_codable_default_unkeyed_any_if_present)))
}
pub fn keyed_default(name: &str) -> usize {
    default_for(name, default_keyed_if_present_entries, |t| keyed_decode_if_present_name(t, "_0I0QztKF"), (KEYED_DECODE_ANY_IF_PRESENT, crate::swift_entry_addr!(obuntu_codable_default_keyed_any_if_present)))
}

/// Decodes `document` as `ty` into `out`.
pub fn decode_document(document: Value, settings: Settings, ty: u64, table: u64, out: u64) -> Result<(), Thrown> {
    let document = Arc::new((document, settings));
    let at = &document.0 as *const Value;
    decode_into(&Node { document, at, path: Path::default() }, ty, table, out)
}

/// The standard types' `Decodable` conformance.
pub fn define_conformances() {
    let st = stdlib_types();
    let p = decodable().descriptor;
    let init: crate::conformance::Witnesses = |_| vec![(1, crate::swift_entry_addr!(obuntu_codable_standard_init) as u64)];
    fn elements(ty: u64) -> bool {
        let n = if is_dict_desc(descriptor_of(ty)) { 2 } else { 1 };
        (0..n).all(|i| conforms(generic_arg(ty, i), decodable().current_descriptor()) != 0)
    }
    fn wrapped(ty: u64) -> bool {
        conforms(metadata::optional_elem_meta(ty as *const c_void) as u64, decodable().current_descriptor()) != 0
    }
    for n in 0..PRIMS.len() {
        crate::conformance::define(descriptor_of(prim_type(n)), p, None, init);
    }
    for d in [st.t_array.desc as u64, crate::array_ext::contiguous_array_desc() as u64, st.t_set.desc as u64, st.t_dict.desc as u64] {
        crate::conformance::define(d, p, Some(elements), init);
    }
    crate::conformance::define(st.t_optional.desc as u64, p, Some(wrapped), init);
    for name in protocols::FOUNDATION {
        if let Some(t) = metadata::lookup_known_mangled_type(name) {
            crate::conformance::define(descriptor_of(t as u64), p, None, init);
        }
    }
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    let mut add = |name: String, at: usize| {
        syms.insert(Box::leak(name.into_boxed_str()), at);
    };
    let keyed = "_$ss22KeyedDecodingContainerV";
    for (n, (t, _)) in PRIMS.iter().enumerate() {
        add(format!("{keyed}{}", keyed_decode_name(t, "_xtKF")), keyed_read_entries()[n]);
        add(format!("{keyed}{}", keyed_decode_if_present_name(t, "_xtKF")), keyed_read_if_present_entries()[n]);
        add(format!("_$ss30KeyedDecodingContainerProtocolPsE{}", keyed_decode_if_present_name(t, "_0I0QztKF")), default_keyed_if_present_entries()[n]);
        add(format!("_$ss24UnkeyedDecodingContainerPsE{}", decode_if_present_name(t)), default_unkeyed_if_present_entries()[n]);
        add(format!("_$sSYsSeRz{t}8RawValueSYRtzrlE4fromxs7Decoder_p_tKcfC"), raw_init_entries()[n]);
    }
    for t in ["s6Int128V", "s7UInt128V"] {
        add(format!("_$ss30KeyedDecodingContainerProtocolPsE{}", keyed_decode_name(t, "_0G0QztKF")), wide_default());
        add(format!("_$ss30KeyedDecodingContainerProtocolPsE{}", keyed_decode_if_present_name(t, "_0I0QztKF")), wide_default());
        add(format!("_$ss24UnkeyedDecodingContainerPsE{}", decode_name(t)), wide_default());
        add(format!("_$ss24UnkeyedDecodingContainerPsE{}", decode_if_present_name(t)), wide_default());
        add(format!("_$ss28SingleValueDecodingContainerPsE{}", decode_name(t)), wide_default());
    }
    add(format!("{keyed}Mn"), keyed_descriptor() as usize);
    add(format!("{keyed}Ma"), keyed_accessor as *const () as usize);
    add(format!("{keyed}yAByxGqd__c3KeyQyd__Rszs0abC8ProtocolRd__lufC"), crate::swift_entry_addr!(obuntu_codable_keyed_init));
    add(format!("{keyed}6decode_6forKeyqd__qd__m_xtKSeRd__lF"), crate::swift_entry_addr!(obuntu_codable_keyed_any));
    add(format!("{keyed}15decodeIfPresent_6forKeyqd__Sgqd__m_xtKSeRd__lF"), crate::swift_entry_addr!(obuntu_codable_keyed_any_if_present));
    add(format!("{keyed}10codingPathSays9CodingKey_pGvg"), crate::swift_entry_addr!(obuntu_codable_keyed_path));
    add(format!("{keyed}7allKeysSayxGvg"), crate::swift_entry_addr!(obuntu_codable_keyed_all_keys));
    add(format!("{keyed}8containsySbxF"), crate::swift_entry_addr!(obuntu_codable_keyed_contains));
    add(format!("{keyed}9decodeNil6forKeySbx_tKF"), crate::swift_entry_addr!(obuntu_codable_keyed_nil));
    add(format!("{keyed}06nestedC07keyedBy6forKeyAByqd__Gqd__m_xtKs06CodingH0Rd__lF"), crate::swift_entry_addr!(obuntu_codable_keyed_nested));
    add(format!("{keyed}013nestedUnkeyedC06forKeys0ebC0_px_tKF"), crate::swift_entry_addr!(obuntu_codable_keyed_nested_unkeyed));
    add(format!("{keyed}12superDecoder6forKeys0E0_px_tKF"), crate::swift_entry_addr!(obuntu_codable_keyed_super));
    add("_$ss30KeyedDecodingContainerProtocolPsE15decodeIfPresent_6forKeyqd__Sgqd__m_0I0QztKSeRd__lF".into(), crate::swift_entry_addr!(obuntu_codable_default_keyed_any_if_present_ext));
    add("_$ss24UnkeyedDecodingContainerPsE15decodeIfPresentyqd__Sgqd__mKSeRd__lF".into(), crate::swift_entry_addr!(obuntu_codable_default_unkeyed_any_if_present_ext));
    add("_$sSqsSeRzlE4fromxSgs7Decoder_p_tKcfC".into(), crate::swift_entry_addr!(obuntu_codable_optional_init));
    let p = decodable().descriptor;
    for (t, _) in PRIMS {
        add(format!("_$s{t}SesWP"), conforms(known_type(t), p) as usize);
    }
    for t in protocols::FOUNDATION {
        add(format!("_$s{t}SeAAMc"), crate::conformance::define(descriptor_of(known_type(t)), p, None, |_| Vec::new()) as usize);
    }
    for (name, mangled) in protocols::GEOMETRY {
        let d = crate::conformance::define_for_c_type(name, p, |_| vec![(1, crate::swift_entry_addr!(obuntu_codable_standard_init) as u64)]);
        add(format!("_$s{mangled}Se12CoreGraphicsMc"), d as usize);
    }
    let st = stdlib_types();
    let conformance = |d: u64| crate::conformance::define(d, p, None, |_| Vec::new()) as usize;
    add("_$sSayxGSesSeRzlMc".into(), conformance(st.t_array.desc as u64));
    add("_$ss15ContiguousArrayVyxGSesSeRzlMc".into(), conformance(crate::array_ext::contiguous_array_desc() as u64));
    add("_$sShyxGSesSeRzrlMc".into(), conformance(st.t_set.desc as u64));
    add("_$sSDyxq_GSesSeRzSeR_rlMc".into(), conformance(st.t_dict.desc as u64));
    add("_$sxSgSesSeRzlMc".into(), conformance(st.t_optional.desc as u64));
    if let Some(dec_ty) = metadata::lookup_known_mangled_type("So9NSDecimala") {
        crate::conformance::define(descriptor_of(dec_ty as u64), p, None, |_| vec![(1, crate::swift_entry_addr!(obuntu_codable_standard_init) as u64)]);
    }
    let _ = crate::conformance::define_for_c_type("Decimal", p, |_| vec![(1, crate::swift_entry_addr!(obuntu_codable_standard_init) as u64)]);
    let dec_c = crate::conformance::define_for_c_type("NSDecimal", p, |_| vec![(1, crate::swift_entry_addr!(obuntu_codable_standard_init) as u64)]);
    add("_$sSo9NSDecimalaSe10FoundationMc".into(), dec_c as usize);
}

// --- Entry points ---

crate::swift_entry!(obuntu_codable_host_read_0, host_read::<0>);
crate::swift_entry!(obuntu_codable_host_read_1, host_read::<1>);
crate::swift_entry!(obuntu_codable_host_read_2, host_read::<2>);
crate::swift_entry!(obuntu_codable_host_read_3, host_read::<3>);
crate::swift_entry!(obuntu_codable_host_read_4, host_read::<4>);
crate::swift_entry!(obuntu_codable_host_read_5, host_read::<5>);
crate::swift_entry!(obuntu_codable_host_read_6, host_read::<6>);
crate::swift_entry!(obuntu_codable_host_read_7, host_read::<7>);
crate::swift_entry!(obuntu_codable_host_read_8, host_read::<8>);
crate::swift_entry!(obuntu_codable_host_read_9, host_read::<9>);
crate::swift_entry!(obuntu_codable_host_read_10, host_read::<10>);
crate::swift_entry!(obuntu_codable_host_read_11, host_read::<11>);
crate::swift_entry!(obuntu_codable_host_read_12, host_read::<12>);
crate::swift_entry!(obuntu_codable_host_read_13, host_read::<13>);
fn host_read_entries() -> [usize; 14] {
    [crate::swift_entry_addr!(obuntu_codable_host_read_0), crate::swift_entry_addr!(obuntu_codable_host_read_1), crate::swift_entry_addr!(obuntu_codable_host_read_2), crate::swift_entry_addr!(obuntu_codable_host_read_3), crate::swift_entry_addr!(obuntu_codable_host_read_4), crate::swift_entry_addr!(obuntu_codable_host_read_5), crate::swift_entry_addr!(obuntu_codable_host_read_6), crate::swift_entry_addr!(obuntu_codable_host_read_7), crate::swift_entry_addr!(obuntu_codable_host_read_8), crate::swift_entry_addr!(obuntu_codable_host_read_9), crate::swift_entry_addr!(obuntu_codable_host_read_10), crate::swift_entry_addr!(obuntu_codable_host_read_11), crate::swift_entry_addr!(obuntu_codable_host_read_12), crate::swift_entry_addr!(obuntu_codable_host_read_13)]
}
crate::swift_entry!(obuntu_codable_host_read_if_present_0, host_read_if_present::<0>);
crate::swift_entry!(obuntu_codable_host_read_if_present_1, host_read_if_present::<1>);
crate::swift_entry!(obuntu_codable_host_read_if_present_2, host_read_if_present::<2>);
crate::swift_entry!(obuntu_codable_host_read_if_present_3, host_read_if_present::<3>);
crate::swift_entry!(obuntu_codable_host_read_if_present_4, host_read_if_present::<4>);
crate::swift_entry!(obuntu_codable_host_read_if_present_5, host_read_if_present::<5>);
crate::swift_entry!(obuntu_codable_host_read_if_present_6, host_read_if_present::<6>);
crate::swift_entry!(obuntu_codable_host_read_if_present_7, host_read_if_present::<7>);
crate::swift_entry!(obuntu_codable_host_read_if_present_8, host_read_if_present::<8>);
crate::swift_entry!(obuntu_codable_host_read_if_present_9, host_read_if_present::<9>);
crate::swift_entry!(obuntu_codable_host_read_if_present_10, host_read_if_present::<10>);
crate::swift_entry!(obuntu_codable_host_read_if_present_11, host_read_if_present::<11>);
crate::swift_entry!(obuntu_codable_host_read_if_present_12, host_read_if_present::<12>);
crate::swift_entry!(obuntu_codable_host_read_if_present_13, host_read_if_present::<13>);
fn host_read_if_present_entries() -> [usize; 14] {
    [crate::swift_entry_addr!(obuntu_codable_host_read_if_present_0), crate::swift_entry_addr!(obuntu_codable_host_read_if_present_1), crate::swift_entry_addr!(obuntu_codable_host_read_if_present_2), crate::swift_entry_addr!(obuntu_codable_host_read_if_present_3), crate::swift_entry_addr!(obuntu_codable_host_read_if_present_4), crate::swift_entry_addr!(obuntu_codable_host_read_if_present_5), crate::swift_entry_addr!(obuntu_codable_host_read_if_present_6), crate::swift_entry_addr!(obuntu_codable_host_read_if_present_7), crate::swift_entry_addr!(obuntu_codable_host_read_if_present_8), crate::swift_entry_addr!(obuntu_codable_host_read_if_present_9), crate::swift_entry_addr!(obuntu_codable_host_read_if_present_10), crate::swift_entry_addr!(obuntu_codable_host_read_if_present_11), crate::swift_entry_addr!(obuntu_codable_host_read_if_present_12), crate::swift_entry_addr!(obuntu_codable_host_read_if_present_13)]
}
crate::swift_entry!(obuntu_codable_keyed_read_0, keyed_read::<0>);
crate::swift_entry!(obuntu_codable_keyed_read_1, keyed_read::<1>);
crate::swift_entry!(obuntu_codable_keyed_read_2, keyed_read::<2>);
crate::swift_entry!(obuntu_codable_keyed_read_3, keyed_read::<3>);
crate::swift_entry!(obuntu_codable_keyed_read_4, keyed_read::<4>);
crate::swift_entry!(obuntu_codable_keyed_read_5, keyed_read::<5>);
crate::swift_entry!(obuntu_codable_keyed_read_6, keyed_read::<6>);
crate::swift_entry!(obuntu_codable_keyed_read_7, keyed_read::<7>);
crate::swift_entry!(obuntu_codable_keyed_read_8, keyed_read::<8>);
crate::swift_entry!(obuntu_codable_keyed_read_9, keyed_read::<9>);
crate::swift_entry!(obuntu_codable_keyed_read_10, keyed_read::<10>);
crate::swift_entry!(obuntu_codable_keyed_read_11, keyed_read::<11>);
crate::swift_entry!(obuntu_codable_keyed_read_12, keyed_read::<12>);
crate::swift_entry!(obuntu_codable_keyed_read_13, keyed_read::<13>);
fn keyed_read_entries() -> [usize; 14] {
    [crate::swift_entry_addr!(obuntu_codable_keyed_read_0), crate::swift_entry_addr!(obuntu_codable_keyed_read_1), crate::swift_entry_addr!(obuntu_codable_keyed_read_2), crate::swift_entry_addr!(obuntu_codable_keyed_read_3), crate::swift_entry_addr!(obuntu_codable_keyed_read_4), crate::swift_entry_addr!(obuntu_codable_keyed_read_5), crate::swift_entry_addr!(obuntu_codable_keyed_read_6), crate::swift_entry_addr!(obuntu_codable_keyed_read_7), crate::swift_entry_addr!(obuntu_codable_keyed_read_8), crate::swift_entry_addr!(obuntu_codable_keyed_read_9), crate::swift_entry_addr!(obuntu_codable_keyed_read_10), crate::swift_entry_addr!(obuntu_codable_keyed_read_11), crate::swift_entry_addr!(obuntu_codable_keyed_read_12), crate::swift_entry_addr!(obuntu_codable_keyed_read_13)]
}
crate::swift_entry!(obuntu_codable_keyed_read_if_present_0, keyed_read_if_present::<0>);
crate::swift_entry!(obuntu_codable_keyed_read_if_present_1, keyed_read_if_present::<1>);
crate::swift_entry!(obuntu_codable_keyed_read_if_present_2, keyed_read_if_present::<2>);
crate::swift_entry!(obuntu_codable_keyed_read_if_present_3, keyed_read_if_present::<3>);
crate::swift_entry!(obuntu_codable_keyed_read_if_present_4, keyed_read_if_present::<4>);
crate::swift_entry!(obuntu_codable_keyed_read_if_present_5, keyed_read_if_present::<5>);
crate::swift_entry!(obuntu_codable_keyed_read_if_present_6, keyed_read_if_present::<6>);
crate::swift_entry!(obuntu_codable_keyed_read_if_present_7, keyed_read_if_present::<7>);
crate::swift_entry!(obuntu_codable_keyed_read_if_present_8, keyed_read_if_present::<8>);
crate::swift_entry!(obuntu_codable_keyed_read_if_present_9, keyed_read_if_present::<9>);
crate::swift_entry!(obuntu_codable_keyed_read_if_present_10, keyed_read_if_present::<10>);
crate::swift_entry!(obuntu_codable_keyed_read_if_present_11, keyed_read_if_present::<11>);
crate::swift_entry!(obuntu_codable_keyed_read_if_present_12, keyed_read_if_present::<12>);
crate::swift_entry!(obuntu_codable_keyed_read_if_present_13, keyed_read_if_present::<13>);
fn keyed_read_if_present_entries() -> [usize; 14] {
    [crate::swift_entry_addr!(obuntu_codable_keyed_read_if_present_0), crate::swift_entry_addr!(obuntu_codable_keyed_read_if_present_1), crate::swift_entry_addr!(obuntu_codable_keyed_read_if_present_2), crate::swift_entry_addr!(obuntu_codable_keyed_read_if_present_3), crate::swift_entry_addr!(obuntu_codable_keyed_read_if_present_4), crate::swift_entry_addr!(obuntu_codable_keyed_read_if_present_5), crate::swift_entry_addr!(obuntu_codable_keyed_read_if_present_6), crate::swift_entry_addr!(obuntu_codable_keyed_read_if_present_7), crate::swift_entry_addr!(obuntu_codable_keyed_read_if_present_8), crate::swift_entry_addr!(obuntu_codable_keyed_read_if_present_9), crate::swift_entry_addr!(obuntu_codable_keyed_read_if_present_10), crate::swift_entry_addr!(obuntu_codable_keyed_read_if_present_11), crate::swift_entry_addr!(obuntu_codable_keyed_read_if_present_12), crate::swift_entry_addr!(obuntu_codable_keyed_read_if_present_13)]
}
crate::swift_entry!(obuntu_codable_default_keyed_if_present_0, default_keyed_if_present::<0>);
crate::swift_entry!(obuntu_codable_default_keyed_if_present_1, default_keyed_if_present::<1>);
crate::swift_entry!(obuntu_codable_default_keyed_if_present_2, default_keyed_if_present::<2>);
crate::swift_entry!(obuntu_codable_default_keyed_if_present_3, default_keyed_if_present::<3>);
crate::swift_entry!(obuntu_codable_default_keyed_if_present_4, default_keyed_if_present::<4>);
crate::swift_entry!(obuntu_codable_default_keyed_if_present_5, default_keyed_if_present::<5>);
crate::swift_entry!(obuntu_codable_default_keyed_if_present_6, default_keyed_if_present::<6>);
crate::swift_entry!(obuntu_codable_default_keyed_if_present_7, default_keyed_if_present::<7>);
crate::swift_entry!(obuntu_codable_default_keyed_if_present_8, default_keyed_if_present::<8>);
crate::swift_entry!(obuntu_codable_default_keyed_if_present_9, default_keyed_if_present::<9>);
crate::swift_entry!(obuntu_codable_default_keyed_if_present_10, default_keyed_if_present::<10>);
crate::swift_entry!(obuntu_codable_default_keyed_if_present_11, default_keyed_if_present::<11>);
crate::swift_entry!(obuntu_codable_default_keyed_if_present_12, default_keyed_if_present::<12>);
crate::swift_entry!(obuntu_codable_default_keyed_if_present_13, default_keyed_if_present::<13>);
fn default_keyed_if_present_entries() -> [usize; 14] {
    [crate::swift_entry_addr!(obuntu_codable_default_keyed_if_present_0), crate::swift_entry_addr!(obuntu_codable_default_keyed_if_present_1), crate::swift_entry_addr!(obuntu_codable_default_keyed_if_present_2), crate::swift_entry_addr!(obuntu_codable_default_keyed_if_present_3), crate::swift_entry_addr!(obuntu_codable_default_keyed_if_present_4), crate::swift_entry_addr!(obuntu_codable_default_keyed_if_present_5), crate::swift_entry_addr!(obuntu_codable_default_keyed_if_present_6), crate::swift_entry_addr!(obuntu_codable_default_keyed_if_present_7), crate::swift_entry_addr!(obuntu_codable_default_keyed_if_present_8), crate::swift_entry_addr!(obuntu_codable_default_keyed_if_present_9), crate::swift_entry_addr!(obuntu_codable_default_keyed_if_present_10), crate::swift_entry_addr!(obuntu_codable_default_keyed_if_present_11), crate::swift_entry_addr!(obuntu_codable_default_keyed_if_present_12), crate::swift_entry_addr!(obuntu_codable_default_keyed_if_present_13)]
}
crate::swift_entry!(obuntu_codable_default_unkeyed_if_present_0, default_unkeyed_if_present::<0>);
crate::swift_entry!(obuntu_codable_default_unkeyed_if_present_1, default_unkeyed_if_present::<1>);
crate::swift_entry!(obuntu_codable_default_unkeyed_if_present_2, default_unkeyed_if_present::<2>);
crate::swift_entry!(obuntu_codable_default_unkeyed_if_present_3, default_unkeyed_if_present::<3>);
crate::swift_entry!(obuntu_codable_default_unkeyed_if_present_4, default_unkeyed_if_present::<4>);
crate::swift_entry!(obuntu_codable_default_unkeyed_if_present_5, default_unkeyed_if_present::<5>);
crate::swift_entry!(obuntu_codable_default_unkeyed_if_present_6, default_unkeyed_if_present::<6>);
crate::swift_entry!(obuntu_codable_default_unkeyed_if_present_7, default_unkeyed_if_present::<7>);
crate::swift_entry!(obuntu_codable_default_unkeyed_if_present_8, default_unkeyed_if_present::<8>);
crate::swift_entry!(obuntu_codable_default_unkeyed_if_present_9, default_unkeyed_if_present::<9>);
crate::swift_entry!(obuntu_codable_default_unkeyed_if_present_10, default_unkeyed_if_present::<10>);
crate::swift_entry!(obuntu_codable_default_unkeyed_if_present_11, default_unkeyed_if_present::<11>);
crate::swift_entry!(obuntu_codable_default_unkeyed_if_present_12, default_unkeyed_if_present::<12>);
crate::swift_entry!(obuntu_codable_default_unkeyed_if_present_13, default_unkeyed_if_present::<13>);
fn default_unkeyed_if_present_entries() -> [usize; 14] {
    [crate::swift_entry_addr!(obuntu_codable_default_unkeyed_if_present_0), crate::swift_entry_addr!(obuntu_codable_default_unkeyed_if_present_1), crate::swift_entry_addr!(obuntu_codable_default_unkeyed_if_present_2), crate::swift_entry_addr!(obuntu_codable_default_unkeyed_if_present_3), crate::swift_entry_addr!(obuntu_codable_default_unkeyed_if_present_4), crate::swift_entry_addr!(obuntu_codable_default_unkeyed_if_present_5), crate::swift_entry_addr!(obuntu_codable_default_unkeyed_if_present_6), crate::swift_entry_addr!(obuntu_codable_default_unkeyed_if_present_7), crate::swift_entry_addr!(obuntu_codable_default_unkeyed_if_present_8), crate::swift_entry_addr!(obuntu_codable_default_unkeyed_if_present_9), crate::swift_entry_addr!(obuntu_codable_default_unkeyed_if_present_10), crate::swift_entry_addr!(obuntu_codable_default_unkeyed_if_present_11), crate::swift_entry_addr!(obuntu_codable_default_unkeyed_if_present_12), crate::swift_entry_addr!(obuntu_codable_default_unkeyed_if_present_13)]
}
crate::swift_entry!(obuntu_codable_raw_init_0, raw_init::<0>);
crate::swift_entry!(obuntu_codable_raw_init_1, raw_init::<1>);
crate::swift_entry!(obuntu_codable_raw_init_2, raw_init::<2>);
crate::swift_entry!(obuntu_codable_raw_init_3, raw_init::<3>);
crate::swift_entry!(obuntu_codable_raw_init_4, raw_init::<4>);
crate::swift_entry!(obuntu_codable_raw_init_5, raw_init::<5>);
crate::swift_entry!(obuntu_codable_raw_init_6, raw_init::<6>);
crate::swift_entry!(obuntu_codable_raw_init_7, raw_init::<7>);
crate::swift_entry!(obuntu_codable_raw_init_8, raw_init::<8>);
crate::swift_entry!(obuntu_codable_raw_init_9, raw_init::<9>);
crate::swift_entry!(obuntu_codable_raw_init_10, raw_init::<10>);
crate::swift_entry!(obuntu_codable_raw_init_11, raw_init::<11>);
crate::swift_entry!(obuntu_codable_raw_init_12, raw_init::<12>);
crate::swift_entry!(obuntu_codable_raw_init_13, raw_init::<13>);
fn raw_init_entries() -> [usize; 14] {
    [crate::swift_entry_addr!(obuntu_codable_raw_init_0), crate::swift_entry_addr!(obuntu_codable_raw_init_1), crate::swift_entry_addr!(obuntu_codable_raw_init_2), crate::swift_entry_addr!(obuntu_codable_raw_init_3), crate::swift_entry_addr!(obuntu_codable_raw_init_4), crate::swift_entry_addr!(obuntu_codable_raw_init_5), crate::swift_entry_addr!(obuntu_codable_raw_init_6), crate::swift_entry_addr!(obuntu_codable_raw_init_7), crate::swift_entry_addr!(obuntu_codable_raw_init_8), crate::swift_entry_addr!(obuntu_codable_raw_init_9), crate::swift_entry_addr!(obuntu_codable_raw_init_10), crate::swift_entry_addr!(obuntu_codable_raw_init_11), crate::swift_entry_addr!(obuntu_codable_raw_init_12), crate::swift_entry_addr!(obuntu_codable_raw_init_13)]
}
crate::swift_entry!(obuntu_codable_host_path, host_path);
crate::swift_entry!(obuntu_codable_host_user_info, host_user_info);
crate::swift_entry!(obuntu_codable_host_keyed, host_keyed);
crate::swift_entry!(obuntu_codable_host_unkeyed, host_unkeyed);
crate::swift_entry!(obuntu_codable_host_single, host_single);
crate::swift_entry!(obuntu_codable_host_count, host_count);
crate::swift_entry!(obuntu_codable_host_at_end, host_at_end);
crate::swift_entry!(obuntu_codable_host_index, host_index);
crate::swift_entry!(obuntu_codable_host_nil, host_nil);
crate::swift_entry!(obuntu_codable_host_next_nil, host_next_nil);
crate::swift_entry!(obuntu_codable_host_any, host_any);
crate::swift_entry!(obuntu_codable_host_any_if_present, host_any_if_present);
crate::swift_entry!(obuntu_codable_host_nested_keyed, host_nested_keyed);
crate::swift_entry!(obuntu_codable_host_nested_unkeyed, host_nested_unkeyed);
crate::swift_entry!(obuntu_codable_host_super, host_super);
crate::swift_entry!(obuntu_codable_standard_init, standard_init);
crate::swift_entry!(obuntu_codable_keyed_init, keyed_init);
crate::swift_entry!(obuntu_codable_keyed_path, keyed_path);
crate::swift_entry!(obuntu_codable_keyed_all_keys, keyed_all_keys);
crate::swift_entry!(obuntu_codable_keyed_contains, keyed_contains);
crate::swift_entry!(obuntu_codable_keyed_nil, keyed_nil);
crate::swift_entry!(obuntu_codable_keyed_any, keyed_any);
crate::swift_entry!(obuntu_codable_keyed_any_if_present, keyed_any_if_present);
crate::swift_entry!(obuntu_codable_keyed_nested, keyed_nested);
crate::swift_entry!(obuntu_codable_keyed_nested_unkeyed, keyed_nested_unkeyed);
crate::swift_entry!(obuntu_codable_keyed_super, keyed_super);
crate::swift_entry!(obuntu_codable_proto_keyed_any, proto_keyed_any);
crate::swift_entry!(obuntu_codable_proto_keyed_any_if_present, proto_keyed_any_if_present);
crate::swift_entry!(obuntu_codable_proto_keyed_nested, proto_keyed_nested);
crate::swift_entry!(obuntu_codable_proto_keyed_super_default, proto_keyed_super_default);
crate::swift_entry!(obuntu_codable_default_keyed_any_if_present, default_keyed_any_if_present::<false>);
crate::swift_entry!(obuntu_codable_default_keyed_any_if_present_ext, default_keyed_any_if_present::<true>);
crate::swift_entry!(obuntu_codable_default_unkeyed_any_if_present, default_unkeyed_any_if_present::<false>);
crate::swift_entry!(obuntu_codable_default_unkeyed_any_if_present_ext, default_unkeyed_any_if_present::<true>);
crate::swift_entry!(obuntu_codable_no_wide, no_wide_integers);
