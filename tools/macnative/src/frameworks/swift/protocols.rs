//! Protocol requirements: which witness table slot each requirement symbol stands for, and the
//! dispatch thunks (`...Tj`) that resilient callers use to reach a witness.
//!
//! Requirement symbols name a protocol and one of its requirements:
//!
//! ```text
//!   _$s <protocol> <requirement> Tq     method / accessor / initializer
//!   _$s <protocol> <base protocol> Tb   inherited protocol
//!   _$s <protocol> <assoc> <proto> Tn   conformance of an associated type
//!   _$s <assoc name> <protocol> Tl      associated type
//! ```
//!
//! Tables of conformances are built at run time from those symbols' addresses, so any one-to-one
//! assignment of slots works, as long as everybody uses the same one; the few slots the runtime
//! itself reads by number are fixed in `FIXED`.

#![allow(non_snake_case)]

use super::abi::{self, rd16, rd32, rd64, rd8, wr16, wr32, wr64, wr8, Frame};
use super::{conformance, desc, generic, meta_synth, metadata, sections, stdlib};
use crate::wx::WxChunk;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};

// ---------------------------------------------------------------- symbol parsing

/// Identifier reader with Swift's word substitutions (`0A13Representable`).
struct Names<'a> {
    b: &'a [u8],
    pos: usize,
    words: Vec<String>,
}

impl<'a> Names<'a> {
    fn new(s: &'a str) -> Self {
        Names { b: s.as_bytes(), pos: 0, words: Vec::new() }
    }
    fn peek(&self) -> u8 {
        self.b.get(self.pos).copied().unwrap_or(0)
    }
    fn number(&mut self) -> usize {
        let mut n = 0usize;
        while self.peek().is_ascii_digit() {
            n = n * 10 + (self.peek() - b'0') as usize;
            self.pos += 1;
        }
        n
    }
    fn remember_words(&mut self, s: &str) {
        let b = s.as_bytes();
        let mut start: Option<usize> = None;
        for i in 0..=b.len() {
            let c = b.get(i).copied().unwrap_or(0);
            if let Some(s0) = start {
                let ends = c == 0 || c == b'_' || (!b[i - 1].is_ascii_uppercase() && c.is_ascii_uppercase());
                if ends {
                    if i - s0 >= 2 && self.words.len() < 26 {
                        self.words.push(s[s0..i].to_string());
                    }
                    start = None;
                }
            }
            if start.is_none() && c != 0 && c != b'_' && !c.is_ascii_digit() {
                start = Some(i);
            }
        }
    }
    fn ident(&mut self) -> Option<String> {
        if !self.peek().is_ascii_digit() {
            return None;
        }
        let mut substitute = false;
        if self.peek() == b'0' {
            self.pos += 1;
            substitute = true;
        }
        let mut out = String::new();
        loop {
            while substitute && self.peek().is_ascii_alphabetic() {
                let c = self.peek();
                self.pos += 1;
                let i = if c.is_ascii_lowercase() {
                    c - b'a'
                } else {
                    substitute = false;
                    c - b'A'
                };
                out.push_str(self.words.get(i as usize)?);
            }
            if self.peek() == b'0' {
                self.pos += 1;
                break;
            }
            let n = self.number();
            let part = std::str::from_utf8(self.b.get(self.pos..self.pos + n)?).ok()?.to_string();
            self.pos += n;
            self.remember_words(&part);
            out.push_str(&part);
            if !substitute {
                break;
            }
        }
        Some(out)
    }
    /// `(module, name)` of a protocol; a nominal one is followed by `P`.
    fn protocol(&mut self) -> Option<(String, String)> {
        if self.peek() == b'S' {
            let (c, d) = (*self.b.get(self.pos + 1)?, self.b.get(self.pos + 2).copied().unwrap_or(0));
            if c == b'c' {
                let name = match d {
                    b'A' => "Actor",
                    b'F' => "Executor",
                    b'f' => "SerialExecutor",
                    b'h' => "TaskExecutor",
                    b'I' => "AsyncIteratorProtocol",
                    b'i' => "AsyncSequence",
                    _ => return None,
                };
                self.pos += 3;
                return Some(("_Concurrency".into(), name.into()));
            }
            let name = STANDARD.iter().find(|s| s.0 == c)?.1;
            self.pos += 2;
            return Some(("Swift".into(), name.into()));
        }
        let module = if self.peek() == b's' {
            self.pos += 1;
            "Swift".to_string()
        } else {
            self.ident()?
        };
        let name = self.ident()?;
        if self.peek() != b'P' {
            return None;
        }
        self.pos += 1;
        Some((module, name))
    }
}

/// Protocols with a one-letter standard substitution.
const STANDARD: &[(u8, &str)] = &[
    (b'B', "BinaryFloatingPoint"),
    (b'E', "Encodable"),
    (b'e', "Decodable"),
    (b'F', "FloatingPoint"),
    (b'G', "RandomNumberGenerator"),
    (b'H', "Hashable"),
    (b'j', "Numeric"),
    (b'K', "BidirectionalCollection"),
    (b'k', "RandomAccessCollection"),
    (b'L', "Comparable"),
    (b'l', "Collection"),
    (b'M', "MutableCollection"),
    (b'm', "RangeReplaceableCollection"),
    (b'Q', "Equatable"),
    (b'T', "Sequence"),
    (b't', "IteratorProtocol"),
    (b'U', "UnsignedInteger"),
    (b'X', "RangeExpression"),
    (b'x', "Strideable"),
    (b'Y', "RawRepresentable"),
    (b'y', "StringProtocol"),
    (b'Z', "SignedInteger"),
    (b'z', "BinaryInteger"),
];

struct Requirement {
    module: String,
    protocol: String,
    /// Requirement text, or `assoc:<name>` for an associated type.
    key: String,
    /// Name of the associated type for `Tl` and `Tn` symbols.
    assoc: Option<String>,
}

/// Parse a requirement symbol (`Tq`, `Tb`, `Tn`, `Tl`) or dispatch thunk (`Tj`, as its `Tq`).
fn parse(symbol: &str) -> Option<Requirement> {
    let body = symbol.strip_prefix("_$s")?;
    if let Some(b) = body.strip_suffix("Tl") {
        let mut n = Names::new(b);
        let assoc = n.ident()?;
        let (module, protocol) = n.protocol()?;
        return (n.pos == b.len()).then(|| Requirement { module, protocol, key: format!("assoc:{assoc}"), assoc: Some(assoc) });
    }
    let body = match body.strip_suffix("Tj") {
        Some(b) => format!("{b}Tq"),
        None if ["Tq", "Tb", "Tn"].iter().any(|s| body.ends_with(s)) => body.to_string(),
        None => return None,
    };
    let mut n = Names::new(&body);
    let (module, protocol) = n.protocol()?;
    let key = body[n.pos..].to_string();
    let assoc = if key.ends_with("Tn") { n.ident() } else { None };
    Some(Requirement { module, protocol, key, assoc })
}

/// Canonical mangled stem (`_$s7SwiftUI4View`) of a protocol symbol's stem, spelled without
/// word substitutions.
pub fn canonical_stem(stem: &str) -> Option<String> {
    let with_marker = format!("{}P", stem.strip_prefix("_$s")?);
    let mut n = Names::new(&with_marker);
    let (module, name) = n.protocol()?;
    Some(mangle(&module, &name))
}

fn mangle(module: &str, name: &str) -> String {
    if module == "Swift" {
        if let Some(s) = STANDARD.iter().find(|s| s.1 == name) {
            return format!("_$sS{}", s.0 as char);
        }
        return format!("_$ss{}{name}", name.len());
    }
    format!("_$s{}{module}{}{name}", module.len(), name.len())
}


// ---------------------------------------------------------------- default witnesses

/// Standard library protocol requirements whose default implementation (the protocol extension
/// the stdlib ships) a conformance gets when it does not implement the requirement itself:
/// `(requirement, default implementation)`. Both follow the witness calling convention.
const DEFAULTS: &[(&str, &str)] = &[
    ("_$sST12makeIterator0B0QzyFTq", "_$sSlsE12makeIterators16IndexingIteratorVyxGyF"),
    ("_$sSl5countSivgTq", "_$sSlsE5countSivg"),
    ("_$sSl7isEmptySbvgTq", "_$sSlsE7isEmptySbvg"),
    ("_$sSl5index_8offsetBy07limitedC05IndexQzSgAE_SiAEtFTq", "_$sSlsE5index_8offsetBy07limitedC05IndexQzSgAE_SiAEtF"),
    ("_$sSl9formIndex5aftery0B0Qzz_tFTq", "_$sSlsE9formIndex5aftery0B0Qzz_tF"),
    ("_$sSK5index_8offsetBy07limitedC05IndexQzSgAE_SiAEtFTq", "_$sSKsE5index_8offsetBy07limitedC05IndexQzSgAE_SiAEtF"),
    ("_$sSK9formIndex6beforey0B0Qzz_tFTq", "_$sSKsE9formIndex6beforey0B0Qzz_tF"),
    ("_$sST22_copyToContiguousArrays0cD0Vy7ElementQzGyFTq", "_$sSTsE22_copyToContiguousArrays0cD0Vy7ElementQzGyF"),
    ("_$sSM6swapAtyy5IndexSlQz_ADtFTq", "_$sSMsE6swapAtyy5IndexSlQz_ADtF"),
    ("_$sSm6appendyy7ElementQznFTq", "_$sSmsE6appendyy7ElementQznF"),
    ("_$sSm6append10contentsOfyqd__n_tSTRd__7ElementQyd__ACRtzlFTq", "_$sSmsE6append10contentsOfyqd__n_tSTRd__7ElementQyd__ACRtzlF"),
    ("_$sSm6insert_2aty7ElementQzn_5IndexQztFTq", "_$sSmsE6insert_2aty7ElementQzn_5IndexQztF"),
    ("_$sSm6insert10contentsOf2atyqd__n_5IndexQztSlRd__7ElementQyd__AFRtzlFTq", "_$sSmsE6insert10contentsOf2atyqd__n_5IndexQztSlRd__7ElementQyd__AFRtzlF"),
    ("_$sSm6remove2at7ElementQz5IndexQz_tFTq", "_$sSmsE6remove2at7ElementQz5IndexQz_tF"),
    ("_$sSm11removeFirst7ElementQzyFTq", "_$sSmsE11removeFirst7ElementQzyF"),
    ("_$sSm11removeFirstyySiFTq", "_$sSmsE11removeFirstyySiF"),
    ("_$sSm14removeSubrangeyySny5IndexQzGFTq", "_$sSmsE14removeSubrangeyySny5IndexQzGF"),
    ("_$sSm9removeAll15keepingCapacityySb_tFTq", "_$sSmsE9removeAll15keepingCapacityySb_tF"),
    ("_$sSm9removeAll5whereySb7ElementQzKXE_tKFTq", "_$sSmsE9removeAll5whereySb7ElementQzKXE_tKF"),
    ("_$sSm17_customRemoveLast7ElementQzSgyFTq", "_$sSmsE17_customRemoveLast7ElementQzSgyF"),
    ("_$sSm17_customRemoveLastySbSiFTq", "_$sSmsE17_customRemoveLastySbSiF"),
    ("_$sSm15reserveCapacityyySiFTq", "_$sSmsE15reserveCapacityyySiF"),
    ("_$sSm9repeating5countx7ElementQz_SitcfCTq", "_$sSmsE9repeating5countx7ElementQz_SitcfC"),
    ("_$sSmyxqd__cSTRd__7ElementQyd__AARtzlufCTq", "_$sSmsEyxqd__cSTRd__7ElementQyd__AARtzlufC"),
];

/// Default implementation for the requirement descriptor at `req`, if the stdlib has one.
pub fn default_witness(req: u64) -> u64 {
    static MAP: OnceLock<HashMap<u64, u64>> = OnceLock::new();
    let map = MAP.get_or_init(|| {
        DEFAULTS
            .iter()
            .filter_map(|(r, imp)| Some((requirement(r)?, super::resolve(imp)?)))
            .collect()
    });
    map.get(&req).copied().unwrap_or(0)
}

// ---------------------------------------------------------------- slots

/// Slots the runtime reads by number.
const FIXED: &[(&str, &[&str])] = &[
    // Combine: base protocols first, as apps load their tables by position
    ("Publisher", &["assoc:Output", "assoc:Failure", "7FailureAC_s5ErrorTn", "7receive10subscriberyqd___tAA10SubscriberRd__7FailureQyd__AGRtz5InputQyd__6OutputRtzlFTq"]),
    ("Subscriber", &[
        "AA06CustomA21IdentifierConvertibleTb",
        "assoc:Input",
        "assoc:Failure",
        "7FailureAC_s5ErrorTn",
        "7receive12subscriptionyAA12Subscription_p_tFTq",
        "7receiveyAA11SubscribersO6DemandV5InputQzFTq",
        "7receive10completionyAA11SubscribersO10CompletionOy_7FailureQzG_tFTq",
    ]),
    ("Subscription", &["AA11CancellableTb", "AA06CustomA21IdentifierConvertibleTb", "7requestyyAA11SubscribersO6DemandVFTq"]),
    ("Subject", &[
        "AA9PublisherTb",
        "4sendyy6OutputQzFTq",
        "4send10completionyAA11SubscribersO10CompletionOy_7FailureQzG_tFTq",
        "4send12subscriptionyAA12Subscription_p_tFTq",
    ]),
    ("ConnectablePublisher", &["AA0B0Tb", "7connectAA11Cancellable_pyFTq"]),
    ("Cancellable", &["6cancelyyFTq"]),
    ("CustomCombineIdentifierConvertible", &["07combineC0AA0aC0VvgTq"]),
    ("Equatable", &["2eeoiySbx_xtFZTq"]),
    ("Hashable", &["SQTb", "9hashValueSivgTq", "4hash4intoys6HasherVz_tFTq", "13_rawHashValue4seedS2i_tFTq"]),
    ("Comparable", &["SQTb"]),
    ("Strideable", &["SLTb"]),
    ("CustomStringConvertible", &["11descriptionSSvgTq"]),
    ("CustomDebugStringConvertible", &["16debugDescriptionSSvgTq"]),
    ("RawRepresentable", &["assoc:RawValue", "8rawValue03RawB0QzvgTq", "8rawValuexSg03RawB0Qz_tcfCTq"]),
    ("Encodable", &["6encode2toys7Encoder_p_tKFTq"]),
    ("Decodable", &["4fromxs7Decoder_p_tKcfCTq"]),
    ("Sequence", &["assoc:Element", "12makeIterator0B0QzyFTq"]),
    ("IteratorProtocol", &["4next7ElementQzSgyFTq"]),
    ("TextOutputStream", &["5writeyySSFTq"]),
    ("Actor", &["15unownedExecutorScevgTq"]),
    ("AsyncSequence", &[
        "assoc:Element",
        "assoc:Failure",
        "assoc:AsyncIterator",
        "13AsyncIteratorSci_ScITn",
        "17makeAsyncIterator0bC0QzyFTq",
    ]),
    ("AsyncIteratorProtocol", &[
        "assoc:Element",
        "assoc:Failure",
        "7FailureScI_s5ErrorTn",
        "4next7ElementQzSgyYaKFTq",
        "4next9isolation7ElementQzSgScA_pSgYi_tYa7FailureQzYKFTq",
    ]),
    ("Clock", &[
        "assoc:Duration",
        "assoc:Instant",
        "7InstantAB_s0B8ProtocolTn",
        "3now7InstantQzvgTq",
        "17minimumResolution8DurationQzvgTq",
        "5sleep5until9tolerancey7InstantQz_8DurationQzSgtYaKFTq",
    ]),
    ("InstantProtocol", &[
        "SLTb",
        "SHTb",
        "assoc:Duration",
        "8DurationAB_s0cB0Tn",
        "8advanced2byx8DurationQz_tFTq",
        "8duration2to8DurationQzx_tFTq",
    ]),
    ("DurationProtocol", &[
        "SLTb",
        "s18AdditiveArithmeticTb",
        "1doiyxx_SitFZTq",
        "1doiySdx_xtFZTq",
        "1moiyxx_SitFZTq",
    ]),
    ("AdditiveArithmetic", &[
        "SQTb",
        "4zeroxvgZTq",
        "1poiyxx_xtFZTq",
        "2peoiyyxz_xtFZTq",
        "1soiyxx_xtFZTq",
        "2seoiyyxz_xtFZTq",
    ]),
    // SwiftUI.View: see swiftui::resolve
    ("View", &["4BodyAC_AaBTn", "4body4BodyQzvgTq", "_makeView", "_makeViewList", "_viewListCount"]),
];

