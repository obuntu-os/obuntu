//! Swift 5 mangled type name demangler and runtime metadata resolver.
//!
//! Handles the complete Swift 5 type mangling grammar emitted in metadata
//! records (`__swift5_fieldmd`, superclass names, conditional requirements,
//! associated type witnesses, opaque type underlying types) and passed to
//! `swift_getTypeByMangledNameInContext*`:
//! - Symbolic references (`\x01` direct context, `\x02` indirect context,
//!   `\x09` direct accessor, `\x0a` indirect accessor, `\x13`/`\x14` opaque,
//!   `\x15` direct generic type parameter)
//! - Standard substitutions (`Si`, `Su`, `Sb`, `Sd`, `Sf`, `SS`, `Sa`, `SD`,
//!   `Sh`, `Sq`, `Sp`, `SP`, `Sv`, `SV`, `So`, `Sc`, `s`, `yt`, `yp`, `yXl`,
//!   `Bi...`, `Bf...`, `Bp`, `Bo`, `BO`, `Bb`)
//! - Generic instantiations (`y...G`), tuples (`t`), functions (`c`, `K`, `Ya`, `X*`),
//!   metatypes (`m`, `XMT`), existentials (`p`), generic parameters (`x`, `qd__`, `q_`, `q0_`, ...),
//!   and nested nominal types (`V`, `C`, `O`, `P`).

#![allow(non_snake_case, dead_code)]

use super::abi::{rd32, rd64, rd8, rdi32};
use super::{conformance, desc, generic, metadata, sections, stdlib};

/// Determine the byte length of a Swift mangled name (which may contain embedded
/// 5-byte symbolic references with NUL bytes inside their 32-bit offsets!).
pub fn mangled_name_len(ptr: u64) -> usize {
    if ptr == 0 {
        return 0;
    }
    let mut i = 0usize;
    loop {
        let b = rd8(ptr + i as u64);
        if b == 0 {
            return i;
        }
        if (0x01..=0x17).contains(&b) {
            i += 5; // 1-byte kind + 4-byte relative offset
        } else if (0x18..=0x1f).contains(&b) {
            i += 9; // 1-byte kind + 8-byte absolute pointer
        } else {
            i += 1;
        }
        if i > 65536 {
            return i;
        }
    }
}

/// Extract a context descriptor directly from a mangled type name (used by `desc::qualified_name`
/// for `CK_EXTENSION` extended types).
pub fn context_descriptor_of_mangled(ptr: u64, _ctx: u64) -> Option<u64> {
    if ptr == 0 {
        return None;
    }
    let len = mangled_name_len(ptr);
    if len == 0 {
        return None;
    }
    let mut p = Parser::new(ptr, len, 0, 0);
    p.resolve = false;
    match p.parse_node() {
        Some(Node::Context(d)) => Some(d),
        Some(Node::BoundGeneric(d, _)) => Some(d),
        Some(Node::Metadata(m)) => {
            let d = generic::descriptor_of(m);
            if d != 0 { Some(d) } else { None }
        }
        _ => None,
    }
}

#[derive(Clone, Debug)]
enum Node {
    Module(String),
    Context(u64),
    Metadata(u64),
    BoundGeneric(u64, Vec<u64>),
    Protocol(u64),
    ObjCProtocol(u64),
    ProtocolList(Vec<Node>),
    Ident(String),
    List(Vec<Node>),
    /// Generic parameter (depth, index)
    GenericParam(usize, usize),
    /// Dependent member (base, assoc_name)
    /// `Base.Name`, with the protocol that declares it when the mangling names one (else 0).
    DependentMember(Box<Node>, String, u64),
    TupleElt(Option<String>, u64),
    /// `_`: Swift's `FirstElementMarker` (sits on top of the first element of a
    /// tuple / protocol list / generic argument level).
    Marker,
    /// `d`: variadic tuple element / parameter marker.
    Variadic,
    /// A tuple whose elements keep their parameter flags and labels, so it can
    /// be either a tuple type or a function parameter list.
    Tuple(Vec<TupleItem>),
    /// A type wrapped in a parameter ownership / attribute operator
    /// (`z` inout, `h` shared, `n` owned, `Yi` isolated, `Yu` sending, `Yk`).
    Flagged(u32, u64),
    /// Function type modifiers pushed before `c` / `X?` (`K`, `YK`, `Ya`, `Yb`, `Yc`, `YA`, `YT`).
    FnMod(FnMod),
}

#[derive(Clone, Debug)]
struct TupleItem {
    md: u64,
    flags: u32,
    label: Option<String>,
}

#[derive(Clone, Debug)]
enum FnMod {
    Throws(u64),
    Async,
    Sendable,
    GlobalActor(u64),
    IsolatedAny,
    SendingResult,
}

// `ParameterFlags` (swift/ABI/MetadataValues.h)
const PF_INOUT: u32 = 1;
const PF_SHARED: u32 = 2;
const PF_OWNED: u32 = 3;
const PF_VARIADIC: u32 = 0x80;
const PF_AUTOCLOSURE: u32 = 0x100;
const PF_NO_DERIVATIVE: u32 = 0x200;
const PF_ISOLATED: u32 = 0x400;
const PF_SENDING: u32 = 0x800;
// `ExtendedFunctionTypeFlags`
const EXT_TYPED_THROWS: u32 = 0x1;
const EXT_ISOLATED_ANY: u32 = 0x2;
const EXT_SENDING_RESULT: u32 = 0x10;

/// A nominal type by module + name: a registered descriptor (generic or not), else a
/// runtime-provided stdlib metadata.
fn nominal_node(mod_name: &str, name: &str) -> Node {
    if let Some(d) = stdlib::lookup_stdlib_descriptor(mod_name, name) {
        Node::Context(d)
    } else if let Some(&d) = sections::find_types(mod_name, name).first() {
        Node::Context(d)
    } else if let Some(m) = stdlib::lookup_stdlib_type(mod_name, name) {
        Node::Metadata(m)
    } else {
        Node::Metadata(0)
    }
}

fn tuple_metadata_of(items: &[TupleItem]) -> u64 {
    if items.is_empty() {
        return metadata::empty_tuple();
    }
    if items.len() == 1 && items[0].label.is_none() {
        return items[0].md;
    }
    let elts: Vec<u64> = items.iter().map(|i| i.md).collect();
    if items.iter().any(|i| i.label.is_some()) {
        // Runtime label string: each label followed by a space ("a  b " = (a:, _, b:)).
        let mut l = String::new();
        for i in items {
            if let Some(s) = &i.label {
                l.push_str(s);
            }
            l.push(' ');
        }
        let c = std::ffi::CString::new(l).unwrap_or_default();
        metadata::tuple_metadata(&elts, c.as_ptr() as u64)
    } else {
        metadata::tuple_metadata(&elts, 0)
    }
}

