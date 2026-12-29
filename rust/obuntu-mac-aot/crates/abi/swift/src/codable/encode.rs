//! Encoding: the runtime's encoder for JSON and property lists, the containers apps write
//! into, and how standard types encode themselves.
//!
//! What has been written is a tree of [`Cell`]s, so containers handed out earlier can still
//! be written to after later ones.

use super::decode::user_info;
use super::errors;
use super::path::{Item, Path};
use super::protocols::{self, *};
use super::value::Value;
use crate::metadata::{self, MetadataResponse, KIND_OPTIONAL};
use crate::rt::*;
use crate::stdlib::{stdlib_types, SwiftString};
use crate::swiftcc::SwiftFrame;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{Arc, Mutex, OnceLock};

type Thrown = u64;

pub use super::decode::{Dates, Keys};

#[derive(Clone, Default)]
pub struct Settings {
    pub dates: Dates,
    pub keys: Keys,
    pub user_info: u64,
    pub is_plist: bool,
}

enum Slot {
    Empty,
    Leaf(Value),
    Array(Vec<Arc<Cell>>),
    Object(Vec<(String, Arc<Cell>)>),
}
struct Cell(Mutex<Slot>);

impl Cell {
    fn new(s: Slot) -> Arc<Cell> {
        Arc::new(Cell(Mutex::new(s)))
    }
    fn set(&self, v: Value) {
        *self.0.lock().unwrap() = Slot::Leaf(v);
    }
    /// None when nothing was written.
    fn value(&self) -> Option<Value> {
        // A container that was asked for but not written to is still an empty container.
        match &*self.0.lock().unwrap() {
            Slot::Empty => None,
            Slot::Leaf(v) => Some(v.clone()),
            Slot::Array(a) => Some(Value::Array(a.iter().map(|c| c.value().unwrap_or(Value::Object(Vec::new()))).collect())),
            Slot::Object(o) => Some(Value::Object(o.iter().map(|(k, c)| (k.clone(), c.value().unwrap_or(Value::Object(Vec::new())))).collect())),
        }
    }
}

/// A place being written to.
#[derive(Clone)]
struct Node {
    cell: Arc<Cell>,
    settings: Arc<Settings>,
    path: Path,
}

impl Node {
    fn child(&self, cell: Arc<Cell>, item: Item) -> Node {
        Node { cell, settings: self.settings.clone(), path: self.path.then(item) }
    }
    /// The place for `key`; writing a key again replaces its value.
    fn at_key(&self, key: Item) -> Node {
        let name = if self.settings.keys == Keys::SnakeCase { to_snake_case(&key.text) } else { key.text.clone() };
        let cell = Cell::new(Slot::Empty);
        if let Slot::Object(o) = &mut *self.cell.0.lock().unwrap() {
            match o.iter_mut().find(|(k, _)| *k == name) {
                Some((_, c)) => *c = cell.clone(),
                None => o.push((name, cell.clone())),
            }
        }
        self.child(cell, key)
    }
    fn next(&self) -> Node {
        let cell = Cell::new(Slot::Empty);
        let mut i = 0;
        if let Slot::Array(a) = &mut *self.cell.0.lock().unwrap() {
            i = a.len();
            a.push(cell.clone());
        }
        self.child(cell, Item::index(i))
    }
    fn make_object(&self) {
        let mut s = self.cell.0.lock().unwrap();
        if !matches!(*s, Slot::Object(_)) {
            *s = Slot::Object(Vec::new());
        }
    }
    fn make_array(&self) {
        let mut s = self.cell.0.lock().unwrap();
        if !matches!(*s, Slot::Array(_)) {
            *s = Slot::Array(Vec::new());
        }
    }
}

/// `oneTwoURL` as `one_two_url`.
pub fn to_snake_case(s: &str) -> String {
    let c: Vec<char> = s.chars().collect();
    let mut out = String::new();
    for i in 0..c.len() {
        if c[i].is_uppercase() && i > 0 && c[i - 1] != '_' {
            let ends_word = c.get(i + 1).is_some_and(|n| n.is_lowercase());
            if !c[i - 1].is_uppercase() || ends_word {
                out.push('_');
            }
        }
        out.extend(c[i].to_lowercase());
    }
    out
}

/// A floating-point number as Swift writes it, without the `.0` of a whole one.
fn number(v: f64, short: String) -> String {
    let a = v.abs();
    if a == 0.0 || (1e-4..1e16).contains(&a) {
        return short;
    }
    let e = format!("{v:e}");
    // Rust formats the shortest digits either way; take a `Float`'s from its own.
    let (m, x) = e.split_once('e').unwrap_or((&e, "0"));
    let m = if short.len() < e.len() { short.split('e').next().unwrap_or(m) } else { m };
    let x: i32 = x.parse().unwrap_or(0);
    format!("{m}e{}{:02}", if x < 0 { '-' } else { '+' }, x.abs())
}

/// The primitive `n` whose registers start at integer argument `at`.
fn argument(f: &SwiftFrame, n: usize, at: usize) -> Result<Value, f64> {
    let w = f.arg(at);
    match PRIMS[n].1 {
        Prim::Bool => Ok(Value::Bool(w & 1 != 0)),
        Prim::String => Ok(Value::String(SwiftString { count_and_flags: w, object: f.arg(at + 1) }.to_utf8_string())),
        Prim::Double => real(f.f64_arg(0), false),
        Prim::Float => real(f32::from_bits(f.xmm[0] as u32) as f64, true),
        Prim::Int(size, signed) => Ok(whole(w, size, signed)),
    }
}
fn whole(w: u64, size: u8, signed: bool) -> Value {
    let shift = 64 - 8 * size as u32;
    Value::Number(if signed { ((w << shift) as i64 >> shift).to_string() } else { (w << shift >> shift).to_string() })
}
fn real(v: f64, single: bool) -> Result<Value, f64> {
    if !v.is_finite() {
        return Err(v);
    }
    let a = v.abs();
    if single && !(a == 0.0 || (1e-4..1e16).contains(&a)) {
        let e = format!("{:e}", v as f32);
        return Ok(Value::Number(number(v, e)));
    }
    Ok(Value::Number(number(v, if single { (v as f32).to_string() } else { v.to_string() })))
}
/// The optional primitive `n` whose registers start at `at`; None for `nil`.
fn optional_argument(f: &SwiftFrame, n: usize, at: usize) -> Option<Result<Value, f64>> {
    let (w, x) = (f.arg(at), f.arg(at + 1));
    match PRIMS[n].1 {
        Prim::Bool => (w & 0xff != 2).then(|| Ok(Value::Bool(w & 1 != 0))),
        Prim::String => (x != 0).then(|| argument(f, n, at)),
        Prim::Double => (x & 1 == 0).then(|| real(f64::from_bits(w), false)),
        Prim::Float => (w >> 32 & 1 == 0).then(|| real(f32::from_bits(w as u32) as f64, true)),
        Prim::Int(8, signed) => (x & 1 == 0).then(|| Ok(whole(w, 8, signed))),
        Prim::Int(size, signed) => (w >> (8 * size) & 1 == 0).then(|| Ok(whole(w, size, signed))),
    }
}
/// The primitive `n` in memory at `p`.
fn stored(p: u64, n: usize) -> Result<Value, f64> {
    match PRIMS[n].1 {
        Prim::Bool => Ok(Value::Bool(rd8(p) & 1 != 0)),
        Prim::String => Ok(Value::String(SwiftString { count_and_flags: rd64(p), object: rd64(p + 8) }.to_utf8_string())),
        Prim::Double => real(f64::from_bits(rd64(p)), false),
        Prim::Float => real(f32::from_bits(rd32(p)) as f64, true),
        Prim::Int(8, s) => Ok(whole(rd64(p), 8, s)),
        Prim::Int(4, s) => Ok(whole(rd32(p) as u64, 4, s)),
        Prim::Int(2, s) => Ok(whole(unsafe { *(p as *const u16) } as u64, 2, s)),
        Prim::Int(_, s) => Ok(whole(rd8(p) as u64, 1, s)),
    }
}
fn put(node: &Node, v: Result<Value, f64>) -> Result<(), Thrown> {
    match v {
        Ok(v) => {
            node.cell.set(v);
            Ok(())
        }
        Err(v) => {
            let what = format!("Unable to encode {}.{} directly in JSON.", "Double", if v.is_nan() { "nan" } else { "infinity" });
            Err(errors::invalid_value(&v as *const f64 as u64, prim_type(2), &node.path, &what))
        }
    }
}
fn prim_index(ty: u64) -> Option<usize> {
    // `CGFloat` is written as the double it is.
    let ty = if is(ty, "12CoreGraphics7CGFloatV") { prim_type(2) } else { ty };
    (0..PRIMS.len()).find(|&n| prim_type(n) == ty)
}
/// The integer words before the key, or the witness table's `Self`, in calls about primitive `n`.
fn value_words(n: usize) -> usize {
    words(PRIMS[n].1)
}
fn finish(f: &mut SwiftFrame, r: Result<(), Thrown>) {
    f.error = r.err().unwrap_or(0);
}