#[derive(Default)]
struct Slots {
    /// `(protocol, requirement) -> slot`
    by_key: HashMap<(u64, String), u32>,
    used: HashMap<u64, u32>,
    /// requirement descriptor -> (protocol stem, associated type name)
    names: HashMap<u64, (String, String)>,
}

fn slots() -> &'static Mutex<Slots> {
    static S: OnceLock<Mutex<Slots>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(Slots::default()))
}

pub fn protocol_descriptor(module: &str, name: &str) -> u64 {
    if module == "Swift" {
        return stdlib::swift_protocol(name);
    }
    sections::find_protocol(module, name).unwrap_or_else(|| meta_synth::protocol_for_stem(&mangle(module, name)))
}

fn slot_of(protocol: u64, r: &Requirement) -> u32 {
    let mut s = slots().lock().unwrap();
    if !s.used.contains_key(&protocol) {
        let fixed = FIXED.iter().find(|f| f.0 == r.protocol).map(|f| f.1).unwrap_or(&[]);
        for (i, k) in fixed.iter().enumerate() {
            s.by_key.insert((protocol, k.to_string()), i as u32);
        }
        s.used.insert(protocol, fixed.len() as u32);
    }
    if let Some(&i) = s.by_key.get(&(protocol, r.key.clone())) {
        return i;
    }
    let next = s.used[&protocol];
    if next >= desc::protocol_num_requirements(protocol) {
        abi::fatal(&format!("protocol {} has more requirements than slots", r.protocol));
    }
    s.by_key.insert((protocol, r.key.clone()), next);
    s.used.insert(protocol, next + 1);
    next
}

/// Address of the requirement descriptor a `Tq` / `Tb` / `Tn` / `Tl` symbol names.
pub fn requirement(symbol: &str) -> Option<u64> {
    let r = parse(symbol)?;
    let p = protocol_descriptor(&r.module, &r.protocol);
    let addr = desc::protocol_requirements_start(p) + 8 * slot_of(p, &r) as u64;
    if let Some(a) = r.assoc {
        slots().lock().unwrap().names.insert(addr, (mangle(&r.module, &r.protocol), a));
    }
    Some(addr)
}

/// `(protocol, requirement descriptor)` of associated type `name` in the runtime's own protocols:
/// in `proto`, or (when 0) in every one known to declare it.
pub fn assoc_requirements(proto: u64, name: &str) -> Vec<(u64, u64)> {
    let key = format!("assoc:{name}");
    let at = |p: u64, slot: u32| (p, desc::protocol_requirements_start(p) + 8 * slot as u64);
    if proto != 0 {
        if !super::arena::contains(proto) {
            return Vec::new(); // the app's own protocol: its records are in `__swift5_assocty`
        }
        let r = Requirement { module: String::new(), protocol: desc::name(proto), key, assoc: Some(name.to_string()) };
        return vec![at(proto, slot_of(proto, &r))];
    }
    let mut v: Vec<(u64, u64)> =
        slots().lock().unwrap().by_key.iter().filter(|((_, k), _)| *k == key).map(|((p, _), &i)| at(*p, i)).collect();
    v.sort_unstable();
    v
}

/// `(protocol stem, associated type name)` of a `Tl` / `Tn` requirement descriptor.
pub fn requirement_names(addr: u64) -> Option<(String, String)> {
    slots().lock().unwrap().names.get(&addr).cloned()
}

// ---------------------------------------------------------------- dispatch thunks

struct Thunk {
    protocol: u64,
    slot: u32,
    key: String,
    symbol: String,
    /// The method has a generic parameter constrained to the same protocol, whose witness table
    /// comes before Self's.
    skip: u32,
    /// argument index of Self's witness table, learned on the first call (`u32::MAX`: unknown)
    wt_arg: AtomicU32,
}

pub(crate) fn is_witness_table_for(w: u64, protocol: u64) -> bool {
    if w < 0x10000 || w >= 0x0000_8000_0000_0000 || w & 7 != 0 {
        return false;
    }
    let Some(cd) = abi::try_rd64(w) else {
        return false;
    };
    cd >= 0x10000 && cd & 3 == 0 && abi::rel_indirectable_safe(cd) == protocol
}

/// Self's metadata and witness table end the argument list of a witness method call.
fn find_table(t: &Thunk, f: &Frame) -> u64 {
    let known = t.wt_arg.load(Ordering::Relaxed);
    if known != u32::MAX {
        return f.arg(known as usize);
    }
    let mut skip = t.skip;
    for i in 1..14 {
        if is_witness_table_for(f.arg(i), t.protocol) {
            if skip > 0 {
                skip -= 1;
                continue;
            }
            t.wt_arg.store(i as u32, Ordering::Relaxed);
            return f.arg(i);
        }
    }
    // `<Self>(...)` with no formal argument
    if is_witness_table_for(f.arg(0), t.protocol) {
        t.wt_arg.store(0, Ordering::Relaxed);
        return f.arg(0);
    }
    abi::fatal(&format!("{}: no witness table in the arguments", t.symbol))
}

extern "C" fn dispatch(f: &mut Frame, t: &Thunk) {
    let mut table = find_table(t, f);
    if table == 0 {
        let i = t.wt_arg.load(Ordering::Relaxed) as usize;
        let ty = if i > 0 && i != u32::MAX as usize { f.arg(i - 1) } else { f.self_ };
        if ty >= 0x10000 {
            table = conformance::swift_conformsToProtocol2(ty, t.protocol);
        }
    }
    let target = if table != 0 { rd64(table + 8 * (1 + t.slot as u64)) } else { 0 };
    if target == 0 {
        let i = t.wt_arg.load(Ordering::Relaxed) as usize;
        let ty = if i > 0 { f.arg(i - 1) } else { f.self_ };
        if builtin_witness(&t.key, ty, f) {
            return;
        }
        abi::fatal(&format!("{} does not implement the requirement {}", generic::type_name(ty, true), t.symbol));
    }
    let mut c = abi::SwiftCall {
        func: target,
        self_: f.self_,
        error: f.error,
        async_ctx: f.async_ctx,
        indirect: f.indirect,
        gpr: f.gpr,
        xmm: f.xmm,
        // arguments beyond the registers: pass on what the caller may have put on its stack
        nstack: 8,
        stack: f.stack,
        ..Default::default()
    };
    abi::invoke(&mut c);
    f.ret = c.ret;
    f.fret = c.fret;
    f.error = c.error;
}

extern "C" {
    fn obuntu_swift_inbound();
}

/// Code for one thunk: an entry that builds a `Frame` and a body that adds the `Thunk` argument.
fn emit(t: &'static Thunk) -> u64 {
    static POOL: OnceLock<Mutex<Vec<WxChunk>>> = OnceLock::new();
    const LEN: usize = 64;
    let mut pool = POOL.get_or_init(|| Mutex::new(Vec::new())).lock().unwrap();
    if pool.last().map(|c| c.remaining() < LEN + 16).unwrap_or(true) {
        pool.push(WxChunk::new(65536).unwrap_or_else(|e| abi::fatal(&e)));
    }
    let chunk = pool.last_mut().unwrap();
    let Some((entry, off)) = chunk.reserve(LEN, 16) else { abi::fatal("out of thunk memory") };
    let body = entry + 32;
    let mut code = vec![0x90u8; LEN];
    // entry: mov r11, body; mov r10, obuntu_swift_inbound; jmp r10
    code[0..2].copy_from_slice(&[0x49, 0xbb]);
    code[2..10].copy_from_slice(&body.to_le_bytes());
    code[10..12].copy_from_slice(&[0x49, 0xba]);
    code[12..20].copy_from_slice(&(obuntu_swift_inbound as *const () as u64).to_le_bytes());
    code[20..23].copy_from_slice(&[0x41, 0xff, 0xe2]);
    // body(frame in rdi): mov rsi, thunk; mov rax, dispatch; jmp rax
    code[32..34].copy_from_slice(&[0x48, 0xbe]);
    code[34..42].copy_from_slice(&(t as *const Thunk as u64).to_le_bytes());
    code[42..44].copy_from_slice(&[0x48, 0xb8]);
    code[44..52].copy_from_slice(&(dispatch as *const () as u64).to_le_bytes());
    code[52..54].copy_from_slice(&[0xff, 0xe0]);
    let at = chunk.write_at(off, &code);
    crate::rosetta::bridge::note_swift_entry(at);
    at
}

/// Resolve requirement descriptors and dispatch thunks.
pub fn resolve(symbol: &str) -> Option<u64> {
    if !symbol.starts_with("_$s") {
        return None;
    }
    if let Some(t) = plain_symbol(symbol) {
        return Some(t);
    }
    if let Some(a) = resolve_kec(symbol) {
        return Some(a);
    }
    if !symbol.ends_with("Tj") {
        return requirement(symbol);
    }
    // `async` requirements are called through async function pointers, not through this thunk.
    if symbol.contains("YaF") || symbol.contains("YaK") {
        return None;
    }
    static CACHE: OnceLock<Mutex<HashMap<String, u64>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(&a) = cache.lock().unwrap().get(symbol) {
        return Some(a);
    }
    let r = parse(symbol)?;
    let protocol = protocol_descriptor(&r.module, &r.protocol);
    let letter = STANDARD.iter().find(|s| s.1 == r.protocol).map(|s| s.0 as char);
    let same_constraint = letter.map(|l| r.key.contains(&format!("S{l}Rd__"))).unwrap_or(false);
    let t: &'static Thunk = Box::leak(Box::new(Thunk {
        protocol,
        slot: slot_of(protocol, &r),
        key: r.key,
        symbol: symbol.to_string(),
        skip: same_constraint as u32,
        wt_arg: AtomicU32::new(u32::MAX),
    }));
    let a = emit(t);
    cache.lock().unwrap().insert(symbol.to_string(), a);
    Some(a)
}

// ---------------------------------------------------------------- witnesses of built-in numbers

#[derive(Clone, Copy, PartialEq)]
enum Number {
    Int { size: usize, signed: bool },
    Float,
    Double,
}

fn number(ty: u64) -> Option<Number> {
    static T: OnceLock<HashMap<u64, Number>> = OnceLock::new();
    let m = T.get_or_init(|| {
        let int = |size, signed| Number::Int { size, signed };
        HashMap::from([
            (stdlib::md_int(), int(8, true)),
            (stdlib::md_int64(), int(8, true)),
            (stdlib::md_int32(), int(4, true)),
            (stdlib::md_int16(), int(2, true)),
            (stdlib::md_int8(), int(1, true)),
            (stdlib::md_uint(), int(8, false)),
            (stdlib::md_uint64(), int(8, false)),
            (stdlib::md_uint32(), int(4, false)),
            (stdlib::md_uint16(), int(2, false)),
            (stdlib::md_uint8(), int(1, false)),
            (stdlib::md_float(), Number::Float),
            (stdlib::md_double(), Number::Double),
            (stdlib::md_cgfloat(), Number::Double),
        ])
    });
    m.get(&ty).copied()
}

pub fn load_int(p: u64, size: usize, signed: bool) -> i128 {
    match (size, signed) {
        (1, true) => rd8(p) as i8 as i128,
        (1, false) => rd8(p) as i128,
        (2, true) => rd16(p) as i16 as i128,
        (2, false) => rd16(p) as i128,
        (4, true) => rd32(p) as i32 as i128,
        (4, false) => rd32(p) as i128,
        (_, true) => rd64(p) as i64 as i128,
        (_, false) => rd64(p) as i128,
    }
}
/// `(bits, signed)` of a built-in integer type.
pub fn integer(ty: u64) -> Option<(usize, bool)> {
    match number(ty) {
        Some(Number::Int { size, signed }) => Some((size * 8, signed)),
        _ => None,
    }
}
/// Store the low bits and say whether the value did not fit.
pub fn store_int(p: u64, v: i128, size: usize, signed: bool) -> bool {
    match size {
        1 => wr8(p, v as u8),
        2 => wr16(p, v as u16),
        4 => wr32(p, v as u32),
        _ => wr64(p, v as u64),
    }
    load_int(p, size, signed) != v
}

/// Witness of a built-in number type for the requirement `key`; operands and results of `Self`
/// type are passed by address.
fn builtin_witness(key: &str, ty: u64, f: &mut Frame) -> bool {
    match number(ty) {
        Some(Number::Int { size, signed }) => int_witness(key, size, signed, f),
        Some(Number::Double) => float_witness(key, f, |p| f64::from_bits(rd64(p)), |p, v| wr64(p, v.to_bits()), 64),
        Some(Number::Float) => float_witness(key, f, |p| f32::from_bits(rd32(p)) as f64, |p, v| wr32(p, (v as f32).to_bits()), 32),
        None => false,
    }
}