/// Swift standard substitutions (`swift/Demangling/StandardTypesMangling.def`);
/// `second` selects the `Sc` (_Concurrency) table.
fn standard_substitution(ch: u8, second: bool) -> Option<Node> {
    let proto = |m: &str, n: &str| Node::Protocol(stdlib::lookup_or_create_protocol(m, n));
    if second {
        super::concurrency::ensure();
        let c = "_Concurrency";
        return Some(match ch {
            b'A' => proto(c, "Actor"),
            b'C' => nominal_node(c, "CheckedContinuation"),
            b'c' => nominal_node(c, "UnsafeContinuation"),
            b'E' => nominal_node(c, "CancellationError"),
            b'e' => nominal_node(c, "UnownedSerialExecutor"),
            b'F' => proto(c, "Executor"),
            b'f' => proto(c, "SerialExecutor"),
            b'G' => nominal_node(c, "TaskGroup"),
            b'g' => nominal_node(c, "ThrowingTaskGroup"),
            b'h' => proto(c, "TaskExecutor"),
            b'I' => proto(c, "AsyncIteratorProtocol"),
            b'i' => proto(c, "AsyncSequence"),
            b'J' => nominal_node(c, "UnownedJob"),
            b'M' => nominal_node(c, "MainActor"),
            b'P' => nominal_node(c, "TaskPriority"),
            b'S' => nominal_node(c, "AsyncStream"),
            b's' => nominal_node(c, "AsyncThrowingStream"),
            b'T' => nominal_node(c, "Task"),
            b't' => nominal_node(c, "UnsafeCurrentTask"),
            _ => return None,
        });
    }
    let s = "Swift";
    Some(match ch {
        // structures
        b'A' => nominal_node(s, "AutoreleasingUnsafeMutablePointer"),
        b'a' => Node::Context(stdlib::desc_array()),
        b'b' => Node::Metadata(stdlib::md_bool()),
        b'D' => Node::Context(stdlib::desc_dictionary()),
        b'd' => Node::Metadata(stdlib::md_double()),
        b'f' => Node::Metadata(stdlib::md_float()),
        b'h' => Node::Context(stdlib::desc_set()),
        b'I' => nominal_node(s, "DefaultIndices"),
        b'i' => Node::Metadata(stdlib::md_int()),
        b'J' => Node::Metadata(stdlib::md_character()),
        b'N' => Node::Context(stdlib::desc_closed_range()),
        b'n' => Node::Context(stdlib::desc_range()),
        b'O' => Node::Metadata(stdlib::md_object_identifier()),
        b'P' => Node::Context(stdlib::desc_unsafe_pointer()),
        b'p' => Node::Context(stdlib::desc_unsafe_mutable_pointer()),
        b'R' => Node::Context(stdlib::desc_unsafe_buffer_pointer()),
        b'r' => Node::Context(stdlib::desc_unsafe_mutable_buffer_pointer()),
        b'S' => Node::Metadata(stdlib::md_string()),
        b's' => Node::Metadata(stdlib::md_substring()),
        b'u' => Node::Metadata(stdlib::md_uint()),
        b'V' => Node::Metadata(stdlib::md_unsafe_raw_pointer()),
        b'v' => Node::Metadata(stdlib::md_unsafe_mutable_raw_pointer()),
        b'W' => nominal_node(s, "UnsafeRawBufferPointer"),
        b'w' => nominal_node(s, "UnsafeMutableRawBufferPointer"),
        // enums
        b'q' => Node::Context(stdlib::desc_optional()),
        // protocols
        b'B' => proto(s, "BinaryFloatingPoint"),
        b'E' => Node::Protocol(stdlib::proto_encodable()),
        b'e' => Node::Protocol(stdlib::proto_decodable()),
        b'F' => proto(s, "FloatingPoint"),
        b'G' => proto(s, "RandomNumberGenerator"),
        b'H' => Node::Protocol(stdlib::proto_hashable()),
        b'j' => proto(s, "Numeric"),
        b'K' => Node::Protocol(stdlib::proto_bidirectional_collection()),
        b'k' => Node::Protocol(stdlib::proto_random_access_collection()),
        b'L' => Node::Protocol(stdlib::proto_comparable()),
        b'l' => Node::Protocol(stdlib::proto_collection()),
        b'M' => Node::Protocol(stdlib::proto_mutable_collection()),
        b'm' => Node::Protocol(stdlib::proto_range_replaceable_collection()),
        b'Q' => Node::Protocol(stdlib::proto_equatable()),
        b'T' => Node::Protocol(stdlib::proto_sequence()),
        b't' => Node::Protocol(stdlib::proto_iterator()),
        b'U' => proto(s, "UnsignedInteger"),
        b'X' => proto(s, "RangeExpression"),
        b'x' => Node::Protocol(stdlib::proto_strideable()),
        b'Y' => Node::Protocol(stdlib::proto_raw_representable()),
        b'y' => Node::Protocol(stdlib::proto_string_protocol()),
        b'Z' => Node::Protocol(stdlib::proto_signed_integer()),
        b'z' => proto(s, "BinaryInteger"),
        _ => return None,
    })
}

struct Parser {
    base: u64,
    len: usize,
    pos: usize,
    ctx: u64,
    /// `GenericEnvironmentDescriptor` describing `generic_args` when there is no context (key paths)
    env: u64,
    generic_args: u64,
    stack: Vec<Node>,
    subs: Vec<Node>,
    words: Vec<String>,
    /// diagnostics (`OBUNTU_MAC_SWIFT_GUARD`): a generic argument resolved to null
    bad: bool,
    /// `false`: only identify context descriptors, never instantiate metadata (instantiating a
    /// generic type with unbound parameters would run its completion function on null arguments).
    resolve: bool,
}

impl Parser {
    fn new(base: u64, len: usize, ctx: u64, generic_args: u64) -> Self {
        Self { base, len, pos: 0, ctx, env: 0, generic_args, stack: Vec::new(), subs: Vec::new(), words: Vec::new(), bad: false, resolve: true }
    }

    fn peek(&self) -> Option<u8> {
        if self.pos < self.len { Some(rd8(self.base + self.pos as u64)) } else { None }
    }
    fn peek_at(&self, off: usize) -> Option<u8> {
        if self.pos + off < self.len { Some(rd8(self.base + (self.pos + off) as u64)) } else { None }
    }
    fn next_byte(&mut self) -> Option<u8> {
        let b = self.peek()?;
        self.pos += 1;
        Some(b)
    }

    fn read_nat(&mut self) -> Option<usize> {
        let mut n = 0usize;
        let mut any = false;
        while let Some(b) = self.peek() {
            if b.is_ascii_digit() {
                any = true;
                n = n.saturating_mul(10).saturating_add((b - b'0') as usize);
                self.pos += 1;
            } else {
                break;
            }
        }
        if any { Some(n) } else { None }
    }

    fn read_index(&mut self) -> usize {
        if self.peek() == Some(b'_') {
            self.pos += 1;
            return 0;
        }
        let n = self.read_nat().unwrap_or(0);
        if self.peek() == Some(b'_') {
            self.pos += 1;
        }
        n + 1
    }

    fn remember_words(&mut self, s: &str) {
        let b = s.as_bytes();
        let mut start: Option<usize> = None;
        for i in 0..=b.len() {
            let c = b.get(i).copied().unwrap_or(0);
            let is_word_ch = c.is_ascii_alphabetic();
            let word_start = is_word_ch
                && (i == 0
                    || !b[i - 1].is_ascii_alphabetic()
                    || (!b[i - 1].is_ascii_uppercase() && c.is_ascii_uppercase())
                    || (c.is_ascii_uppercase() && b.get(i + 1).is_some_and(|n| n.is_ascii_lowercase())));
            if let Some(s0) = start {
                if !is_word_ch || word_start {
                    if i - s0 >= 2 && self.words.len() < 26 {
                        self.words.push(s[s0..i].to_string());
                    }
                    start = if is_word_ch { Some(i) } else { None };
                }
            } else if is_word_ch {
                start = Some(i);
            }
        }
    }

    fn read_ident(&mut self) -> Option<String> {
        if self.peek() == Some(b'0') {
            self.pos += 1;
            let mut substitute = true;
            let mut out = String::new();
            loop {
                while substitute && self.peek().is_some_and(|c| c.is_ascii_alphabetic()) {
                    let c = self.next_byte()?;
                    let idx = if c.is_ascii_lowercase() {
                        (c - b'a') as usize
                    } else {
                        substitute = false;
                        (c - b'A') as usize
                    };
                    if let Some(w) = self.words.get(idx) {
                        out.push_str(w);
                    }
                }
                if self.peek() == Some(b'0') {
                    self.pos += 1;
                    break;
                }
                if !self.peek().is_some_and(|c| c.is_ascii_digit()) {
                    break;
                }
                let n = self.read_nat()?;
                if self.pos + n > self.len {
                    return None;
                }
                let bytes: Vec<u8> = (0..n).map(|i| rd8(self.base + (self.pos + i) as u64)).collect();
                self.pos += n;
                let part = String::from_utf8_lossy(&bytes).into_owned();
                self.remember_words(&part);
                out.push_str(&part);
                if !substitute {
                    break;
                }
            }
            return Some(out);
        }
        let n = self.read_nat()?;
        if self.pos + n > self.len {
            return None;
        }
        let bytes: Vec<u8> = (0..n).map(|i| rd8(self.base + (self.pos + i) as u64)).collect();
        self.pos += n;
        let part = String::from_utf8_lossy(&bytes).into_owned();
        self.remember_words(&part);
        Some(part)
    }

    fn resolve_symbolic_rel(&mut self, indirect: bool) -> u64 {
        let field = self.base + self.pos as u64;
        let off = rdi32(field);
        self.pos += 4;
        if off == 0 {
            return 0;
        }
        let target = field.wrapping_add(off as i64 as u64);
        if indirect { rd64(target) } else { target }
    }

    fn resolve_generic_param(&self, depth: usize, index: usize) -> u64 {
        let r = self.resolve_generic_param_inner(depth, index);
        if r == 0 && std::env::var_os("OBUNTU_MAC_SWIFT_GUARD").is_some() {
            let ctx = if self.ctx != 0 { desc::qualified_name(self.ctx) } else { "-".into() };
            let ga: Vec<u64> = if self.generic_args != 0 { (0..4).map(|i| rd64(self.generic_args + 8 * i)).collect() } else { vec![] };
            let g = if self.ctx != 0 { desc::generics(self.ctx).map(|g| (g.num_params, g.num_key_arguments, g.params.clone())) } else { None };
            let m: String = (0..self.len)
                .map(|i| {
                    let b = rd8(self.base + i as u64);
                    if (0x20..0x7f).contains(&b) { (b as char).to_string() } else { format!("\\x{b:02x}") }
                })
                .collect();
            eprintln!(
                "  [demangle] generic param ({depth},{index}) of {ctx} (kind {}) generics={g:?} ga={ga:x?} in {m:?} lr={} -> 0\n      guest stack: {:?}",
                if self.ctx != 0 { desc::kind(self.ctx) } else { 0 },
                crate::loader::describe_mac_only(crate::rosetta::current_guest_lr()),
                guest_stack_return_addresses(12)
            );
        }
        r
    }