// --- The runtime's encoder ---

fn host_class() -> &'static BoxClass<Node> {
    static C: OnceLock<BoxClass<Node>> = OnceLock::new();
    C.get_or_init(|| BoxClass::new("_DocumentEncoder"))
}
/// The runtime's `Encoder`, also its unkeyed and single-value containers, and their tables.
fn host_type() -> &'static (u64, [u64; 3]) {
    static T: OnceLock<(u64, [u64; 3])> = OnceLock::new();
    T.get_or_init(|| {
        let md = reference_struct("_DocumentEncoder", "10Foundation16_DocumentEncoderV");
        let d = descriptor_of(md);
        let protos = [encoder(), unkeyed_encoding(), single_value_encoding()];
        let descs = protos.map(|p| p.current_descriptor());
        crate::conformance::define(d, descs[0], None, |_| slots(encoder()));
        crate::conformance::define(d, descs[1], None, |_| slots(unkeyed_encoding()));
        crate::conformance::define(d, descs[2], None, |_| slots(single_value_encoding()));
        (md, descs.map(|pd| conforms(md, pd)))
    })
}
const AS_ENCODER: usize = 0;
const AS_UNKEYED: usize = 1;
const AS_SINGLE: usize = 2;

fn slots(p: &Proto) -> Vec<(usize, u64)> {
    p.names().filter_map(|(name, slot)| host_witness(name).map(|w| (slot, w as u64))).collect()
}
fn host_witness(name: &str) -> Option<usize> {
    if let Some(n) = PRIMS.iter().position(|(t, _)| encode_name(t) == name) {
        return Some(host_write_entries()[n]);
    }
    Some(match name {
        CODING_PATH => crate::swift_entry_addr!(obuntu_codable_enc_path),
        "8userInfoSDys010CodingUserC3KeyVypGvg" => crate::swift_entry_addr!(obuntu_codable_enc_user_info),
        n if n.starts_with("9container7keyedBy") => crate::swift_entry_addr!(obuntu_codable_enc_keyed),
        n if n.starts_with("16unkeyedContainer") => crate::swift_entry_addr!(obuntu_codable_enc_unkeyed),
        n if n.starts_with("20singleValueContainer") => crate::swift_entry_addr!(obuntu_codable_enc_single),
        "5countSivg" => crate::swift_entry_addr!(obuntu_codable_enc_count),
        "9encodeNilyyKF" => crate::swift_entry_addr!(obuntu_codable_enc_nil),
        ENCODE_ANY => crate::swift_entry_addr!(obuntu_codable_enc_any),
        n if n.starts_with("06nestedC07keyedBy") => crate::swift_entry_addr!(obuntu_codable_enc_nested_keyed),
        n if n.starts_with("06nestedaC0") => crate::swift_entry_addr!(obuntu_codable_enc_nested_unkeyed),
        n if n.starts_with("12superEncoder") => crate::swift_entry_addr!(obuntu_codable_enc_super),
        _ => return None,
    })
}
fn put_host(out: u64, node: Node, table: usize) {
    let (md, tables) = host_type();
    wr64(out, host_class().make(node));
    wr64(out + 24, *md);
    wr64(out + 32, tables[table]);
}
fn host(f: &SwiftFrame) -> &'static Node {
    host_class().get(rd64(f.self_)).unwrap_or_else(|| fatal("an encoder lost its document"))
}
/// Where a container writes next: itself, or for an unkeyed one a new element.
fn target(f: &SwiftFrame, table_at: usize) -> Node {
    if f.arg(table_at) == host_type().1[AS_UNKEYED] { host(f).next() } else { host(f).clone() }
}

extern "C" fn host_write<const N: usize>(f: &mut SwiftFrame) {
    let r = put(&target(f, value_words(N) + 1), argument(f, N, 0));
    finish(f, r);
}
extern "C" fn enc_nil(f: &mut SwiftFrame) {
    target(f, 1).cell.set(Value::Null);
    f.error = 0;
}
/// `encode(_:)`: `(value, T, T: Encodable, Self, table)`.
extern "C" fn enc_any(f: &mut SwiftFrame) {
    let r = encode_into(&target(f, 4), f.arg(0), f.arg(1), f.arg(2));
    finish(f, r);
}
extern "C" fn enc_path(f: &mut SwiftFrame) {
    f.ret1(host(f).path.to_swift());
}
extern "C" fn enc_user_info(f: &mut SwiftFrame) {
    f.ret1(user_info(host(f).settings.user_info));
}
fn put_keyed_container(out: u64, node: Node, k: u64, k_wt: u64) {
    let raw = keyed_class().make(Keyed::Own(node));
    let ext_init = crate::stdlib::external_stdlib().keyed_enc_init;
    if ext_init != 0 {
        let c_md = crate::gtype::access(host_keyed_descriptor(), [k as usize, k_wt as usize, 0]).value as u64;
        let c_wt = conforms(c_md, keyed_encoding().current_descriptor());
        let mut raw_val = raw;
        call(ext_init, 0, out, &[&mut raw_val as *mut u64 as u64, k, c_md, c_wt]);
    } else {
        wr64(out, raw);
    }
}
extern "C" fn enc_keyed(f: &mut SwiftFrame) {
    let n = host(f);
    n.make_object();
    put_keyed_container(f.indirect, n.clone(), f.arg(1), f.arg(2));
}
extern "C" fn enc_unkeyed(f: &mut SwiftFrame) {
    let n = host(f);
    n.make_array();
    put_host(f.indirect, n.clone(), AS_UNKEYED);
}
extern "C" fn enc_single(f: &mut SwiftFrame) {
    put_host(f.indirect, host(f).clone(), AS_SINGLE);
}
extern "C" fn enc_count(f: &mut SwiftFrame) {
    let n = match &*host(f).cell.0.lock().unwrap() {
        Slot::Array(a) => a.len(),
        _ => 0,
    };
    f.ret1(n as u64);
}
extern "C" fn enc_nested_keyed(f: &mut SwiftFrame) {
    let n = host(f).next();
    n.make_object();
    put_keyed_container(f.indirect, n, f.arg(1), f.arg(2));
}
extern "C" fn enc_nested_unkeyed(f: &mut SwiftFrame) {
    let n = host(f).next();
    n.make_array();
    put_host(f.indirect, n, AS_UNKEYED);
}
extern "C" fn enc_super(f: &mut SwiftFrame) {
    put_host(f.indirect, host(f).next(), AS_ENCODER);
}

// --- Encoding any type ---

fn encode_into(node: &Node, value: u64, ty: u64, table: u64) -> Result<(), Thrown> {
    if let Some(r) = standard(node, value, ty) {
        return r;
    }
    let table = if table < 0x1000 { conforms(ty, encodable().current_descriptor()) } else { table };
    if table == 0 {
        fatal(&format!("{} is not encodable", type_name(ty)));
    }
    let e = alloc(40, 7);
    put_host(e, node.clone(), AS_ENCODER);
    let thrown = call(encodable().witness(table, "6encode2toys7Encoder_p_tKF"), value, 0, &[e, ty, table]).error;
    protocols::close(e);
    dealloc(e);
    if thrown == 0 { Ok(()) } else { Err(thrown) }
}

fn is(ty: u64, name: &str) -> bool {
    metadata::lookup_known_mangled_type(name).is_some_and(|t| t as u64 == ty)
}