fn int_witness(key: &str, size: usize, signed: bool, f: &mut Frame) -> bool {
    let bits = size as u32 * 8;
    let get = |p: u64| load_int(p, size, signed);
    let trap = |overflow: bool, what: &str| {
        if overflow {
            abi::fatal(&format!("arithmetic overflow in {what}"));
        }
    };
    let (out, a, b) = (f.indirect, f.arg(0), f.arg(1));
    let op = key.strip_suffix("Tq").unwrap_or(key);
    // checked arithmetic: static func + (lhs, rhs) -> Self, and the `+=` forms on (inout lhs, rhs)
    let binary = |symbol: &str, x: i128, y: i128| -> Option<i128> {
        Some(match symbol {
            "1p" | "2pe" => x + y,
            "1s" | "2se" => x - y,
            "1m" | "2me" => x * y,
            "1d" | "2de" => {
                trap(y == 0, "division by zero");
                x / y
            }
            "1r" | "2re" => {
                trap(y == 0, "division by zero");
                x % y
            }
            "1a" | "2ae" => x & y,
            "1o" | "2oe" => x | y,
            "1x" | "2xe" => x ^ y,
            _ => return None,
        })
    };
    if let Some(symbol) = op.strip_suffix("oiyxx_xtFZ") {
        if let Some(v) = binary(symbol, get(a), get(b)) {
            trap(store_int(out, v, size, signed), op);
            return true;
        }
        let (x, y) = (get(a), get(b));
        let v = match symbol {
            // &+ &- &* &<< &>>
            "2ap" => x + y,
            "2as" => x - y,
            "2am" => x.wrapping_mul(y),
            "3all" => x << (y as u32 & (bits - 1)),
            "3agg" => x >> (y as u32 & (bits - 1)),
            _ => return false,
        };
        store_int(out, v, size, signed);
        return true;
    }
    if let Some(symbol) = op.strip_suffix("oiyyxz_xtFZ") {
        let Some(v) = binary(symbol, get(a), get(b)) else { return false };
        trap(store_int(a, v, size, signed), op);
        return true;
    }
    if let Some(symbol) = op.strip_suffix("oiySbx_xtFZ") {
        let (x, y) = (get(a), get(b));
        f.ret1(match symbol {
            "1l" => x < y,
            "1g" => x > y,
            "2le" => x <= y,
            "2ge" => x >= y,
            "2ee" => x == y,
            _ => return false,
        } as u64);
        return true;
    }
    match op {
        "8bitWidthSivg" | "03bitB0SivgZ" => f.ret1(bits as u64),
        "8isSignedSbvgZ" => f.ret1(signed as u64),
        "8_lowWordSuvg" => f.ret1(get(f.self_) as u64),
        "15nonzeroBitCountSivg" => {
            let mask = (1i128 << bits) - 1;
            f.ret1((get(f.self_) & mask).count_ones() as u64)
        }
        "19leadingZeroBitCountSivg" => {
            let mask = (1i128 << bits) - 1;
            f.ret1(((get(f.self_) & mask).leading_zeros() - (128 - bits)) as u64)
        }
        "20trailingZeroBitCountSivg" => f.ret1(get(f.self_).trailing_zeros().min(bits) as u64),
        "9bigEndianxvg" | "11byteSwappedxvg" => {
            let mut v = [0u8; 8];
            v[..size].copy_from_slice(&(get(f.self_) as u64).to_le_bytes()[..size]);
            v[..size].reverse();
            store_int(out, u64::from_le_bytes(v) as i128, size, signed);
        }
        "12littleEndianxvg" => {
            store_int(out, get(f.self_), size, signed);
        }
        "4zeroxvgZ" => {
            store_int(out, 0, size, signed);
        }
        "3maxxvgZ" => {
            store_int(out, if signed { (1i128 << (bits - 1)) - 1 } else { (1i128 << bits) - 1 }, size, signed);
        }
        "3minxvgZ" => {
            store_int(out, if signed { -(1i128 << (bits - 1)) } else { 0 }, size, signed);
        }
        "1topxFZ" | "1toiyxxFZ" => {
            store_int(out, !get(a), size, signed);
        }
        "1sopyxxFZ" => trap(store_int(out, -get(a), size, signed), op),
        "6negateyyF" => {
            let v = -get(f.self_);
            trap(store_int(f.self_, v, size, signed), op)
        }
        "8distance2to6StrideQzx_tF" => {
            let d = get(a) - get(f.self_);
            wr64(out, d as u64)
        }
        "8advanced2byx6StrideQz_tF" => {
            let v = get(f.self_) + rd64(a) as i64 as i128;
            trap(store_int(out, v, size, signed), op)
        }
        // (partialValue: Self by address, returns overflow)
        "23addingReportingOverflowyx12partialValue_Sb8overflowtxF" => {
            let o = store_int(out, get(f.self_) + get(a), size, signed);
            f.ret1(o as u64)
        }
        "28subtractingReportingOverflowyx12partialValue_Sb8overflowtxF" => {
            let o = store_int(out, get(f.self_) - get(a), size, signed);
            f.ret1(o as u64)
        }
        "27multipliedReportingOverflow2byx12partialValue_Sb8overflowtx_tF" => {
            let o = store_int(out, get(f.self_).wrapping_mul(get(a)), size, signed);
            f.ret1(o as u64)
        }
        _ => return false,
    }
    true
}

fn float_witness(key: &str, f: &mut Frame, get: fn(u64) -> f64, put: fn(u64, f64), bits: u32) -> bool {
    let (out, a, b) = (f.indirect, f.arg(0), f.arg(1));
    let op = key.strip_suffix("Tq").unwrap_or(key);
    let binary = |symbol: &str, x: f64, y: f64| -> Option<f64> {
        Some(match symbol {
            "1p" | "2pe" => x + y,
            "1s" | "2se" => x - y,
            "1m" | "2me" => x * y,
            "1d" | "2de" => x / y,
            _ => return None,
        })
    };
    if let Some(symbol) = op.strip_suffix("oiyxx_xtFZ") {
        let Some(v) = binary(symbol, get(a), get(b)) else { return false };
        put(out, v);
        return true;
    }
    if let Some(symbol) = op.strip_suffix("oiyyxz_xtFZ") {
        let Some(v) = binary(symbol, get(a), get(b)) else { return false };
        put(a, v);
        return true;
    }
    if let Some(symbol) = op.strip_suffix("oiySbx_xtFZ") {
        let (x, y) = (get(a), get(b));
        f.ret1(match symbol {
            "1l" => x < y,
            "1g" => x > y,
            "2le" => x <= y,
            "2ge" => x >= y,
            "2ee" => x == y,
            _ => return false,
        } as u64);
        return true;
    }
    let x = if op.ends_with('Z') { 0.0 } else if f.self_ != 0 { get(f.self_) } else { 0.0 };
    match op {
        "5isNaNSbvg" => f.ret1(x.is_nan() as u64),
        "6isZeroSbvg" => f.ret1((x == 0.0) as u64),
        "8isFiniteSbvg" => f.ret1(x.is_finite() as u64),
        "10isInfiniteSbvg" => f.ret1(x.is_infinite() as u64),
        "8isNormalSbvg" => f.ret1(if bits == 32 { (x as f32).is_normal() } else { x.is_normal() } as u64),
        "5radixSivgZ" => f.ret1(2),
        "4zeroxvgZ" => put(out, 0.0),
        "2pixvgZ" => put(out, std::f64::consts::PI),
        "8infinityxvgZ" => put(out, f64::INFINITY),
        "3nanxvgZ" => put(out, f64::NAN),
        "20leastNormalMagnitudexvgZ" => put(out, if bits == 32 { f32::MIN_POSITIVE as f64 } else { f64::MIN_POSITIVE }),
        "23greatestFiniteMagnitudexvgZ" => put(out, if bits == 32 { f32::MAX as f64 } else { f64::MAX }),
        "10squareRootxyF" => put(out, x.sqrt()),
        "9magnitude9MagnitudeQzvg" => put(out, x.abs()),
        "1sopyxxFZ" => put(out, -get(a)),
        "6negateyyF" => put(f.self_, -x),
        "13addingProductyxx_xtF" => put(out, get(a).mul_add(get(b), x)),
        "8distance2to6StrideQzx_tF" => put(out, get(a) - x),
        "8advanced2byx6StrideQz_tF" => put(out, x + get(a)),
        // FloatingPointRoundingRule { toNearestOrAwayFromZero, toNearestOrEven, up, down, towardZero, awayFromZero }
        "7roundedyxs25FloatingPointRoundingRuleOF" => {
            let rule = rd8(a);
            put(out, round(x, rule))
        }
        // init(_: Int)
        "yxSicfC" => put(out, a as i64 as f64),
        // init(_: Double)
        "yxSdcfC" => put(out, f64::from_bits(f.xmm[0])),
        _ => return false,
    }
    true
}

// ---------------------------------------------------------------- Equatable / Hashable / Comparable tables
//
// Witnesses take `self` and operands by address and end with (Self metadata, witness table), so one
// set of functions serves every built-in type.