    fn resolve_generic_param_inner(&self, depth: usize, index: usize) -> u64 {
        if self.generic_args == 0 {
            return 0;
        }
        // Compute flat index across enclosing generic contexts.
        let flat = if self.env != 0 {
            // { flags: level count (12 bits) | requirement count (16 bits) << 12,
            //   u16 cumulative parameter count per level, u8 parameter descriptors, ... }
            let levels = (rd32(self.env) & 0xfff) as usize;
            let params = self.env + 4 + 2 * levels as u64;
            let before = if depth == 0 { 0 } else { super::abi::rd16(self.env + 4 + 2 * (depth.min(levels) as u64 - 1)) as usize };
            // only parameters with a key argument occupy a slot
            (0..before + index).filter(|&i| rd8(params + i as u64) & desc::GP_HAS_KEY != 0).count()
        } else if self.ctx == 0 {
            index
        } else {
            let mut chain = Vec::new();
            let mut c = self.ctx;
            let mut guard = 0;
            while c != 0 && guard < 32 {
                if desc::is_generic(c) {
                    chain.push(c);
                }
                c = desc::parent(c);
                guard += 1;
            }
            chain.reverse();
            // For depth 0..chain.len()-1, count key params before `depth`.
            // Note: in Swift descriptors, `generics(c).num_params` is cumulative!
            let base_idx = if depth == 0 {
                0
            } else if depth <= chain.len() {
                let prev = chain[depth - 1];
                desc::generics(prev)
                    .map(|g| g.params.iter().filter(|&&p| p & desc::GP_HAS_KEY != 0).count())
                    .unwrap_or(0)
            } else {
                0
            };
            base_idx + index
        };
        rd64(self.generic_args + 8 * flat as u64)
    }

    fn instantiate_node(&self, node: &Node) -> u64 {
        if !self.resolve {
            return match node {
                Node::Metadata(m) | Node::Flagged(_, m) | Node::TupleElt(_, m) => *m,
                _ => 0,
            };
        }
        match node {
            Node::Metadata(m) => *m,
            Node::Context(d) => instantiate_descriptor(*d, &[]),
            Node::BoundGeneric(d, args) => instantiate_descriptor(*d, args),
            Node::GenericParam(depth, idx) => self.resolve_generic_param(*depth, *idx),
            Node::Protocol(p) => metadata::existential_metadata(false, 0, &[*p]),
            Node::ObjCProtocol(p) => metadata::existential_metadata(true, 0, &[*p | 1]),
            Node::DependentMember(base, assoc_name, proto) => {
                let bmd = self.instantiate_node(base);
                resolve_associated_type(bmd, assoc_name, *proto)
            }
            Node::Flagged(_, m) => *m,
            Node::TupleElt(_, m) => *m,
            Node::Tuple(items) => tuple_metadata_of(items),
            _ => 0,
        }
    }

    /// Swift's `popProtocolList`: `y` (empty) or protocols down to (and including)
    /// the one under the first-element marker.
    fn pop_protocol_list(&mut self) -> Vec<Node> {
        if matches!(self.stack.last(), Some(Node::List(_))) {
            self.stack.pop();
            return Vec::new();
        }
        let mut v = Vec::new();
        loop {
            let first = matches!(self.stack.last(), Some(Node::Marker));
            if first {
                self.stack.pop();
            }
            match self.pop_protocol_node() {
                Some(p) => v.push(p),
                None => break,
            }
            if first || self.stack.is_empty() || matches!(self.stack.last(), Some(Node::List(_))) {
                break;
            }
        }
        v.reverse();
        v
    }

    /// Swift's `popTuple`: `y` (empty tuple) or `type [label] [d]` elements down to
    /// (and including) the one under the first-element marker.
    fn pop_tuple(&mut self) -> Node {
        if matches!(self.stack.last(), Some(Node::List(_))) {
            self.stack.pop();
            return Node::Metadata(metadata::empty_tuple());
        }
        let mut items = Vec::new();
        loop {
            let first = matches!(self.stack.last(), Some(Node::Marker));
            if first {
                self.stack.pop();
            }
            let mut flags = 0u32;
            if matches!(self.stack.last(), Some(Node::Variadic)) {
                self.stack.pop();
                flags |= PF_VARIADIC;
            }
            let label = if matches!(self.stack.last(), Some(Node::Ident(_))) {
                match self.stack.pop() {
                    Some(Node::Ident(s)) => Some(s),
                    _ => None,
                }
            } else {
                None
            };
            let Some(ty) = self.stack.pop() else { break };
            if matches!(ty, Node::List(_)) {
                self.stack.push(ty);
                break;
            }
            if let Node::Flagged(f, _) = &ty {
                flags |= *f;
            }
            items.push(TupleItem { md: self.instantiate_node(&ty), flags, label });
            if first || self.stack.is_empty() {
                break;
            }
        }
        items.reverse();
        Node::Tuple(items)
    }

    /// Swift's `popFunctionType`: modifiers, then the parameter type, then the result.
    fn pop_function(&mut self, conv: u64, escaping: bool, autoclosure: bool) -> Node {
        let mut flags = conv << metadata::FN_CONVENTION_SHIFT;
        if escaping {
            flags |= metadata::FN_ESCAPING;
        }
        let (mut global_actor, mut thrown_error, mut ext_flags) = (0u64, 0u64, 0u32);
        while let Some(Node::FnMod(_)) = self.stack.last() {
            let Some(Node::FnMod(m)) = self.stack.pop() else { break };
            match m {
                FnMod::Throws(t) => {
                    flags |= metadata::FN_THROWS;
                    if t != 0 {
                        thrown_error = t;
                        ext_flags |= EXT_TYPED_THROWS;
                    }
                }
                FnMod::Async => flags |= metadata::FN_ASYNC,
                FnMod::Sendable => flags |= metadata::FN_SENDABLE,
                FnMod::GlobalActor(g) => {
                    flags |= metadata::FN_GLOBAL_ACTOR;
                    global_actor = g;
                }
                FnMod::IsolatedAny => ext_flags |= EXT_ISOLATED_ANY,
                FnMod::SendingResult => ext_flags |= EXT_SENDING_RESULT,
            }
        }
        if ext_flags != 0 {
            flags |= metadata::FN_EXTENDED;
        }
        let param_node = self.stack.pop();
        let ret_node = self.stack.pop();
        let result = ret_node.as_ref().map(|n| self.instantiate_node(n)).unwrap_or_else(metadata::empty_tuple);
        let mut params = Vec::new();
        let mut pflags = Vec::new();
        match param_node {
            Some(Node::Tuple(items)) => {
                for it in items {
                    params.push(it.md);
                    pflags.push(it.flags);
                }
            }
            Some(Node::Flagged(f, m)) => {
                params.push(m);
                pflags.push(f);
            }
            Some(pn) => {
                let pmd = self.instantiate_node(&pn);
                if pmd == metadata::empty_tuple() {
                    // `()`: no parameters
                } else if metadata::kind(pmd) == metadata::K_TUPLE && matches!(pn, Node::Metadata(_)) {
                    for i in 0..metadata::tuple_count(pmd) {
                        params.push(metadata::tuple_elt(pmd, i).0);
                        pflags.push(0);
                    }
                } else if pmd != 0 {
                    params.push(pmd);
                    pflags.push(0);
                }
            }
            None => {}
        }
        if autoclosure && pflags.is_empty() {
            // autoclosures take no parameters; nothing to flag
        }
        flags |= params.len() as u64;
        let has_pf = pflags.iter().any(|&f| f != 0);
        if has_pf {
            flags |= metadata::FN_PARAM_FLAGS;
        } else {
            pflags.clear();
        }
        Node::Metadata(metadata::function_metadata(&metadata::FnType {
            flags,
            params,
            param_flags: pflags,
            result,
            diff_kind: 0,
            global_actor,
            ext_flags,
            thrown_error,
        }))
    }

    /// Wrap the type on top of the stack in parameter flags (`z`, `h`, `n`, `Yi`, ...).
    fn flag_top(&mut self, flag: u32) {
        if let Some(top) = self.stack.pop() {
            let n = match top {
                Node::Flagged(f, m) => Node::Flagged(f | flag, m),
                other => Node::Flagged(flag, self.instantiate_node(&other)),
            };
            self.stack.push(n);
        }
    }

    fn existential_of(protos_in: Vec<Node>, mut class_bound: bool, superclass: u64) -> u64 {
        let mut protos = Vec::new();
        for item in protos_in {
            match item {
                Node::Protocol(p) if p != 0 => protos.push(p),
                Node::ObjCProtocol(p) => {
                    class_bound = true;
                    if p != 0 {
                        protos.push(p | 1);
                    }
                }
                _ => {}
            }
        }
        metadata::existential_metadata(class_bound, superclass, &protos)
    }

    fn pop_protocol_node(&mut self) -> Option<Node> {
        match self.stack.pop()? {
            n @ (Node::Protocol(_) | Node::ObjCProtocol(_)) => Some(n),
            Node::Ident(name) => {
                let parent = self.stack.pop();
                let mod_name = match &parent {
                    Some(Node::Module(m)) => m.clone(),
                    Some(Node::Ident(m)) => m.clone(),
                    Some(Node::Context(d)) => desc::name(desc::module_of(*d)),
                    _ => String::new(),
                };
                let n = if mod_name == "__C" {
                    let op = crate::frameworks::objc::protocol_by_name(&name);
                    Node::ObjCProtocol(op)
                } else if let Some(p) = sections::find_protocol(&mod_name, &name) {
                    Node::Protocol(p)
                } else {
                    Node::Protocol(stdlib::lookup_or_create_protocol(&mod_name, &name))
                };
                self.subs.push(n.clone());
                Some(n)
            }
            Node::Context(d) => Some(Node::Protocol(d)),
            other => {
                self.stack.push(other);
                None
            }
        }
    }