/// Types whose own `encode(to:)` would do nothing but this. None for the others.
fn standard(node: &Node, value: u64, ty: u64) -> Option<Result<(), Thrown>> {
    if let Some(n) = prim_index(ty) {
        return Some(put(node, stored(value, n)));
    }
    if kind(ty) == KIND_OPTIONAL {
        let wrapped = metadata::optional_elem_meta(ty as *const c_void) as u64;
        if is_nil(wrapped, value) {
            node.cell.set(Value::Null);
            return Some(Ok(()));
        }
        return Some(encode_into(node, value, wrapped, 0));
    }
    let d = descriptor_of(ty);
    if is_array_desc(d) {
        node.make_array();
        let of = generic_arg(ty, 0);
        let storage = rd64(value);
        return Some(elements(storage, of).into_iter().try_for_each(|p| encode_into(&node.next(), p, of, 0)));
    }
    if is_set_desc(d) {
        node.make_array();
        let of = generic_arg(ty, 0);
        return Some(crate::hash_table::set_elements(rd64(value), of).into_iter().try_for_each(|p| encode_into(&node.next(), p, of, 0)));
    }
    if is_dict_desc(d) {
        return Some(dictionary(node, value, ty));
    }
    let text = |s: String| {
        node.cell.set(Value::String(s));
        Ok(())
    };
    Some(if is(ty, "10Foundation4DateV") {
        date(node, value)
    } else if is(ty, "10Foundation3URLV") {
        let u = crate::foundation_overlay::SwiftURL { nsurl: rd64(value) as *mut c_void };
        text(u.absolute_string())
    } else if is(ty, "10Foundation4UUIDV") {
        let b: [u8; 16] = unsafe { *(value as *const [u8; 16]) };
        let h: String = b.iter().map(|x| format!("{x:02X}")).collect();
        text(format!("{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..]))
    } else if is(ty, "10Foundation4DataV") {
        let d = crate::data_overlay::SwiftData { w0: rd64(value), w1: rd64(value + 8) }.to_vec();
        node.cell.set(if node.settings.is_plist { Value::Data(d) } else { Value::String(crate::data_overlay::base64(&d)) });
        Ok(())
    } else if protocols::is_decimal(ty) {
        let dec = unsafe { *(value as *const crate::foundation_overlay::SwiftDecimal) };
        node.cell.set(Value::Number(format!("{}", dec.to_f64())));
        Ok(())
    } else if let Some(pairs) = protocols::geometry(ty) {
        let pair = |node: &Node, at: u64| {
            node.make_array();
            (0..2).try_for_each(|i| encode_into(&node.next(), at + 8 * i, prim_type(2), 0))
        };
        if pairs == 1 {
            return Some(pair(node, value));
        }
        node.make_array();
        (0..pairs).try_for_each(|i| pair(&node.next(), value + 16 * i))
    } else {
        return None;
    })
}

/// Addresses of an array's elements.
fn elements(storage: u64, of: u64) -> Vec<u64> {
    if obuntu_abi_objc::runtime::is_objc_instance((storage & 0x00ff_ffff_ffff_fff8) as *const c_void) {
        fatal("an array to encode is still an Objective-C one");
    }
    let base = storage & 0x00ff_ffff_ffff_fff8;
    (0..rd64(base + 16)).map(|i| base + 32 + i * stride_of(of) as u64).collect()
}

fn dictionary(node: &Node, value: u64, ty: u64) -> Result<(), Thrown> {
    let (k, v) = (generic_arg(ty, 0), generic_arg(ty, 1));
    let table = crate::hash_table::Table::at(rd64(value), k, v, 0);
    let keyed = is_string_meta(k) || is_int_meta(k);
    if keyed { node.make_object() } else { node.make_array() }
    for b in table.occupied() {
        let (key, value) = (table.key_at(b), table.value_at(b));
        if keyed {
            // A dictionary's keys are data: no key strategy applies to them.
            let name = match prim_index(k).map(|n| stored(key, n)) {
                Some(Ok(Value::String(s) | Value::Number(s))) => s,
                _ => String::new(),
            };
            let cell = Cell::new(Slot::Empty);
            if let Slot::Object(o) = &mut *node.cell.0.lock().unwrap() {
                o.push((name.clone(), cell.clone()));
            }
            encode_into(&node.child(cell, Item::named(&name)), value, v, 0)?;
        } else {
            encode_into(&node.next(), key, k, 0)?;
            encode_into(&node.next(), value, v, 0)?;
        }
    }
    Ok(())
}

const REFERENCE: f64 = 978_307_200.0;

fn date(node: &Node, value: u64) -> Result<(), Thrown> {
    let t = f64::from_bits(rd64(value));
    let text = |s: String| {
        node.cell.set(Value::String(s));
        Ok(())
    };
    match node.settings.dates {
        _ if node.settings.is_plist => {
            node.cell.set(Value::Date(t));
            Ok(())
        }
        Dates::Deferred => put(node, real(t, false)),
        Dates::Seconds => put(node, real(t + REFERENCE, false)),
        Dates::Milliseconds => put(node, real((t + REFERENCE) * 1000.0, false)),
        Dates::Iso8601 => text(super::dates::format(t + REFERENCE)),
        Dates::Formatted(formatter) => text(super::dates::with_formatter(formatter, t)),
        Dates::Custom(function, context) => {
            let e = alloc(40, 7);
            put_host(e, node.clone(), AS_ENCODER);
            let thrown = call(function, context, 0, &[value, e]).error;
            protocols::close(e);
            dealloc(e);
            if thrown == 0 { Ok(()) } else { Err(thrown) }
        }
    }
}

// --- Standard types given an encoder ---

/// `encode(to:)` of every standard type: `(encoder, Self, table)`, borrowing the encoder.
extern "C" fn standard_encode(f: &mut SwiftFrame) {
    let ty = f.arg(1);
    let r = to_encoder(f.arg(0), f.self_, ty);
    finish(f, r);
}
fn to_encoder(encoder_at: u64, value: u64, ty: u64) -> Result<(), Thrown> {
    let (e, md, table) = protocols::open(encoder_at);
    if md == host_type().0 {
        let n = host_class().get(rd64(e)).unwrap_or_else(|| fatal("an encoder lost its document"));
        return standard(n, value, ty).unwrap_or_else(|| fatal(&format!("{} is not a standard encodable type", type_name(ty))));
    }
    // An encoder of the app's own: through its containers.
    let c = alloc(40, 7);
    let is_array = is_array_desc(descriptor_of(ty));
    let name = if is_array { "16unkeyedContainers015UnkeyedEncodingC0_pyF" } else { "20singleValueContainers06Singlec8EncodingD0_pyF" };
    call(encoder().witness(table, name), e, c, &[md, table]);
    let (v, t, w) = protocols::open(c);
    let thrown = if is_array {
        let of = generic_arg(ty, 0);
        let inner = conforms(of, encodable().current_descriptor());
        let f = unkeyed_encoding().witness(w, ENCODE_ANY);
        elements(rd64(value), of).into_iter().map(|p| call(f, v, 0, &[p, of, inner, t, w]).error).find(|&e| e != 0).unwrap_or(0)
    } else if protocols::is_decimal(ty) {
        let dec = unsafe { *(value as *const crate::foundation_overlay::SwiftDecimal) };
        let f = single_value_encoding().witness(w, &encode_name("Sd"));
        call_fp(f, v, 0, &[t, w], &[dec.to_f64()]).error
    } else if let Some(n) = prim_index(ty) {
        let f = single_value_encoding().witness(w, &encode_name(PRIMS[n].0));
        match PRIMS[n].1 {
            Prim::Double => call_fp(f, v, 0, &[t, w], &[f64::from_bits(rd64(value))]).error,
            Prim::Float => call_fp(f, v, 0, &[t, w], &[f64::from_bits(rd32(value) as u64)]).error,
            Prim::String => call(f, v, 0, &[rd64(value), rd64(value + 8), t, w]).error,
            Prim::Bool | Prim::Int(1, _) => call(f, v, 0, &[rd8(value) as u64, t, w]).error,
            Prim::Int(2, _) => call(f, v, 0, &[unsafe { *(value as *const u16) } as u64, t, w]).error,
            Prim::Int(4, _) => call(f, v, 0, &[rd32(value) as u64, t, w]).error,
            Prim::Int(..) => call(f, v, 0, &[rd64(value), t, w]).error,
        }
    } else if kind(ty) == KIND_OPTIONAL {
        let wrapped = metadata::optional_elem_meta(ty as *const c_void) as u64;
        if is_nil(wrapped, value) {
            call(single_value_encoding().witness(w, "9encodeNilyyKF"), v, 0, &[t, w]).error
        } else {
            call(single_value_encoding().witness(w, ENCODE_ANY), v, 0, &[value, wrapped, conforms(wrapped, encodable().current_descriptor()), t, w]).error
        }
    } else {
        fatal(&format!("encoding {} to an encoder of the app's own is not supported", type_name(ty)))
    };
    protocols::close(c);
    dealloc(c);
    if thrown == 0 { Ok(()) } else { Err(thrown) }
}

/// `encode(to:)` called directly on an array or set, `self` being its storage:
/// `(encoder, Element, ...)`.
extern "C" fn collection_encode<const SET: bool>(f: &mut SwiftFrame) {
    let of = f.arg(1);
    let storage = [f.self_];
    let ty = if SET {
        crate::stdlib::ma_set(0, of as *const c_void, crate::hash_table::hashable(of) as usize).value as u64
    } else {
        array_of(of)
    };
    let r = to_encoder(f.arg(0), storage.as_ptr() as u64, ty);
    finish(f, r);
}
crate::swift_entry!(obuntu_codable_enc_array, collection_encode::<false>);
crate::swift_entry!(obuntu_codable_enc_set, collection_encode::<true>);

/// `encode(to:)` of a `RawRepresentable` whose raw value is primitive `N`:
/// `(encoder, Self, Self: Encodable, Self: RawRepresentable)`.
extern "C" fn raw_encode<const N: usize>(f: &mut SwiftFrame) {
    let (ty, table) = (f.arg(1), f.arg(3));
    let raw = alloc(16, 7);
    call(crate::stdlib_collections::raw_value_getter(table), f.self_, raw, &[ty, table]);
    let r = to_encoder(f.arg(0), raw, prim_type(N));
    destroy(prim_type(N), raw);
    dealloc(raw);
    finish(f, r);
}

// --- KeyedEncodingContainer ---

enum Keyed {
    Own(Node),
    /// A container of the app's: its type, `KeyedEncodingContainerProtocol` table and value.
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
    C.get_or_init(|| BoxClass::new("_KeyedEncodingContainerBox"))
}
fn keyed_descriptor() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| {
        fn build(desc: *const c_void, key: &[usize]) -> *const c_void {
            let mut words = [0; 4];
            words[..key.len()].copy_from_slice(key);
            metadata::alloc_type_metadata_with_vwt_args(metadata::make_class_existential_vwt(8), metadata::KIND_STRUCT, desc, words)
        }
        let d = crate::gtype::struct_descriptor(crate::gtype::module_descriptor("Swift"), "KeyedEncodingContainer", 1, &[(0, coding_key().descriptor)], 0, build);
        metadata::register_host_generic_name("s22KeyedEncodingContainerV", d as *const c_void);
        d
    })
}
extern "C" fn keyed_accessor(_request: usize, key: usize, table: usize) -> MetadataResponse {
    crate::gtype::access(keyed_descriptor(), [key, table, 0])
}
fn keyed_self(f: &SwiftFrame) -> &'static Keyed {
    keyed_class().get(rd64(f.self_)).unwrap_or_else(|| fatal("a keyed container lost its contents"))
}
fn at_key(node: &Node, key: u64, md: u64) -> Node {
    let (k, table) = (generic_arg(md, 0), generic_arg(md, 1));
    node.at_key(Item::of_key(key, k, table))
}
/// Passes a call on to the app's container; `n` integer words before `Self` are the same.
fn pass_on(f: &mut SwiftFrame, name: &str, (ty, table, value): (u64, u64, u64), args: &[u64]) {
    let mut all = args.to_vec();
    all.extend([ty, table]);
    let fps = [f.f64_arg(0)];
    let r = call_fp(keyed_encoding().witness(table, name), value, f.indirect, &all, &fps);
    f.ret4(r.ints[0], r.ints[1], r.ints[2], r.ints[3]);
    f.error = r.error;
}