/// Built-in types with value equality, by mangled name.
fn plain_types() -> &'static [(&'static str, u64, u64)] {
    static T: OnceLock<Vec<(&'static str, u64, u64)>> = OnceLock::new();
    T.get_or_init(|| {
        let t = |name, md: u64| (name, md, generic::descriptor_of(md));
        vec![
            t("SS", stdlib::md_string()),
            t("Ss", stdlib::md_substring()),
            t("SJ", stdlib::md_character()),
            t("Si", stdlib::md_int()),
            t("Su", stdlib::md_uint()),
            t("Sb", stdlib::md_bool()),
            t("Sd", stdlib::md_double()),
            t("Sf", stdlib::md_float()),
            t("s4Int8V", stdlib::md_int8()),
            t("s5Int16V", stdlib::md_int16()),
            t("s5Int32V", stdlib::md_int32()),
            t("s5Int64V", stdlib::md_int64()),
            t("s5UInt8V", stdlib::md_uint8()),
            t("s6UInt16V", stdlib::md_uint16()),
            t("s6UInt32V", stdlib::md_uint32()),
            t("s6UInt64V", stdlib::md_uint64()),
            t("12CoreGraphics7CGFloatV", stdlib::md_cgfloat()),
            t("SO", stdlib::md_object_identifier()),
        ]
    })
}

fn text(p: u64, ty: u64) -> Option<String> {
    super::string_ext::string_protocol(p, ty)
}

fn hash_value_into(hasher: u64, p: u64, ty: u64) {
    if let Some(s) = text(p, ty) {
        stdlib::hasher_combine_bytes(hasher, s.as_bytes());
        stdlib::hasher_combine_bytes(hasher, &[0xff]);
        return;
    }
    match number(ty) {
        // zeros of either sign are equal
        Some(Number::Double) if f64::from_bits(rd64(p)) == 0.0 => return stdlib::hasher_combine_u64(hasher, 0),
        Some(Number::Float) if f32::from_bits(rd32(p)) == 0.0 => return stdlib::hasher_combine_bytes(hasher, &[0; 4]),
        _ => {}
    }
    let n = metadata::size_of(ty);
    stdlib::hasher_combine_bytes(hasher, unsafe { std::slice::from_raw_parts(p as *const u8, n) });
}

fn seeded(p: u64, ty: u64, seed: u64) -> u64 {
    let mut h = [0u64; 12];
    let hp = h.as_mut_ptr() as u64;
    stdlib::hasher_init(hp, seed);
    hash_value_into(hp, p, ty);
    stdlib::hasher_finalize(hp)
}

// A wrapper type may use the table of the one type it stores: believe the table, not the metadata.
fn type_of_table(table: u64, ty: u64) -> u64 {
    if plain_types().iter().any(|t| t.1 == ty) {
        return ty;
    }
    let (_, d) = conformance::conf_type_ref(rd64(table));
    plain_types().iter().find(|t| t.2 == d).map(|t| t.1).unwrap_or(ty)
}

extern "C" fn body_plain_eq(f: &mut Frame) {
    let (a, b, ty) = (f.arg(0), f.arg(1), type_of_table(f.arg(3), f.arg(2)));
    f.ret1(match (text(a, ty), text(b, ty)) {
        (Some(x), Some(y)) => stdlib::compare_strings(&x, &y).is_eq(),
        _ => match number(ty) {
            Some(Number::Double) => f64::from_bits(rd64(a)) == f64::from_bits(rd64(b)),
            Some(Number::Float) => f32::from_bits(rd32(a)) == f32::from_bits(rd32(b)),
            _ => (0..metadata::size_of(ty) as u64).all(|i| rd8(a + i) == rd8(b + i)),
        },
    } as u64);
}
crate::swift_entry!(obuntu_plain_eq, body_plain_eq);
extern "C" fn body_plain_hash_value(f: &mut Frame) {
    f.ret1(seeded(f.self_, type_of_table(f.arg(1), f.arg(0)), 0));
}
crate::swift_entry!(obuntu_plain_hash_value, body_plain_hash_value);
extern "C" fn body_plain_hash_into(f: &mut Frame) {
    hash_value_into(f.arg(0), f.self_, type_of_table(f.arg(2), f.arg(1)));
}
crate::swift_entry!(obuntu_plain_hash_into, body_plain_hash_into);
extern "C" fn body_plain_raw_hash(f: &mut Frame) {
    f.ret1(seeded(f.self_, type_of_table(f.arg(2), f.arg(1)), f.arg(0)));
}
crate::swift_entry!(obuntu_plain_raw_hash, body_plain_raw_hash);

fn order(f: &Frame) -> Option<std::cmp::Ordering> {
    let (a, b, ty) = (f.arg(0), f.arg(1), type_of_table(f.arg(3), f.arg(2)));
    if let (Some(x), Some(y)) = (text(a, ty), text(b, ty)) {
        return Some(stdlib::compare_strings(&x, &y));
    }
    match number(ty)? {
        Number::Double => f64::from_bits(rd64(a)).partial_cmp(&f64::from_bits(rd64(b))),
        Number::Float => f32::from_bits(rd32(a)).partial_cmp(&f32::from_bits(rd32(b))),
        Number::Int { size, signed } => Some(load_int(a, size, signed).cmp(&load_int(b, size, signed))),
    }
}
macro_rules! comparison {
    ($($entry:ident $body:ident |$o:ident| $e:expr;)*) => { $(
        extern "C" fn $body(f: &mut Frame) {
            let r: bool = order(f).map(|$o| $e).unwrap_or(false);
            f.ret1(r as u64);
        }
        crate::swift_entry!($entry, $body);
    )* };
}
comparison! {
    obuntu_plain_lt body_plain_lt |o| o.is_lt();
    obuntu_plain_le body_plain_le |o| o.is_le();
    obuntu_plain_ge body_plain_ge |o| o.is_ge();
    obuntu_plain_gt body_plain_gt |o| o.is_gt();
}

/// Built-in types with Codable (`Encodable` / `Decodable`) conformances beyond `plain_types()`.
fn extra_codable_types() -> &'static [(&'static str, u64, u64)] {
    static T: OnceLock<Vec<(&'static str, u64, u64)>> = OnceLock::new();
    T.get_or_init(|| {
        let t = |name, md: u64| (name, md, generic::descriptor_of(md));
        vec![
            t("s5NeverO", stdlib::md_never()),
            t("s8DurationV", stdlib::md_duration()),
            t("10Foundation4DataV", super::overlays::md_data()),
            t("10Foundation4DateV", super::overlays::md_date()),
            t("10Foundation3URLV", super::overlays::md_url()),
            t("10Foundation4UUIDV", super::overlays::md_uuid()),
            t("10Foundation6LocaleV", super::overlays::md_locale()),
            t("10Foundation12CharacterSetV", super::overlays::md_charset()),
        ]
    })
}

pub(crate) fn proto_slot_fn(wt: u64, proto: u64, req_sym: &str) -> u64 {
    if wt < 0x1000 {
        return 0;
    }
    let Some(req) = requirement(req_sym) else {
        return 0;
    };
    let start = desc::protocol_requirements_start(proto);
    if req < start {
        return 0;
    }
    rd64(wt + 8 + (req - start))
}

fn encode_string_to_svc(svc_self: u64, svc_md: u64, svc_wt: u64, w0: u64, w1: u64) -> u64 {
    let f = proto_slot_fn(
        svc_wt,
        stdlib::proto_single_value_encoding_container(),
        "_$ss28SingleValueEncodingContainerP6encodeyySSKFTq",
    );
    if f == 0 {
        return 0;
    }
    let mut c = abi::SwiftCall { func: f, self_: svc_self, ..Default::default() };
    c.gpr[0] = w0;
    c.gpr[1] = w1;
    c.gpr[2] = svc_md;
    c.gpr[3] = svc_wt;
    abi::invoke(&mut c);
    c.error
}

fn encode_int_to_svc(svc_self: u64, svc_md: u64, svc_wt: u64, req_sym: &str, val: u64) -> u64 {
    let f = proto_slot_fn(svc_wt, stdlib::proto_single_value_encoding_container(), req_sym);
    if f == 0 {
        return 0;
    }
    let mut c = abi::SwiftCall { func: f, self_: svc_self, ..Default::default() };
    c.gpr[0] = val;
    c.gpr[1] = svc_md;
    c.gpr[2] = svc_wt;
    abi::invoke(&mut c);
    c.error
}

fn encode_float_to_svc(svc_self: u64, svc_md: u64, svc_wt: u64, req_sym: &str, bits: u64) -> u64 {
    let f = proto_slot_fn(svc_wt, stdlib::proto_single_value_encoding_container(), req_sym);
    if f == 0 {
        return 0;
    }
    let mut c = abi::SwiftCall { func: f, self_: svc_self, ..Default::default() };
    c.xmm[0] = bits;
    c.gpr[0] = svc_md;
    c.gpr[1] = svc_wt;
    abi::invoke(&mut c);
    c.error
}

fn encode_via_unkeyed_elem(uec_self: u64, uec_md: u64, uec_wt: u64, elem_ptr: u64, elem_md: u64, elem_wt: u64) -> u64 {
    let f = proto_slot_fn(
        uec_wt,
        stdlib::proto_unkeyed_encoding_container(),
        "_$ss24UnkeyedEncodingContainerP6encodeyyqd__KSERd__lFTq",
    );
    if f == 0 {
        return 0;
    }
    let mut c = abi::SwiftCall { func: f, self_: uec_self, ..Default::default() };
    c.gpr[0] = elem_ptr;
    c.gpr[1] = elem_md;
    c.gpr[2] = elem_wt;
    c.gpr[3] = uec_md;
    c.gpr[4] = uec_wt;
    abi::invoke(&mut c);
    c.error
}

fn get_single_value_enc_container(enc: u64) -> Option<[u64; 5]> {
    if enc < 0x1000 {
        return None;
    }
    let enc_md = rd64(enc + 24);
    let enc_wt = rd64(enc + 32);
    let f = proto_slot_fn(
        enc_wt,
        stdlib::proto_encoder(),
        "_$ss7EncoderP20singleValueContainers06Singlec8EncodingD0_pyFTq",
    );
    if f == 0 || enc_md < 0x1000 {
        return None;
    }
    let enc_self = metadata::project_buffer(enc_md, enc);
    let mut svc = [0u64; 5];
    let mut c = abi::SwiftCall {
        func: f,
        self_: enc_self,
        indirect: svc.as_mut_ptr() as u64,
        ..Default::default()
    };
    c.gpr[0] = enc_md;
    c.gpr[1] = enc_wt;
    abi::invoke(&mut c);
    if svc[3] == 0 || svc[4] == 0 { None } else { Some(svc) }
}

fn get_unkeyed_enc_container(enc: u64) -> Option<[u64; 5]> {
    if enc < 0x1000 {
        return None;
    }
    let enc_md = rd64(enc + 24);
    let enc_wt = rd64(enc + 32);
    let f = proto_slot_fn(
        enc_wt,
        stdlib::proto_encoder(),
        "_$ss7EncoderP16unkeyedContainers015UnkeyedEncodingC0_pyFTq",
    );
    if f == 0 || enc_md < 0x1000 {
        return None;
    }
    let enc_self = metadata::project_buffer(enc_md, enc);
    let mut uec = [0u64; 5];
    let mut c = abi::SwiftCall {
        func: f,
        self_: enc_self,
        indirect: uec.as_mut_ptr() as u64,
        ..Default::default()
    };
    c.gpr[0] = enc_md;
    c.gpr[1] = enc_wt;
    abi::invoke(&mut c);
    if uec[3] == 0 || uec[4] == 0 { None } else { Some(uec) }
}

fn encode_value_to_encoder(val: u64, ty: u64, enc: u64) -> u64 {
    if val == 0 || ty == 0 || enc < 0x1000 {
        return 0;
    }
    let td = generic::descriptor_of(ty);
    // Optional<Wrapped>
    if td == stdlib::desc_optional() {
        let wrapped = rd64(generic::generic_args_ptr(ty));
        let tag = metadata::vwt_get_tag_sp(wrapped, val, 1);
        let Some(mut svc) = get_single_value_enc_container(enc) else {
            return 0;
        };
        let (svc_md, svc_wt) = (svc[3], svc[4]);
        let svc_self = metadata::project_buffer(svc_md, svc.as_mut_ptr() as u64);
        let err = if tag != 0 {
            let f = proto_slot_fn(
                svc_wt,
                stdlib::proto_single_value_encoding_container(),
                "_$ss28SingleValueEncodingContainerP9encodeNilyyKFTq",
            );
            if f != 0 {
                let mut c = abi::SwiftCall { func: f, self_: svc_self, ..Default::default() };
                c.gpr[0] = svc_md;
                c.gpr[1] = svc_wt;
                abi::invoke(&mut c);
                c.error
            } else {
                0
            }
        } else {
            let w_wt = conformance::swift_conformsToProtocol2(wrapped, stdlib::proto_encodable());
            let f = proto_slot_fn(
                svc_wt,
                stdlib::proto_single_value_encoding_container(),
                "_$ss28SingleValueEncodingContainerP6encodeyyqd__KSERd__lFTq",
            );
            if f != 0 && w_wt != 0 {
                let mut c = abi::SwiftCall { func: f, self_: svc_self, ..Default::default() };
                c.gpr[0] = val;
                c.gpr[1] = wrapped;
                c.gpr[2] = w_wt;
                c.gpr[3] = svc_md;
                c.gpr[4] = svc_wt;
                abi::invoke(&mut c);
                c.error
            } else if w_wt != 0 {
                let wf = rd64(w_wt + 8);
                if wf != 0 {
                    let mut c = abi::SwiftCall { func: wf, self_: val, ..Default::default() };
                    c.gpr[0] = enc;
                    c.gpr[1] = wrapped;
                    c.gpr[2] = w_wt;
                    abi::invoke(&mut c);
                    c.error
                } else {
                    0
                }
            } else {
                0
            }
        };
        metadata::destroy_buffer(svc_md, svc.as_mut_ptr() as u64);
        return err;
    }

    // Array<Element> / ContiguousArray<Element>
    if td == stdlib::desc_array() || td == stdlib::desc_contiguous_array() {
        let elem = rd64(generic::generic_args_ptr(ty));
        let elem_wt = conformance::swift_conformsToProtocol2(elem, stdlib::proto_encodable());
        let Some(mut uec) = get_unkeyed_enc_container(enc) else {
            return 0;
        };
        let (uec_md, uec_wt) = (uec[3], uec[4]);
        let uec_self = metadata::project_buffer(uec_md, uec.as_mut_ptr() as u64);
        let raw = rd64(val);
        let storage = super::heap::bridge_pointer(raw);
        let mut err = 0u64;
        if storage >= 0x1000 && storage != stdlib::empty_array_storage() && super::interop::is_native_object(storage) {
            let count = stdlib::array_count_of(storage);
            let base = stdlib::array_storage_elems(storage, elem);
            let stride = metadata::stride_of(elem).max(1) as u64;
            for i in 0..count {
                err = encode_via_unkeyed_elem(uec_self, uec_md, uec_wt, base + (i as u64) * stride, elem, elem_wt);
                if err != 0 {
                    break;
                }
            }
        }
        metadata::destroy_buffer(uec_md, uec.as_mut_ptr() as u64);
        return err;
    }

    // Set<Element>
    if td == stdlib::desc_set() {
        let elem = rd64(generic::generic_args_ptr(ty));
        let elem_wt = conformance::swift_conformsToProtocol2(elem, stdlib::proto_encodable());
        let Some(mut uec) = get_unkeyed_enc_container(enc) else {
            return 0;
        };
        let (uec_md, uec_wt) = (uec[3], uec[4]);
        let uec_self = metadata::project_buffer(uec_md, uec.as_mut_ptr() as u64);
        let storage = super::heap::bridge_pointer(rd64(val));
        let mut err = 0u64;
        if storage >= 0x1000 && storage != stdlib::empty_set_singleton() && super::interop::is_native_object(storage) {
            for (ep, _) in stdlib::dict_occupied_entries(storage, elem, 0, true) {
                err = encode_via_unkeyed_elem(uec_self, uec_md, uec_wt, ep, elem, elem_wt);
                if err != 0 {
                    break;
                }
            }
        }
        metadata::destroy_buffer(uec_md, uec.as_mut_ptr() as u64);
        return err;
    }

    // Dictionary<Key, Value>
    if td == stdlib::desc_dictionary() {
        let ga = generic::generic_args_ptr(ty);
        let (k_md, v_md) = (rd64(ga), rd64(ga + 8));
        let k_wt = conformance::swift_conformsToProtocol2(k_md, stdlib::proto_encodable());
        let v_wt = conformance::swift_conformsToProtocol2(v_md, stdlib::proto_encodable());
        let Some(mut uec) = get_unkeyed_enc_container(enc) else {
            return 0;
        };
        let (uec_md, uec_wt) = (uec[3], uec[4]);
        let uec_self = metadata::project_buffer(uec_md, uec.as_mut_ptr() as u64);
        let storage = super::heap::bridge_pointer(rd64(val));
        let mut err = 0u64;
        if storage >= 0x1000 && storage != stdlib::empty_dict_singleton() && super::interop::is_native_object(storage) {
            for (kp, vp) in stdlib::dict_occupied_entries(storage, k_md, v_md, false) {
                err = encode_via_unkeyed_elem(uec_self, uec_md, uec_wt, kp, k_md, k_wt);
                if err != 0 {
                    break;
                }
                err = encode_via_unkeyed_elem(uec_self, uec_md, uec_wt, vp, v_md, v_wt);
                if err != 0 {
                    break;
                }
            }
        }
        metadata::destroy_buffer(uec_md, uec.as_mut_ptr() as u64);
        return err;
    }

    // Data: unkeyed sequence of UInt8
    if ty == super::overlays::md_data() {
        let bytes = super::overlays::data_words_to_vec(rd64(val), rd64(val + 8));
        let Some(mut uec) = get_unkeyed_enc_container(enc) else {
            return 0;
        };
        let (uec_md, uec_wt) = (uec[3], uec[4]);
        let uec_self = metadata::project_buffer(uec_md, uec.as_mut_ptr() as u64);
        let u8_f = proto_slot_fn(
            uec_wt,
            stdlib::proto_unkeyed_encoding_container(),
            "_$ss24UnkeyedEncodingContainerP6encodeyys5UInt8VKFTq",
        );
        let mut err = 0u64;
        if u8_f != 0 {
            for &b in &bytes {
                let mut c = abi::SwiftCall { func: u8_f, self_: uec_self, ..Default::default() };
                c.gpr[0] = b as u64;
                c.gpr[1] = uec_md;
                c.gpr[2] = uec_wt;
                abi::invoke(&mut c);
                if c.error != 0 {
                    err = c.error;
                    break;
                }
            }
        }
        metadata::destroy_buffer(uec_md, uec.as_mut_ptr() as u64);
        return err;
    }

    // Duration: unkeyed (seconds: Int64, attoseconds: Int64)
    if ty == stdlib::md_duration() {
        let Some(mut uec) = get_unkeyed_enc_container(enc) else {
            return 0;
        };
        let (uec_md, uec_wt) = (uec[3], uec[4]);
        let uec_self = metadata::project_buffer(uec_md, uec.as_mut_ptr() as u64);
        let i64_f = proto_slot_fn(
            uec_wt,
            stdlib::proto_unkeyed_encoding_container(),
            "_$ss24UnkeyedEncodingContainerP6encodeyys5Int64VKFTq",
        );
        let mut err = 0u64;
        if i64_f != 0 {
            for off in [0u64, 8u64] {
                let mut c = abi::SwiftCall { func: i64_f, self_: uec_self, ..Default::default() };
                c.gpr[0] = rd64(val + off);
                c.gpr[1] = uec_md;
                c.gpr[2] = uec_wt;
                abi::invoke(&mut c);
                if c.error != 0 {
                    err = c.error;
                    break;
                }
            }
        }
        metadata::destroy_buffer(uec_md, uec.as_mut_ptr() as u64);
        return err;
    }

    // Single-value types
    let Some(mut svc) = get_single_value_enc_container(enc) else {
        return 0;
    };
    let (svc_md, svc_wt) = (svc[3], svc[4]);
    let svc_self = metadata::project_buffer(svc_md, svc.as_mut_ptr() as u64);

    let err = if ty == stdlib::md_string() {
        encode_string_to_svc(svc_self, svc_md, svc_wt, rd64(val), rd64(val + 8))
    } else if let Some(s) = text(val, ty) {
        let (w0, w1) = stdlib::rust_to_string(&s);
        let e = encode_string_to_svc(svc_self, svc_md, svc_wt, w0, w1);
        stdlib::string_release(w0, w1);
        e
    } else if ty == super::overlays::md_uuid() {
        let b: [u8; 16] = std::array::from_fn(|i| rd8(val + i as u64));
        let s = format!(
            "{:02X}{:02X}{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}",
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7], b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
        );
        let (w0, w1) = stdlib::rust_to_string(&s);
        let e = encode_string_to_svc(svc_self, svc_md, svc_wt, w0, w1);
        stdlib::string_release(w0, w1);
        e
    } else if ty == super::overlays::md_url() {
        let nsurl = rd64(val);
        let s = if nsurl != 0 {
            let abs = unsafe { crate::frameworks::objc::msg_send(nsurl, "absoluteString", &[]) };
            super::overlays::nsstring_to_rust(abs)
        } else {
            String::new()
        };
        let (w0, w1) = stdlib::rust_to_string(&s);
        let e = encode_string_to_svc(svc_self, svc_md, svc_wt, w0, w1);
        stdlib::string_release(w0, w1);
        e
    } else if ty == super::overlays::md_locale() {
        let nsloc = rd64(val);
        let s = if nsloc != 0 {
            let id = unsafe { crate::frameworks::objc::msg_send(nsloc, "localeIdentifier", &[]) };
            super::overlays::nsstring_to_rust(id)
        } else {
            String::new()
        };
        let (w0, w1) = stdlib::rust_to_string(&s);
        let e = encode_string_to_svc(svc_self, svc_md, svc_wt, w0, w1);
        stdlib::string_release(w0, w1);
        e
    } else if ty == stdlib::md_bool() {
        encode_int_to_svc(svc_self, svc_md, svc_wt, "_$ss28SingleValueEncodingContainerP6encodeyySbKFTq", (rd8(val) & 1) as u64)
    } else if ty == stdlib::md_double() || ty == stdlib::md_cgfloat() || ty == super::overlays::md_date() {
        encode_float_to_svc(svc_self, svc_md, svc_wt, "_$ss28SingleValueEncodingContainerP6encodeyySdKFTq", rd64(val))
    } else if ty == stdlib::md_float() {
        encode_float_to_svc(svc_self, svc_md, svc_wt, "_$ss28SingleValueEncodingContainerP6encodeyySfKFTq", rd32(val) as u64)
    } else if ty == stdlib::md_int() {
        encode_int_to_svc(svc_self, svc_md, svc_wt, "_$ss28SingleValueEncodingContainerP6encodeyySiKFTq", rd64(val))
    } else if ty == stdlib::md_uint() {
        encode_int_to_svc(svc_self, svc_md, svc_wt, "_$ss28SingleValueEncodingContainerP6encodeyySuKFTq", rd64(val))
    } else if ty == stdlib::md_int8() {
        encode_int_to_svc(svc_self, svc_md, svc_wt, "_$ss28SingleValueEncodingContainerP6encodeyys4Int8VKFTq", rd8(val) as i8 as i64 as u64)
    } else if ty == stdlib::md_int16() {
        encode_int_to_svc(svc_self, svc_md, svc_wt, "_$ss28SingleValueEncodingContainerP6encodeyys5Int16VKFTq", rd16(val) as i16 as i64 as u64)
    } else if ty == stdlib::md_int32() {
        encode_int_to_svc(svc_self, svc_md, svc_wt, "_$ss28SingleValueEncodingContainerP6encodeyys5Int32VKFTq", rd32(val) as i32 as i64 as u64)
    } else if ty == stdlib::md_int64() {
        encode_int_to_svc(svc_self, svc_md, svc_wt, "_$ss28SingleValueEncodingContainerP6encodeyys5Int64VKFTq", rd64(val))
    } else if ty == stdlib::md_uint8() {
        encode_int_to_svc(svc_self, svc_md, svc_wt, "_$ss28SingleValueEncodingContainerP6encodeyys5UInt8VKFTq", rd8(val) as u64)
    } else if ty == stdlib::md_uint16() {
        encode_int_to_svc(svc_self, svc_md, svc_wt, "_$ss28SingleValueEncodingContainerP6encodeyys6UInt16VKFTq", rd16(val) as u64)
    } else if ty == stdlib::md_uint32() {
        encode_int_to_svc(svc_self, svc_md, svc_wt, "_$ss28SingleValueEncodingContainerP6encodeyys6UInt32VKFTq", rd32(val) as u64)
    } else if ty == stdlib::md_uint64() {
        encode_int_to_svc(svc_self, svc_md, svc_wt, "_$ss28SingleValueEncodingContainerP6encodeyys6UInt64VKFTq", rd64(val))
    } else {
        0
    };
    metadata::destroy_buffer(svc_md, svc.as_mut_ptr() as u64);
    err
}