    fn parse_node(&mut self) -> Option<Node> {
        // Optional `$s` or `_$s` prefix
        if self.peek() == Some(b'_') && self.peek_at(1) == Some(b'$') {
            self.pos += 1;
        }
        if self.peek() == Some(b'$') && matches!(self.peek_at(1), Some(b's') | Some(b'S')) {
            self.pos += 2;
        }
        while self.pos < self.len {
            let b = self.next_byte()?;
            match b {
                // Symbolic references
                0x01 => {
                    let target = self.resolve_symbolic_rel(false);
                    let is_opaque = target != 0 && desc::kind(target) == desc::CK_OPAQUE;
                    let n = if target != 0 && desc::kind(target) == desc::CK_PROTOCOL {
                        Node::Protocol(target)
                    } else {
                        Node::Context(target)
                    };
                    if !is_opaque {
                        self.subs.push(n.clone());
                    }
                    self.stack.push(n);
                }
                0x02 => {
                    let field = self.base + self.pos as u64;
                    let target = self.resolve_symbolic_rel(true);
                    if target == 0 && std::env::var_os("OBUNTU_MAC_SWIFT_GUARD").is_some() {
                        let slot = field.wrapping_add(rdi32(field) as i64 as u64);
                        eprintln!("  [demangle] unbound indirect symbolic ref: slot {} ({slot:#x})", crate::loader::describe_mac_only(slot));
                    }
                    let is_opaque = target != 0 && desc::kind(target) == desc::CK_OPAQUE;
                    let n = if target != 0 && desc::kind(target) == desc::CK_PROTOCOL {
                        Node::Protocol(target)
                    } else {
                        Node::Context(target)
                    };
                    if !is_opaque {
                        self.subs.push(n.clone());
                    }
                    self.stack.push(n);
                }
                0x09 | 0x0a => {
                    // Direct/indirect accessor function symbolic reference
                    let acc = self.resolve_symbolic_rel(b == 0x0a);
                    let md = if acc != 0 {
                        let f: extern "C" fn(u64) -> metadata::MetadataResponse =
                            unsafe { std::mem::transmute(crate::rosetta::bridge::ensure_host_callable(acc)) };
                        f(metadata::STATE_COMPLETE).value
                    } else {
                        0
                    };
                    let n = Node::Metadata(md);
                    self.subs.push(n.clone());
                    self.stack.push(n);
                }
                0x0c => {
                    // Objective-C protocol: a `{ relative protocol-reference slot, relative name }`
                    // pair; the slot holds the protocol. A substitution candidate like contexts.
                    let pair = self.resolve_symbolic_rel(false);
                    let slot = if pair != 0 { pair.wrapping_add(rdi32(pair) as i64 as u64) } else { 0 };
                    let proto = if slot != 0 { rd64(slot) } else { 0 };
                    if proto == 0 {
                        eprintln!("obuntu-mac: [swift] type name refers to a missing Objective-C protocol");
                        self.bad = true;
                        return None;
                    }
                    let n = Node::ObjCProtocol(proto);
                    self.subs.push(n.clone());
                    self.stack.push(n);
                }
                0x13 | 0x14 => {
                    // Opaque type descriptor symbolic reference (not added to `subs` per Swift ABI)
                    let odesc = self.resolve_symbolic_rel(b == 0x14);
                    self.stack.push(Node::Context(odesc));
                }
                0x15 => {
                    // Direct generic type parameter: 2 bytes depth, 2 bytes index? No: 4-byte packed (depth, index) or u16+u16
                    let field = self.base + self.pos as u64;
                    let raw = rd32(field);
                    self.pos += 4;
                    let depth = (raw & 0xffff) as usize;
                    let idx = (raw >> 16) as usize;
                    let n = Node::GenericParam(depth, idx);
                    self.stack.push(n);
                }
                // Identifiers (digits)
                b'0'..=b'9' => {
                    self.pos -= 1;
                    if let Some(id) = self.read_ident() {
                        let n = Node::Ident(id);
                        self.subs.push(n.clone());
                        self.stack.push(n);
                    }
                }
                // Standard substitutions `S...` (`So`, `SC`, `Sg`, `S<repeat>[c]<kind>`)
                b'S' => match self.peek() {
                    Some(b'o') => {
                        self.pos += 1;
                        self.stack.push(Node::Module("__C".into()));
                    }
                    Some(b'C') => {
                        self.pos += 1;
                        self.stack.push(Node::Module("__C_Synthesized".into()));
                    }
                    Some(b'g') => {
                        // `T Sg` = Optional<T> sugar (a substitution candidate)
                        self.pos += 1;
                        if let Some(inner) = self.stack.pop() {
                            let n = if self.resolve {
                                let imd = self.instantiate_node(&inner);
                                Node::Metadata(instantiate_descriptor(stdlib::desc_optional(), &[imd]))
                            } else {
                                Node::BoundGeneric(stdlib::desc_optional(), Vec::new())
                            };
                            self.subs.push(n.clone());
                            self.stack.push(n);
                        }
                    }
                    _ => {
                        let repeat = self.read_nat().unwrap_or(1).max(1);
                        let second = if self.peek() == Some(b'c') {
                            self.pos += 1;
                            true
                        } else {
                            false
                        };
                        if let Some(n) = self.next_byte().and_then(|ch| standard_substitution(ch, second)) {
                            for _ in 0..repeat {
                                self.stack.push(n.clone());
                            }
                        }
                    }
                },
                // `s` = Swift module
                b's' => {
                    self.stack.push(Node::Module("Swift".into()));
                }
                // Builtins `B...`
                b'B' => {
                    let b_vwts = metadata::builtins();
                    if let Some(ch) = self.next_byte() {
                        let md = match ch {
                            b'i' => {
                                let bits = self.read_nat().unwrap_or(64);
                                if self.peek() == Some(b'_') { self.pos += 1; }
                                match bits {
                                    1 => metadata::opaque_metadata(b_vwts.i1),
                                    8 => metadata::opaque_metadata(b_vwts.i8),
                                    16 => metadata::opaque_metadata(b_vwts.i16),
                                    32 => metadata::opaque_metadata(b_vwts.i32),
                                    64 => metadata::opaque_metadata(b_vwts.i64),
                                    128 => metadata::opaque_metadata(b_vwts.i128),
                                    256 => metadata::opaque_metadata(b_vwts.i256),
                                    _ => metadata::opaque_metadata(b_vwts.i64),
                                }
                            }
                            b'f' => {
                                let bits = self.read_nat().unwrap_or(64);
                                if self.peek() == Some(b'_') { self.pos += 1; }
                                match bits {
                                    16 => metadata::opaque_metadata(b_vwts.f16),
                                    32 => metadata::opaque_metadata(b_vwts.f32),
                                    64 => metadata::opaque_metadata(b_vwts.f64),
                                    80 => metadata::opaque_metadata(b_vwts.f80),
                                    _ => metadata::opaque_metadata(b_vwts.f64),
                                }
                            }
                            b'p' => metadata::opaque_metadata(b_vwts.raw_ptr),
                            b'o' => metadata::opaque_metadata(b_vwts.native),
                            b'O' => metadata::opaque_metadata(b_vwts.unknown),
                            b'b' => metadata::opaque_metadata(b_vwts.bridge),
                            b'B' => metadata::opaque_metadata(b_vwts.unsafe_value_buffer),
                            _ => metadata::opaque_metadata(b_vwts.i64),
                        };
                        self.stack.push(Node::Metadata(md));
                    }
                }
                // Nominal type suffixes: V (struct), C (class), O (enum), P (protocol)
                b'V' | b'C' | b'O' | b'P' => {
                    let name = match self.stack.pop() {
                        Some(Node::Ident(s)) => s,
                        _ => String::new(),
                    };
                    let parent = self.stack.pop();
                    let mod_name = match &parent {
                        Some(Node::Module(m)) => m.clone(),
                        Some(Node::Ident(m)) => m.clone(),
                        Some(Node::Context(d)) => desc::name(desc::module_of(*d)),
                        _ => String::new(),
                    };
                    let n = if b == b'P' {
                        if mod_name == "__C" {
                            let op = crate::frameworks::objc::protocol_by_name(&name);
                            Node::ObjCProtocol(op)
                        } else if let Some(p) = sections::find_protocol(&mod_name, &name) {
                            Node::Protocol(p)
                        } else {
                            Node::Protocol(stdlib::lookup_or_create_protocol(&mod_name, &name))
                        }
                    } else if mod_name == "__C" {
                        if b == b'C' {
                            let cls = crate::frameworks::objc::class_by_name(&name);
                            Node::Metadata(if cls != 0 {
                                super::interop::swift_getObjCClassMetadata(cls)
                            } else {
                                metadata::any_object_metadata()
                            })
                        } else {
                            // C struct/enum (CGRect, CGPoint, CGSize, NSRange, etc.)
                            Node::Metadata(stdlib::lookup_c_struct_metadata(&name))
                        }
                    } else {
                        match &parent {
                            // nested type: the one declared in that parent
                            Some(Node::Context(pd)) => sections::find_types(&mod_name, &name)
                                .into_iter()
                                .find(|&d| desc::parent(d) == *pd)
                                .map(Node::Context)
                                .unwrap_or_else(|| nominal_node(&mod_name, &name)),
                            _ => nominal_node(&mod_name, &name),
                        }
                    };
                    self.subs.push(n.clone());
                    self.stack.push(n);
                }
                // `y`: empty list marker (starts generic arg list or empty tuple `yt` or `yp` / `yXl`)
                b'y' => {
                    self.stack.push(Node::List(Vec::new()));
                }
                // `t`: tuple (`yt` = `()`, `A_B[label]t`, ...)
                b't' => {
                    let n = self.pop_tuple();
                    self.stack.push(n);
                }
                // `_`: first-element marker (tuple / protocol list / generic argument level)
                b'_' => self.stack.push(Node::Marker),
                // `d`: variadic marker (`Sid_t` = `(Int...)`)
                b'd' => self.stack.push(Node::Variadic),
                // `p`: existential (`yp` = Any, `P_p` = any P, `P1_P2p` = any P1 & P2)
                b'p' => {
                    let protos = self.pop_protocol_list();
                    let md = Self::existential_of(protos, false, 0);
                    self.stack.push(Node::Metadata(md));
                }
                // `G`: bound generic type (`Context List args G`)
                b'G' => {
                    let mut args = Vec::new();
                    while let Some(top) = self.stack.pop() {
                        match top {
                            Node::List(_) => break,
                            // `_` separates generic parameter levels; arguments stay flat
                            Node::Marker => {}
                            other => {
                                let a = self.instantiate_node(&other);
                                if a == 0 && self.resolve && std::env::var_os("OBUNTU_MAC_SWIFT_GUARD").is_some() {
                                    let dn = match &other {
                                        Node::Context(d) if *d != 0 => format!(
                                            "{} kind={} flags={:#x} acc={:#x}",
                                            desc::qualified_name(*d),
                                            desc::kind(*d),
                                            rd32(*d),
                                            desc::access_function(*d)
                                        ),
                                        _ => String::new(),
                                    };
                                    eprintln!("  [demangle] null generic argument from node {other:?} {dn}");
                                    self.bad = true;
                                }
                                args.push(a)
                            }
                        }
                    }
                    args.reverse();
                    let base = self.stack.pop();
                    if !self.resolve {
                        let n = match base {
                            Some(Node::Context(d)) => Node::BoundGeneric(d, args),
                            Some(other) => other,
                            None => Node::Metadata(0),
                        };
                        self.subs.push(n.clone());
                        self.stack.push(n);
                        continue;
                    }
                    let md = match &base {
                        Some(Node::Context(d)) => instantiate_descriptor(*d, &args),
                        Some(Node::Metadata(m)) => *m,
                        _ => 0,
                    };
                    if md == 0 && std::env::var_os("OBUNTU_MAC_SWIFT_GUARD").is_some() {
                        let bd = match &base {
                            Some(Node::Context(d)) | Some(Node::Protocol(d)) if *d != 0 => {
                                format!("{} kind={} flags={:#x}", desc::qualified_name(*d), desc::kind(*d), rd32(*d))
                            }
                            other => format!("{other:?}"),
                        };
                        eprintln!("  [demangle] bound generic base {bd} args={args:x?} -> 0");
                    }
                    let n = Node::Metadata(md);
                    self.subs.push(n.clone());
                    self.stack.push(n);
                }
                // `g`: Optional<T> shorthand
                b'g' => {
                    if let Some(inner) = self.stack.pop() {
                        let imd = self.instantiate_node(&inner);
                        let opt = instantiate_descriptor(stdlib::desc_optional(), &[imd]);
                        let n = Node::Metadata(opt);
                        self.subs.push(n.clone());
                        self.stack.push(n);
                    }
                }
                // `m`: Metatype `T.Type`
                b'm' => {
                    if let Some(inner) = self.stack.pop() {
                        let imd = self.instantiate_node(&inner);
                        let m = if metadata::kind(imd) == metadata::K_EXISTENTIAL {
                            metadata::existential_metatype_metadata(imd)
                        } else {
                            metadata::metatype_metadata(imd)
                        };
                        self.stack.push(Node::Metadata(m));
                    }
                }
                // `c`: Swift function type `(params) -> result`
                b'c' => {
                    let n = self.pop_function(metadata::CONV_SWIFT, true, false);
                    self.stack.push(n);
                }
                // `K`: `throws` annotation (consumed by the next function type operator)
                b'K' => self.stack.push(Node::FnMod(FnMod::Throws(0))),
                // parameter ownership: `z` inout, `h` shared (borrowing), `n` owned (consuming)
                b'z' => self.flag_top(PF_INOUT),
                b'h' => self.flag_top(PF_SHARED),
                b'n' => self.flag_top(PF_OWNED),
                // `x`: first generic parameter (0, 0)
                b'x' => {
                    self.stack.push(Node::GenericParam(0, 0));
                }
                // `q`: generic parameter (`q_` = (0,1), `q0_` = (0,2), `qd__` = (1,0), etc.)
                b'q' => {
                    if self.peek() == Some(b'd') {
                        self.pos += 1;
                        let depth = self.read_index() + 1;
                        let idx = self.read_index();
                        self.stack.push(Node::GenericParam(depth, idx));
                    } else {
                        let idx = self.read_index() + 1;
                        self.stack.push(Node::GenericParam(0, idx));
                    }
                }
                // `Q`: opaque type (`Qo<idx>`) or dependent member type (`Qz`/`Qy`/`Qa`/`Qx`/`Qw`/`Qu` & chained)
                b'Q' => {
                    let sub = self.next_byte().unwrap_or(0);
                    if sub == b'o' {
                        let idx = self.read_index();
                        // Pop one or more `y`-delimited generic argument lists (`Node::List` / `Node::Marker`),
                        // then resolve the opaque type descriptor (`CK_OPAQUE`).
                        let mut args = Vec::new();
                        let mut found_desc = 0u64;
                        while let Some(top) = self.stack.pop() {
                            match top {
                                Node::Marker => {
                                    // `_` separates generic parameter levels; keep collecting arguments.
                                }
                                Node::List(_) => {
                                    // `y` marks the start of a generic argument list; stop once the opaque
                                    // descriptor sits directly underneath it.
                                    if matches!(self.stack.last(), Some(Node::Context(d)) if desc::kind(*d) == desc::CK_OPAQUE) {
                                        if let Some(Node::Context(d)) = self.stack.pop() {
                                            found_desc = d;
                                            break;
                                        }
                                    }
                                }
                                Node::Context(d) if desc::kind(d) == desc::CK_OPAQUE => {
                                    found_desc = d;
                                    break;
                                }
                                other => {
                                    let a = self.instantiate_node(&other);
                                    args.push(a);
                                }
                            }
                        }
                        if found_desc != 0 {
                            args.reverse();
                            let md = if self.resolve {
                                generic::swift_getOpaqueTypeMetadata2(
                                    metadata::STATE_COMPLETE,
                                    if args.is_empty() { 0 } else { args.as_ptr() as u64 },
                                    found_desc,
                                    idx,
                                )
                                .value
                            } else {
                                0
                            };
                            let n = Node::Metadata(md);
                            self.subs.push(n.clone());
                            self.stack.push(n);
                        } else {
                            self.stack.push(Node::Metadata(0));
                        }
                        continue;
                    }
                    let with_proto = matches!(sub, b'a' | b'y' | b'z' | b'A' | b'Y' | b'Z');
                    let is_chain = sub.is_ascii_uppercase();
                    let pop_assoc = |stack: &mut Vec<Node>| -> (String, u64) {
                        let mut proto = 0;
                        if with_proto
                            && matches!(
                                stack.last(),
                                Some(Node::Protocol(_) | Node::ObjCProtocol(_) | Node::Context(_) | Node::ProtocolList(_))
                            )
                        {
                            if let Some(Node::Protocol(p)) = stack.pop() {
                                proto = p;
                            }
                        }
                        match stack.pop() {
                            Some(Node::Ident(s)) => (s, proto),
                            _ => (String::new(), 0),
                        }
                    };
                    let mut names = Vec::new();
                    if is_chain {
                        while !self.stack.is_empty() {
                            if matches!(self.stack.last(), Some(Node::Marker)) {
                                self.stack.pop();
                                break;
                            }
                            let a = pop_assoc(&mut self.stack);
                            if a.0.is_empty() {
                                break;
                            }
                            names.push(a);
                        }
                        names.reverse();
                    } else {
                        names.push(pop_assoc(&mut self.stack));
                    }
                    let base = match sub {
                        b'z' | b'x' | b'Z' | b'X' => Some(Node::GenericParam(0, 0)),
                        b'y' | b'w' | b'Y' | b'W' => {
                            let (depth, idx) = if self.peek() == Some(b'd') {
                                self.pos += 1;
                                (self.read_index() + 1, self.read_index())
                            } else {
                                (0, self.read_index() + 1)
                            };
                            Some(Node::GenericParam(depth, idx))
                        }
                        _ => self.stack.pop(),
                    };
                    if let Some(mut cur) = base {
                        for (assoc, proto) in names {
                            cur = Node::DependentMember(Box::new(cur), assoc, proto);
                            self.subs.push(cur.clone());
                        }
                        self.stack.push(cur);
                    }
                }
                // `A`: substitutions (`AA`..`AZ`, multi `AbcD`, repeat `A3B`, `A<n>_` = index n+27)
                b'A' => {
                    let mut repeat: usize = 1;
                    let mut idx_base_repeat: Option<usize> = None;
                    while let Some(ch) = self.next_byte() {
                        if ch.is_ascii_lowercase() || ch.is_ascii_uppercase() {
                            let idx = if ch.is_ascii_lowercase() { ch - b'a' } else { ch - b'A' } as usize;
                            if let Some(n) = self.subs.get(idx).cloned() {
                                for _ in 0..repeat.max(1) {
                                    self.stack.push(n.clone());
                                }
                            }
                            repeat = 1;
                            idx_base_repeat = None;
                            if ch.is_ascii_uppercase() {
                                break;
                            }
                        } else if ch == b'_' {
                            let idx = idx_base_repeat.map(|r| r + 27).unwrap_or(26);
                            if let Some(n) = self.subs.get(idx).cloned() {
                                self.stack.push(n);
                            }
                            break;
                        } else if ch.is_ascii_digit() {
                            self.pos -= 1;
                            let r = self.read_nat().unwrap_or(1);
                            repeat = r;
                            idx_base_repeat = Some(r);
                        } else {
                            self.pos -= 1;
                            break;
                        }
                    }
                }
                // `X`: special types
                b'X' => {
                    if let Some(ch) = self.next_byte() {
                        match ch {
                            // `yXl` = AnyObject, `P_Xl` = any P & AnyObject
                            b'l' => {
                                let protos = self.pop_protocol_list();
                                let md = Self::existential_of(protos, true, 0);
                                self.stack.push(Node::Metadata(md));
                            }
                            // `P_SuperXc` = any Super & P
                            b'c' => {
                                let sup = self.stack.pop().map(|n| self.instantiate_node(&n)).unwrap_or(0);
                                let protos = self.pop_protocol_list();
                                let sc = if sup != 0 { metadata::class_object_of(sup) } else { 0 };
                                let md = Self::existential_of(protos, true, sc);
                                self.stack.push(Node::Metadata(md));
                            }
                            b'E' => {
                                let n = self.pop_function(metadata::CONV_SWIFT, false, false);
                                self.stack.push(n);
                            }
                            b'A' | b'K' => {
                                // autoclosure (escaping / non-escaping)
                                let n = self.pop_function(metadata::CONV_SWIFT, ch == b'A', true);
                                self.stack.push(n);
                            }
                            b'f' => {
                                let n = self.pop_function(metadata::CONV_THIN, true, false);
                                self.stack.push(n);
                            }
                            b'B' | b'L' | b'b' => {
                                let n = self.pop_function(metadata::CONV_BLOCK, true, false);
                                self.stack.push(n);
                            }
                            b'C' => {
                                let n = self.pop_function(metadata::CONV_C, true, false);
                                self.stack.push(n);
                            }
                            b'z' => {
                                // `XzB` / `XzC`: function type with an embedded Clang type
                                let kind = self.next_byte();
                                if let Some(len) = self.read_nat() {
                                    self.pos = (self.pos + len).min(self.len);
                                }
                                let conv = if kind == Some(b'C') { metadata::CONV_C } else { metadata::CONV_BLOCK };
                                let n = self.pop_function(conv, true, false);
                                self.stack.push(n);
                            }
                            b'M' | b'm' => {
                                // metatype with representation (`XMt` thin, `XMT` thick, `XMo` ObjC)
                                let _ = self.next_byte();
                                if let Some(inner) = self.stack.pop() {
                                    let imd = self.instantiate_node(&inner);
                                    let m = if ch == b'm' || metadata::kind(imd) == metadata::K_EXISTENTIAL {
                                        metadata::existential_metatype_metadata(imd)
                                    } else {
                                        metadata::metatype_metadata(imd)
                                    };
                                    self.stack.push(Node::Metadata(m));
                                }
                            }
                            b'p' => {
                                // existential metatype `any P.Type`
                                if let Some(inner) = self.stack.pop() {
                                    let imd = self.instantiate_node(&inner);
                                    self.stack.push(Node::Metadata(metadata::existential_metatype_metadata(imd)));
                                }
                            }
                            // `Xo` unowned, `Xu` unmanaged, `Xw` weak, `XD` dynamic Self: storage
                            // wrappers around the type on the stack (same formal type)
                            _ => {}
                        }
                    }
                }
                // `Y`: async / sendable / etc. function modifiers (`Ya`, `Yb`, `Yc`)
                b'Y' => match self.next_byte() {
                    Some(b'a') => self.stack.push(Node::FnMod(FnMod::Async)),
                    Some(b'b') => self.stack.push(Node::FnMod(FnMod::Sendable)),
                    Some(b'c') => {
                        let g = self.stack.pop().map(|n| self.instantiate_node(&n)).unwrap_or(0);
                        self.stack.push(Node::FnMod(FnMod::GlobalActor(g)));
                    }
                    Some(b'K') => {
                        let t = self.stack.pop().map(|n| self.instantiate_node(&n)).unwrap_or(0);
                        self.stack.push(Node::FnMod(FnMod::Throws(t)));
                    }
                    Some(b'A') => self.stack.push(Node::FnMod(FnMod::IsolatedAny)),
                    Some(b'T') => self.stack.push(Node::FnMod(FnMod::SendingResult)),
                    Some(b'i') => self.flag_top(PF_ISOLATED),
                    Some(b'u') => self.flag_top(PF_SENDING),
                    Some(b'k') => self.flag_top(PF_NO_DERIVATIVE),
                    _ => {}
                },
                // `a`: typealias or array/arg marker; ignore punctuation
                b'u' | b'r' => {}
                0x01..=0x1f => {
                    // Its offset bytes must not be read as type codes
                    eprintln!("obuntu-mac: [swift] type name uses symbolic reference kind {b:#x}, which is not implemented");
                    self.bad = true;
                    return None;
                }
                _ => {}
            }
        }
        self.stack.pop()
    }
}