/// `encode(_:forKey:)` of primitive `N`: `(value, key, KeyedEncodingContainer<K>)`.
extern "C" fn keyed_write<const N: usize>(f: &mut SwiftFrame) {
    let w = value_words(N);
    match keyed_self(f) {
        Keyed::Own(node) => {
            let r = put(&at_key(node, f.arg(w), f.arg(w + 1)), argument(f, N, 0));
            finish(f, r);
        }
        &Keyed::App(ty, table, value) => {
            let args: Vec<u64> = (0..=w).map(|i| f.arg(i)).collect();
            pass_on(f, &keyed_encode_name(PRIMS[N].0, "_0G0QztKF"), (ty, table, value), &args);
        }
    }
}
extern "C" fn keyed_write_if_present<const N: usize>(f: &mut SwiftFrame) {
    let w = optional_words(PRIMS[N].1);
    match keyed_self(f) {
        Keyed::Own(node) => {
            let r = optional_argument(f, N, 0).map_or(Ok(()), |v| put(&at_key(node, f.arg(w), f.arg(w + 1)), v));
            finish(f, r);
        }
        &Keyed::App(ty, table, value) => {
            let args: Vec<u64> = (0..=w).map(|i| f.arg(i)).collect();
            pass_on(f, &keyed_encode_if_present_name(PRIMS[N].0, "_0I0QztKF"), (ty, table, value), &args);
        }
    }
}
/// `encode(_:forKey:)`: `(value, key, KeyedEncodingContainer<K>, T, T: Encodable)`.
extern "C" fn keyed_any(f: &mut SwiftFrame) {
    let (from, key, t, t_table) = (f.arg(0), f.arg(1), f.arg(3), f.arg(4));
    match keyed_self(f) {
        Keyed::Own(node) => {
            let r = encode_into(&at_key(node, key, f.arg(2)), from, t, t_table);
            finish(f, r);
        }
        &Keyed::App(ty, table, value) => pass_on(f, KEYED_ENCODE_ANY, (ty, table, value), &[from, key, t, t_table]),
    }
}
extern "C" fn keyed_any_if_present(f: &mut SwiftFrame) {
    let (from, key, t, t_table) = (f.arg(0), f.arg(1), f.arg(3), f.arg(4));
    match keyed_self(f) {
        Keyed::Own(node) => {
            let r = if is_nil(t, from) { Ok(()) } else { encode_into(&at_key(node, key, f.arg(2)), from, t, t_table) };
            finish(f, r);
        }
        &Keyed::App(ty, table, value) => pass_on(f, KEYED_ENCODE_ANY_IF_PRESENT, (ty, table, value), &[from, key, t, t_table]),
    }
}
extern "C" fn keyed_nil(f: &mut SwiftFrame) {
    let key = f.arg(0);
    match keyed_self(f) {
        Keyed::Own(node) => {
            at_key(node, key, f.arg(1)).cell.set(Value::Null);
            f.error = 0;
        }
        &Keyed::App(ty, table, value) => pass_on(f, "9encodeNil6forKeyy0H0Qz_tKF", (ty, table, value), &[key]),
    }
}
/// `KeyedEncodingContainer<K>.init<C: KeyedEncodingContainerProtocol>(_ container: C) where C.Key == K`:
/// `(container, K, C, C: KeyedEncodingContainerProtocol)` — Swift omits `K: CodingKey`
/// because `C: KeyedEncodingContainerProtocol` already implies `C.Key == K: CodingKey`.
extern "C" fn keyed_init(f: &mut SwiftFrame) {
    let (from, ty, table) = (f.arg(0), f.arg(2), f.arg(3));
    let value = alloc(size_of(ty).max(1), align_mask_of(ty));
    init_take(ty, value, from);
    wr64(f.indirect, keyed_class().make(Keyed::App(ty, table, value)));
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
            "_HostKeyedEncodingContainer",
            1,
            &[(0, coding_key().current_descriptor())],
            0,
            build,
        );
        crate::conformance::define(d, keyed_encoding().current_descriptor(), None, |ty| {
            let p = keyed_encoding();
            let mut out = vec![
                (p.slot("_$ss30KeyedEncodingContainerProtocolP3KeyAB_s06CodingE0Tn"), generic_arg(ty, 1)),
                (p.slot("_$s3Keys30KeyedEncodingContainerProtocolPTl"), generic_arg(ty, 0)),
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
    if let Some(n) = PRIMS.iter().position(|(t, _)| keyed_encode_name(t, "_0G0QztKF") == name) {
        return Some(keyed_write_entries()[n]);
    }
    if let Some(n) = PRIMS.iter().position(|(t, _)| keyed_encode_if_present_name(t, "_0I0QztKF") == name) {
        return Some(keyed_write_if_present_entries()[n]);
    }
    if name.contains("Int128V") {
        return Some(super::decode::wide_default());
    }
    Some(match name {
        CODING_PATH => crate::swift_entry_addr!(obuntu_codable_enc_keyed_path),
        "9encodeNil6forKeyy0H0Qz_tKF" => crate::swift_entry_addr!(obuntu_codable_enc_keyed_nil),
        KEYED_ENCODE_ANY => crate::swift_entry_addr!(obuntu_codable_enc_proto_keyed_any),
        KEYED_ENCODE_ANY_IF_PRESENT => crate::swift_entry_addr!(obuntu_codable_enc_proto_keyed_any_if_present),
        KEYED_CONDITIONAL => crate::swift_entry_addr!(obuntu_codable_enc_default_keyed_conditional),
        "06nestedC07keyedBy6forKeys0abC0Vyqd__Gqd__m_0I0Qzts06CodingI0Rd__lF" => crate::swift_entry_addr!(obuntu_codable_enc_proto_keyed_nested),
        "013nestedUnkeyedC06forKeys0fbC0_p0H0Qz_tF" => crate::swift_entry_addr!(obuntu_codable_enc_keyed_nested_unkeyed),
        "12superEncoders0F0_pyF" => crate::swift_entry_addr!(obuntu_codable_enc_proto_keyed_super_default),
        "12superEncoder6forKeys0F0_p0H0Qz_tF" => crate::swift_entry_addr!(obuntu_codable_enc_keyed_super),
        _ => return None,
    })
}

extern "C" fn keyed_path(f: &mut SwiftFrame) {
    match keyed_self(f) {
        Keyed::Own(node) => f.ret1(node.path.to_swift()),
        &Keyed::App(ty, table, value) => pass_on(f, CODING_PATH, (ty, table, value), &[]),
    }
}
/// Protocol witness `encode(_:forKey:)`: `(value, key, T, T: Encodable, Self, Self_wt)`.
extern "C" fn proto_keyed_any(f: &mut SwiftFrame) {
    let (from, key, t, t_table, self_md) = (f.arg(0), f.arg(1), f.arg(2), f.arg(3), f.arg(4));
    match keyed_self(f) {
        Keyed::Own(node) => {
            let r = encode_into(&at_key(node, key, self_md), from, t, t_table);
            finish(f, r);
        }
        &Keyed::App(ty, table, value) => pass_on(f, KEYED_ENCODE_ANY, (ty, table, value), &[from, key, t, t_table]),
    }
}
/// Protocol witness `encodeIfPresent(_:forKey:)`: `(value?, key, T, T: Encodable, Self, Self_wt)`.
extern "C" fn proto_keyed_any_if_present(f: &mut SwiftFrame) {
    let (from, key, t, t_table, self_md) = (f.arg(0), f.arg(1), f.arg(2), f.arg(3), f.arg(4));
    match keyed_self(f) {
        Keyed::Own(node) => {
            let r = if is_nil(t, from) { Ok(()) } else { encode_into(&at_key(node, key, self_md), from, t, t_table) };
            finish(f, r);
        }
        &Keyed::App(ty, table, value) => pass_on(f, KEYED_ENCODE_ANY_IF_PRESENT, (ty, table, value), &[from, key, t, t_table]),
    }
}
/// Protocol witness `nestedContainer(keyedBy:forKey:)`: `(N.Type, key, N, N: CodingKey, Self, Self_wt)`.
extern "C" fn proto_keyed_nested(f: &mut SwiftFrame) {
    let (key, n_ty, n_table, self_md) = (f.arg(1), f.arg(2), f.arg(3), f.arg(4));
    match keyed_self(f) {
        Keyed::Own(node) => {
            let n = at_key(node, key, self_md);
            n.make_object();
            put_keyed_container(f.indirect, n, n_ty, n_table);
        }
        &Keyed::App(ty, table, value) => {
            pass_on(f, "06nestedC07keyedBy6forKeys0abC0Vyqd__Gqd__m_0I0Qzts06CodingI0Rd__lF", (ty, table, value), &[n_ty, key, n_ty, n_table]);
        }
    }
}
/// Protocol witness `superEncoder()`: `(Self, Self_wt)`.
extern "C" fn proto_keyed_super_default(f: &mut SwiftFrame) {
    match keyed_self(f) {
        Keyed::Own(node) => put_host(f.indirect, node.at_key(Item::named("super")), AS_ENCODER),
        &Keyed::App(ty, table, value) => pass_on(f, "12superEncoders0F0_pyF", (ty, table, value), &[]),
    }
}

/// `nestedContainer(keyedBy:forKey:)`: `(N.Type, key, KeyedEncodingContainer<K>, N, N: CodingKey)`.
extern "C" fn keyed_nested(f: &mut SwiftFrame) {
    let key = f.arg(1);
    match keyed_self(f) {
        Keyed::Own(node) => {
            let n = at_key(node, key, f.arg(2));
            n.make_object();
            put_keyed_container(f.indirect, n, f.arg(3), f.arg(4));
        }
        &Keyed::App(ty, table, value) => {
            let (n, n_table) = (f.arg(3), f.arg(4));
            pass_on(f, "06nestedC07keyedBy6forKeys0abC0Vyqd__Gqd__m_0I0Qzts06CodingI0Rd__lF", (ty, table, value), &[n, key, n, n_table]);
        }
    }
}
extern "C" fn keyed_nested_unkeyed(f: &mut SwiftFrame) {
    let key = f.arg(0);
    match keyed_self(f) {
        Keyed::Own(node) => {
            let n = at_key(node, key, f.arg(1));
            n.make_array();
            put_host(f.indirect, n, AS_UNKEYED);
        }
        &Keyed::App(ty, table, value) => pass_on(f, "013nestedUnkeyedC06forKeys0fbC0_p0H0Qz_tF", (ty, table, value), &[key]),
    }
}
extern "C" fn keyed_super(f: &mut SwiftFrame) {
    let key = f.arg(0);
    match keyed_self(f) {
        Keyed::Own(node) => put_host(f.indirect, at_key(node, key, f.arg(1)), AS_ENCODER),
        &Keyed::App(ty, table, value) => pass_on(f, "12superEncoder6forKeys0F0_p0H0Qz_tF", (ty, table, value), &[key]),
    }
}

// --- What app containers leave to the defaults ---

/// `encodeIfPresent(_:forKey:)` in terms of `encode`: `(value?, key, Self, table)`.
extern "C" fn default_keyed_if_present<const N: usize>(f: &mut SwiftFrame) {
    let p = PRIMS[N].1;
    let w = optional_words(p);
    let (key, ty, table) = (f.arg(w), f.arg(w + 1), f.arg(w + 2));
    let (a, b) = (f.arg(0), f.arg(1));
    f.error = 0;
    if optional_argument(f, N, 0).is_none() {
        return;
    }
    let g = keyed_encoding().witness(table, &keyed_encode_name(PRIMS[N].0, "_0G0QztKF"));
    f.error = match p {
        Prim::Double | Prim::Float => call_fp(g, f.self_, 0, &[key, ty, table], &[f64::from_bits(a)]).error,
        Prim::String => call(g, f.self_, 0, &[a, b, key, ty, table]).error,
        _ => call(g, f.self_, 0, &[a, key, ty, table]).error,
    };
}
/// Witness order (`EXT == false`): `(value?, key, T, T: Encodable, Self, table)`.
/// Protocol extension (`PsE`, `EXT == true`): `(value?, key, Self, T, table, T: Encodable)`.
extern "C" fn default_keyed_any_if_present<const EXT: bool>(f: &mut SwiftFrame) {
    let (from, key) = (f.arg(0), f.arg(1));
    let (t, t_table, ty, table) = if EXT {
        (f.arg(3), f.arg(5), f.arg(2), f.arg(4))
    } else {
        (f.arg(2), f.arg(3), f.arg(4), f.arg(5))
    };
    f.error = if is_nil(t, from) { 0 } else { call(keyed_encoding().witness(table, KEYED_ENCODE_ANY), f.self_, 0, &[from, key, t, t_table, ty, table]).error };
}
/// `encodeConditional(_:forKey:)` encodes the object like any other value.
extern "C" fn default_keyed_conditional<const EXT: bool>(f: &mut SwiftFrame) {
    let (from, key) = (f.arg(0), f.arg(1));
    let (t, t_table, ty, table) = if EXT {
        (f.arg(3), f.arg(5), f.arg(2), f.arg(4))
    } else {
        (f.arg(2), f.arg(3), f.arg(4), f.arg(5))
    };
    let object = [from];
    f.error = call(keyed_encoding().witness(table, KEYED_ENCODE_ANY), f.self_, 0, &[object.as_ptr() as u64, key, t, t_table, ty, table]).error;
}
extern "C" fn default_unkeyed_conditional<const EXT: bool>(f: &mut SwiftFrame) {
    let from = f.arg(0);
    let (t, t_table, ty, table) = if EXT {
        (f.arg(2), f.arg(4), f.arg(1), f.arg(3))
    } else {
        (f.arg(1), f.arg(2), f.arg(3), f.arg(4))
    };
    let object = [from];
    f.error = call(unkeyed_encoding().witness(table, ENCODE_ANY), f.self_, 0, &[object.as_ptr() as u64, t, t_table, ty, table]).error;
}

/// `encode(contentsOf:)`:
/// Witness (`EXT == false`): `(sequence, S, S: Sequence, (S.Element: Encodable,) Self, table)`.
/// Extension (`PsE`, `EXT == true`): `(sequence, Self, S, table, S: Sequence (, S.Element: Encodable))`.
extern "C" fn contents<const HAS_ENCODABLE: bool, const EXT: bool>(f: &mut SwiftFrame) {
    let value = f.arg(0);
    let (s, ty, table) = if EXT {
        (f.arg(2), f.arg(1), f.arg(3))
    } else {
        let at = 3 + HAS_ENCODABLE as usize;
        (f.arg(1), f.arg(at), f.arg(at + 1))
    };
    if !is_array_desc(descriptor_of(s)) {
        fatal(&format!("encoding the contents of {} is not supported", type_name(s)));
    }
    let of = generic_arg(s, 0);
    let inner = conforms(of, encodable().current_descriptor());
    let g = unkeyed_encoding().witness(table, ENCODE_ANY);
    f.error = elements(rd64(value), of).into_iter().map(|p| call(g, f.self_, 0, &[p, of, inner, ty, table]).error).find(|&e| e != 0).unwrap_or(0);
}
crate::swift_entry!(obuntu_codable_enc_contents, contents::<false, false>);
crate::swift_entry!(obuntu_codable_enc_contents_any, contents::<true, false>);
crate::swift_entry!(obuntu_codable_enc_contents_ext, contents::<false, true>);
crate::swift_entry!(obuntu_codable_enc_contents_any_ext, contents::<true, true>);

pub fn keyed_default(name: &str) -> usize {
    if name.contains("Int128V") {
        return super::decode::wide_default();
    }
    match name {
        KEYED_ENCODE_ANY_IF_PRESENT => crate::swift_entry_addr!(obuntu_codable_enc_default_any_if_present),
        KEYED_CONDITIONAL => crate::swift_entry_addr!(obuntu_codable_enc_default_keyed_conditional),
        _ => PRIMS.iter().position(|(t, _)| keyed_encode_if_present_name(t, "_0I0QztKF") == name).map_or(0, |n| default_keyed_if_present_enc_entries()[n]),
    }
}
pub fn unkeyed_default(name: &str) -> usize {
    match name {
        "6encode10contentsOfyqd___tKSTRd__SE7ElementRpd__lF" => crate::swift_entry_addr!(obuntu_codable_enc_contents_any),
        _ if name.starts_with("6encode10contentsOf") => crate::swift_entry_addr!(obuntu_codable_enc_contents),
        _ if name.contains("Int128V") => super::decode::wide_default(),
        CONDITIONAL => crate::swift_entry_addr!(obuntu_codable_enc_default_unkeyed_conditional),
        _ => 0,
    }
}

/// Encodes the value at `value`; Foundation wants something to have been written.
pub fn encode_document(value: u64, ty: u64, table: u64, settings: Settings) -> Result<Value, Thrown> {
    let node = Node { cell: Cell::new(Slot::Empty), settings: Arc::new(settings), path: Path::default() };
    encode_into(&node, value, ty, table)?;
    node.cell.value().ok_or_else(|| errors::invalid_value(value, ty, &node.path, &format!("Top-level {} did not encode any values.", type_name(ty))))
}

/// The standard types' `Encodable` conformance.
pub fn define_conformances() {
    let st = stdlib_types();
    let p = encodable().descriptor;
    let encode: crate::conformance::Witnesses = |_| vec![(1, crate::swift_entry_addr!(obuntu_codable_standard_encode) as u64)];
    fn parts(ty: u64) -> bool {
        let n = if is_dict_desc(descriptor_of(ty)) { 2 } else { 1 };
        (0..n).all(|i| conforms(generic_arg(ty, i), encodable().current_descriptor()) != 0)
    }
    fn wrapped(ty: u64) -> bool {
        conforms(metadata::optional_elem_meta(ty as *const c_void) as u64, encodable().current_descriptor()) != 0
    }
    for n in 0..PRIMS.len() {
        crate::conformance::define(descriptor_of(prim_type(n)), p, None, encode);
    }
    for d in [st.t_array.desc as u64, crate::array_ext::contiguous_array_desc() as u64, st.t_set.desc as u64, st.t_dict.desc as u64] {
        crate::conformance::define(d, p, Some(parts), encode);
    }
    crate::conformance::define(st.t_optional.desc as u64, p, Some(wrapped), encode);
    for name in protocols::FOUNDATION {
        if let Some(t) = metadata::lookup_known_mangled_type(name) {
            crate::conformance::define(descriptor_of(t as u64), p, None, encode);
        }
    }
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    let mut add = |name: String, at: usize| {
        syms.insert(Box::leak(name.into_boxed_str()), at);
    };
    let keyed = "_$ss22KeyedEncodingContainerV";
    let keyed_defaults = "_$ss30KeyedEncodingContainerProtocolPsE";
    for (n, (t, _)) in PRIMS.iter().enumerate() {
        add(format!("{keyed}{}", keyed_encode_name(t, "_xtKF")), keyed_write_entries()[n]);
        add(format!("{keyed}{}", keyed_encode_if_present_name(t, "_xtKF")), keyed_write_if_present_entries()[n]);
        add(format!("{keyed_defaults}{}", keyed_encode_if_present_name(t, "_0I0QztKF")), default_keyed_if_present_enc_entries()[n]);
        add(format!("_$sSYsSERz{t}8RawValueSYRtzrlE6encode2toys7Encoder_p_tKF"), raw_encode_entries()[n]);
    }
    for (name, _) in unkeyed_encoding().names().filter(|(n, _)| n.starts_with("6encode10contentsOf")) {
        let entry = if name == "6encode10contentsOfyqd___tKSTRd__SE7ElementRpd__lF" {
            crate::swift_entry_addr!(obuntu_codable_enc_contents_any_ext)
        } else {
            crate::swift_entry_addr!(obuntu_codable_enc_contents_ext)
        };
        add(format!("_$ss24UnkeyedEncodingContainerPsE{name}"), entry);
    }
    let wide = super::decode::wide_default();
    for t in ["s6Int128V", "s7UInt128V"] {
        add(format!("{keyed_defaults}{}", keyed_encode_name(t, "_0G0QztKF")), wide);
        add(format!("{keyed_defaults}{}", keyed_encode_if_present_name(t, "_0I0QztKF")), wide);
        add(format!("_$ss24UnkeyedEncodingContainerPsE{}", encode_name(t)), wide);
        add(format!("_$ss28SingleValueEncodingContainerPsE{}", encode_name(t)), wide);
    }
    add(format!("{keyed}Mn"), keyed_descriptor() as usize);
    add(format!("{keyed}Ma"), keyed_accessor as *const () as usize);
    add(format!("{keyed}yAByxGqd__c3KeyQyd__Rszs0abC8ProtocolRd__lufC"), crate::swift_entry_addr!(obuntu_codable_enc_keyed_init));
    add(format!("{keyed}6encode_6forKeyyqd___xtKSERd__lF"), crate::swift_entry_addr!(obuntu_codable_enc_keyed_any));
    add(format!("{keyed}15encodeIfPresent_6forKeyyqd__Sg_xtKSERd__lF"), crate::swift_entry_addr!(obuntu_codable_enc_keyed_any_if_present));
    add(format!("{keyed}9encodeNil6forKeyyx_tKF"), crate::swift_entry_addr!(obuntu_codable_enc_keyed_nil));
    add(format!("{keyed}06nestedC07keyedBy6forKeyAByqd__Gqd__m_xts06CodingH0Rd__lF"), crate::swift_entry_addr!(obuntu_codable_enc_keyed_nested));
    add(format!("{keyed}013nestedUnkeyedC06forKeys0ebC0_px_tF"), crate::swift_entry_addr!(obuntu_codable_enc_keyed_nested_unkeyed));
    add(format!("{keyed}12superEncoder6forKeys0E0_px_tF"), crate::swift_entry_addr!(obuntu_codable_enc_keyed_super));
    add(format!("{keyed_defaults}{KEYED_ENCODE_ANY_IF_PRESENT}"), crate::swift_entry_addr!(obuntu_codable_enc_default_any_if_present_ext));
    add(format!("{keyed_defaults}17encodeConditional_6forKeyyqd___0H0QztKRld__CSERd__lF"), crate::swift_entry_addr!(obuntu_codable_enc_default_keyed_conditional_ext));
    add("_$ss24UnkeyedEncodingContainerPsE17encodeConditionalyyqd__KRld__CSERd__lF".into(), crate::swift_entry_addr!(obuntu_codable_enc_default_unkeyed_conditional_ext));
    add("_$sSasSERzlE6encode2toys7Encoder_p_tKF".into(), crate::swift_entry_addr!(obuntu_codable_enc_array));
    add("_$sShsSERzrlE6encode2toys7Encoder_p_tKF".into(), crate::swift_entry_addr!(obuntu_codable_enc_set));
    // An optional is passed by address, with its own type.
    add("_$sSqsSERzlE6encode2toys7Encoder_p_tKF".into(), crate::swift_entry_addr!(obuntu_codable_standard_encode));
    let p = encodable().descriptor;
    for (t, _) in PRIMS {
        add(format!("_$s{t}SEsWP"), conforms(known_type(t), p) as usize);
    }
    for t in protocols::FOUNDATION {
        add(format!("_$s{t}SEAAMc"), crate::conformance::define(descriptor_of(known_type(t)), p, None, |_| Vec::new()) as usize);
    }
    for (name, mangled) in protocols::GEOMETRY {
        let d = crate::conformance::define_for_c_type(name, p, |_| vec![(1, crate::swift_entry_addr!(obuntu_codable_standard_encode) as u64)]);
        add(format!("_$s{mangled}SE12CoreGraphicsMc"), d as usize);
    }
    let st = stdlib_types();
    let conformance = |d: u64| crate::conformance::define(d, p, None, |_| Vec::new()) as usize;
    add("_$sSayxGSEsSERzlMc".into(), conformance(st.t_array.desc as u64));
    add("_$ss15ContiguousArrayVyxGSEsSERzlMc".into(), conformance(crate::array_ext::contiguous_array_desc() as u64));
    add("_$sShyxGSEsSERzrlMc".into(), conformance(st.t_set.desc as u64));
    add("_$sSDyxq_GSEsSERzSER_rlMc".into(), conformance(st.t_dict.desc as u64));
    add("_$sxSgSEsSERzlMc".into(), conformance(st.t_optional.desc as u64));
    if let Some(dec_ty) = metadata::lookup_known_mangled_type("So9NSDecimala") {
        crate::conformance::define(descriptor_of(dec_ty as u64), p, None, |_| vec![(1, crate::swift_entry_addr!(obuntu_codable_standard_encode) as u64)]);
    }
    let _ = crate::conformance::define_for_c_type("Decimal", p, |_| vec![(1, crate::swift_entry_addr!(obuntu_codable_standard_encode) as u64)]);
    let dec_c = crate::conformance::define_for_c_type("NSDecimal", p, |_| vec![(1, crate::swift_entry_addr!(obuntu_codable_standard_encode) as u64)]);
    add("_$sSo9NSDecimalaSE10FoundationMc".into(), dec_c as usize);
}

// --- Entry points ---

crate::swift_entry!(obuntu_codable_host_write_0, host_write::<0>);
crate::swift_entry!(obuntu_codable_host_write_1, host_write::<1>);
crate::swift_entry!(obuntu_codable_host_write_2, host_write::<2>);
crate::swift_entry!(obuntu_codable_host_write_3, host_write::<3>);
crate::swift_entry!(obuntu_codable_host_write_4, host_write::<4>);
crate::swift_entry!(obuntu_codable_host_write_5, host_write::<5>);
crate::swift_entry!(obuntu_codable_host_write_6, host_write::<6>);
crate::swift_entry!(obuntu_codable_host_write_7, host_write::<7>);
crate::swift_entry!(obuntu_codable_host_write_8, host_write::<8>);
crate::swift_entry!(obuntu_codable_host_write_9, host_write::<9>);
crate::swift_entry!(obuntu_codable_host_write_10, host_write::<10>);
crate::swift_entry!(obuntu_codable_host_write_11, host_write::<11>);
crate::swift_entry!(obuntu_codable_host_write_12, host_write::<12>);
crate::swift_entry!(obuntu_codable_host_write_13, host_write::<13>);
fn host_write_entries() -> [usize; 14] {
    [crate::swift_entry_addr!(obuntu_codable_host_write_0), crate::swift_entry_addr!(obuntu_codable_host_write_1), crate::swift_entry_addr!(obuntu_codable_host_write_2), crate::swift_entry_addr!(obuntu_codable_host_write_3), crate::swift_entry_addr!(obuntu_codable_host_write_4), crate::swift_entry_addr!(obuntu_codable_host_write_5), crate::swift_entry_addr!(obuntu_codable_host_write_6), crate::swift_entry_addr!(obuntu_codable_host_write_7), crate::swift_entry_addr!(obuntu_codable_host_write_8), crate::swift_entry_addr!(obuntu_codable_host_write_9), crate::swift_entry_addr!(obuntu_codable_host_write_10), crate::swift_entry_addr!(obuntu_codable_host_write_11), crate::swift_entry_addr!(obuntu_codable_host_write_12), crate::swift_entry_addr!(obuntu_codable_host_write_13)]
}
crate::swift_entry!(obuntu_codable_keyed_write_0, keyed_write::<0>);
crate::swift_entry!(obuntu_codable_keyed_write_1, keyed_write::<1>);
crate::swift_entry!(obuntu_codable_keyed_write_2, keyed_write::<2>);
crate::swift_entry!(obuntu_codable_keyed_write_3, keyed_write::<3>);
crate::swift_entry!(obuntu_codable_keyed_write_4, keyed_write::<4>);
crate::swift_entry!(obuntu_codable_keyed_write_5, keyed_write::<5>);
crate::swift_entry!(obuntu_codable_keyed_write_6, keyed_write::<6>);
crate::swift_entry!(obuntu_codable_keyed_write_7, keyed_write::<7>);
crate::swift_entry!(obuntu_codable_keyed_write_8, keyed_write::<8>);
crate::swift_entry!(obuntu_codable_keyed_write_9, keyed_write::<9>);
crate::swift_entry!(obuntu_codable_keyed_write_10, keyed_write::<10>);
crate::swift_entry!(obuntu_codable_keyed_write_11, keyed_write::<11>);
crate::swift_entry!(obuntu_codable_keyed_write_12, keyed_write::<12>);
crate::swift_entry!(obuntu_codable_keyed_write_13, keyed_write::<13>);
fn keyed_write_entries() -> [usize; 14] {
    [crate::swift_entry_addr!(obuntu_codable_keyed_write_0), crate::swift_entry_addr!(obuntu_codable_keyed_write_1), crate::swift_entry_addr!(obuntu_codable_keyed_write_2), crate::swift_entry_addr!(obuntu_codable_keyed_write_3), crate::swift_entry_addr!(obuntu_codable_keyed_write_4), crate::swift_entry_addr!(obuntu_codable_keyed_write_5), crate::swift_entry_addr!(obuntu_codable_keyed_write_6), crate::swift_entry_addr!(obuntu_codable_keyed_write_7), crate::swift_entry_addr!(obuntu_codable_keyed_write_8), crate::swift_entry_addr!(obuntu_codable_keyed_write_9), crate::swift_entry_addr!(obuntu_codable_keyed_write_10), crate::swift_entry_addr!(obuntu_codable_keyed_write_11), crate::swift_entry_addr!(obuntu_codable_keyed_write_12), crate::swift_entry_addr!(obuntu_codable_keyed_write_13)]
}
crate::swift_entry!(obuntu_codable_keyed_write_if_present_0, keyed_write_if_present::<0>);
crate::swift_entry!(obuntu_codable_keyed_write_if_present_1, keyed_write_if_present::<1>);
crate::swift_entry!(obuntu_codable_keyed_write_if_present_2, keyed_write_if_present::<2>);
crate::swift_entry!(obuntu_codable_keyed_write_if_present_3, keyed_write_if_present::<3>);
crate::swift_entry!(obuntu_codable_keyed_write_if_present_4, keyed_write_if_present::<4>);
crate::swift_entry!(obuntu_codable_keyed_write_if_present_5, keyed_write_if_present::<5>);
crate::swift_entry!(obuntu_codable_keyed_write_if_present_6, keyed_write_if_present::<6>);
crate::swift_entry!(obuntu_codable_keyed_write_if_present_7, keyed_write_if_present::<7>);
crate::swift_entry!(obuntu_codable_keyed_write_if_present_8, keyed_write_if_present::<8>);
crate::swift_entry!(obuntu_codable_keyed_write_if_present_9, keyed_write_if_present::<9>);
crate::swift_entry!(obuntu_codable_keyed_write_if_present_10, keyed_write_if_present::<10>);
crate::swift_entry!(obuntu_codable_keyed_write_if_present_11, keyed_write_if_present::<11>);
crate::swift_entry!(obuntu_codable_keyed_write_if_present_12, keyed_write_if_present::<12>);
crate::swift_entry!(obuntu_codable_keyed_write_if_present_13, keyed_write_if_present::<13>);
fn keyed_write_if_present_entries() -> [usize; 14] {
    [crate::swift_entry_addr!(obuntu_codable_keyed_write_if_present_0), crate::swift_entry_addr!(obuntu_codable_keyed_write_if_present_1), crate::swift_entry_addr!(obuntu_codable_keyed_write_if_present_2), crate::swift_entry_addr!(obuntu_codable_keyed_write_if_present_3), crate::swift_entry_addr!(obuntu_codable_keyed_write_if_present_4), crate::swift_entry_addr!(obuntu_codable_keyed_write_if_present_5), crate::swift_entry_addr!(obuntu_codable_keyed_write_if_present_6), crate::swift_entry_addr!(obuntu_codable_keyed_write_if_present_7), crate::swift_entry_addr!(obuntu_codable_keyed_write_if_present_8), crate::swift_entry_addr!(obuntu_codable_keyed_write_if_present_9), crate::swift_entry_addr!(obuntu_codable_keyed_write_if_present_10), crate::swift_entry_addr!(obuntu_codable_keyed_write_if_present_11), crate::swift_entry_addr!(obuntu_codable_keyed_write_if_present_12), crate::swift_entry_addr!(obuntu_codable_keyed_write_if_present_13)]
}
crate::swift_entry!(obuntu_codable_default_keyed_if_present_enc_0, default_keyed_if_present::<0>);
crate::swift_entry!(obuntu_codable_default_keyed_if_present_enc_1, default_keyed_if_present::<1>);
crate::swift_entry!(obuntu_codable_default_keyed_if_present_enc_2, default_keyed_if_present::<2>);
crate::swift_entry!(obuntu_codable_default_keyed_if_present_enc_3, default_keyed_if_present::<3>);
crate::swift_entry!(obuntu_codable_default_keyed_if_present_enc_4, default_keyed_if_present::<4>);
crate::swift_entry!(obuntu_codable_default_keyed_if_present_enc_5, default_keyed_if_present::<5>);
crate::swift_entry!(obuntu_codable_default_keyed_if_present_enc_6, default_keyed_if_present::<6>);
crate::swift_entry!(obuntu_codable_default_keyed_if_present_enc_7, default_keyed_if_present::<7>);
crate::swift_entry!(obuntu_codable_default_keyed_if_present_enc_8, default_keyed_if_present::<8>);
crate::swift_entry!(obuntu_codable_default_keyed_if_present_enc_9, default_keyed_if_present::<9>);
crate::swift_entry!(obuntu_codable_default_keyed_if_present_enc_10, default_keyed_if_present::<10>);
crate::swift_entry!(obuntu_codable_default_keyed_if_present_enc_11, default_keyed_if_present::<11>);
crate::swift_entry!(obuntu_codable_default_keyed_if_present_enc_12, default_keyed_if_present::<12>);
crate::swift_entry!(obuntu_codable_default_keyed_if_present_enc_13, default_keyed_if_present::<13>);
fn default_keyed_if_present_enc_entries() -> [usize; 14] {
    [crate::swift_entry_addr!(obuntu_codable_default_keyed_if_present_enc_0), crate::swift_entry_addr!(obuntu_codable_default_keyed_if_present_enc_1), crate::swift_entry_addr!(obuntu_codable_default_keyed_if_present_enc_2), crate::swift_entry_addr!(obuntu_codable_default_keyed_if_present_enc_3), crate::swift_entry_addr!(obuntu_codable_default_keyed_if_present_enc_4), crate::swift_entry_addr!(obuntu_codable_default_keyed_if_present_enc_5), crate::swift_entry_addr!(obuntu_codable_default_keyed_if_present_enc_6), crate::swift_entry_addr!(obuntu_codable_default_keyed_if_present_enc_7), crate::swift_entry_addr!(obuntu_codable_default_keyed_if_present_enc_8), crate::swift_entry_addr!(obuntu_codable_default_keyed_if_present_enc_9), crate::swift_entry_addr!(obuntu_codable_default_keyed_if_present_enc_10), crate::swift_entry_addr!(obuntu_codable_default_keyed_if_present_enc_11), crate::swift_entry_addr!(obuntu_codable_default_keyed_if_present_enc_12), crate::swift_entry_addr!(obuntu_codable_default_keyed_if_present_enc_13)]
}
crate::swift_entry!(obuntu_codable_raw_encode_0, raw_encode::<0>);
crate::swift_entry!(obuntu_codable_raw_encode_1, raw_encode::<1>);
crate::swift_entry!(obuntu_codable_raw_encode_2, raw_encode::<2>);
crate::swift_entry!(obuntu_codable_raw_encode_3, raw_encode::<3>);
crate::swift_entry!(obuntu_codable_raw_encode_4, raw_encode::<4>);
crate::swift_entry!(obuntu_codable_raw_encode_5, raw_encode::<5>);
crate::swift_entry!(obuntu_codable_raw_encode_6, raw_encode::<6>);
crate::swift_entry!(obuntu_codable_raw_encode_7, raw_encode::<7>);
crate::swift_entry!(obuntu_codable_raw_encode_8, raw_encode::<8>);
crate::swift_entry!(obuntu_codable_raw_encode_9, raw_encode::<9>);
crate::swift_entry!(obuntu_codable_raw_encode_10, raw_encode::<10>);
crate::swift_entry!(obuntu_codable_raw_encode_11, raw_encode::<11>);
crate::swift_entry!(obuntu_codable_raw_encode_12, raw_encode::<12>);
crate::swift_entry!(obuntu_codable_raw_encode_13, raw_encode::<13>);
fn raw_encode_entries() -> [usize; 14] {
    [crate::swift_entry_addr!(obuntu_codable_raw_encode_0), crate::swift_entry_addr!(obuntu_codable_raw_encode_1), crate::swift_entry_addr!(obuntu_codable_raw_encode_2), crate::swift_entry_addr!(obuntu_codable_raw_encode_3), crate::swift_entry_addr!(obuntu_codable_raw_encode_4), crate::swift_entry_addr!(obuntu_codable_raw_encode_5), crate::swift_entry_addr!(obuntu_codable_raw_encode_6), crate::swift_entry_addr!(obuntu_codable_raw_encode_7), crate::swift_entry_addr!(obuntu_codable_raw_encode_8), crate::swift_entry_addr!(obuntu_codable_raw_encode_9), crate::swift_entry_addr!(obuntu_codable_raw_encode_10), crate::swift_entry_addr!(obuntu_codable_raw_encode_11), crate::swift_entry_addr!(obuntu_codable_raw_encode_12), crate::swift_entry_addr!(obuntu_codable_raw_encode_13)]
}
crate::swift_entry!(obuntu_codable_enc_path, enc_path);
crate::swift_entry!(obuntu_codable_enc_user_info, enc_user_info);
crate::swift_entry!(obuntu_codable_enc_keyed, enc_keyed);
crate::swift_entry!(obuntu_codable_enc_unkeyed, enc_unkeyed);
crate::swift_entry!(obuntu_codable_enc_single, enc_single);
crate::swift_entry!(obuntu_codable_enc_count, enc_count);
crate::swift_entry!(obuntu_codable_enc_nil, enc_nil);
crate::swift_entry!(obuntu_codable_enc_any, enc_any);
crate::swift_entry!(obuntu_codable_enc_nested_keyed, enc_nested_keyed);
crate::swift_entry!(obuntu_codable_enc_nested_unkeyed, enc_nested_unkeyed);
crate::swift_entry!(obuntu_codable_enc_super, enc_super);
crate::swift_entry!(obuntu_codable_standard_encode, standard_encode);
crate::swift_entry!(obuntu_codable_enc_keyed_init, keyed_init);
crate::swift_entry!(obuntu_codable_enc_keyed_any, keyed_any);
crate::swift_entry!(obuntu_codable_enc_keyed_any_if_present, keyed_any_if_present);
crate::swift_entry!(obuntu_codable_enc_keyed_nil, keyed_nil);
crate::swift_entry!(obuntu_codable_enc_keyed_nested, keyed_nested);
crate::swift_entry!(obuntu_codable_enc_keyed_nested_unkeyed, keyed_nested_unkeyed);
crate::swift_entry!(obuntu_codable_enc_keyed_super, keyed_super);
crate::swift_entry!(obuntu_codable_enc_keyed_path, keyed_path);
crate::swift_entry!(obuntu_codable_enc_proto_keyed_any, proto_keyed_any);
crate::swift_entry!(obuntu_codable_enc_proto_keyed_any_if_present, proto_keyed_any_if_present);
crate::swift_entry!(obuntu_codable_enc_proto_keyed_nested, proto_keyed_nested);
crate::swift_entry!(obuntu_codable_enc_proto_keyed_super_default, proto_keyed_super_default);
crate::swift_entry!(obuntu_codable_enc_default_any_if_present, default_keyed_any_if_present::<false>);
crate::swift_entry!(obuntu_codable_enc_default_any_if_present_ext, default_keyed_any_if_present::<true>);
crate::swift_entry!(obuntu_codable_enc_default_keyed_conditional, default_keyed_conditional::<false>);
crate::swift_entry!(obuntu_codable_enc_default_keyed_conditional_ext, default_keyed_conditional::<true>);
crate::swift_entry!(obuntu_codable_enc_default_unkeyed_conditional, default_unkeyed_conditional::<false>);
crate::swift_entry!(obuntu_codable_enc_default_unkeyed_conditional_ext, default_unkeyed_conditional::<true>);