extern "C" fn body_plain_encode(f: &mut Frame) {
    let enc = f.arg(0);
    let ty = type_of_table(f.arg(2), f.arg(1));
    f.error = encode_value_to_encoder(f.self_, ty, enc);
}
crate::swift_entry!(obuntu_plain_encode, body_plain_encode);

pub(crate) fn decode_value_from_decoder(out: u64, ty: u64, dec: u64) -> u64 {
    if out == 0 || ty == 0 || dec < 0x1000 {
        return 0;
    }
    if let Some((val, cfg, path)) = super::codable::decoder_ex_val(dec) {
        return super::codable::decode_any_value(&val, ty, 0, &cfg, &path, out).err().unwrap_or(0);
    }
    let dec_md = rd64(dec + 24);
    let dec_wt = rd64(dec + 32);
    let svc_fn = proto_slot_fn(
        dec_wt,
        stdlib::proto_decoder(),
        "_$ss7DecoderP20singleValueContainers06Singlec8DecodingD0_pyKFTq",
    );
    if svc_fn == 0 || dec_md < 0x1000 {
        return 0;
    }
    let dec_self = metadata::project_buffer(dec_md, dec);
    let mut svc = [0u64; 5];
    let mut c = abi::SwiftCall {
        func: svc_fn,
        self_: dec_self,
        indirect: svc.as_mut_ptr() as u64,
        ..Default::default()
    };
    c.gpr[0] = dec_md;
    c.gpr[1] = dec_wt;
    abi::invoke(&mut c);
    if c.error != 0 {
        return c.error;
    }
    let (svc_md, svc_wt) = (svc[3], svc[4]);
    if svc_md == 0 || svc_wt == 0 {
        return 0;
    }
    let svc_self = metadata::project_buffer(svc_md, svc.as_mut_ptr() as u64);

    let call_decode = |req_sym: &str| -> (u64, u64, u64, u64) {
        let f = proto_slot_fn(svc_wt, stdlib::proto_single_value_decoding_container(), req_sym);
        if f == 0 {
            return (0, 0, 0, 0);
        }
        let mut dc = abi::SwiftCall { func: f, self_: svc_self, ..Default::default() };
        dc.gpr[0] = svc_md;
        dc.gpr[1] = svc_wt;
        abi::invoke(&mut dc);
        (dc.ret[0], dc.ret[1], dc.fret[0], dc.error)
    };

    let td = generic::descriptor_of(ty);
    let err = if td == stdlib::desc_optional() {
        let wrapped = rd64(generic::generic_args_ptr(ty));
        let nil_f = proto_slot_fn(
            svc_wt,
            stdlib::proto_single_value_decoding_container(),
            "_$ss28SingleValueDecodingContainerP9decodeNilSbyFTq",
        );
        let is_nil = if nil_f != 0 {
            let mut nc = abi::SwiftCall { func: nil_f, self_: svc_self, ..Default::default() };
            nc.gpr[0] = svc_md;
            nc.gpr[1] = svc_wt;
            abi::invoke(&mut nc);
            (nc.ret[0] & 1) != 0
        } else {
            true
        };
        if is_nil {
            metadata::vwt_store_tag_sp(wrapped, out, 1, 1);
            0
        } else {
            let w_wt = conformance::swift_conformsToProtocol2(wrapped, stdlib::proto_decodable());
            let gen_f = proto_slot_fn(
                svc_wt,
                stdlib::proto_single_value_decoding_container(),
                "_$ss28SingleValueDecodingContainerP6decodeyqd__qd__mKSeRd__lFTq",
            );
            if gen_f != 0 && w_wt != 0 {
                let mut dc = abi::SwiftCall { func: gen_f, self_: svc_self, indirect: out, ..Default::default() };
                dc.gpr[0] = wrapped;
                dc.gpr[1] = wrapped;
                dc.gpr[2] = w_wt;
                dc.gpr[3] = svc_md;
                dc.gpr[4] = svc_wt;
                abi::invoke(&mut dc);
                if dc.error == 0 {
                    metadata::vwt_store_tag_sp(wrapped, out, 0, 1);
                }
                dc.error
            } else {
                metadata::vwt_store_tag_sp(wrapped, out, 1, 1);
                0
            }
        }
    } else if ty == stdlib::md_string() {
        let (w0, w1, _, e) = call_decode("_$ss28SingleValueDecodingContainerP6decodeyS2SmKFTq");
        if e == 0 {
            wr64(out, w0);
            wr64(out + 8, w1);
        }
        e
    } else if ty == stdlib::md_bool() {
        let (r, _, _, e) = call_decode("_$ss28SingleValueDecodingContainerP6decodeyS2bmKFTq");
        if e == 0 {
            wr8(out, (r & 1) as u8);
        }
        e
    } else if ty == stdlib::md_double() || ty == stdlib::md_cgfloat() || ty == super::overlays::md_date() {
        let (_, _, f0, e) = call_decode("_$ss28SingleValueDecodingContainerP6decodeyS2dmKFTq");
        if e == 0 {
            wr64(out, f0);
        }
        e
    } else if ty == stdlib::md_float() {
        let (_, _, f0, e) = call_decode("_$ss28SingleValueDecodingContainerP6decodeyS2fmKFTq");
        if e == 0 {
            wr32(out, f0 as u32);
        }
        e
    } else if ty == stdlib::md_int() {
        let (r, _, _, e) = call_decode("_$ss28SingleValueDecodingContainerP6decodeyS2imKFTq");
        if e == 0 {
            wr64(out, r);
        }
        e
    } else if ty == stdlib::md_uint() {
        let (r, _, _, e) = call_decode("_$ss28SingleValueDecodingContainerP6decodeyS2umKFTq");
        if e == 0 {
            wr64(out, r);
        }
        e
    } else if ty == stdlib::md_int8() {
        let (r, _, _, e) = call_decode("_$ss28SingleValueDecodingContainerP6decodeys4Int8VAEmKFTq");
        if e == 0 {
            wr8(out, r as u8);
        }
        e
    } else if ty == stdlib::md_int16() {
        let (r, _, _, e) = call_decode("_$ss28SingleValueDecodingContainerP6decodeys5Int16VAEmKFTq");
        if e == 0 {
            wr16(out, r as u16);
        }
        e
    } else if ty == stdlib::md_int32() {
        let (r, _, _, e) = call_decode("_$ss28SingleValueDecodingContainerP6decodeys5Int32VAEmKFTq");
        if e == 0 {
            wr32(out, r as u32);
        }
        e
    } else if ty == stdlib::md_int64() {
        let (r, _, _, e) = call_decode("_$ss28SingleValueDecodingContainerP6decodeys5Int64VAEmKFTq");
        if e == 0 {
            wr64(out, r);
        }
        e
    } else if ty == stdlib::md_uint8() {
        let (r, _, _, e) = call_decode("_$ss28SingleValueDecodingContainerP6decodeys5UInt8VAEmKFTq");
        if e == 0 {
            wr8(out, r as u8);
        }
        e
    } else if ty == stdlib::md_uint16() {
        let (r, _, _, e) = call_decode("_$ss28SingleValueDecodingContainerP6decodeys6UInt16VAEmKFTq");
        if e == 0 {
            wr16(out, r as u16);
        }
        e
    } else if ty == stdlib::md_uint32() {
        let (r, _, _, e) = call_decode("_$ss28SingleValueDecodingContainerP6decodeys6UInt32VAEmKFTq");
        if e == 0 {
            wr32(out, r as u32);
        }
        e
    } else if ty == stdlib::md_uint64() {
        let (r, _, _, e) = call_decode("_$ss28SingleValueDecodingContainerP6decodeys6UInt64VAEmKFTq");
        if e == 0 {
            wr64(out, r);
        }
        e
    } else {
        0
    };
    metadata::destroy_buffer(svc_md, svc.as_mut_ptr() as u64);
    err
}

extern "C" fn body_plain_decode(f: &mut Frame) {
    let dec = f.arg(0);
    let ty = type_of_table(f.arg(2), if f.arg(1) != 0 { f.arg(1) } else { f.self_ });
    f.error = decode_value_from_decoder(f.indirect, ty, dec);
}
crate::swift_entry!(obuntu_plain_decode, body_plain_decode);

pub fn plain_decode_addr() -> u64 {
    crate::entry_addr!(obuntu_plain_decode)
}

fn generic_codable_wt(type_desc: u64, encodable: bool) -> u64 {
    static WTS: OnceLock<Mutex<HashMap<(u64, bool), u64>>> = OnceLock::new();
    let map = WTS.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(&wt) = map.lock().unwrap().get(&(type_desc, encodable)) {
        return wt;
    }
    let proto = if encodable { stdlib::proto_encodable() } else { stdlib::proto_decodable() };
    let witness = if encodable {
        crate::entry_addr!(obuntu_plain_encode)
    } else {
        crate::entry_addr!(obuntu_plain_decode)
    };
    let wt = stdlib::make_witness_table_unregistered(proto, type_desc, &[witness]);
    *map.lock().unwrap().entry((type_desc, encodable)).or_insert(wt)
}

/// Generic conformance descriptor for `Array`/`ContiguousArray`/`Set`/`Optional`/`Dictionary`/`Range`
/// conforming to `Encodable` or `Decodable`.
pub fn generic_codable_cd(type_desc: u64, encodable: bool) -> u64 {
    rd64(generic_codable_wt(type_desc, encodable))
}

fn generic_codable_wt_for_1(ty: u64, encodable: bool) -> u64 {
    let ga = generic::generic_args_ptr(ty);
    if ga == 0 {
        return 0;
    }
    let elem = rd64(ga);
    let proto = if encodable { stdlib::proto_encodable() } else { stdlib::proto_decodable() };
    if elem == 0 || conformance::swift_conformsToProtocol2(elem, proto) == 0 {
        return 0;
    }
    let td = generic::descriptor_of(ty);
    generic_codable_wt(td, encodable)
}

fn generic_codable_wt_for_2(ty: u64, encodable: bool) -> u64 {
    let ga = generic::generic_args_ptr(ty);
    if ga == 0 {
        return 0;
    }
    let (a, b) = (rd64(ga), rd64(ga + 8));
    let proto = if encodable { stdlib::proto_encodable() } else { stdlib::proto_decodable() };
    if a == 0 || b == 0
        || conformance::swift_conformsToProtocol2(a, proto) == 0
        || conformance::swift_conformsToProtocol2(b, proto) == 0
    {
        return 0;
    }
    let td = generic::descriptor_of(ty);
    generic_codable_wt(td, encodable)
}

fn factory_enc1(ty: u64) -> u64 { generic_codable_wt_for_1(ty, true) }
fn factory_dec1(ty: u64) -> u64 { generic_codable_wt_for_1(ty, false) }
fn factory_enc2(ty: u64) -> u64 { generic_codable_wt_for_2(ty, true) }
fn factory_dec2(ty: u64) -> u64 { generic_codable_wt_for_2(ty, false) }

/// Witness table of a built-in type for `Equatable`, `Hashable`, `Comparable`, `Encodable`, or `Decodable`.
pub fn plain_table(ty: u64, protocol: &str) -> u64 {
    static T: OnceLock<Mutex<HashMap<(u64, String), u64>>> = OnceLock::new();
    let tables = T.get_or_init(|| Mutex::new(HashMap::new()));
    let key = (ty, protocol.to_string());
    if let Some(&w) = tables.lock().unwrap().get(&key) {
        return w;
    }
    let d = generic::descriptor_of(ty);
    let p = stdlib::swift_protocol(protocol);
    let w = match protocol {
        "Equatable" => stdlib::make_witness_table(p, d, &[crate::entry_addr!(obuntu_plain_eq)]),
        "Hashable" => stdlib::make_witness_table(
            p,
            d,
            &[
                plain_table(ty, "Equatable"),
                crate::entry_addr!(obuntu_plain_hash_value),
                crate::entry_addr!(obuntu_plain_hash_into),
                crate::entry_addr!(obuntu_plain_raw_hash),
            ],
        ),
        "Encodable" => stdlib::make_witness_table(p, d, &[crate::entry_addr!(obuntu_plain_encode)]),
        "Decodable" => stdlib::make_witness_table(p, d, &[crate::entry_addr!(obuntu_plain_decode)]),
        _ => {
            let w = stdlib::make_witness_table(p, d, &[plain_table(ty, "Equatable")]);
            for (symbol, f) in [
                ("_$sSL1loiySbx_xtFZTq", crate::entry_addr!(obuntu_plain_lt)),
                ("_$sSL2leoiySbx_xtFZTq", crate::entry_addr!(obuntu_plain_le)),
                ("_$sSL2geoiySbx_xtFZTq", crate::entry_addr!(obuntu_plain_ge)),
                ("_$sSL1goiySbx_xtFZTq", crate::entry_addr!(obuntu_plain_gt)),
            ] {
                let slot = requirement(symbol).unwrap() - desc::protocol_requirements_start(p);
                wr64(w + 8 + slot, f);
            }
            w
        }
    };
    let w = *tables.lock().unwrap().entry(key).or_insert(w);
    conformance::register_direct_conformance(ty, p, w);
    w
}

/// Make every built-in conformance findable at run time.
pub fn register_plain_tables() {
    for &(_, ty, _) in plain_types() {
        plain_table(ty, "Hashable");
        if ty != stdlib::md_bool() && ty != stdlib::md_object_identifier() {
            plain_table(ty, "Comparable");
        }
        if ty != stdlib::md_object_identifier() {
            plain_table(ty, "Encodable");
            plain_table(ty, "Decodable");
        }
    }
    for &(_, ty, _) in extra_codable_types() {
        plain_table(ty, "Encodable");
        plain_table(ty, "Decodable");
    }
    let pe = stdlib::proto_encodable();
    let pd = stdlib::proto_decodable();
    for td in [
        stdlib::desc_array(),
        stdlib::desc_contiguous_array(),
        stdlib::desc_set(),
        stdlib::desc_optional(),
        stdlib::desc_range(),
        stdlib::desc_closed_range(),
    ] {
        conformance::register_generic_conformance_factory(td, pe, factory_enc1);
        conformance::register_generic_conformance_factory(td, pd, factory_dec1);
    }
    conformance::register_generic_conformance_factory(stdlib::desc_dictionary(), pe, factory_enc2);
    conformance::register_generic_conformance_factory(stdlib::desc_dictionary(), pd, factory_dec2);
}