/// Instantiate metadata from a nominal context descriptor and its generic arguments.
pub fn instantiate_descriptor(d: u64, args: &[u64]) -> u64 {
    if d == 0 {
        return 0;
    }
    let k = desc::kind(d);
    if k == desc::CK_OPAQUE {
        let mut full_args = args.to_vec();
        if let Some(g) = desc::generics(d) {
            let need = g.num_key_arguments as usize;
            while full_args.len() < need {
                full_args.push(0);
            }
        }
        return generic::swift_getOpaqueTypeMetadata2(
            metadata::STATE_COMPLETE,
            if full_args.is_empty() { 0 } else { full_args.as_ptr() as u64 },
            d,
            0,
        )
        .value;
    }
    if k != desc::CK_CLASS && k != desc::CK_STRUCT && k != desc::CK_ENUM {
        return 0;
    }
    if desc::is_generic(d) {
        let mut full_args = args.to_vec();
        // Runtime-built Dictionary / Set / _NativeDictionary / _NativeSet descriptors take the
        // key's `Hashable` witness table as their last key argument.
        let hashable_after = if d == stdlib::desc_dictionary() || d == stdlib::desc_native_dictionary() {
            Some(2)
        } else if d == stdlib::desc_set() || d == stdlib::desc_native_set() {
            Some(1)
        } else {
            None
        };
        if let Some(n) = hashable_after {
            if full_args.len() == n && full_args[0] != 0 {
                full_args.push(conformance::swift_conformsToProtocol2(full_args[0], stdlib::proto_hashable()));
            }
        }
        // Append witness table key arguments automatically if the descriptor expects
        // protocol conformances in its key arguments beyond the type arguments!
        if let Some(g) = desc::generics(d) {
            let need = g.num_key_arguments as usize;
            if full_args.len() < need {
                for req in &g.requirements {
                    if full_args.len() >= need {
                        break;
                    }
                    if req.kind() == desc::RK_PROTOCOL && req.has_key_argument() {
                        let (proto, is_objc) = req.protocol();
                        if !is_objc {
                            let subject = resolve_mangled_type(req.param, 0, d, full_args.as_ptr() as u64);
                            let wt = if subject != 0 {
                                conformance::swift_conformsToProtocol2(subject, proto)
                            } else {
                                0
                            };
                            full_args.push(wt);
                        }
                    }
                }
                while full_args.len() < need {
                    full_args.push(0);
                }
            }
        }
        let resp = generic::swift_getGenericMetadata(metadata::STATE_COMPLETE, full_args.as_ptr() as u64, d);
        if resp.value == 0 && std::env::var_os("OBUNTU_MAC_SWIFT_GUARD").is_some() {
            eprintln!(
                "  [demangle] generic instantiate {} (kind {}) args={full_args:x?} -> 0",
                desc::qualified_name(d),
                desc::kind(d)
            );
        }
        return resp.value;
    }
    let k = desc::kind(d);
    if k != desc::CK_CLASS && k != desc::CK_STRUCT && k != desc::CK_ENUM {
        return 0;
    }
    if let Some(md) = generic::metadata_for_descriptor(d) {
        return md;
    }
    let acc = desc::access_function(d);
    if acc != 0 {
        let host_ok = crate::rosetta::is_guest_code(acc)
            || crate::loader::segment_prot(acc).map(|p| p & 4 != 0).unwrap_or(false);
        if host_ok {
            let f: extern "C" fn(u64) -> metadata::MetadataResponse =
                unsafe { std::mem::transmute(crate::rosetta::bridge::ensure_host_callable(acc)) };
            return f(metadata::STATE_COMPLETE).value;
        }
    }
    generic::swift_getSingletonMetadata(metadata::STATE_COMPLETE, d).value
}

/// Resolve associated type `assoc_name` of `base_md`: from the app's `__swift5_assocty` records,
/// else through the type's conformance to the declaring protocol `proto` (0: any protocol of ours
/// with such an associated type). 0 when the type has none.
pub(crate) fn resolve_associated_type(base_md: u64, assoc_name: &str, proto: u64) -> u64 {
    if base_md == 0 || assoc_name.is_empty() {
        return 0;
    }
    if let Some(md) = resolve_assoc_from_sections(base_md, assoc_name) {
        return md;
    }
    for (p, req) in super::protocols::assoc_requirements(proto, assoc_name) {
        let wt = conformance::swift_conformsToProtocol2(base_md, p);
        if wt != 0 {
            let md = conformance::swift_getAssociatedTypeWitness(0, wt, base_md, desc::protocol_requirements_base(p), req).value;
            if md != 0 {
                return md;
            }
        }
    }
    match assoc_name {
        "Element" => {
            let td = generic::descriptor_of(base_md);
            if td == stdlib::desc_array() || td == stdlib::desc_set() || td == stdlib::desc_optional() {
                return rd64(generic::generic_args_ptr(base_md));
            }
            if base_md == stdlib::md_string() {
                return stdlib::md_character();
            }
        }
        "Index" => return stdlib::md_int(),
        "Key" => {
            if generic::descriptor_of(base_md) == stdlib::desc_dictionary() {
                return rd64(generic::generic_args_ptr(base_md));
            }
        }
        "Value" => {
            if generic::descriptor_of(base_md) == stdlib::desc_dictionary() {
                return rd64(generic::generic_args_ptr(base_md) + 8);
            }
        }
        _ => {}
    }
    eprintln!(
        "obuntu-mac: swift: no associated type {assoc_name} found for {}",
        generic::full_type_name(base_md)
    );
    0
}