/// `_$s<type>S{Q,H,L,E,e}{s,AA}{WP,Mc}`: table or conformance descriptor of a built-in type.
fn plain_symbol(symbol: &str) -> Option<u64> {
    let body = symbol.strip_prefix("_$s")?;
    let (body, descriptor) = match body.strip_suffix("WP") {
        Some(b) => (b, false),
        None => (body.strip_suffix("Mc")?, true),
    };
    let body = body.strip_suffix("AA").or_else(|| body.strip_suffix('s')).unwrap_or(body);
    let (name, protocol) = [
        ("SQ", "Equatable"),
        ("SH", "Hashable"),
        ("SL", "Comparable"),
        ("SE", "Encodable"),
        ("Se", "Decodable"),
    ]
    .iter()
    .find_map(|&(s, p)| body.strip_suffix(s).map(|n| (n, p)))?;
    let ty = plain_types()
        .iter()
        .find(|t| t.0 == name)
        .or_else(|| extra_codable_types().iter().find(|t| t.0 == name))?
        .1;
    let w = plain_table(ty, protocol);
    Some(if descriptor { rd64(w) } else { w })
}

pub fn round(x: f64, rule: u8) -> f64 {
    match rule {
        0 => x.round(),
        1 => x.round_ties_even(),
        2 => x.ceil(),
        3 => x.floor(),
        4 => x.trunc(),
        _ => if x < 0.0 { x.floor() } else { x.ceil() },
    }
}

// ---------------------------------------------------------------- KeyedEncodingContainer<K>

fn desc_kec() -> u64 {
    static D: OnceLock<u64> = OnceLock::new();
    *D.get_or_init(|| {
        stdlib::make_generic_value_desc("Swift", "KeyedEncodingContainer", false, 1, metadata::builtins().native, 0)
    })
}

extern "C" fn ma_kec(req: u64, key_md: u64) -> metadata::MetadataResponse {
    let args = [key_md];
    generic::swift_getGenericMetadata(req, args.as_ptr() as u64, desc_kec())
}

extern "C" fn body_kec_box_destroy(f: &mut Frame) {
    let obj = f.self_;
    if obj >= 0x1000 {
        let c_ptr = rd64(obj + 16);
        let c_md = rd64(obj + 24);
        if c_ptr >= 0x1000 && c_md >= 0x1000 {
            let sz = metadata::size_of(c_md);
            let align = metadata::align_mask_of(c_md).max(15);
            if sz > 0 {
                metadata::vwt_destroy(c_md, c_ptr);
            }
            super::heap::swift_slowDealloc(c_ptr, sz.max(16), align);
        }
        super::heap::swift_deallocObject(obj, 48, 7);
    }
}
crate::swift_entry!(obuntu_kec_box_destroy, body_kec_box_destroy);

fn kec_box_md() -> u64 {
    static MD: OnceLock<u64> = OnceLock::new();
    *MD.get_or_init(|| {
        let full = super::arena::alloc(16 + 80, 16);
        wr64(full, crate::entry_addr!(obuntu_kec_box_destroy));
        wr64(full + 8, metadata::builtins().native);
        let md = full + 16;
        wr64(md, 0);
        wr64(md + 8, super::interop::swift_object_class());
        wr32(md + 32, 2); // Swift class flag
        wr32(md + 48, 48); // instanceSize
        wr16(md + 52, 7); // alignMask
        wr32(md + 56, 80); // classSize
        wr32(md + 60, 16); // classAddressPoint
        md
    })
}

extern "C" fn body_kec_init(f: &mut Frame) {
    let src = f.arg(0);
    let key_md = f.arg(1);
    let c_md = f.arg(2);
    let c_wt = f.arg(3);
    let c_ptr = if c_md >= 0x1000 && src >= 0x1000 {
        let sz = metadata::size_of(c_md);
        let align = metadata::align_mask_of(c_md).max(15);
        let buf = super::heap::swift_slowAlloc(sz.max(16), align);
        unsafe { std::ptr::write_bytes(buf as *mut u8, 0, sz.max(16)) };
        if sz > 0 {
            metadata::vwt_init_with_take(c_md, buf, src);
        }
        buf
    } else {
        0
    };
    let obj = super::heap::swift_allocObject(kec_box_md(), 48, 7);
    wr64(obj + 16, c_ptr);
    wr64(obj + 24, c_md);
    wr64(obj + 32, c_wt);
    wr64(obj + 40, key_md);
    if f.indirect != 0 {
        wr64(f.indirect, obj);
    }
    f.ret1(obj);
}
crate::swift_entry!(obuntu_kec_init, body_kec_init);

fn kec_parts(self_ptr: u64) -> Option<(u64, u64, u64)> {
    if self_ptr < 0x1000 {
        return None;
    }
    let obj = rd64(self_ptr);
    if obj < 0x1000 {
        return None;
    }
    let c_ptr = rd64(obj + 16);
    let c_md = rd64(obj + 24);
    let c_wt = rd64(obj + 32);
    if c_ptr < 0x1000 || c_md < 0x1000 || c_wt < 0x1000 {
        return None;
    }
    Some((c_ptr, c_md, c_wt))
}

fn kec_call_int(c_ptr: u64, c_md: u64, c_wt: u64, req_sym: &str, val: u64, key_ptr: u64) -> u64 {
    let f = proto_slot_fn(c_wt, stdlib::proto_keyed_encoding_container_protocol(), req_sym);
    if f == 0 {
        return 0;
    }
    let mut c = abi::SwiftCall { func: f, self_: c_ptr, ..Default::default() };
    c.gpr[0] = val;
    c.gpr[1] = key_ptr;
    c.gpr[2] = c_md;
    c.gpr[3] = c_wt;
    abi::invoke(&mut c);
    c.error
}

fn kec_call_float(c_ptr: u64, c_md: u64, c_wt: u64, req_sym: &str, bits: u64, key_ptr: u64) -> u64 {
    let f = proto_slot_fn(c_wt, stdlib::proto_keyed_encoding_container_protocol(), req_sym);
    if f == 0 {
        return 0;
    }
    let mut c = abi::SwiftCall { func: f, self_: c_ptr, ..Default::default() };
    c.xmm[0] = bits;
    c.gpr[0] = key_ptr;
    c.gpr[1] = c_md;
    c.gpr[2] = c_wt;
    abi::invoke(&mut c);
    c.error
}

fn kec_call_string(c_ptr: u64, c_md: u64, c_wt: u64, w0: u64, w1: u64, key_ptr: u64) -> u64 {
    let f = proto_slot_fn(
        c_wt,
        stdlib::proto_keyed_encoding_container_protocol(),
        "_$ss30KeyedEncodingContainerProtocolP6encode_6forKeyySS_0G0QztKFTq",
    );
    if f == 0 {
        return 0;
    }
    let mut c = abi::SwiftCall { func: f, self_: c_ptr, ..Default::default() };
    c.gpr[0] = w0;
    c.gpr[1] = w1;
    c.gpr[2] = key_ptr;
    c.gpr[3] = c_md;
    c.gpr[4] = c_wt;
    abi::invoke(&mut c);
    c.error
}

fn kec_call_generic(c_ptr: u64, c_md: u64, c_wt: u64, val_ptr: u64, key_ptr: u64, t_md: u64, t_wt: u64) -> u64 {
    let f = proto_slot_fn(
        c_wt,
        stdlib::proto_keyed_encoding_container_protocol(),
        "_$ss30KeyedEncodingContainerProtocolP6encode_6forKeyyqd___0G0QztKSERd__lFTq",
    );
    if f == 0 {
        return 0;
    }
    let mut c = abi::SwiftCall { func: f, self_: c_ptr, ..Default::default() };
    c.gpr[0] = val_ptr;
    c.gpr[1] = key_ptr;
    c.gpr[2] = t_md;
    c.gpr[3] = t_wt;
    c.gpr[4] = c_md;
    c.gpr[5] = c_wt;
    abi::invoke(&mut c);
    c.error
}

extern "C" fn body_kec_encode_nil(f: &mut Frame) {
    if let Some((c_ptr, c_md, c_wt)) = kec_parts(f.self_) {
        let func = proto_slot_fn(
            c_wt,
            stdlib::proto_keyed_encoding_container_protocol(),
            "_$ss30KeyedEncodingContainerProtocolP9encodeNil6forKeyy0H0Qz_tKFTq",
        );
        if func != 0 {
            let mut c = abi::SwiftCall { func, self_: c_ptr, ..Default::default() };
            c.gpr[0] = f.arg(0);
            c.gpr[1] = c_md;
            c.gpr[2] = c_wt;
            abi::invoke(&mut c);
            f.error = c.error;
        }
    }
}
crate::swift_entry!(obuntu_kec_encode_nil, body_kec_encode_nil);

extern "C" fn body_kec_encode_string(f: &mut Frame) {
    if let Some((c_ptr, c_md, c_wt)) = kec_parts(f.self_) {
        f.error = kec_call_string(c_ptr, c_md, c_wt, f.arg(0), f.arg(1), f.arg(2));
    }
}
crate::swift_entry!(obuntu_kec_encode_string, body_kec_encode_string);

extern "C" fn body_kec_encode_generic(f: &mut Frame) {
    if let Some((c_ptr, c_md, c_wt)) = kec_parts(f.self_) {
        f.error = kec_call_generic(c_ptr, c_md, c_wt, f.arg(0), f.arg(1), f.arg(3), f.arg(4));
    }
}
crate::swift_entry!(obuntu_kec_encode_generic, body_kec_encode_generic);

macro_rules! kec_int_entry {
    ($sym:ident, $body:ident, $req:literal) => {
        extern "C" fn $body(f: &mut Frame) {
            if let Some((c_ptr, c_md, c_wt)) = kec_parts(f.self_) {
                f.error = kec_call_int(c_ptr, c_md, c_wt, $req, f.arg(0), f.arg(1));
            }
        }
        crate::swift_entry!($sym, $body);
    };
}
kec_int_entry!(obuntu_kec_encode_bool, body_kec_encode_bool, "_$ss30KeyedEncodingContainerProtocolP6encode_6forKeyySb_0G0QztKFTq");
kec_int_entry!(obuntu_kec_encode_int, body_kec_encode_int, "_$ss30KeyedEncodingContainerProtocolP6encode_6forKeyySi_0G0QztKFTq");
kec_int_entry!(obuntu_kec_encode_int8, body_kec_encode_int8, "_$ss30KeyedEncodingContainerProtocolP6encode_6forKeyys4Int8V_0G0QztKFTq");
kec_int_entry!(obuntu_kec_encode_int16, body_kec_encode_int16, "_$ss30KeyedEncodingContainerProtocolP6encode_6forKeyys5Int16V_0G0QztKFTq");
kec_int_entry!(obuntu_kec_encode_int32, body_kec_encode_int32, "_$ss30KeyedEncodingContainerProtocolP6encode_6forKeyys5Int32V_0G0QztKFTq");
kec_int_entry!(obuntu_kec_encode_int64, body_kec_encode_int64, "_$ss30KeyedEncodingContainerProtocolP6encode_6forKeyys5Int64V_0G0QztKFTq");
kec_int_entry!(obuntu_kec_encode_uint, body_kec_encode_uint, "_$ss30KeyedEncodingContainerProtocolP6encode_6forKeyySu_0G0QztKFTq");
kec_int_entry!(obuntu_kec_encode_uint8, body_kec_encode_uint8, "_$ss30KeyedEncodingContainerProtocolP6encode_6forKeyys5UInt8V_0G0QztKFTq");
kec_int_entry!(obuntu_kec_encode_uint16, body_kec_encode_uint16, "_$ss30KeyedEncodingContainerProtocolP6encode_6forKeyys6UInt16V_0G0QztKFTq");
kec_int_entry!(obuntu_kec_encode_uint32, body_kec_encode_uint32, "_$ss30KeyedEncodingContainerProtocolP6encode_6forKeyys6UInt32V_0G0QztKFTq");
kec_int_entry!(obuntu_kec_encode_uint64, body_kec_encode_uint64, "_$ss30KeyedEncodingContainerProtocolP6encode_6forKeyys6UInt64V_0G0QztKFTq");

extern "C" fn body_kec_encode_double(f: &mut Frame) {
    if let Some((c_ptr, c_md, c_wt)) = kec_parts(f.self_) {
        f.error = kec_call_float(
            c_ptr,
            c_md,
            c_wt,
            "_$ss30KeyedEncodingContainerProtocolP6encode_6forKeyySd_0G0QztKFTq",
            f.xmm[0],
            f.arg(0),
        );
    }
}
crate::swift_entry!(obuntu_kec_encode_double, body_kec_encode_double);

extern "C" fn body_kec_encode_float(f: &mut Frame) {
    if let Some((c_ptr, c_md, c_wt)) = kec_parts(f.self_) {
        f.error = kec_call_float(
            c_ptr,
            c_md,
            c_wt,
            "_$ss30KeyedEncodingContainerProtocolP6encode_6forKeyySf_0G0QztKFTq",
            f.xmm[0],
            f.arg(0),
        );
    }
}
crate::swift_entry!(obuntu_kec_encode_float, body_kec_encode_float);

extern "C" fn body_kec_opt_string(f: &mut Frame) {
    if f.arg(1) == 0 {
        return;
    }
    if let Some((c_ptr, c_md, c_wt)) = kec_parts(f.self_) {
        f.error = kec_call_string(c_ptr, c_md, c_wt, f.arg(0), f.arg(1), f.arg(2));
    }
}
crate::swift_entry!(obuntu_kec_opt_string, body_kec_opt_string);

extern "C" fn body_kec_opt_bool(f: &mut Frame) {
    let raw = f.arg(0) as u8;
    if raw > 1 {
        return;
    }
    if let Some((c_ptr, c_md, c_wt)) = kec_parts(f.self_) {
        f.error = kec_call_int(
            c_ptr,
            c_md,
            c_wt,
            "_$ss30KeyedEncodingContainerProtocolP6encode_6forKeyySb_0G0QztKFTq",
            raw as u64,
            f.arg(1),
        );
    }
}
crate::swift_entry!(obuntu_kec_opt_bool, body_kec_opt_bool);

extern "C" fn body_kec_opt_generic(f: &mut Frame) {
    let opt_ptr = f.arg(0);
    let key_ptr = f.arg(1);
    let t_md = f.arg(3);
    let t_wt = f.arg(4);
    if opt_ptr < 0x1000 || t_md < 0x1000 {
        return;
    }
    if metadata::vwt_get_tag_sp(t_md, opt_ptr, 1) != 0 {
        return;
    }
    if let Some((c_ptr, c_md, c_wt)) = kec_parts(f.self_) {
        f.error = kec_call_generic(c_ptr, c_md, c_wt, opt_ptr, key_ptr, t_md, t_wt);
    }
}
crate::swift_entry!(obuntu_kec_opt_generic, body_kec_opt_generic);

macro_rules! kec_opt_int_entry {
    ($sym:ident, $body:ident, $req:literal) => {
        extern "C" fn $body(f: &mut Frame) {
            if (f.arg(1) & 1) != 0 {
                return;
            }
            if let Some((c_ptr, c_md, c_wt)) = kec_parts(f.self_) {
                f.error = kec_call_int(c_ptr, c_md, c_wt, $req, f.arg(0), f.arg(2));
            }
        }
        crate::swift_entry!($sym, $body);
    };
}
kec_opt_int_entry!(obuntu_kec_opt_int, body_kec_opt_int, "_$ss30KeyedEncodingContainerProtocolP6encode_6forKeyySi_0G0QztKFTq");
kec_opt_int_entry!(obuntu_kec_opt_int8, body_kec_opt_int8, "_$ss30KeyedEncodingContainerProtocolP6encode_6forKeyys4Int8V_0G0QztKFTq");
kec_opt_int_entry!(obuntu_kec_opt_int16, body_kec_opt_int16, "_$ss30KeyedEncodingContainerProtocolP6encode_6forKeyys5Int16V_0G0QztKFTq");
kec_opt_int_entry!(obuntu_kec_opt_int32, body_kec_opt_int32, "_$ss30KeyedEncodingContainerProtocolP6encode_6forKeyys5Int32V_0G0QztKFTq");
kec_opt_int_entry!(obuntu_kec_opt_int64, body_kec_opt_int64, "_$ss30KeyedEncodingContainerProtocolP6encode_6forKeyys5Int64V_0G0QztKFTq");
kec_opt_int_entry!(obuntu_kec_opt_uint, body_kec_opt_uint, "_$ss30KeyedEncodingContainerProtocolP6encode_6forKeyySu_0G0QztKFTq");
kec_opt_int_entry!(obuntu_kec_opt_uint8, body_kec_opt_uint8, "_$ss30KeyedEncodingContainerProtocolP6encode_6forKeyys5UInt8V_0G0QztKFTq");
kec_opt_int_entry!(obuntu_kec_opt_uint16, body_kec_opt_uint16, "_$ss30KeyedEncodingContainerProtocolP6encode_6forKeyys6UInt16V_0G0QztKFTq");
kec_opt_int_entry!(obuntu_kec_opt_uint32, body_kec_opt_uint32, "_$ss30KeyedEncodingContainerProtocolP6encode_6forKeyys6UInt32V_0G0QztKFTq");
kec_opt_int_entry!(obuntu_kec_opt_uint64, body_kec_opt_uint64, "_$ss30KeyedEncodingContainerProtocolP6encode_6forKeyys6UInt64V_0G0QztKFTq");

extern "C" fn body_kec_opt_double(f: &mut Frame) {
    if (f.arg(1) & 1) != 0 {
        return;
    }
    if let Some((c_ptr, c_md, c_wt)) = kec_parts(f.self_) {
        f.error = kec_call_float(
            c_ptr,
            c_md,
            c_wt,
            "_$ss30KeyedEncodingContainerProtocolP6encode_6forKeyySd_0G0QztKFTq",
            f.arg(0),
            f.arg(2),
        );
    }
}
crate::swift_entry!(obuntu_kec_opt_double, body_kec_opt_double);

extern "C" fn body_kec_opt_float(f: &mut Frame) {
    if (f.arg(1) & 1) != 0 {
        return;
    }
    if let Some((c_ptr, c_md, c_wt)) = kec_parts(f.self_) {
        f.error = kec_call_float(
            c_ptr,
            c_md,
            c_wt,
            "_$ss30KeyedEncodingContainerProtocolP6encode_6forKeyySf_0G0QztKFTq",
            f.arg(0),
            f.arg(2),
        );
    }
}
crate::swift_entry!(obuntu_kec_opt_float, body_kec_opt_float);

extern "C" fn body_kec_nested(f: &mut Frame) {
    if let Some((c_ptr, c_md, c_wt)) = kec_parts(f.self_) {
        let func = proto_slot_fn(
            c_wt,
            stdlib::proto_keyed_encoding_container_protocol(),
            "_$ss30KeyedEncodingContainerProtocolP06nestedC07keyedBy6forKeys0abC0Vyqd__Gqd__m_0G0Qzts9CodingKeyRd__lFTq",
        );
        if func != 0 {
            let mut c = abi::SwiftCall {
                func,
                self_: c_ptr,
                indirect: f.indirect,
                ..Default::default()
            };
            c.gpr[0] = f.arg(0);
            c.gpr[1] = f.arg(1);
            c.gpr[2] = f.arg(3);
            c.gpr[3] = f.arg(4);
            c.gpr[4] = c_md;
            c.gpr[5] = c_wt;
            abi::invoke(&mut c);
            f.ret = c.ret;
            f.error = c.error;
        }
    }
}
crate::swift_entry!(obuntu_kec_nested, body_kec_nested);

extern "C" fn body_kec_super_encoder(f: &mut Frame) {
    if let Some((c_ptr, c_md, c_wt)) = kec_parts(f.self_) {
        let func = proto_slot_fn(
            c_wt,
            stdlib::proto_keyed_encoding_container_protocol(),
            "_$ss30KeyedEncodingContainerProtocolP12superEncoder6forKeys0F0_p0G0Qz_tFTq",
        );
        if func != 0 {
            let mut c = abi::SwiftCall {
                func,
                self_: c_ptr,
                indirect: f.indirect,
                ..Default::default()
            };
            c.gpr[0] = f.arg(0);
            c.gpr[1] = c_md;
            c.gpr[2] = c_wt;
            abi::invoke(&mut c);
            f.ret = c.ret;
            f.error = c.error;
        }
    }
}
crate::swift_entry!(obuntu_kec_super_encoder, body_kec_super_encoder);

// KeyedEncodingContainerProtocol default extension `encodeIfPresent`
extern "C" fn body_kecp_opt_string(f: &mut Frame) {
    if f.arg(1) == 0 {
        return;
    }
    f.error = kec_call_string(f.self_, f.arg(3), f.arg(4), f.arg(0), f.arg(1), f.arg(2));
}
crate::swift_entry!(obuntu_kecp_opt_string, body_kecp_opt_string);

extern "C" fn body_kecp_opt_bool(f: &mut Frame) {
    let raw = f.arg(0) as u8;
    if raw > 1 {
        return;
    }
    f.error = kec_call_int(
        f.self_,
        f.arg(2),
        f.arg(3),
        "_$ss30KeyedEncodingContainerProtocolP6encode_6forKeyySb_0G0QztKFTq",
        raw as u64,
        f.arg(1),
    );
}
crate::swift_entry!(obuntu_kecp_opt_bool, body_kecp_opt_bool);

extern "C" fn body_kecp_opt_generic(f: &mut Frame) {
    let opt_ptr = f.arg(0);
    let key_ptr = f.arg(1);
    let self_md = f.arg(2);
    let t_md = f.arg(3);
    let self_wt = f.arg(4);
    let t_wt = f.arg(5);
    if opt_ptr < 0x1000 || t_md < 0x1000 {
        return;
    }
    if metadata::vwt_get_tag_sp(t_md, opt_ptr, 1) != 0 {
        return;
    }
    f.error = kec_call_generic(f.self_, self_md, self_wt, opt_ptr, key_ptr, t_md, t_wt);
}
crate::swift_entry!(obuntu_kecp_opt_generic, body_kecp_opt_generic);

macro_rules! kecp_opt_int_entry {
    ($sym:ident, $body:ident, $req:literal) => {
        extern "C" fn $body(f: &mut Frame) {
            if (f.arg(1) & 1) != 0 {
                return;
            }
            f.error = kec_call_int(f.self_, f.arg(3), f.arg(4), $req, f.arg(0), f.arg(2));
        }
        crate::swift_entry!($sym, $body);
    };
}
kecp_opt_int_entry!(obuntu_kecp_opt_int, body_kecp_opt_int, "_$ss30KeyedEncodingContainerProtocolP6encode_6forKeyySi_0G0QztKFTq");
kecp_opt_int_entry!(obuntu_kecp_opt_int8, body_kecp_opt_int8, "_$ss30KeyedEncodingContainerProtocolP6encode_6forKeyys4Int8V_0G0QztKFTq");
kecp_opt_int_entry!(obuntu_kecp_opt_int16, body_kecp_opt_int16, "_$ss30KeyedEncodingContainerProtocolP6encode_6forKeyys5Int16V_0G0QztKFTq");
kecp_opt_int_entry!(obuntu_kecp_opt_int32, body_kecp_opt_int32, "_$ss30KeyedEncodingContainerProtocolP6encode_6forKeyys5Int32V_0G0QztKFTq");
kecp_opt_int_entry!(obuntu_kecp_opt_int64, body_kecp_opt_int64, "_$ss30KeyedEncodingContainerProtocolP6encode_6forKeyys5Int64V_0G0QztKFTq");
kecp_opt_int_entry!(obuntu_kecp_opt_uint, body_kecp_opt_uint, "_$ss30KeyedEncodingContainerProtocolP6encode_6forKeyySu_0G0QztKFTq");
kecp_opt_int_entry!(obuntu_kecp_opt_uint8, body_kecp_opt_uint8, "_$ss30KeyedEncodingContainerProtocolP6encode_6forKeyys5UInt8V_0G0QztKFTq");
kecp_opt_int_entry!(obuntu_kecp_opt_uint16, body_kecp_opt_uint16, "_$ss30KeyedEncodingContainerProtocolP6encode_6forKeyys6UInt16V_0G0QztKFTq");
kecp_opt_int_entry!(obuntu_kecp_opt_uint32, body_kecp_opt_uint32, "_$ss30KeyedEncodingContainerProtocolP6encode_6forKeyys6UInt32V_0G0QztKFTq");
kecp_opt_int_entry!(obuntu_kecp_opt_uint64, body_kecp_opt_uint64, "_$ss30KeyedEncodingContainerProtocolP6encode_6forKeyys6UInt64V_0G0QztKFTq");

extern "C" fn body_kecp_opt_double(f: &mut Frame) {
    if (f.arg(1) & 1) != 0 {
        return;
    }
    f.error = kec_call_float(
        f.self_,
        f.arg(3),
        f.arg(4),
        "_$ss30KeyedEncodingContainerProtocolP6encode_6forKeyySd_0G0QztKFTq",
        f.arg(0),
        f.arg(2),
    );
}
crate::swift_entry!(obuntu_kecp_opt_double, body_kecp_opt_double);

extern "C" fn body_kecp_opt_float(f: &mut Frame) {
    if (f.arg(1) & 1) != 0 {
        return;
    }
    f.error = kec_call_float(
        f.self_,
        f.arg(3),
        f.arg(4),
        "_$ss30KeyedEncodingContainerProtocolP6encode_6forKeyySf_0G0QztKFTq",
        f.arg(0),
        f.arg(2),
    );
}
crate::swift_entry!(obuntu_kecp_opt_float, body_kecp_opt_float);

extern "C" fn body_kecp_noop(f: &mut Frame) {
    f.error = 0;
}
crate::swift_entry!(obuntu_kecp_noop, body_kecp_noop);