fn resolve_assoc_from_sections(base_md: u64, assoc_name: &str) -> Option<u64> {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    #[derive(Default)]
    struct AssocIndex {
        indexed: usize,
        by_type: HashMap<(u64, String), Vec<u64>>,
    }
    static IDX: OnceLock<Mutex<AssocIndex>> = OnceLock::new();
    let idx_lock = IDX.get_or_init(|| Mutex::new(AssocIndex::default()));

    // Incrementally index newly loaded `__swift5_assocty` descriptors without holding both locks.
    let (already, new_atds): (usize, Vec<u64>) = {
        let already = idx_lock.lock().unwrap().indexed;
        let reg = sections::registry().lock().unwrap();
        let slice = if reg.assoc_type_descriptors.len() > already {
            reg.assoc_type_descriptors[already..].to_vec()
        } else {
            Vec::new()
        };
        (already, slice)
    };
    if !new_atds.is_empty() {
        let mut parsed: Vec<((u64, String), u64)> = Vec::new();
        for &atd in &new_atds {
            let conf_mangled = super::abi::rel(atd);
            let count = rd32(atd + 8) as u64;
            let rsize = (rd32(atd + 12) as u64).max(8);
            if conf_mangled == 0 || count == 0 || count > 1024 {
                continue;
            }
            if let Some(cd) = context_descriptor_of_mangled(conf_mangled, 0) {
                for i in 0..count {
                    let rec = atd + 16 + i * rsize;
                    let name_ptr = super::abi::rel(rec);
                    let subst_ptr = super::abi::rel(rec + 4);
                    if name_ptr != 0 && subst_ptr != 0 {
                        let name = super::abi::cstr(name_ptr);
                        if !name.is_empty() {
                            parsed.push(((cd, name), subst_ptr));
                        }
                    }
                }
            }
        }
        let mut g = idx_lock.lock().unwrap();
        if g.indexed == already {
            for (k, subst_ptr) in parsed {
                g.by_type.entry(k).or_default().push(subst_ptr);
            }
            g.indexed = already + new_atds.len();
        }
    }

    // Walk `base_md` and its Swift superclasses (for inherited protocol conformances).
    let mut cur = base_md;
    for _ in 0..8 {
        if cur < 0x1000 {
            break;
        }
        let cd = generic::descriptor_of(cur);
        if cd != 0 {
            let substs: Vec<u64> = idx_lock
                .lock()
                .unwrap()
                .by_type
                .get(&(cd, assoc_name.to_string()))
                .cloned()
                .unwrap_or_default();
            if !substs.is_empty() {
                let ga = generic::generic_args_ptr(cur);
                for subst_ptr in substs {
                    let resolved = resolve_mangled_type(subst_ptr, 0, cd, ga);
                    if resolved != 0 {
                        return Some(resolved);
                    }
                }
            }
        }
        if !metadata::is_swift_class(cur) {
            break;
        }
        let sup = rd64(cur + 8);
        if sup < 0x1000 || sup == cur {
            break;
        }
        cur = sup;
    }
    None
}

/// Diagnostics only (`OBUNTU_MAC_SWIFT_GUARD`): return addresses found on the current guest
/// stack (words that point just after a `bl`/`blr` in guest code), innermost first.
pub fn guest_stack_return_addresses(max: usize) -> Vec<String> {
    let Some(regs) = crate::rosetta::describe_fault(0, std::ptr::null()) else { return Vec::new() };
    let Some(sp) = regs
        .split_whitespace()
        .find_map(|w| w.strip_prefix("sp=0x"))
        .and_then(|h| u64::from_str_radix(h.trim_end_matches(|c: char| !c.is_ascii_hexdigit()), 16).ok())
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for i in 0..768u64 {
        let v = rd64(sp + 8 * i);
        if v & 3 == 0 && crate::rosetta::is_guest_code(v) && crate::rosetta::is_guest_code(v - 4) {
            let ins = rd32(v - 4);
            if ins & 0xFC00_0000 == 0x9400_0000 || ins & 0xFFFF_FC1F == 0xD63F_0000 {
                out.push(crate::loader::describe_mac_only(v));
                if out.len() >= max {
                    break;
                }
            }
        }
    }
    out
}

/// Resolve a mangled name whose generic parameters are described by a generic environment.
pub fn resolve_mangled_type_in_environment(name: u64, environment: u64, generic_args: u64) -> u64 {
    let len = if name != 0 { mangled_name_len(name) } else { 0 };
    if len == 0 {
        return 0;
    }
    let mut p = Parser::new(name, len, 0, generic_args);
    p.env = environment;
    match p.parse_node() {
        Some(n) => p.instantiate_node(&n),
        None => 0,
    }
}

/// Core resolver called by both internal runtime code and the public C entry points.
pub fn resolve_mangled_type(name: u64, len: usize, context: u64, generic_args: u64) -> u64 {
    if name == 0 {
        return 0;
    }
    let real_len = if len == 0 { mangled_name_len(name) } else { len };
    if real_len == 0 {
        return 0;
    }
    let mut p = Parser::new(name, real_len, context, generic_args);
    let r = match p.parse_node() {
        Some(n) => p.instantiate_node(&n),
        None => 0,
    };
    if std::env::var_os("OBUNTU_MAC_SWIFT_GUARD").is_some() {
        let bad = r == 0
            || p.bad
            || (metadata::is_swift_class(r) && rd64(r + 64) == stdlib::desc_dictionary_storage() && (rd64(r + 80) == 0 || rd64(r + 88) == 0));
        if bad {
            let s: String = (0..real_len)
                .map(|i| {
                    let b = rd8(name + i as u64);
                    if (0x20..0x7f).contains(&b) { (b as char).to_string() } else { format!("\\x{b:02x}") }
                })
                .collect();
            eprintln!("  [demangle] {s:?} ctx={context:#x} ga={generic_args:#x} -> {r:#x} lr={}", crate::loader::describe_mac_only(crate::rosetta::current_guest_lr()));
        }
    }
    r
}

// ---------------------------------------------------------------- Public runtime entry points

pub extern "C" fn swift_getTypeByMangledNameInContext(
    name: u64,
    len: usize,
    context: u64,
    generic_args: u64,
) -> u64 {
    resolve_mangled_type(name, len, context, generic_args)
}

pub extern "C" fn swift_getTypeByMangledNameInContext2(
    name: u64,
    len: usize,
    context: u64,
    generic_args: u64,
) -> u64 {
    resolve_mangled_type(name, len, context, generic_args)
}

pub extern "C" fn swift_getTypeByMangledNameInContextInMetadataState(
    _state: u64,
    name: u64,
    len: usize,
    context: u64,
    generic_args: u64,
) -> u64 {
    resolve_mangled_type(name, len, context, generic_args)
}