fn resolve_kec(symbol: &str) -> Option<u64> {
    let a = match symbol {
        "_$ss22KeyedEncodingContainerVMn" => desc_kec(),
        "_$ss22KeyedEncodingContainerVMa" => ma_kec as *const () as u64,
        "_$ss22KeyedEncodingContainerVyAByxGqd__c3KeyQyd__Rszs0abC8ProtocolRd__lufC" => {
            crate::entry_addr!(obuntu_kec_init)
        }
        "_$ss22KeyedEncodingContainerV9encodeNil6forKeyyx_tKF" => crate::entry_addr!(obuntu_kec_encode_nil),
        "_$ss22KeyedEncodingContainerV6encode_6forKeyySS_xtKF" => crate::entry_addr!(obuntu_kec_encode_string),
        "_$ss22KeyedEncodingContainerV6encode_6forKeyyqd___xtKSERd__lF" => crate::entry_addr!(obuntu_kec_encode_generic),
        "_$ss22KeyedEncodingContainerV6encode_6forKeyySb_xtKF" => crate::entry_addr!(obuntu_kec_encode_bool),
        "_$ss22KeyedEncodingContainerV6encode_6forKeyySi_xtKF" => crate::entry_addr!(obuntu_kec_encode_int),
        "_$ss22KeyedEncodingContainerV6encode_6forKeyys4Int8V_xtKF" => crate::entry_addr!(obuntu_kec_encode_int8),
        "_$ss22KeyedEncodingContainerV6encode_6forKeyys5Int16V_xtKF" => crate::entry_addr!(obuntu_kec_encode_int16),
        "_$ss22KeyedEncodingContainerV6encode_6forKeyys5Int32V_xtKF" => crate::entry_addr!(obuntu_kec_encode_int32),
        "_$ss22KeyedEncodingContainerV6encode_6forKeyys5Int64V_xtKF" => crate::entry_addr!(obuntu_kec_encode_int64),
        "_$ss22KeyedEncodingContainerV6encode_6forKeyySu_xtKF" => crate::entry_addr!(obuntu_kec_encode_uint),
        "_$ss22KeyedEncodingContainerV6encode_6forKeyys5UInt8V_xtKF" => crate::entry_addr!(obuntu_kec_encode_uint8),
        "_$ss22KeyedEncodingContainerV6encode_6forKeyys6UInt16V_xtKF" => crate::entry_addr!(obuntu_kec_encode_uint16),
        "_$ss22KeyedEncodingContainerV6encode_6forKeyys6UInt32V_xtKF" => crate::entry_addr!(obuntu_kec_encode_uint32),
        "_$ss22KeyedEncodingContainerV6encode_6forKeyys6UInt64V_xtKF" => crate::entry_addr!(obuntu_kec_encode_uint64),
        "_$ss22KeyedEncodingContainerV6encode_6forKeyySd_xtKF" => crate::entry_addr!(obuntu_kec_encode_double),
        "_$ss22KeyedEncodingContainerV6encode_6forKeyySf_xtKF" => crate::entry_addr!(obuntu_kec_encode_float),
        "_$ss22KeyedEncodingContainerV15encodeIfPresent_6forKeyySSSg_xtKF" => crate::entry_addr!(obuntu_kec_opt_string),
        "_$ss22KeyedEncodingContainerV15encodeIfPresent_6forKeyySbSg_xtKF" => crate::entry_addr!(obuntu_kec_opt_bool),
        "_$ss22KeyedEncodingContainerV15encodeIfPresent_6forKeyyqd__Sg_xtKSERd__lF" => {
            crate::entry_addr!(obuntu_kec_opt_generic)
        }
        "_$ss22KeyedEncodingContainerV15encodeIfPresent_6forKeyySiSg_xtKF" => crate::entry_addr!(obuntu_kec_opt_int),
        "_$ss22KeyedEncodingContainerV15encodeIfPresent_6forKeyys4Int8VSg_xtKF" => crate::entry_addr!(obuntu_kec_opt_int8),
        "_$ss22KeyedEncodingContainerV15encodeIfPresent_6forKeyys5Int16VSg_xtKF" => crate::entry_addr!(obuntu_kec_opt_int16),
        "_$ss22KeyedEncodingContainerV15encodeIfPresent_6forKeyys5Int32VSg_xtKF" => crate::entry_addr!(obuntu_kec_opt_int32),
        "_$ss22KeyedEncodingContainerV15encodeIfPresent_6forKeyys5Int64VSg_xtKF" => crate::entry_addr!(obuntu_kec_opt_int64),
        "_$ss22KeyedEncodingContainerV15encodeIfPresent_6forKeyySuSg_xtKF" => crate::entry_addr!(obuntu_kec_opt_uint),
        "_$ss22KeyedEncodingContainerV15encodeIfPresent_6forKeyys5UInt8VSg_xtKF" => crate::entry_addr!(obuntu_kec_opt_uint8),
        "_$ss22KeyedEncodingContainerV15encodeIfPresent_6forKeyys6UInt16VSg_xtKF" => crate::entry_addr!(obuntu_kec_opt_uint16),
        "_$ss22KeyedEncodingContainerV15encodeIfPresent_6forKeyys6UInt32VSg_xtKF" => crate::entry_addr!(obuntu_kec_opt_uint32),
        "_$ss22KeyedEncodingContainerV15encodeIfPresent_6forKeyys6UInt64VSg_xtKF" => crate::entry_addr!(obuntu_kec_opt_uint64),
        "_$ss22KeyedEncodingContainerV15encodeIfPresent_6forKeyySdSg_xtKF" => crate::entry_addr!(obuntu_kec_opt_double),
        "_$ss22KeyedEncodingContainerV15encodeIfPresent_6forKeyySfSg_xtKF" => crate::entry_addr!(obuntu_kec_opt_float),
        "_$ss22KeyedEncodingContainerV06nestedC07keyedBy6forKeyAByqd__Gqd__m_xts06CodingH0Rd__lF" => {
            crate::entry_addr!(obuntu_kec_nested)
        }
        "_$ss22KeyedEncodingContainerV12superEncoder6forKeys0E0_px_tF" => {
            crate::entry_addr!(obuntu_kec_super_encoder)
        }
        // KeyedEncodingContainerProtocol default extensions
        "_$ss30KeyedEncodingContainerProtocolPsE15encodeIfPresent_6forKeyySSSg_0I0QztKF" => {
            crate::entry_addr!(obuntu_kecp_opt_string)
        }
        "_$ss30KeyedEncodingContainerProtocolPsE15encodeIfPresent_6forKeyySbSg_0I0QztKF" => {
            crate::entry_addr!(obuntu_kecp_opt_bool)
        }
        "_$ss30KeyedEncodingContainerProtocolPsE15encodeIfPresent_6forKeyyqd__Sg_0I0QztKSERd__lF" => {
            crate::entry_addr!(obuntu_kecp_opt_generic)
        }
        "_$ss30KeyedEncodingContainerProtocolPsE15encodeIfPresent_6forKeyySiSg_0I0QztKF" => {
            crate::entry_addr!(obuntu_kecp_opt_int)
        }
        "_$ss30KeyedEncodingContainerProtocolPsE15encodeIfPresent_6forKeyys4Int8VSg_0I0QztKF" => {
            crate::entry_addr!(obuntu_kecp_opt_int8)
        }
        "_$ss30KeyedEncodingContainerProtocolPsE15encodeIfPresent_6forKeyys5Int16VSg_0I0QztKF" => {
            crate::entry_addr!(obuntu_kecp_opt_int16)
        }
        "_$ss30KeyedEncodingContainerProtocolPsE15encodeIfPresent_6forKeyys5Int32VSg_0I0QztKF" => {
            crate::entry_addr!(obuntu_kecp_opt_int32)
        }
        "_$ss30KeyedEncodingContainerProtocolPsE15encodeIfPresent_6forKeyys5Int64VSg_0I0QztKF" => {
            crate::entry_addr!(obuntu_kecp_opt_int64)
        }
        "_$ss30KeyedEncodingContainerProtocolPsE15encodeIfPresent_6forKeyySuSg_0I0QztKF" => {
            crate::entry_addr!(obuntu_kecp_opt_uint)
        }
        "_$ss30KeyedEncodingContainerProtocolPsE15encodeIfPresent_6forKeyys5UInt8VSg_0I0QztKF" => {
            crate::entry_addr!(obuntu_kecp_opt_uint8)
        }
        "_$ss30KeyedEncodingContainerProtocolPsE15encodeIfPresent_6forKeyys6UInt16VSg_0I0QztKF" => {
            crate::entry_addr!(obuntu_kecp_opt_uint16)
        }
        "_$ss30KeyedEncodingContainerProtocolPsE15encodeIfPresent_6forKeyys6UInt32VSg_0I0QztKF" => {
            crate::entry_addr!(obuntu_kecp_opt_uint32)
        }
        "_$ss30KeyedEncodingContainerProtocolPsE15encodeIfPresent_6forKeyys6UInt64VSg_0I0QztKF" => {
            crate::entry_addr!(obuntu_kecp_opt_uint64)
        }
        "_$ss30KeyedEncodingContainerProtocolPsE15encodeIfPresent_6forKeyySdSg_0I0QztKF" => {
            crate::entry_addr!(obuntu_kecp_opt_double)
        }
        "_$ss30KeyedEncodingContainerProtocolPsE15encodeIfPresent_6forKeyySfSg_0I0QztKF" => {
            crate::entry_addr!(obuntu_kecp_opt_float)
        }
        "_$ss30KeyedEncodingContainerProtocolPsE15encodeIfPresent_6forKeyys6Int128VSg_0I0QztKF"
        | "_$ss30KeyedEncodingContainerProtocolPsE15encodeIfPresent_6forKeyys7UInt128VSg_0I0QztKF"
        | "_$ss30KeyedEncodingContainerProtocolPsE6encode_6forKeyys6Int128V_0G0QztKF"
        | "_$ss30KeyedEncodingContainerProtocolPsE6encode_6forKeyys7UInt128V_0G0QztKF"
        | "_$ss30KeyedEncodingContainerProtocolPsE17encodeConditional_6forKeyyqd___0H0QztKRld__CSERd__lF" => {
            crate::entry_addr!(obuntu_kecp_noop)
        }
        _ => return None,
    };
    Some(a)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requirement_symbols_name_distinct_slots() {
        super::super::ensure();
        let p = stdlib::proto_collection();
        let at = |s: &str| requirement(s).unwrap();
        let base = desc::protocol_requirements_start(p);
        let all = ["_$sSl5countSivgTq", "_$sSl5index5after5IndexQzAD_tFTq", "_$sSl9formIndex5aftery0B0Qzz_tFTq", "_$s5IndexSlTl", "_$sSlSTTb"];
        let mut seen: Vec<u64> = all.iter().map(|s| at(s)).collect();
        assert!(seen.iter().all(|a| (*a - base) % 8 == 0 && *a >= base));
        seen.sort();
        seen.dedup();
        assert_eq!(seen.len(), all.len());
        assert_eq!(at("_$sSl5countSivgTq"), at("_$sSl5countSivgTq"));
        // slots read by the runtime
        assert_eq!(at("_$sSH4hash4intoys6HasherVz_tFTq"), desc::protocol_requirements_start(stdlib::proto_hashable()) + 16);
    }

    #[test]
    fn associated_types_are_found_from_the_base_descriptor() {
        super::super::ensure();
        // the way compiled code asks: (table, type, `...TL`, `...Tl`)
        let p = stdlib::proto_iterator();
        let element = requirement("_$s7ElementStTl").unwrap();
        let wt = stdlib::make_witness_table(p, stdlib::desc_array(), &[]);
        wr64(wt + 8 + (element - desc::protocol_requirements_start(p)), stdlib::md_string());
        let base = super::super::resolve("_$sStTL").unwrap();
        assert_eq!(conformance::swift_getAssociatedTypeWitness(0, wt, stdlib::md_int(), base, element).value, stdlib::md_string());
    }

    #[test]
    fn word_substitutions_in_protocol_names() {
        super::super::ensure();
        // "ExpressibleByArrayLiteral", spelled with words of the associated type's name
        let a = parse("_$s19ArrayLiteralElements013ExpressibleByaB0PTl").unwrap();
        assert_eq!((a.module.as_str(), a.protocol.as_str(), a.key.as_str()), ("Swift", "ExpressibleByArrayLiteral", "assoc:ArrayLiteralElement"));
        assert_eq!(canonical_stem("_$s7SwiftUI0A13Representable").as_deref(), Some("_$s7SwiftUI18SwiftRepresentable"));
        assert!(parse("_$s7Combine14AnyCancellableC6cancelyyFTq").is_none(), "a class method");
    }

    extern "C" fn body_test_count(f: &mut Frame) {
        // (Self metadata, Self: Collection) after no formal arguments
        f.ret1(rd64(f.self_) + (f.arg(0) == 0x1234_0000) as u64);
    }
    crate::swift_entry!(obuntu_test_witness_count, body_test_count);

    #[test]
    fn thunk_calls_the_witness_in_the_table() {
        super::super::ensure();
        let p = stdlib::proto_collection();
        let req = requirement("_$sSl5countSivgTq").unwrap();
        let slot = ((req - desc::protocol_requirements_start(p)) / 8) as usize;
        let mut witnesses = vec![0u64; slot + 1];
        witnesses[slot] = crate::entry_addr!(obuntu_test_witness_count);
        let wt = stdlib::make_witness_table(p, stdlib::desc_array(), &witnesses);
        let value = 41u64;
        let mut c = abi::SwiftCall { func: resolve("_$sSl5countSivgTj").unwrap(), self_: &value as *const u64 as u64, ..Default::default() };
        c.gpr[0] = 0x1234_0000;
        c.gpr[1] = wt;
        abi::invoke(&mut c);
        assert_eq!(c.ret[0], 42);
    }

    #[test]
    fn hashing_through_the_witness_table() {
        super::super::ensure();
        // `x.hash(into:)` / `_rawHashValue` / `==` on generic values: self by address
        let raw = |p: u64, ty: u64| {
            let wt = plain_table(ty, "Hashable");
            let f = rd64(wt + 32);
            abi::call_self(f, p, &[7, ty, wt]).0
        };
        let s = |t: &str| {
            let (a, b) = stdlib::rust_to_string(t);
            [a, b]
        };
        let (a, b, c) = (s("a fairly long key"), s("a fairly long key"), s("other"));
        let st = stdlib::md_string();
        assert_eq!(raw(a.as_ptr() as u64, st), raw(b.as_ptr() as u64, st));
        assert_ne!(raw(a.as_ptr() as u64, st), raw(c.as_ptr() as u64, st));
        let (x, y) = (3u8, 3u8);
        let u8_ = stdlib::md_uint8();
        assert_eq!(raw(&x as *const u8 as u64, u8_), raw(&y as *const u8 as u64, u8_));
        assert_eq!(resolve("_$ss5UInt8VSHsWP"), Some(plain_table(u8_, "Hashable")));
        assert_eq!(conformance::swift_conformsToProtocol2(stdlib::md_double(), stdlib::proto_hashable()), plain_table(stdlib::md_double(), "Hashable"));
    }

    #[test]
    fn built_in_numbers_have_witnesses() {
        super::super::ensure();
        let wt = stdlib::make_witness_table(stdlib::swift_protocol("AdditiveArithmetic"), stdlib::desc_int(), &[]);
        let (a, b, mut out) = (40i32, 2i32, 0i32);
        let mut c = abi::SwiftCall { func: resolve("_$ss18AdditiveArithmeticP1poiyxx_xtFZTj").unwrap(), indirect: &mut out as *mut i32 as u64, ..Default::default() };
        c.gpr[..4].copy_from_slice(&[&a as *const i32 as u64, &b as *const i32 as u64, stdlib::md_int32(), wt]);
        abi::invoke(&mut c);
        assert_eq!(out, 42);
    }

    static CAPTURED_ENCODED: OnceLock<Mutex<String>> = OnceLock::new();

    extern "C" fn body_test_svc_encode_str(f: &mut Frame) {
        let s = stdlib::string_to_rust(f.arg(0), f.arg(1));
        *CAPTURED_ENCODED.get_or_init(|| Mutex::new(String::new())).lock().unwrap() = s;
    }
    crate::swift_entry!(obuntu_test_svc_encode_str, body_test_svc_encode_str);

    extern "C" fn body_test_enc_svc(f: &mut Frame) {
        let svc_wt = rd64(f.self_);
        wr64(f.indirect, 0);
        wr64(f.indirect + 24, stdlib::md_int());
        wr64(f.indirect + 32, svc_wt);
    }
    crate::swift_entry!(obuntu_test_enc_svc, body_test_enc_svc);

    #[test]
    fn codable_conformances_and_encode_dispatch() {
        super::super::ensure();
        let pe = stdlib::proto_encodable();
        let pd = stdlib::proto_decodable();

        // Direct stdlib & Foundation conformances
        for ty in [
            stdlib::md_string(),
            stdlib::md_int(),
            stdlib::md_bool(),
            stdlib::md_double(),
            stdlib::md_duration(),
            super::super::overlays::md_data(),
            super::super::overlays::md_date(),
            super::super::overlays::md_url(),
            super::super::overlays::md_uuid(),
        ] {
            assert_ne!(conformance::swift_conformsToProtocol2(ty, pe), 0);
            assert_ne!(conformance::swift_conformsToProtocol2(ty, pd), 0);
        }
        assert_eq!(resolve("_$sSSSEsWP"), Some(plain_table(stdlib::md_string(), "Encodable")));
        assert_eq!(resolve("_$s10Foundation4UUIDVSEAAMc"), Some(rd64(plain_table(super::super::overlays::md_uuid(), "Encodable"))));

        // ObjectIdentifier is NOT Codable
        assert_eq!(conformance::swift_conformsToProtocol2(stdlib::md_object_identifier(), pe), 0);

        // Generic conditional conformances
        let arr_str = stdlib::md_array(stdlib::md_string());
        let arr_oid = stdlib::md_array(stdlib::md_object_identifier());
        let opt_int = stdlib::md_optional(stdlib::md_int());
        assert_ne!(conformance::swift_conformsToProtocol2(arr_str, pe), 0);
        assert_eq!(conformance::swift_conformsToProtocol2(arr_oid, pe), 0);
        assert_ne!(conformance::swift_conformsToProtocol2(opt_int, pd), 0);

        // Dynamic cast `String` -> `any Encodable`
        let ex_enc = metadata::existential_metadata(false, 0, &[pe]);
        let (w0, w1) = stdlib::rust_to_string("hello-codable");
        let mut src = [w0, w1];
        let mut dst = [0u64; 5];
        assert!(super::super::cast::swift_dynamicCast(
            dst.as_mut_ptr() as u64,
            src.as_mut_ptr() as u64,
            stdlib::md_string(),
            ex_enc,
            0,
        ));
        assert_eq!(dst[3], stdlib::md_string());
        assert_eq!(dst[4], plain_table(stdlib::md_string(), "Encodable"));

        // Invoke `Encodable.encode(to:)` witness through mock Encoder -> SingleValueEncodingContainer
        let svc_proto = stdlib::proto_single_value_encoding_container();
        let svc_slot = ((requirement("_$ss28SingleValueEncodingContainerP6encodeyySSKFTq").unwrap()
            - desc::protocol_requirements_start(svc_proto)) / 8) as usize;
        let mut svc_wits = vec![0u64; svc_slot + 1];
        svc_wits[svc_slot] = crate::entry_addr!(obuntu_test_svc_encode_str);
        let svc_wt = stdlib::make_witness_table(svc_proto, stdlib::desc_int(), &svc_wits);

        let enc_proto = stdlib::proto_encoder();
        let enc_slot = ((requirement("_$ss7EncoderP20singleValueContainers06Singlec8EncodingD0_pyFTq").unwrap()
            - desc::protocol_requirements_start(enc_proto)) / 8) as usize;
        let mut enc_wits = vec![0u64; enc_slot + 1];
        enc_wits[enc_slot] = crate::entry_addr!(obuntu_test_enc_svc);
        let enc_wt = stdlib::make_witness_table(enc_proto, stdlib::desc_int(), &enc_wits);

        let mut enc_ex = [svc_wt, 0, 0, stdlib::md_int(), enc_wt];
        let encode_fn = rd64(dst[4] + 8);
        let mut c = abi::SwiftCall { func: encode_fn, self_: src.as_ptr() as u64, ..Default::default() };
        c.gpr[0] = enc_ex.as_mut_ptr() as u64;
        c.gpr[1] = stdlib::md_string();
        c.gpr[2] = dst[4];
        abi::invoke(&mut c);
        assert_eq!(c.error, 0);
        assert_eq!(
            CAPTURED_ENCODED.get_or_init(|| Mutex::new(String::new())).lock().unwrap().as_str(),
            "hello-codable"
        );
    }
}