pub extern "C" fn swift_getTypeByMangledNameInContextInMetadataState2(
    _state: u64,
    name: u64,
    len: usize,
    context: u64,
    generic_args: u64,
) -> u64 {
    resolve_mangled_type(name, len, context, generic_args)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dm(s: &[u8]) -> u64 {
        super::super::ensure();
        resolve_mangled_type(s.as_ptr() as u64, s.len(), 0, 0)
    }

    #[test]
    fn standard_substitution_repeat_counts() {
        // `[ObjectIdentifier: ObjectIdentifier]` and `[String: String]` use `S2O` / `S2S`
        let d = dm(b"SDyS2OG");
        assert_ne!(d, 0);
        let ga = generic::generic_args_ptr(d);
        assert_eq!(rd64(ga), stdlib::md_object_identifier());
        assert_eq!(rd64(ga + 8), stdlib::md_object_identifier());
        assert_eq!(dm(b"SDyS2SG"), dm(b"SDySSSSG"));
        // Encodable / Decodable standard protocols
        assert_eq!(dm(b"SE_p"), metadata::existential_metadata(false, 0, &[stdlib::proto_encodable()]));
        assert_eq!(dm(b"Se_p"), metadata::existential_metadata(false, 0, &[stdlib::proto_decodable()]));
    }

    #[test]
    fn dictionary_storage_of_repeat_substitution_has_both_type_args() {
        super::super::ensure();
        let _ = stdlib::desc_dictionary_storage();
        let md = dm(b"s18_DictionaryStorageCyS2OG");
        assert_ne!(md, 0);
        assert_eq!(rd64(md + 64), stdlib::desc_dictionary_storage());
        assert_eq!(rd64(md + 80), stdlib::md_object_identifier());
        assert_eq!(rd64(md + 88), stdlib::md_object_identifier());
    }

    #[test]
    fn tuples_use_first_element_marker() {
        let int_bool = metadata::tuple_metadata(&[stdlib::md_int(), stdlib::md_bool()], 0);
        assert_eq!(dm(b"Si_Sbt"), int_bool);
        // `[(String, Any)]`: the tuple must not swallow the generic argument list
        let arr = dm(b"SaySS_yptG");
        assert_ne!(arr, 0);
        let elt = rd64(generic::generic_args_ptr(arr));
        assert_eq!(metadata::kind(elt), metadata::K_TUPLE);
        assert_eq!(metadata::tuple_count(elt), 2);
        assert_eq!(metadata::tuple_elt(elt, 0).0, stdlib::md_string());
        assert_eq!(metadata::tuple_elt(elt, 1).0, metadata::any_metadata());
        // `(String, String?)` with the optional sugar inside
        let t = dm(b"SS_SSSgt");
        assert_eq!(metadata::tuple_count(t), 2);
        assert_eq!(metadata::tuple_elt(t, 1).0, stdlib::md_optional(stdlib::md_string()));
        // labeled `(a: Int, b: Bool)`
        let labeled = dm(b"Si1a_Sb1bt");
        assert_eq!(metadata::tuple_count(labeled), 2);
        assert_eq!(super::super::abi::cstr(rd64(labeled + 16)), "a b ");
        assert_ne!(labeled, int_bool);
        // empty tuple
        assert_eq!(dm(b"yt"), metadata::empty_tuple());
    }

    #[test]
    fn objc_protocol_symbolic_reference() {
        super::super::ensure();
        #[repr(C, align(8))]
        struct Image {
            slot: u64,
            pair: [i32; 2],
            name: [u8; 16],
        }
        let mut proto = [0u64; 12];
        proto[1] = c"MSAsset".as_ptr() as u64;
        // `[any MSAsset]`: `Say \x0c<rel32> _p G`, with offset bytes that look like type codes
        let mut im = Image { slot: proto.as_ptr() as u64, pair: [-8, 0], name: *b"Say\x0c\0\0\0\0_pG\0\0\0\0\0" };
        let rel = (&raw const im.pair as i64 - (&raw const im.name as i64 + 4)) as i32;
        im.name[4..8].copy_from_slice(&rel.to_le_bytes());
        let at = &raw const im.name as u64;
        let md = resolve_mangled_type(at, mangled_name_len(at), 0, 0);
        assert_ne!(md, 0);
        let element = rd64(generic::generic_args_ptr(md));
        assert_eq!(metadata::kind(element), metadata::K_EXISTENTIAL);
        assert_eq!(metadata::existential_protocols(element), vec![proto.as_ptr() as u64 | 1]);
        assert!(metadata::existential_is_class_bound(element));
        // An unknown reference kind stops instead of reading its offset as type codes
        im.name[3] = 0x0d;
        im.name[4..8].copy_from_slice(&[0x13, 1, 1, 1]);
        assert_eq!(resolve_mangled_type(at, 11, 0, 0), 0);
    }

    #[test]
    fn existentials_and_protocol_lists() {
        super::super::ensure();
        assert_eq!(dm(b"yp"), metadata::any_metadata());
        let err = dm(b"s5Error_p");
        assert_eq!(metadata::kind(err), metadata::K_EXISTENTIAL);
        assert_eq!(metadata::existential_protocols(err), vec![stdlib::proto_error()]);
        let comp = dm(b"SH_SLp");
        assert_eq!(metadata::existential_protocols(comp), vec![stdlib::proto_hashable(), stdlib::proto_comparable()]);
        assert_eq!(dm(b"yXl"), metadata::any_object_metadata());
        // `[String: any Error]`
        let d = dm(b"SDySSs5Error_pG");
        assert_eq!(rd64(generic::generic_args_ptr(d) + 8), err);
    }

    #[test]
    fn function_types_with_modifiers_and_param_flags() {
        // `(Int) -> String`
        let f = dm(b"SSSic");
        assert_eq!(metadata::kind(f), metadata::K_FUNCTION);
        let flags = rd64(f + 8);
        assert_eq!(flags & metadata::FN_NUM_PARAMS_MASK, 1);
        assert_eq!(rd64(f + 16), stdlib::md_string());
        assert_eq!(rd64(f + 24), stdlib::md_int());
        // `(Int, Bool) throws -> ()`
        let g = dm(b"ytSi_SbtKc");
        let gf = rd64(g + 8);
        assert_eq!(gf & metadata::FN_NUM_PARAMS_MASK, 2);
        assert_ne!(gf & metadata::FN_THROWS, 0);
        assert_eq!(rd64(g + 16), metadata::empty_tuple());
        // `(inout Int) -> ()` carries parameter flags
        let h = dm(b"ytSizc");
        let hf = rd64(h + 8);
        assert_ne!(hf & metadata::FN_PARAM_FLAGS, 0);
        assert_eq!(rd32(h + 32) & 0x7f, PF_INOUT);
        // `() async -> ()` and `@Sendable () -> ()`
        assert_ne!(rd64(dm(b"ytytYac") + 8) & metadata::FN_ASYNC, 0);
        assert_ne!(rd64(dm(b"ytytYbc") + 8) & metadata::FN_SENDABLE, 0);
        // non-escaping `() -> ()`
        assert_eq!(rd64(dm(b"ytytXE") + 8) & metadata::FN_ESCAPING, 0);
    }

    #[test]
    fn runtime_built_nominals_and_hashable_witnesses() {
        // `Never` has no accessor / singleton record: resolved through the descriptor registry
        assert_eq!(dm(b"s5NeverO"), stdlib::md_never());
        assert_eq!(instantiate_descriptor(stdlib::desc_never_public(), &[]), stdlib::md_never());
        // `[String: Int]` from a mangled name carries `String: Hashable`
        let d = dm(b"SDySSSiG");
        let wt = rd64(generic::generic_args_ptr(d) + 16);
        assert_ne!(wt, 0);
        assert_eq!(wt, conformance::swift_conformsToProtocol2(stdlib::md_string(), stdlib::proto_hashable()));
        // `_NativeDictionary<String, String>` is a generic struct holding one native reference
        let nd = dm(b"s17_NativeDictionaryVyS2SG");
        assert_ne!(nd, 0);
        assert_eq!(metadata::kind(nd), metadata::K_STRUCT);
        assert_eq!(metadata::size_of(nd), 8);
        assert_ne!(rd64(generic::generic_args_ptr(nd) + 16), 0);
    }

    #[test]
    fn extension_context_lookup_never_instantiates_unbound_generics() {
        super::super::ensure();
        // `extension Array where ...` / `extension Dictionary` extended-type names mention generic
        // parameters; finding the context must not build `Array<null>` metadata.
        let a = b"SayxG\0";
        assert_eq!(context_descriptor_of_mangled(a.as_ptr() as u64, 0), Some(stdlib::desc_array()));
        let d = b"SDyxq_G\0";
        assert_eq!(context_descriptor_of_mangled(d.as_ptr() as u64, 0), Some(stdlib::desc_dictionary()));
        let o = b"xSg\0";
        assert_eq!(context_descriptor_of_mangled(o.as_ptr() as u64, 0), Some(stdlib::desc_optional()));
    }

    #[test]
    fn substitution_repeat_and_indices() {
        // `[Int: [Int]]` spelled with a bound-generic substitution: `SaySiG` is subs[0]
        let arr = dm(b"SaySiG");
        let d = dm(b"SDySiSaySiGG");
        // `SaySiG` then `SDySiAAG`-style back reference to subs[0]
        let d2 = dm(b"SaySiGSDySiAAG");
        assert_eq!(rd64(generic::generic_args_ptr(d) + 8), arr);
        assert_eq!(rd64(generic::generic_args_ptr(d2) + 8), arr);
    }
}
