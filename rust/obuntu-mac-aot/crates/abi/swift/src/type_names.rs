//! Swift runtime type names: parsing and resolution to metadata.
//!
//! The compiler stores types as mangled names (field types, associated type witnesses,
//! generic requirements, opaque result types, `swift_getTypeByMangledNameInContext`). This
//! module parses that mangling the way Swift's own demangler does — a postfix stack machine
//! with substitutions, word substitutions and symbolic references — into a small type tree,
//! then resolves the tree to metadata against a generic environment: the generic parameters
//! and conformances of the context the name was written in.

use crate::metadata::{
    is_host_generic_type, lookup_known_mangled_type, make_optional_metadata, metadata_kind, metadata_vwt,
    swift_conformsToProtocol, swift_getExistentialMetatypeMetadata, swift_getExistentialTypeMetadata,
    swift_getFunctionTypeMetadata, swift_getGenericMetadata, swift_getMetatypeMetadata, swift_getTupleTypeMetadata,
    swift_getTypeContextDescriptor, KIND_OPTIONAL, OBJC_PROTOCOL_BIT,
};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{Mutex, OnceLock};

/// A parsed type (or a marker that only exists while parsing).
#[derive(Clone, Debug, PartialEq)]
pub enum TypeNode {
    Module(String),
    Ident(String),
    /// `private` declaration name: `(name, discriminator)`.
    PrivateName(String, String),
    /// Standard-library type spelled with a standard substitution (`Si`, `SS`, `Sa`, ...),
    /// identified by its registry key.
    Known(&'static str, u8),
    /// A nominal type spelled by name: kind is `V`, `C`, `O`, `P` or `a` (type alias).
    Nominal { kind: u8, ctx: Box<TypeNode>, name: Box<TypeNode> },
    /// A context descriptor reached through a symbolic reference.
    Symbolic(usize),
    /// An Objective-C protocol reached through a symbolic reference.
    ObjCProtocol(usize),
    /// An extension of `base` declared in `module` (a context for the types it declares).
    Extension { base: Box<TypeNode>, module: String },
    /// An accessor function reached through a symbolic reference.
    Accessor(usize),
    Bound { base: Box<TypeNode>, args: Vec<TypeNode> },
    Param { depth: u32, index: u32 },
    Member { base: Box<TypeNode>, name: String, proto: Option<Box<TypeNode>> },
    Tuple(Vec<(Option<String>, TypeNode)>),
    Function(Box<FunctionNode>),
    Metatype(Box<TypeNode>),
    ExistentialMetatype(Box<TypeNode>),
    Existential { protos: Vec<TypeNode>, superclass: Option<Box<TypeNode>>, any_object: bool },
    Opaque { decl: Box<TypeNode>, index: u32, args: Vec<TypeNode> },
    OpaqueReturnTypeOf(Box<TypeNode>),
    Builtin(&'static str),
    /// A wrapped type whose wrapper does not change its metadata (`inout`, `__owned`,
    /// `weak`, `unowned`, `@Sendable` parameter annotations, ...).
    Wrapped(Box<TypeNode>),
    // Parse-time markers.
    EmptyList,
    FirstElement,
    Variadic,
    Throws,
    Async,
    Sendable,
    GlobalActor(Box<TypeNode>),
    IsolatedAny,
    SendingResult,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FunctionNode {
    pub convention: u8,
    pub escaping: bool,
    pub throws: bool,
    pub is_async: bool,
    pub sendable: bool,
    pub params: Vec<TypeNode>,
    pub result: TypeNode,
}

const CONV_SWIFT: u8 = 0;
const CONV_BLOCK: u8 = 1;
const CONV_THIN: u8 = 2;
const CONV_C: u8 = 3;

impl TypeNode {
    fn is_type(&self) -> bool {
        !matches!(
            self,
            TypeNode::Module(_)
                | TypeNode::Ident(_)
                | TypeNode::PrivateName(..)
                | TypeNode::Extension { .. }
                | TypeNode::EmptyList
                | TypeNode::FirstElement
                | TypeNode::Variadic
                | TypeNode::Throws
                | TypeNode::Async
                | TypeNode::Sendable
                | TypeNode::GlobalActor(_)
                | TypeNode::IsolatedAny
                | TypeNode::SendingResult
        )
    }

    fn is_protocol(&self) -> bool {
        match self {
            TypeNode::Nominal { kind, .. } => *kind == b'P',
            TypeNode::Known(_, kind) => *kind == b'P',
            TypeNode::Symbolic(d) => is_protocol_descriptor(*d),
            TypeNode::ObjCProtocol(_) => true,
            _ => false,
        }
    }
}

const KIND_EXTENSION_CTX: u32 = 1;
const KIND_ANONYMOUS_CTX: u32 = 2;
const KIND_PROTOCOL_CTX: u32 = 3;
/// Protocol descriptors the runtime allocates itself carry kind 7 (unused by the compiler)
/// so they are never parsed as compiled descriptors.
const KIND_HOST_PROTOCOL_CTX: u32 = 7;

fn is_protocol_descriptor(desc: usize) -> bool {
    matches!(context_kind(desc), Some(KIND_PROTOCOL_CTX | KIND_HOST_PROTOCOL_CTX))
}
const KIND_OPAQUE_CTX: u32 = 4;
const KIND_CLASS_CTX: u32 = 16;
const KIND_STRUCT_CTX: u32 = 17;
const KIND_ENUM_CTX: u32 = 18;

fn valid(addr: usize) -> bool {
    (0x1000..0x0000_8000_0000_0000).contains(&addr)
}

fn context_kind(desc: usize) -> Option<u32> {
    if !valid(desc) || desc & 3 != 0 {
        return None;
    }
    Some(unsafe { *(desc as *const u32) } & 0x1f)
}

fn rel_direct(slot: usize) -> usize {
    let rel = unsafe { std::ptr::read_unaligned(slot as *const i32) };
    if rel == 0 {
        0
    } else {
        slot.wrapping_add_signed(rel as isize)
    }
}

fn rel_indirectable(slot: usize) -> usize {
    let rel = unsafe { std::ptr::read_unaligned(slot as *const i32) };
    if rel == 0 {
        return 0;
    }
    let target = slot.wrapping_add_signed((rel & !1) as isize);
    if rel & 1 != 0 {
        if valid(target) {
            unsafe { *(target as *const usize) }
        } else {
            0
        }
    } else {
        target
    }
}

/// Length of a mangled name that may contain symbolic references (which can contain 0
/// bytes inside their offsets).
pub fn mangled_name_len(ptr: *const u8) -> usize {
    if !valid(ptr as usize) {
        return 0;
    }
    // SwiftUI view types routinely mangle to several kilobytes.
    let mut i = 0usize;
    while i < 1 << 16 {
        match unsafe { *ptr.add(i) } {
            0 => break,
            0x01..=0x17 => i += 5,
            0x18..=0x1f => i += 9,
            _ => i += 1,
        }
    }
    i
}

// --- Parsing ---

struct Parser<'a> {
    text: &'a [u8],
    base: usize,
    pos: usize,
    stack: Vec<TypeNode>,
    subs: Vec<TypeNode>,
    words: Vec<String>,
}

fn is_word_start(c: u8) -> bool {
    c != 0 && !c.is_ascii_digit() && c != b'_'
}

fn is_word_end(c: u8, prev: u8) -> bool {
    c == b'_' || c == 0 || (!prev.is_ascii_uppercase() && c.is_ascii_uppercase())
}

impl<'a> Parser<'a> {
    fn peek(&self) -> u8 {
        self.text.get(self.pos).copied().unwrap_or(0)
    }

    fn next(&mut self) -> u8 {
        let c = self.peek();
        if self.pos < self.text.len() {
            self.pos += 1;
        }
        c
    }

    fn next_if(&mut self, c: u8) -> bool {
        if self.peek() == c && self.pos < self.text.len() {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn natural(&mut self) -> Option<usize> {
        if !self.peek().is_ascii_digit() {
            return None;
        }
        let mut n = 0usize;
        while self.peek().is_ascii_digit() {
            n = n.checked_mul(10)?.checked_add((self.next() - b'0') as usize)?;
        }
        Some(n)
    }

    /// `_` = 0, `<n>_` = n + 1.
    fn index(&mut self) -> Option<usize> {
        if self.next_if(b'_') {
            return Some(0);
        }
        let n = self.natural()?;
        self.next_if(b'_').then_some(n + 1)
    }

    fn pop(&mut self) -> Option<TypeNode> {
        self.stack.pop()
    }

    fn pop_if(&mut self, pred: impl Fn(&TypeNode) -> bool) -> Option<TypeNode> {
        if self.stack.last().is_some_and(pred) {
            self.stack.pop()
        } else {
            None
        }
    }

    fn pop_type(&mut self) -> Option<TypeNode> {
        self.pop_if(TypeNode::is_type)
    }

    fn parse(mut self) -> Option<TypeNode> {
        if self.text.starts_with(b"_$s") {
            self.pos = 3;
        } else if self.text.starts_with(b"$s") || self.text.starts_with(b"$S") {
            self.pos = 2;
        }
        while self.pos < self.text.len() {
            let at = self.pos;
            let Some(node) = self.operator() else {
                if trace() {
                    let show = |b: &[u8]| b.iter().map(|&c| if (0x20..0x7f).contains(&c) { (c as char).to_string() } else { format!("\\x{c:02x}") }).collect::<String>();
                    eprintln!(
                        "[types]   parse stopped at byte {at} ({:?} | {:?}), stack {}",
                        show(&self.text[at.saturating_sub(24)..at]),
                        show(&self.text[at..(at + 24).min(self.text.len())]),
                        self.stack.iter().rev().take(3).map(describe).collect::<Vec<_>>().join(" ; ")
                    );
                }
                return None;
            };
            self.stack.push(node);
        }
        // A type mangling may end with an explicit `D` (type mangling) marker.
        let top = self.stack.pop()?;
        if !(self.stack.is_empty() && top.is_type()) {
            if trace() {
                eprintln!(
                    "[types]   parse left {} extra node(s): {} ; top {}",
                    self.stack.len(),
                    self.stack.iter().map(|n| describe(n).chars().take(150).collect::<String>()).collect::<Vec<_>>().join(" | "),
                    describe(&top).chars().take(200).collect::<String>()
                );
                eprintln!("[types]   name hex {}", self.text.iter().map(|b| format!("{b:02x}")).collect::<String>());
            }
            return None;
        }
        Some(top)
    }

    /// Parses a protocol conformance mangling (`<type> <protocol> <module>`, optionally
    /// followed by a conditional generic signature): the conforming type and the
    /// protocol's name.
    fn parse_conformance(mut self) -> Option<(TypeNode, String)> {
        if self.text.starts_with(b"_$s") {
            self.pos = 3;
        }
        while self.pos < self.text.len() {
            if matches!(self.peek(), b'R' | b'r' | b'l') {
                break;
            }
            let node = self.operator()?;
            self.stack.push(node);
        }
        let ty = self.stack.first()?.clone();
        if !ty.is_type() {
            return None;
        }
        const MODULES: [&str; 5] = ["SwiftUI", "Swift", "Foundation", "CoreGraphics", "SwiftUICore"];
        let proto = self.stack[1..].iter().find_map(|n| match n {
            TypeNode::Ident(s) if !MODULES.contains(&s.as_str()) => Some(s.clone()),
            TypeNode::Known(k, b'P') => Some((*k).to_owned()),
            _ => None,
        })?;
        Some((ty, proto))
    }

    fn operator(&mut self) -> Option<TypeNode> {
        let c = self.next();
        match c {
            0x01..=0x17 => self.symbolic(c),
            0x18..=0x1f => None,
            b'A' => self.multi_substitution(),
            b'B' => self.builtin(),
            b'C' | b'O' | b'P' | b'V' | b'a' => self.nominal(c),
            // `<extended context> <module> E`: an extension declared in another module.
            b'E' => {
                let TypeNode::Ident(module) = self.pop()? else { return None };
                let base = self.pop_context()?;
                Some(TypeNode::Extension { base: Box::new(base), module })
            }
            b'D' => self.pop_type(),
            b'G' => self.bound_generic(),
            b'K' => Some(TypeNode::Throws),
            b'L' => self.local_name(),
            b'M' => None,
            b'Q' => self.archetype(),
            b'S' => self.standard_substitution(),
            b'X' => self.special_type(),
            b'Y' => self.type_annotation(),
            b'c' => self.function(CONV_SWIFT, true),
            b'd' => Some(TypeNode::Variadic),
            b'h' | b'n' | b'z' => Some(TypeNode::Wrapped(Box::new(self.pop_type()?))),
            b'm' => Some(TypeNode::Metatype(Box::new(self.pop_type()?))),
            b'p' => self.protocol_list_type(),
            b'q' => self.generic_param(),
            b's' => Some(TypeNode::Module("Swift".into())),
            b't' => self.tuple(),
            b'x' => Some(TypeNode::Param { depth: 0, index: 0 }),
            b'y' => Some(TypeNode::EmptyList),
            b'_' => Some(TypeNode::FirstElement),
            b'0'..=b'9' => {
                self.pos -= 1;
                self.identifier()
            }
            _ => None,
        }
    }

    fn symbolic(&mut self, kind: u8) -> Option<TypeNode> {
        if self.pos + 4 > self.text.len() {
            return None;
        }
        let slot = self.base + self.pos;
        self.pos += 4;
        let target = rel_direct(slot);
        let node = match kind {
            0x01 => TypeNode::Symbolic(target),
            0x02 => {
                if !valid(target) {
                    return None;
                }
                TypeNode::Symbolic(unsafe { *(target as *const usize) })
            }
            0x09 => TypeNode::Accessor(target),
            // `{ relative offset to the protocol slot, relative offset to the name }`
            0x0c => {
                if !valid(target) || target & 3 != 0 {
                    return None;
                }
                let proto_slot = rel_direct(target);
                if !valid(proto_slot) || proto_slot & 7 != 0 {
                    return None;
                }
                TypeNode::ObjCProtocol(unsafe { *(proto_slot as *const usize) })
            }
            // Any other kind ends the parse: skipping it would read its offset bytes as
            // type codes.
            _ => return None,
        };
        // Symbolic references register as substitutions, except references to opaque
        // type descriptors.
        if let TypeNode::Symbolic(d) = node {
            if context_kind(d) != Some(KIND_OPAQUE_CTX) {
                self.subs.push(node.clone());
            }
        }
        Some(node)
    }

    fn identifier(&mut self) -> Option<TypeNode> {
        let mut has_word_substs = false;
        if self.peek() == b'0' {
            self.pos += 1;
            if self.peek() == b'0' {
                return None; // punycode identifiers do not occur in type names we resolve
            }
            has_word_substs = true;
        }
        let mut ident = String::new();
        loop {
            while has_word_substs && self.peek().is_ascii_alphabetic() {
                let c = self.next();
                let idx = if c.is_ascii_lowercase() {
                    (c - b'a') as usize
                } else {
                    has_word_substs = false;
                    (c - b'A') as usize
                };
                ident.push_str(self.words.get(idx)?);
            }
            if self.next_if(b'0') {
                break;
            }
            let n = self.natural()?;
            if n == 0 || self.pos + n > self.text.len() {
                return None;
            }
            let slice = &self.text[self.pos..self.pos + n];
            let s = std::str::from_utf8(slice).ok()?.to_owned();
            let mut word_start: Option<usize> = None;
            for i in 0..=slice.len() {
                let c = slice.get(i).copied().unwrap_or(0);
                if let Some(ws) = word_start {
                    if is_word_end(c, slice[i - 1]) {
                        if i - ws >= 2 && self.words.len() < 26 {
                            self.words.push(s[ws..i].to_owned());
                        }
                        word_start = None;
                    }
                }
                if word_start.is_none() && is_word_start(c) {
                    word_start = Some(i);
                }
            }
            ident.push_str(&s);
            self.pos += n;
            if !has_word_substs {
                break;
            }
        }
        let node = TypeNode::Ident(ident);
        self.subs.push(node.clone());
        Some(node)
    }

    fn local_name(&mut self) -> Option<TypeNode> {
        if self.next_if(b'L') {
            let TypeNode::Ident(discriminator) = self.pop()? else { return None };
            let TypeNode::Ident(name) = self.pop()? else { return None };
            return Some(TypeNode::PrivateName(name, discriminator));
        }
        None
    }

    fn pop_context(&mut self) -> Option<TypeNode> {
        match self.stack.last()? {
            TypeNode::Ident(_) => match self.pop()? {
                TypeNode::Ident(m) => Some(TypeNode::Module(m)),
                _ => None,
            },
            TypeNode::Module(_)
            | TypeNode::Extension { .. }
            | TypeNode::Nominal { .. }
            | TypeNode::Symbolic(_)
            | TypeNode::Known(..)
            | TypeNode::Bound { .. } => self.pop(),
            _ => None,
        }
    }

    fn nominal(&mut self, kind: u8) -> Option<TypeNode> {
        let name = self.pop_if(|n| matches!(n, TypeNode::Ident(_) | TypeNode::PrivateName(..)))?;
        let ctx = self.pop_context()?;
        let node = TypeNode::Nominal { kind, ctx: Box::new(ctx), name: Box::new(name) };
        self.subs.push(node.clone());
        Some(node)
    }

    fn multi_substitution(&mut self) -> Option<TypeNode> {
        let mut repeat: Option<usize> = None;
        loop {
            let c = self.next();
            match c {
                b'a'..=b'z' => {
                    let node = self.subs.get((c - b'a') as usize)?.clone();
                    for _ in 1..repeat.unwrap_or(1) {
                        self.stack.push(node.clone());
                    }
                    self.stack.push(node);
                    repeat = None;
                }
                b'A'..=b'Z' => {
                    let node = self.subs.get((c - b'A') as usize)?.clone();
                    for _ in 1..repeat.unwrap_or(1) {
                        self.stack.push(node.clone());
                    }
                    return Some(node);
                }
                b'_' => {
                    let idx = repeat.map(|r| r + 27).unwrap_or(26);
                    return self.subs.get(idx).cloned();
                }
                b'0'..=b'9' => {
                    self.pos -= 1;
                    repeat = Some(self.natural()?);
                }
                _ => return None,
            }
        }
    }

    fn standard_substitution(&mut self) -> Option<TypeNode> {
        match self.peek() {
            b'o' => {
                self.pos += 1;
                return Some(TypeNode::Module("__C".into()));
            }
            b'C' => {
                self.pos += 1;
                return Some(TypeNode::Module("__C_Synthesized".into()));
            }
            b'g' => {
                self.pos += 1;
                let inner = self.pop_type()?;
                let node = TypeNode::Bound { base: Box::new(TypeNode::Known("Sq", b'O')), args: vec![inner] };
                self.subs.push(node.clone());
                return Some(node);
            }
            _ => {}
        }
        let repeat = self.natural().unwrap_or(1);
        let c = self.next();
        let node = if c == b'c' {
            let c2 = self.next();
            standard_concurrency(c2)?
        } else {
            standard_type(c)?
        };
        for _ in 1..repeat {
            self.stack.push(node.clone());
        }
        Some(node)
    }

    fn builtin(&mut self) -> Option<TypeNode> {
        let c = self.next();
        let name = match c {
            b'b' => "Bb",
            b'B' => "BB",
            b'o' => "Bo",
            b'O' => "BO",
            b'p' => "Bp",
            b'w' => "Bw",
            b'i' => {
                let bits = self.natural()?;
                self.next_if(b'_');
                match bits {
                    1 => "Bi1_",
                    8 => "Bi8_",
                    16 => "Bi16_",
                    32 => "Bi32_",
                    64 => "Bi64_",
                    128 => "Bi128_",
                    _ => return None,
                }
            }
            b'f' => {
                let bits = self.natural()?;
                self.next_if(b'_');
                match bits {
                    16 => "Bf16_",
                    32 => "Bf32_",
                    64 => "Bf64_",
                    80 => "Bf80_",
                    _ => return None,
                }
            }
            _ => return None,
        };
        Some(TypeNode::Builtin(name))
    }

    fn bound_generic(&mut self) -> Option<TypeNode> {
        // Lists are written outermost first; collect them innermost first, then flatten.
        let mut lists: Vec<Vec<TypeNode>> = Vec::new();
        loop {
            let mut list = Vec::new();
            while let Some(t) = self.pop_type() {
                list.push(t);
            }
            list.reverse();
            lists.push(list);
            if self.pop_if(|n| *n == TypeNode::EmptyList).is_some() {
                break;
            }
            self.pop_if(|n| *n == TypeNode::FirstElement)?;
        }
        let base = self.pop_type()?;
        let args: Vec<TypeNode> = lists.into_iter().rev().flatten().collect();
        let node = TypeNode::Bound { base: Box::new(base), args };
        self.subs.push(node.clone());
        Some(node)
    }

    fn generic_param(&mut self) -> Option<TypeNode> {
        if self.next_if(b'd') {
            let depth = self.index()? + 1;
            let index = self.index()?;
            return Some(TypeNode::Param { depth: depth as u32, index: index as u32 });
        }
        let index = self.index()? + 1;
        Some(TypeNode::Param { depth: 0, index: index as u32 })
    }

    fn pop_assoc_name(&mut self) -> Option<(String, Option<TypeNode>)> {
        let proto = self.pop_if(|n| n.is_protocol());
        let TypeNode::Ident(name) = self.pop()? else { return None };
        Some((name, proto))
    }

    fn archetype(&mut self) -> Option<TypeNode> {
        let c = self.next();
        let node = match c {
            b'a' => {
                let TypeNode::Ident(name) = self.pop()? else { return None };
                let base = self.pop_type()?;
                TypeNode::Member { base: Box::new(base), name, proto: None }
            }
            b'O' => {
                let ctx = self.pop()?;
                return Some(TypeNode::OpaqueReturnTypeOf(Box::new(ctx)));
            }
            b'o' => {
                let index = self.index()? as u32;
                let mut lists: Vec<Vec<TypeNode>> = Vec::new();
                loop {
                    let mut list = Vec::new();
                    while let Some(t) = self.pop_type() {
                        list.push(t);
                    }
                    list.reverse();
                    lists.push(list);
                    if self.pop_if(|n| *n == TypeNode::EmptyList).is_some() {
                        break;
                    }
                    self.pop_if(|n| *n == TypeNode::FirstElement)?;
                }
                let decl = self.pop()?;
                let args = lists.into_iter().rev().flatten().collect();
                TypeNode::Opaque { decl: Box::new(decl), index, args }
            }
            b'x' | b'y' | b'z' => {
                let base = match c {
                    b'z' => TypeNode::Param { depth: 0, index: 0 },
                    b'y' => self.generic_param()?,
                    _ => {
                        let (name, proto) = self.pop_assoc_name()?;
                        let base = self.pop_type()?;
                        let node = TypeNode::Member { base: Box::new(base), name, proto: proto.map(Box::new) };
                        self.subs.push(node.clone());
                        return Some(node);
                    }
                };
                let (name, proto) = self.pop_assoc_name()?;
                TypeNode::Member { base: Box::new(base), name, proto: proto.map(Box::new) }
            }
            b'X' | b'Y' | b'Z' => {
                let mut names = Vec::new();
                loop {
                    let first = self.pop_if(|n| *n == TypeNode::FirstElement).is_some();
                    names.push(self.pop_assoc_name()?);
                    if first {
                        break;
                    }
                }
                let mut base = match c {
                    b'Z' => TypeNode::Param { depth: 0, index: 0 },
                    b'Y' => self.generic_param()?,
                    _ => self.pop_type()?,
                };
                while let Some((name, proto)) = names.pop() {
                    base = TypeNode::Member { base: Box::new(base), name, proto: proto.map(Box::new) };
                }
                base
            }
            _ => return None,
        };
        self.subs.push(node.clone());
        Some(node)
    }

    fn special_type(&mut self) -> Option<TypeNode> {
        match self.next() {
            b'E' => self.function(CONV_SWIFT, false),
            b'A' | b'K' => self.function(CONV_SWIFT, true),
            b'f' => self.function(CONV_THIN, false),
            b'B' | b'L' => self.function(CONV_BLOCK, true),
            b'C' => self.function(CONV_C, false),
            b'o' | b'u' | b'w' => Some(TypeNode::Wrapped(Box::new(self.pop_type()?))),
            b'D' => Some(TypeNode::Wrapped(Box::new(self.pop_type()?))),
            b'M' => {
                let _repr = self.next();
                Some(TypeNode::Metatype(Box::new(self.pop_type()?)))
            }
            b'm' => {
                let _repr = self.next();
                Some(TypeNode::ExistentialMetatype(Box::new(self.pop_type()?)))
            }
            b'p' => Some(TypeNode::ExistentialMetatype(Box::new(self.pop_type()?))),
            b'c' => {
                let superclass = self.pop_type()?;
                let protos = self.protocol_list()?;
                Some(TypeNode::Existential { protos, superclass: Some(Box::new(superclass)), any_object: false })
            }
            b'l' => {
                let protos = self.protocol_list()?;
                Some(TypeNode::Existential { protos, superclass: None, any_object: true })
            }
            _ => None,
        }
    }

    fn type_annotation(&mut self) -> Option<TypeNode> {
        match self.next() {
            b'a' => Some(TypeNode::Async),
            b'b' => Some(TypeNode::Sendable),
            b'c' => Some(TypeNode::GlobalActor(Box::new(self.pop_type()?))),
            b'A' => Some(TypeNode::IsolatedAny),
            b'T' => Some(TypeNode::SendingResult),
            b'K' => {
                self.pop_type()?;
                Some(TypeNode::Throws)
            }
            b'i' | b'u' | b't' | b'k' => Some(TypeNode::Wrapped(Box::new(self.pop_type()?))),
            _ => None,
        }
    }

    fn pop_function_params(&mut self) -> Option<TypeNode> {
        if self.pop_if(|n| *n == TypeNode::EmptyList).is_some() {
            return Some(TypeNode::Tuple(Vec::new()));
        }
        self.pop_type()
    }

    fn function(&mut self, convention: u8, escaping: bool) -> Option<TypeNode> {
        let mut f = FunctionNode {
            convention,
            escaping,
            throws: false,
            is_async: false,
            sendable: false,
            params: Vec::new(),
            result: TypeNode::Tuple(Vec::new()),
        };
        self.pop_if(|n| matches!(n, TypeNode::GlobalActor(_)));
        self.pop_if(|n| *n == TypeNode::IsolatedAny);
        self.pop_if(|n| *n == TypeNode::SendingResult);
        f.throws = self.pop_if(|n| *n == TypeNode::Throws).is_some();
        f.sendable = self.pop_if(|n| *n == TypeNode::Sendable).is_some();
        f.is_async = self.pop_if(|n| *n == TypeNode::Async).is_some();
        let params = self.pop_function_params()?;
        f.result = self.pop_function_params()?;
        f.params = match params {
            TypeNode::Tuple(elems) => elems.into_iter().map(|(_, t)| t).collect(),
            other => vec![other],
        };
        Some(TypeNode::Function(Box::new(f)))
    }

    fn tuple(&mut self) -> Option<TypeNode> {
        let mut elems = Vec::new();
        if self.pop_if(|n| *n == TypeNode::EmptyList).is_none() {
            loop {
                let first = self.pop_if(|n| *n == TypeNode::FirstElement).is_some();
                self.pop_if(|n| *n == TypeNode::Variadic);
                let label = match self.pop_if(|n| matches!(n, TypeNode::Ident(_))) {
                    Some(TypeNode::Ident(s)) => Some(s),
                    _ => None,
                };
                let ty = self.pop_type()?;
                elems.push((label, ty));
                if first {
                    break;
                }
            }
            elems.reverse();
        }
        Some(TypeNode::Tuple(elems))
    }

    fn pop_protocol(&mut self) -> Option<TypeNode> {
        if let Some(t) = self.pop_if(|n| n.is_protocol()) {
            return Some(t);
        }
        let name = self.pop_if(|n| matches!(n, TypeNode::Ident(_) | TypeNode::PrivateName(..)))?;
        let ctx = self.pop_context()?;
        Some(TypeNode::Nominal { kind: b'P', ctx: Box::new(ctx), name: Box::new(name) })
    }

    fn protocol_list(&mut self) -> Option<Vec<TypeNode>> {
        let mut protos = Vec::new();
        if self.pop_if(|n| *n == TypeNode::EmptyList).is_none() {
            loop {
                let first = self.pop_if(|n| *n == TypeNode::FirstElement).is_some();
                protos.push(self.pop_protocol()?);
                if first {
                    break;
                }
            }
            protos.reverse();
        }
        Some(protos)
    }

    fn protocol_list_type(&mut self) -> Option<TypeNode> {
        let protos = self.protocol_list()?;
        Some(TypeNode::Existential { protos, superclass: None, any_object: false })
    }
}

fn standard_type(c: u8) -> Option<TypeNode> {
    let (key, kind) = match c {
        b'A' => ("SA", b'V'),
        b'a' => ("Sa", b'V'),
        b'b' => ("Sb", b'V'),
        b'D' => ("SD", b'V'),
        b'd' => ("Sd", b'V'),
        b'f' => ("Sf", b'V'),
        b'h' => ("Sh", b'V'),
        b'I' => ("SI", b'V'),
        b'i' => ("Si", b'V'),
        b'J' => ("SJ", b'V'),
        b'N' => ("SN", b'V'),
        b'n' => ("Sn", b'V'),
        b'O' => ("SO", b'V'),
        b'P' => ("SP", b'V'),
        b'p' => ("Sp", b'V'),
        b'R' => ("SR", b'V'),
        b'r' => ("Sr", b'V'),
        b'S' => ("SS", b'V'),
        b's' => ("Ss", b'V'),
        b'u' => ("Su", b'V'),
        b'V' => ("SV", b'V'),
        b'v' => ("Sv", b'V'),
        b'W' => ("SW", b'V'),
        b'w' => ("Sw", b'V'),
        b'q' => ("Sq", b'O'),
        b'B' => ("SB", b'P'),
        b'E' => ("SE", b'P'),
        b'e' => ("Se", b'P'),
        b'F' => ("SF", b'P'),
        b'G' => ("SG", b'P'),
        b'H' => ("SH", b'P'),
        b'j' => ("Sj", b'P'),
        b'K' => ("SK", b'P'),
        b'k' => ("Sk", b'P'),
        b'L' => ("SL", b'P'),
        b'l' => ("Sl", b'P'),
        b'M' => ("SM", b'P'),
        b'm' => ("Sm", b'P'),
        b'Q' => ("SQ", b'P'),
        b'T' => ("ST", b'P'),
        b't' => ("St", b'P'),
        b'U' => ("SU", b'P'),
        b'X' => ("SX", b'P'),
        b'x' => ("Sx", b'P'),
        b'Y' => ("SY", b'P'),
        b'y' => ("Sy", b'P'),
        b'Z' => ("SZ", b'P'),
        b'z' => ("Sz", b'P'),
        _ => return None,
    };
    Some(TypeNode::Known(key, kind))
}

fn standard_concurrency(c: u8) -> Option<TypeNode> {
    let (key, kind) = match c {
        b'A' => ("ScA", b'P'),
        b'C' => ("ScC", b'V'),
        b'c' => ("Scc", b'V'),
        b'E' => ("ScE", b'V'),
        b'e' => ("Sce", b'V'),
        b'F' => ("ScF", b'P'),
        b'f' => ("Scf", b'P'),
        b'G' => ("ScG", b'V'),
        b'g' => ("Scg", b'V'),
        b'I' => ("ScI", b'P'),
        b'i' => ("Sci", b'P'),
        b'J' => ("ScJ", b'V'),
        b'M' => ("ScM", b'C'),
        b'P' => ("ScP", b'V'),
        b'S' => ("ScS", b'V'),
        b's' => ("Scs", b'V'),
        b'T' => ("ScT", b'V'),
        b't' => ("Sct", b'V'),
        _ => return None,
    };
    Some(TypeNode::Known(key, kind))
}

/// Parses the conformance part of a `…Mc` / `…WP` symbol (without that suffix): the
/// conforming type and the protocol name.
pub fn parse_conformance_symbol(text: &[u8]) -> Option<(TypeNode, String)> {
    Parser { text, base: text.as_ptr() as usize, pos: 0, stack: Vec::new(), subs: Vec::new(), words: Vec::new() }
        .parse_conformance()
}

/// Registry key of a nominal type node, if it names one.
pub fn nominal_key(node: &TypeNode) -> Option<String> {
    canonical_name(node)
}

/// Parses a runtime type name. `base` is the address of `text` in memory, needed to follow
/// symbolic references.
pub fn parse_type_name(text: &[u8], base: usize) -> Option<TypeNode> {
    Parser { text, base, pos: 0, stack: Vec::new(), subs: Vec::new(), words: Vec::new() }.parse()
}

// --- Generic environments ---

/// A generic requirement of a context: `param` (a parsed type, usually a generic parameter
/// or a member of one) conforms to `proto`; its witness table is key argument `key_index`.
#[derive(Clone, Debug)]
struct ConformanceReq {
    param: TypeNode,
    proto: usize,
    key_index: Option<usize>,
}

/// The generic parameters of a context: how many at each depth, where each parameter's
/// metadata is in the key-argument buffer, and the conformance requirements.
#[derive(Clone, Debug, Default)]
pub struct GenericShape {
    per_depth: Vec<usize>,
    param_key_slots: Vec<Option<usize>>,
    reqs: Vec<ConformanceReq>,
    pub num_key_args: usize,
}

const REQ_KIND_PROTOCOL: u32 = 0;
const REQ_HAS_KEY_ARG: u32 = 0x80;
const PARAM_HAS_KEY_ARG: u8 = 0x80;

/// Offset of the generic context header inside a context descriptor of `kind`, and whether
/// the header is a type header (two extra relative pointers before the counts).
fn generic_header(desc: usize) -> Option<(usize, bool)> {
    let flags = unsafe { *(desc as *const u32) };
    if flags & 0x80 == 0 {
        return None;
    }
    match flags & 0x1f {
        KIND_EXTENSION_CTX => Some((desc + 12, false)),
        KIND_ANONYMOUS_CTX | KIND_OPAQUE_CTX => Some((desc + 8, false)),
        KIND_CLASS_CTX => Some((desc + 0x2c, true)),
        KIND_STRUCT_CTX | KIND_ENUM_CTX => Some((desc + 0x1c, true)),
        _ => None,
    }
}

/// `(num_params, num_requirements, num_key_args, params_ptr, requirements_ptr)`.
pub(crate) fn generic_counts(desc: usize) -> Option<(usize, usize, usize, usize, usize)> {
    let (hdr, is_type) = generic_header(desc)?;
    let base = if is_type { hdr + 8 } else { hdr };
    let num_params = unsafe { *(base as *const u16) } as usize;
    let num_reqs = unsafe { *((base + 2) as *const u16) } as usize;
    let num_key = unsafe { *((base + 4) as *const u16) } as usize;
    if num_params > 64 || num_reqs > 256 {
        return None;
    }
    let params = base + 8;
    let reqs = (params + num_params + 3) & !3;
    Some((num_params, num_reqs, num_key, params, reqs))
}

fn parent_context(desc: usize) -> usize {
    rel_indirectable(desc + 4)
}

/// The generic shape of a compiled context descriptor (type, extension, opaque type, ...).
pub fn generic_shape(desc: usize) -> Option<GenericShape> {
    if context_kind(desc).is_none() {
        return None;
    }
    let (num_params, num_reqs, num_key, params, reqs) = generic_counts(desc)?;
    // Parameters at each depth: walk generic ancestors (cumulative counts).
    let mut chain = vec![num_params];
    let mut cur = parent_context(desc);
    for _ in 0..32 {
        if context_kind(cur).is_none() {
            break;
        }
        if let Some((n, ..)) = generic_counts(cur) {
            chain.push(n);
        }
        cur = parent_context(cur);
    }
    chain.reverse();
    let mut per_depth = Vec::new();
    let mut prev = 0usize;
    for n in chain {
        if n > prev {
            per_depth.push(n - prev);
            prev = n;
        }
    }
    let mut param_key_slots = Vec::with_capacity(num_params);
    let mut next_key = 0usize;
    for i in 0..num_params {
        let p = unsafe { *((params + i) as *const u8) };
        if p & PARAM_HAS_KEY_ARG != 0 {
            param_key_slots.push(Some(next_key));
            next_key += 1;
        } else {
            param_key_slots.push(None);
        }
    }
    let mut shape = GenericShape { per_depth, param_key_slots, reqs: Vec::new(), num_key_args: num_key };
    read_requirements(&mut shape, reqs, num_reqs, next_key);
    Some(shape)
}

/// Reads `count` requirement records at `reqs` into `shape`; `next_key` is the index of the
/// first key argument after the generic parameters.
fn read_requirements(shape: &mut GenericShape, reqs: usize, count: usize, mut next_key: usize) {
    for i in 0..count {
        let r = reqs + i * 12;
        let flags = unsafe { *(r as *const u32) };
        let has_key = flags & REQ_HAS_KEY_ARG != 0;
        let key_index = has_key.then_some(next_key);
        next_key += has_key as usize;
        if flags & 0x1f != REQ_KIND_PROTOCOL {
            continue;
        }
        let name = rel_direct(r + 4) as *const u8;
        let len = mangled_name_len(name);
        let Some(param) = parse_type_name(unsafe { std::slice::from_raw_parts(name, len) }, name as usize) else {
            continue;
        };
        // The protocol is a relative indirectable pointer whose bit 1 marks an ObjC protocol.
        let raw = unsafe { std::ptr::read_unaligned((r + 8) as *const i32) };
        let proto = if raw & 2 != 0 {
            0
        } else {
            let target = (r + 8).wrapping_add_signed((raw & !3) as isize);
            if raw & 1 == 0 {
                target
            } else if valid(target) {
                unsafe { *(target as *const usize) }
            } else {
                0
            }
        };
        shape.reqs.push(ConformanceReq { param, proto, key_index });
    }
}

/// How many key arguments of generic type `desc` are witness tables.
pub fn requirement_count(desc: usize) -> usize {
    generic_shape(desc).map(|s| s.reqs.iter().filter(|r| r.key_index.is_some()).count()).unwrap_or(0)
}

/// `(type, protocol)` of each requirement of `desc` that has a witness table argument, for
/// the type arguments `types`.
pub fn requirement_subjects(desc: usize, types: &[usize]) -> Vec<(usize, usize)> {
    let Some(shape) = generic_shape(desc) else { return Vec::new() };
    let reqs: Vec<ConformanceReq> = shape.reqs.iter().filter(|r| r.key_index.is_some()).cloned().collect();
    let env = GenericEnv { shape, args: types.to_vec() };
    reqs.iter().map(|r| (Resolver::new(&env).metadata(&r.param).unwrap_or(0), r.proto)).collect()
}

/// A generic environment: a context's generic shape plus the key arguments bound to it.
#[derive(Clone, Debug, Default)]
pub struct GenericEnv {
    pub shape: GenericShape,
    pub args: Vec<usize>,
}

impl GenericEnv {
    /// Environment of `desc` with the key-argument buffer `args`. When the context's shape
    /// cannot be read, the arguments are treated as one depth of parameters.
    pub fn new(desc: usize, args: *const *const c_void) -> GenericEnv {
        if let Some(shape) = generic_shape(desc) {
            let n = shape.num_key_args;
            let args = if args.is_null() {
                Vec::new()
            } else {
                (0..n).map(|i| unsafe { *args.add(i) } as usize).collect()
            };
            return GenericEnv { shape, args };
        }
        GenericEnv::flat(args, 8)
    }

    /// Environment described by a generic environment record (key path patterns have one):
    /// flags with the number of levels and requirements, the cumulative parameter count of
    /// each level, a byte per parameter, then the requirements.
    pub fn from_environment(env: usize, args: *const *const c_void) -> GenericEnv {
        if !valid(env) || args.is_null() {
            return GenericEnv::default();
        }
        let flags = unsafe { *(env as *const u32) };
        let (levels, num_reqs) = ((flags & 0xfff) as usize, ((flags >> 12) & 0xffff) as usize);
        let counts: Vec<usize> = (0..levels).map(|i| unsafe { *((env + 4 + 2 * i) as *const u16) } as usize).collect();
        let total = counts.last().copied().unwrap_or(0);
        let params = env + 4 + 2 * levels;
        let mut shape = GenericShape::default();
        let mut before = 0;
        for c in counts {
            shape.per_depth.push(c - before);
            before = c;
        }
        let mut next_key = 0;
        for i in 0..total {
            let has_key = unsafe { *((params + i) as *const u8) } & PARAM_HAS_KEY_ARG != 0;
            shape.param_key_slots.push(has_key.then_some(next_key));
            next_key += has_key as usize;
        }
        read_requirements(&mut shape, (params + total + 3) & !3, num_reqs, next_key);
        shape.num_key_args = next_key + shape.reqs.iter().filter(|r| r.key_index.is_some()).count();
        let args = (0..shape.num_key_args).map(|i| unsafe { *args.add(i) } as usize).collect();
        GenericEnv { shape, args }
    }

    /// A single-depth environment of up to `max` parameters, without requirements.
    pub fn flat(args: *const *const c_void, max: usize) -> GenericEnv {
        let mut v = Vec::new();
        if !args.is_null() {
            for i in 0..max {
                let a = unsafe { *args.add(i) } as usize;
                if !valid(a) || a & 7 != 0 {
                    break;
                }
                v.push(a);
            }
        }
        let n = v.len();
        GenericEnv {
            shape: GenericShape {
                per_depth: vec![n],
                param_key_slots: (0..n).map(Some).collect(),
                reqs: Vec::new(),
                num_key_args: n,
            },
            args: v,
        }
    }

    fn param(&self, depth: u32, index: u32) -> Option<usize> {
        let depth = depth as usize;
        if depth >= self.shape.per_depth.len() && !(depth == 0 && self.shape.per_depth.is_empty()) {
            return None;
        }
        let flat: usize = self.shape.per_depth.iter().take(depth).sum::<usize>() + index as usize;
        let slot = (*self.shape.param_key_slots.get(flat)?)?;
        self.args.get(slot).copied().filter(|&a| valid(a))
    }

    /// The witness table proving `param: proto`, from the environment's key arguments.
    fn witness_for(&self, param: &TypeNode, proto: usize) -> Option<usize> {
        self.shape
            .reqs
            .iter()
            .find(|r| r.proto == proto && &r.param == param)
            .and_then(|r| r.key_index)
            .and_then(|k| self.args.get(k).copied())
            .filter(|&w| valid(w))
    }

    /// Protocols `param` is required to conform to.
    fn protocols_of(&self, param: &TypeNode) -> Vec<usize> {
        self.shape.reqs.iter().filter(|r| &r.param == param).map(|r| r.proto).collect()
    }
}

// --- Resolution ---

fn known_generic_cache() -> &'static Mutex<HashMap<(usize, Vec<usize>), usize>> {
    static CACHE: OnceLock<Mutex<HashMap<(usize, Vec<usize>), usize>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Binds generic arguments to a standard-library generic type whose metadata the runtime
/// keeps as a single template (`Array`, `Dictionary`, `Set`, ...): the bound metadata shares
/// the template's value witnesses (the layout does not depend on the element types) and
/// records the arguments at `+16`.
fn bind_known_generic(base: *const c_void, args: &[usize]) -> *const c_void {
    if metadata_kind(base) == KIND_OPTIONAL {
        return args.first().map(|&a| make_optional_metadata(a as *const c_void)).unwrap_or(std::ptr::null());
    }
    let desc = swift_getTypeContextDescriptor(base);
    if valid(desc as usize) && (unsafe { *(desc as *const u32) } & 0x80 != 0 || is_host_generic_type(desc)) {
        let key = crate::metadata::host_generic_key_args(desc, args).unwrap_or_else(|| args.to_vec());
        let ptrs: Vec<*const c_void> = key.iter().map(|&a| a as *const c_void).collect();
        return swift_getGenericMetadata(0, ptrs.as_ptr(), desc).value;
    }
    let key = (base as usize, args.to_vec());
    if let Some(&m) = known_generic_cache().lock().unwrap().get(&key) {
        return m as *const c_void;
    }
    let vwt = metadata_vwt(base);
    let mut words = vec![0usize; 3 + args.len().max(4)];
    words[0] = vwt as usize;
    words[1] = metadata_kind(base);
    words[2] = desc as usize;
    words[3..3 + args.len()].copy_from_slice(args);
    let meta = unsafe { Box::leak(words.into_boxed_slice()).as_ptr().add(1) } as usize;
    *known_generic_cache().lock().unwrap().entry(key).or_insert(meta) as *const c_void
}

/// The unqualified name of a nominal type node (`Text` for `7SwiftUI4TextV`).
pub fn simple_name(node: &TypeNode) -> Option<String> {
    match node {
        TypeNode::Nominal { name, .. } => match name.as_ref() {
            TypeNode::Ident(n) | TypeNode::PrivateName(n, _) => Some(n.clone()),
            _ => None,
        },
        TypeNode::Known(k, _) => Some((*k).to_owned()),
        _ => None,
    }
}

/// Registry key of a nominal type spelled by name (`7SwiftUI4TextV`, `So6CGRectV`, `Si`).
fn canonical_name(node: &TypeNode) -> Option<String> {
    match node {
        TypeNode::Known(k, _) => Some((*k).to_owned()),
        TypeNode::Module(m) if m == "Swift" => Some("s".into()),
        TypeNode::Module(m) if m == "__C" => Some("So".into()),
        TypeNode::Module(m) => Some(format!("{}{}", m.len(), m)),
        TypeNode::Extension { base, module } => Some(format!("{}{}{module}E", canonical_name(base)?, module.len())),
        TypeNode::Nominal { kind, ctx, name } => {
            let TypeNode::Ident(n) = name.as_ref() else { return None };
            let ctx = canonical_name(ctx)?;
            let mut s = format!("{ctx}{}{n}{}", n.len(), *kind as char);
            if ctx == "s" {
                if let Some(std) = swift_module_standard_key(n) {
                    s = std.to_owned();
                }
            }
            Some(s)
        }
        _ => None,
    }
}

fn swift_module_standard_key(name: &str) -> Option<&'static str> {
    Some(match name {
        "Array" => "Sa",
        "Bool" => "Sb",
        "Dictionary" => "SD",
        "Double" => "Sd",
        "Float" => "Sf",
        "Set" => "Sh",
        "Int" => "Si",
        "Character" => "SJ",
        "String" => "SS",
        "Substring" => "Ss",
        "UInt" => "Su",
        "Optional" => "Sq",
        "UnsafeRawPointer" => "SV",
        "UnsafeMutableRawPointer" => "Sv",
        "UnsafePointer" => "SP",
        "UnsafeMutablePointer" => "Sp",
        "Range" => "Sn",
        "ClosedRange" => "SN",
        "ObjectIdentifier" => "SO",
        _ => return None,
    })
}

/// The `(TL base, associated type requirement)` pair for the associated type `name` of
/// protocol `proto`, if it declares one.
fn assoc_requirement(proto: usize, name: &str) -> Option<(usize, usize)> {
    let info = crate::metadata::protocol_requirements_info(proto)?;
    let idx = info.assoc_names.iter().position(|n| n == name)?;
    let req = *info.assoc_type_requirements.get(idx)?;
    Some((info.requirements - 8, req))
}

pub struct Resolver<'e> {
    pub env: &'e GenericEnv,
    depth: usize,
}

impl<'e> Resolver<'e> {
    pub fn new(env: &'e GenericEnv) -> Self {
        Resolver { env, depth: 0 }
    }

    pub fn metadata(&mut self, node: &TypeNode) -> Option<usize> {
        self.depth += 1;
        if self.depth > 64 {
            return None;
        }
        let r = self.metadata_inner(node).filter(|&m| valid(m));
        self.depth -= 1;
        if r.is_none() && trace() {
            let d = describe(node);
            if d.len() < 300 {
                eprintln!("[types]   unresolved part: {d}");
            }
        }
        r
    }

    fn metadata_inner(&mut self, node: &TypeNode) -> Option<usize> {
        match node {
            TypeNode::Known(k, _) => lookup_known_mangled_type(k).map(|m| m as usize),
            TypeNode::Nominal { kind, name, .. } => {
                let key = canonical_name(node)?;
                if let Some(m) = lookup_known_mangled_type(&key) {
                    return Some(m as usize);
                }
                if *kind == b'C' && key.starts_with("So") {
                    let TypeNode::Ident(n) = name.as_ref() else { return None };
                    let c = std::ffi::CString::new(n.as_str()).ok()?;
                    let cls = obuntu_abi_objc::runtime::objc_getClass(c.as_ptr());
                    if cls.is_null() {
                        return None;
                    }
                    return Some(crate::metadata::swift_getObjCClassMetadata(cls as *const c_void) as usize);
                }
                None
            }
            TypeNode::Symbolic(desc) => self.descriptor_metadata(*desc, &[]),
            // Accessor functions receive the context's generic argument buffer.
            TypeNode::Accessor(f) => {
                let r = crate::swiftcc::swift_call(&crate::swiftcc::SwiftCall {
                    func: *f as u64,
                    ints: [self.env.args.as_ptr() as u64, 0, 0, 0, 0, 0],
                    ..Default::default()
                });
                Some(r.ints[0] as usize)
            }
            TypeNode::Bound { base, args } => {
                let mut metas = Vec::with_capacity(args.len());
                for a in args {
                    metas.push(self.metadata(a)?);
                }
                match base.as_ref() {
                    TypeNode::Symbolic(desc) => self.descriptor_metadata(*desc, &metas),
                    TypeNode::Known(k, _) if crate::metadata::host_generic_by_name(k).is_some() => {
                        self.descriptor_metadata(crate::metadata::host_generic_by_name(k)?, &metas)
                    }
                    other @ TypeNode::Nominal { .. }
                        if canonical_name(other).and_then(|k| crate::metadata::host_generic_by_name(&k)).is_some() =>
                    {
                        let desc = canonical_name(other).and_then(|k| crate::metadata::host_generic_by_name(&k))?;
                        self.descriptor_metadata(desc, &metas)
                    }
                    other => {
                        let base_meta = self.metadata(other)?;
                        if crate::metadata::is_host_generic_type(swift_getTypeContextDescriptor(base_meta as *const c_void)) {
                            // A runtime-defined generic type named through a metadata
                            // (not a descriptor): instantiate it properly.
                            let desc = swift_getTypeContextDescriptor(base_meta as *const c_void) as usize;
                            return self.descriptor_metadata(desc, &metas);
                        }
                        let m = bind_known_generic(base_meta as *const c_void, &metas) as usize;
                        valid(m).then_some(m)
                    }
                }
            }
            TypeNode::Param { depth, index } => self.env.param(*depth, *index),
            TypeNode::Member { base, name, proto } => self.member(base, name, proto.as_deref()),
            TypeNode::Tuple(elems) => {
                if elems.is_empty() {
                    return lookup_known_mangled_type("yt").map(|m| m as usize);
                }
                let mut metas = Vec::with_capacity(elems.len());
                for (_, t) in elems {
                    metas.push(self.metadata(t)? as *const c_void);
                }
                let labels = tuple_labels(elems);
                let r = swift_getTupleTypeMetadata(
                    0,
                    metas.len(),
                    metas.as_ptr(),
                    labels.as_ref().map(|l| l.as_ptr()).unwrap_or(std::ptr::null()) as *const _,
                    std::ptr::null(),
                );
                Some(r.value as usize)
            }
            TypeNode::Function(f) => {
                let mut params = Vec::with_capacity(f.params.len());
                for p in &f.params {
                    params.push(self.metadata(p)? as *const c_void);
                }
                let result = self.metadata(&f.result)? as *const c_void;
                let mut flags = params.len() & 0xffff;
                flags |= (f.convention as usize) << 16;
                if f.throws {
                    flags |= 0x0100_0000;
                }
                if f.escaping {
                    flags |= 0x0400_0000;
                }
                if f.is_async {
                    flags |= 0x2000_0000;
                }
                if f.sendable {
                    flags |= 0x4000_0000;
                }
                Some(swift_getFunctionTypeMetadata(flags, params.as_ptr(), std::ptr::null(), result) as usize)
            }
            TypeNode::Metatype(t) => {
                let m = self.metadata(t)?;
                Some(swift_getMetatypeMetadata(m as *const c_void) as usize)
            }
            TypeNode::ExistentialMetatype(t) => {
                let m = self.metadata(t)?;
                Some(swift_getExistentialMetatypeMetadata(m as *const c_void) as usize)
            }
            TypeNode::Existential { protos, superclass, any_object } => {
                let mut ps = Vec::with_capacity(protos.len());
                let mut class_bound = *any_object;
                for p in protos {
                    let d = self.protocol(p)?;
                    if d & OBJC_PROTOCOL_BIT != 0 || crate::metadata::protocol_is_class_bound(d) {
                        class_bound = true;
                    }
                    ps.push(d as *const c_void);
                }
                let sup = match superclass {
                    Some(s) => {
                        class_bound = true;
                        self.metadata(s)? as *const c_void
                    }
                    None => std::ptr::null(),
                };
                let constraint = if class_bound { 0 } else { 1 };
                Some(swift_getExistentialTypeMetadata(constraint, sup, ps.len(), ps.as_ptr()) as usize)
            }
            TypeNode::Opaque { decl, index, args } => {
                let TypeNode::Symbolic(desc) = decl.as_ref() else { return None };
                let mut metas = Vec::with_capacity(args.len());
                for a in args {
                    metas.push(self.metadata(a)?);
                }
                let key = gather_key_args(*desc, &metas)?;
                crate::metadata::opaque_type_metadata(*desc, &key, *index as usize)
            }
            TypeNode::Builtin(b) => {
                let key = match *b {
                    "Bi1_" => "Sb",
                    "Bi8_" => "s5UInt8V",
                    "Bi16_" => "s6UInt16V",
                    "Bi32_" => "s5Int32V",
                    "Bi64_" | "Bw" => "Si",
                    "Bf32_" => "Sf",
                    "Bf64_" => "Sd",
                    "Bp" => "SV",
                    _ => return lookup_known_mangled_type(b).map(|m| m as usize),
                };
                lookup_known_mangled_type(key).map(|m| m as usize)
            }
            TypeNode::Wrapped(t) => self.metadata(t),
            _ => None,
        }
    }

    /// Metadata of the type described by `desc` with generic arguments `type_args`.
    fn descriptor_metadata(&mut self, desc: usize, type_args: &[usize]) -> Option<usize> {
        let kind = context_kind(desc)?;
        if !matches!(kind, KIND_CLASS_CTX | KIND_STRUCT_CTX | KIND_ENUM_CTX) {
            return None;
        }
        let generic = unsafe { *(desc as *const u32) } & 0x80 != 0 || is_host_generic_type(desc as *const c_void);
        if !generic {
            let base = crate::metadata::resolve_descriptor_metadata(desc as *const c_void).map(|m| m as usize);
            if type_args.is_empty() {
                return base;
            }
            // Runtime-defined generic types whose descriptors carry no generic signature
            // (collection storage classes, framework templates) get their arguments
            // stamped onto a copy of the template metadata.
            if kind == KIND_CLASS_CTX {
                let key = (desc, type_args.to_vec());
                if let Some(&m) = known_generic_cache().lock().unwrap().get(&key) {
                    return Some(m);
                }
                let mut ptrs: Vec<*const c_void> = type_args.iter().map(|&a| a as *const c_void).collect();
                while ptrs.len() < 2 {
                    ptrs.push(std::ptr::null());
                }
                let m = crate::metadata::swift_allocateGenericClassMetadata(
                    desc as *const c_void,
                    ptrs.as_ptr(),
                    std::ptr::null(),
                ) as usize;
                return Some(*known_generic_cache().lock().unwrap().entry(key).or_insert(m));
            }
            let m = bind_known_generic(base? as *const c_void, type_args) as usize;
            return valid(m).then_some(m);
        }
        let key = gather_key_args(desc, type_args)?;
        let ptrs: Vec<*const c_void> = key.iter().map(|&a| a as *const c_void).collect();
        let m = swift_getGenericMetadata(0, ptrs.as_ptr(), desc as *const c_void).value as usize;
        valid(m).then_some(m)
    }

    /// A protocol descriptor from a protocol node.
    pub fn protocol(&mut self, node: &TypeNode) -> Option<usize> {
        match node {
            TypeNode::Symbolic(d) => is_protocol_descriptor(*d).then_some(*d),
            TypeNode::ObjCProtocol(p) => valid(*p).then_some(*p | OBJC_PROTOCOL_BIT),
            TypeNode::Known(k, b'P') => crate::metadata::lookup_known_protocol(k),
            TypeNode::Nominal { kind: b'P', .. } => {
                let key = canonical_name(node)?;
                if let Some(p) = crate::metadata::lookup_known_protocol(&key) {
                    return Some(p);
                }
                if let TypeNode::Nominal { ctx, name, .. } = node {
                    if let (TypeNode::Module(m), TypeNode::Ident(n)) = (ctx.as_ref(), name.as_ref()) {
                        let lookup_objc = |s: &str| {
                            let c = std::ffi::CString::new(s).ok()?;
                            let p = obuntu_abi_objc::protocol::objc_getProtocol(c.as_ptr()) as usize;
                            valid(p).then_some(p | OBJC_PROTOCOL_BIT)
                        };
                        if m == "__C" {
                            return lookup_objc(n);
                        }
                        // Swift `@objc protocol Foo` in module `Mod` is registered in the ObjC
                        // runtime as `_TtP{len(Mod)}{Mod}{len(Foo)}{Foo}_` (or `Foo` if `@objc(Foo)`).
                        let ttp = format!("_TtP{}{}{}{}_", m.len(), m, n.len(), n);
                        if let Some(p) = lookup_objc(&ttp).or_else(|| lookup_objc(n)) {
                            return Some(p);
                        }
                    }
                }
                None
            }
            _ => None,
        }
    }

    fn member(&mut self, base: &TypeNode, name: &str, proto: Option<&TypeNode>) -> Option<usize> {
        let base_meta = self.metadata(base)?;
        let candidates: Vec<usize> = match proto {
            Some(p) => vec![self.protocol(p)?],
            None => self.env.protocols_of(base),
        };
        for p in candidates {
            let Some((tl, req)) = assoc_requirement(p, name) else { continue };
            let wt = match self.env.witness_for(base, p) {
                Some(w) => w,
                None => {
                    let w = swift_conformsToProtocol(base_meta as *const c_void, p as *const c_void) as usize;
                    if !valid(w) {
                        continue;
                    }
                    w
                }
            };
            let r = crate::metadata::swift_getAssociatedTypeWitness(
                0,
                wt as *const c_void,
                base_meta as *const c_void,
                tl as *const c_void,
                req as *const c_void,
            );
            let m = r.value as usize;
            if valid(m) {
                return Some(m);
            }
        }
        None
    }
}

/// Space-separated tuple labels in the form `swift_getTupleTypeMetadata` expects, or none.
fn tuple_labels(elems: &[(Option<String>, TypeNode)]) -> Option<std::ffi::CString> {
    if elems.iter().all(|(l, _)| l.is_none()) {
        return None;
    }
    let mut s = String::new();
    for (l, _) in elems {
        if let Some(l) = l {
            s.push_str(l);
        }
        s.push(' ');
    }
    let c = std::ffi::CString::new(s).ok()?;
    // Labels must outlive the uniqued metadata.
    Some(intern_labels(c))
}

fn intern_labels(c: std::ffi::CString) -> std::ffi::CString {
    static LABELS: OnceLock<Mutex<Vec<std::ffi::CString>>> = OnceLock::new();
    let mut v = LABELS.get_or_init(|| Mutex::new(Vec::new())).lock().unwrap();
    if let Some(existing) = v.iter().find(|e| **e == c) {
        return existing.clone();
    }
    v.push(c.clone());
    c
}

/// The key-argument buffer for instantiating `desc` with `type_args`: the generic
/// parameters followed by a witness table for every conformance requirement.
pub fn gather_key_args(desc: usize, type_args: &[usize]) -> Option<Vec<usize>> {
    if let Some(key) = crate::metadata::host_generic_key_args(desc as *const c_void, type_args) {
        return Some(key);
    }
    let Some(shape) = generic_shape(desc) else {
        return Some(type_args.to_vec());
    };
    let is_opaque = context_kind(desc) == Some(KIND_OPAQUE_CTX);
    let num_params = shape.param_key_slots.len();
    let mut key = vec![0usize; shape.num_key_args.max(num_params)];
    let mut ti = type_args.iter();
    for slot in shape.param_key_slots.iter() {
        let Some(&a) = ti.next() else {
            // Swift 5.9+ opaque type descriptors carry an extra trailing generic parameter
            // representing the opaque archetype itself (beyond the caller-supplied parent args).
            if is_opaque {
                break;
            }
            return None;
        };
        if let Some(k) = slot {
            if *k < key.len() {
                key[*k] = a;
            }
        }
    }
    // Resolve requirement subjects against the parameters bound so far.
    let env = GenericEnv { shape: shape.clone(), args: key.clone() };
    for r in &shape.reqs {
        let Some(k) = r.key_index else { continue };
        if r.proto == 0 {
            continue;
        }
        let Some(subject) = Resolver::new(&env).metadata(&r.param).filter(|&s| valid(s)) else {
            if is_opaque {
                continue;
            }
            return None;
        };
        let wt = swift_conformsToProtocol(subject as *const c_void, r.proto as *const c_void) as usize;
        if !valid(wt) {
            let needs = crate::metadata::protocol_name(r.proto);
            let of = descriptor_name(desc).unwrap_or_default();
            crate::metadata::report_type_error("type does not conform", &format!("{of} needs {} to be {needs}", metadata_name(subject)));
            return None;
        }
        if k < key.len() {
            key[k] = wt;
        }
    }
    Some(key)
}

/// Resolves a mangled type name written in context `desc` with key arguments `args`.
pub fn resolve_type_name(name: *const u8, len: usize, desc: usize, args: *const *const c_void) -> Option<usize> {
    if !valid(name as usize) || len == 0 {
        return None;
    }
    let text = unsafe { std::slice::from_raw_parts(name, len) };
    let Some(node) = parse_type_name(text, name as usize) else {
        if trace() {
            eprintln!("[types] cannot parse {:?}", String::from_utf8_lossy(text));
        }
        return None;
    };
    let env = if valid(desc) { GenericEnv::new(desc, args) } else { GenericEnv::flat(args, 8) };
    let r = Resolver::new(&env).metadata(&node);
    if r.is_none() && trace() {
        eprintln!("[types] cannot resolve {}", describe(&node));
    }
    if let Some(m) = r {
        if trace_resolved() {
            eprintln!("[types] {} -> {m:#x} (size {})", describe(&node), crate::metadata::metadata_size(m as *const c_void));
        }
    }
    r
}

/// A mangled name for messages: what it parses to, or its characters with the raw bytes of
/// symbolic references escaped.
pub fn printable(text: &[u8], base: usize) -> String {
    let mut s = String::new();
    for &c in text {
        match c {
            0x20..=0x7e => s.push(c as char),
            _ => s.push_str(&format!("\\x{c:02x}")),
        }
    }
    match parse_type_name(text, base) {
        Some(node) => format!("{} ({s})", describe(&node)),
        None => {
            // Most often what it refers to is an import nobody provides.
            let mut missing = String::new();
            let mut i = 0;
            while i + 5 <= text.len() {
                if (1..=0x17).contains(&text[i]) {
                    if text[i] == 2 {
                        missing += &crate::metadata::missing_import(base + i + 1);
                    }
                    i += 5;
                } else {
                    i += 1;
                }
            }
            format!("{s} (not understood){missing}")
        }
    }
}

/// `OBUNTU_MAC_TRACE_TYPES=all` also lists every resolved name.
fn trace_resolved() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("OBUNTU_MAC_TRACE_TYPES").is_ok_and(|v| v == "all"))
}

fn trace() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("OBUNTU_MAC_TRACE_TYPES").is_some())
}

/// Resolves the NUL-terminated mangled name at `name` in `env`; a failure is reported.
pub fn resolve_in(name: usize, env: &GenericEnv) -> usize {
    let len = mangled_name_len(name as *const u8);
    let text = unsafe { std::slice::from_raw_parts(name as *const u8, len) };
    match parse_type_name(text, name).and_then(|n| Resolver::new(env).metadata(&n)) {
        Some(m) => m,
        None => {
            crate::metadata::report_type_error("cannot resolve type", &printable(text, name));
            0
        }
    }
}

/// The name of a type, with its generic arguments, for messages.
pub fn metadata_name(md: usize) -> String {
    if !valid(md) {
        return format!("invalid type {md:#x}");
    }
    let meta = md as *const c_void;
    let desc = swift_getTypeContextDescriptor(meta) as usize;
    let Some(name) = descriptor_name(desc) else {
        return format!("type of kind {:#x} at {md:#x}", metadata_kind(meta));
    };
    let args = crate::metadata::host_generic_key_count(desc as *const c_void)
        .map(|n| n - requirement_count(desc))
        .or_else(|| generic_shape(desc).map(|s| s.param_key_slots.len()))
        .unwrap_or(0);
    if args == 0 {
        return name;
    }
    let at = crate::metadata::generic_args_ptr_for_metadata(meta);
    let list: Vec<String> = (0..args).map(|i| metadata_name(unsafe { *at.add(i) } as usize)).collect();
    format!("{name}<{}>", list.join(", "))
}

/// Human-readable form of a parsed type, naming descriptors by their `name` field.
pub fn describe(node: &TypeNode) -> String {
    match node {
        TypeNode::Symbolic(d) => format!("<{}>", descriptor_name(*d).unwrap_or_else(|| format!("{d:#x}"))),
        TypeNode::Known(k, _) => (*k).to_owned(),
        TypeNode::Nominal { .. } => canonical_name(node).unwrap_or_default(),
        TypeNode::Bound { base, args } => {
            format!("{}<{}>", describe(base), args.iter().map(describe).collect::<Vec<_>>().join(", "))
        }
        TypeNode::Param { depth, index } => format!("τ_{depth}_{index}"),
        TypeNode::Member { base, name, .. } => format!("{}.{name}", describe(base)),
        TypeNode::Tuple(e) => format!("({})", e.iter().map(|(_, t)| describe(t)).collect::<Vec<_>>().join(", ")),
        TypeNode::Opaque { decl, index, args } => format!(
            "opaque[{index}] of {}<{}>",
            describe(decl),
            args.iter().map(describe).collect::<Vec<_>>().join(", ")
        ),
        other => format!("{other:?}"),
    }
}

/// The name of a context descriptor (`name` is a relative pointer at `+8` for named contexts).
pub fn descriptor_name(desc: usize) -> Option<String> {
    let kind = context_kind(desc)?;
    if !matches!(kind, KIND_PROTOCOL_CTX | KIND_HOST_PROTOCOL_CTX | KIND_CLASS_CTX | KIND_STRUCT_CTX | KIND_ENUM_CTX) {
        return Some(format!("ctx{kind}@{desc:#x}"));
    }
    let p = rel_direct(desc + 8);
    if !valid(p) {
        return crate::metadata::host_descriptor_name(desc);
    }
    Some(unsafe { std::ffi::CStr::from_ptr(p as *const std::ffi::c_char) }.to_string_lossy().into_owned())
}

/// A type's name with the module and types it is declared in: `Module.Outer.Name`.
pub fn qualified_name(md: usize) -> String {
    const MODULE: u32 = 0;
    let own = metadata_name(md);
    let mut desc = if valid(md) { swift_getTypeContextDescriptor(md as *const c_void) as usize } else { 0 };
    let mut outer = Vec::new();
    for _ in 0..16 {
        let Some(kind) = context_kind(desc) else { break };
        if kind == MODULE {
            break;
        }
        let rel = unsafe { std::ptr::read_unaligned((desc + 4) as *const i32) };
        if rel == 0 {
            break;
        }
        let at = (desc + 4).wrapping_add_signed((rel & !1) as isize);
        desc = if rel & 1 != 0 && valid(at) { unsafe { *(at as *const usize) } } else { at };
        // Private and local declarations have nameless contexts between.
        if matches!(context_kind(desc), Some(MODULE | KIND_CLASS_CTX | KIND_STRUCT_CTX | KIND_ENUM_CTX)) {
            let name = rel_direct(desc + 8);
            if valid(name) {
                outer.push(unsafe { std::ffi::CStr::from_ptr(name as *const std::ffi::c_char) }.to_string_lossy().into_owned());
            }
        }
    }
    outer.reverse();
    outer.push(own);
    outer.join(".")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(s: &[u8]) -> Option<TypeNode> {
        parse_type_name(s, s.as_ptr() as usize)
    }

    #[test]
    fn parses_conformance_symbols() {
        let (ty, p) = parse_conformance_symbol(b"_$s7SwiftUI10ScrollViewVyxGAA0D0AA").unwrap();
        assert!(matches!(ty, TypeNode::Bound { .. }));
        assert_eq!(p, "View");
        let (ty, p) = parse_conformance_symbol(b"_$s7SwiftUI4TextVAA4ViewAA").unwrap();
        assert_eq!(canonical_name(&ty).as_deref(), Some("7SwiftUI4TextV"));
        assert_eq!(p, "View");
        let (_, p) = parse_conformance_symbol(b"_$s7SwiftUI15ModifiedContentVyxq_GAA4ViewA2aERzAA0E8ModifierR_rl").unwrap();
        assert_eq!(p, "View");
        let (_, p) = parse_conformance_symbol(b"_$s7SwiftUI14_PaddingLayoutVAA12ViewModifierAA").unwrap();
        assert_eq!(p, "ViewModifier");
    }

    #[test]
    fn parses_standard_and_nominal_types() {
        assert_eq!(parse(b"Si"), Some(TypeNode::Known("Si", b'V')));
        let text = parse(b"7SwiftUI4TextV").unwrap();
        assert_eq!(canonical_name(&text).as_deref(), Some("7SwiftUI4TextV"));
        assert_eq!(canonical_name(&parse(b"s5Int32V").unwrap()).as_deref(), Some("s5Int32V"));
        assert_eq!(canonical_name(&parse(b"So6CGRectV").unwrap()).as_deref(), Some("So6CGRectV"));
    }

    #[test]
    fn parses_bound_generics_with_substitutions() {
        // ModifiedContent<Text, _PaddingLayout>, reusing the `SwiftUI` module substitution.
        let n = parse(b"7SwiftUI15ModifiedContentVyAA4TextVAA14_PaddingLayoutVG").unwrap();
        let TypeNode::Bound { base, args } = n else { panic!("not bound: {n:?}") };
        assert_eq!(canonical_name(&base).as_deref(), Some("7SwiftUI15ModifiedContentV"));
        assert_eq!(args.len(), 2);
        assert_eq!(canonical_name(&args[0]).as_deref(), Some("7SwiftUI4TextV"));
        assert_eq!(canonical_name(&args[1]).as_deref(), Some("7SwiftUI14_PaddingLayoutV"));
        // [String] and String?
        let a = parse(b"SaySSG").unwrap();
        assert!(matches!(a, TypeNode::Bound { ref base, ref args } if **base == TypeNode::Known("Sa", b'V') && args.len() == 1));
        let o = parse(b"SSSg").unwrap();
        assert!(matches!(o, TypeNode::Bound { ref base, .. } if **base == TypeNode::Known("Sq", b'O')));
    }

    #[test]
    fn parses_generic_params_and_members() {
        assert_eq!(parse(b"x"), Some(TypeNode::Param { depth: 0, index: 0 }));
        assert_eq!(parse(b"q_"), Some(TypeNode::Param { depth: 0, index: 1 }));
        assert_eq!(parse(b"q0_"), Some(TypeNode::Param { depth: 0, index: 2 }));
        assert_eq!(parse(b"qd__"), Some(TypeNode::Param { depth: 1, index: 0 }));
        let m = parse(b"4BodyQz").unwrap();
        assert_eq!(
            m,
            TypeNode::Member { base: Box::new(TypeNode::Param { depth: 0, index: 0 }), name: "Body".into(), proto: None }
        );
        let m = parse(b"4Body7SwiftUI4ViewPQz").unwrap();
        let TypeNode::Member { proto: Some(p), .. } = m else { panic!() };
        assert_eq!(canonical_name(&p).as_deref(), Some("7SwiftUI4ViewP"));
    }

    #[test]
    fn parses_tuples_functions_and_existentials() {
        let t = parse(b"Si1x_Si1yt").unwrap();
        assert_eq!(
            t,
            TypeNode::Tuple(vec![
                (Some("x".into()), TypeNode::Known("Si", b'V')),
                (Some("y".into()), TypeNode::Known("Si", b'V'))
            ])
        );
        let f = parse(b"SSSic").unwrap();
        let TypeNode::Function(f) = f else { panic!() };
        assert_eq!(f.params, vec![TypeNode::Known("Si", b'V')]);
        assert_eq!(f.result, TypeNode::Known("SS", b'V'));
        let f = parse(b"yycYbc").unwrap_or_else(|| parse(b"yyYbc").unwrap());
        assert!(matches!(f, TypeNode::Function(_)));
        let e = parse(b"7SwiftUI4View_p").unwrap();
        assert!(matches!(e, TypeNode::Existential { ref protos, .. } if protos.len() == 1));
        assert!(matches!(parse(b"yp").unwrap(), TypeNode::Existential { ref protos, .. } if protos.is_empty()));
    }

    #[test]
    fn word_substitutions_rebuild_identifiers() {
        // `NSViewRepresentable`'s associated type `NSViewType` is spelled with words taken
        // from earlier identifiers: `0A13Representable` = word 0 ("NSView") + "Representable".
        let text = b"10NSViewType7SwiftUI0A13Representable";
        let mut p = Parser { text, base: text.as_ptr() as usize, pos: 0, stack: Vec::new(), subs: Vec::new(), words: Vec::new() };
        let mut idents = Vec::new();
        while p.pos < text.len() {
            idents.push(p.identifier().unwrap());
        }
        assert_eq!(idents.last(), Some(&TypeNode::Ident("NSViewRepresentable".into())));
    }

    fn resolve(s: &[u8]) -> usize {
        resolve_type_name(s.as_ptr(), s.len(), 0, std::ptr::null()).unwrap_or(0)
    }
    fn known(k: &str) -> usize {
        lookup_known_mangled_type(k).unwrap() as usize
    }
    fn word(m: usize, i: usize) -> usize {
        unsafe { *(m as *const usize).add(i) }
    }

    #[test]
    fn repeated_and_back_referenced_substitutions() {
        assert_eq!(resolve(b"SDyS2SG"), resolve(b"SDySSSSG"));
        assert_eq!((word(resolve(b"SDyS2SG"), 2), word(resolve(b"SDyS2SG"), 3)), (known("SS"), known("SS")));
        // `[Int: [Int]]`, and a tuple whose second element is a back reference to the first
        assert_eq!(word(resolve(b"SDySiSaySiGG"), 3), resolve(b"SaySiG"));
        let t = resolve(b"SaySiG_AAt");
        assert_eq!((word(t, 1), word(t, 3), word(t, 5)), (2, resolve(b"SaySiG"), resolve(b"SaySiG")));
    }

    #[test]
    fn tuples_do_not_swallow_the_surrounding_argument_list() {
        let element = word(resolve(b"SaySS_yptG"), 2);
        assert_eq!((metadata_kind(element as *const c_void), word(element, 1)), (crate::metadata::KIND_TUPLE, 2));
        assert_eq!((word(element, 3), word(element, 5)), (known("SS"), known("yp")));
        let labelled = resolve(b"Si1a_Sb1bt");
        assert_eq!(unsafe { std::ffi::CStr::from_ptr(word(labelled, 2) as *const _) }, c"a b ");
        assert_ne!(labelled, resolve(b"Si_Sbt"));
        assert_eq!(resolve(b"yt"), known("yt"));
    }

    #[test]
    fn existential_types_list_their_protocols() {
        let protocols = |m: usize| crate::metadata::lookup_existential_info(m as *const c_void).unwrap().protocols;
        let p = |k| crate::metadata::lookup_known_protocol(k).unwrap();
        assert_eq!(protocols(resolve(b"SH_SLp")), [p("SH"), p("SL")]);
        assert_eq!(protocols(resolve(b"s5Error_p")), [p("s5ErrorP")]);
        assert_eq!(word(resolve(b"SDySSs5Error_pG"), 3), resolve(b"s5Error_p"));
        assert_eq!(crate::metadata::metadata_size(resolve(b"yXl") as *const c_void), 8);
    }

    #[test]
    fn function_metadata_has_flags_result_and_parameters() {
        let f = resolve(b"SSSic");
        assert_eq!((word(f, 1) & 0xffff, word(f, 2), word(f, 3)), (1, known("SS"), known("Si")));
        let throwing = resolve(b"ytSi_SbtKc");
        assert_eq!((word(throwing, 1) & 0xffff, word(throwing, 2)), (2, known("yt")));
        assert_ne!(word(throwing, 1) & 0x0100_0000, 0, "throws");
        assert_ne!(word(resolve(b"ytytYac"), 1) & 0x2000_0000, 0, "async");
        assert_eq!(word(resolve(b"ytytXE"), 1) & 0x0400_0000, 0, "not escaping");
        // A closure is a function and its context; a block is one object.
        let size = |s: &[u8]| crate::metadata::metadata_size(resolve(s) as *const c_void);
        assert_eq!((size(b"ytytc"), size(b"ytytXB")), (16, 8));
    }

    #[test]
    fn objc_protocol_reference_and_unknown_reference_kinds() {
        #[repr(C, align(8))]
        struct Image {
            slot: usize,
            pair: [i32; 2],
            name: [u8; 16],
        }
        let protocol = [0usize; 12];
        // `[any P]`: `Say \x0c<rel32> _p G`; the pair's first offset leads back to the slot
        let mut im = Image { slot: protocol.as_ptr() as usize, pair: [-8, 0], name: *b"Say\x0c\0\0\0\0_pG\0\0\0\0\0" };
        let at = &raw const im.name as usize;
        let rel = (&raw const im.pair as isize - (at as isize + 4)) as i32;
        im.name[4..8].copy_from_slice(&rel.to_le_bytes());
        assert_eq!(mangled_name_len(at as *const u8), 11);
        let array = resolve_type_name(at as *const u8, 11, 0, std::ptr::null()).unwrap();
        let element = word(array, 2) as *const c_void;
        let info = crate::metadata::lookup_existential_info(element).unwrap();
        assert_eq!(info.protocols, [protocol.as_ptr() as usize | 1]);
        assert_eq!(crate::metadata::metadata_size(element), 8, "no witness table for an Objective-C protocol");
        // Offset bytes that look like type codes must not be read as such.
        for kind in [0x03, 0x0a, 0x0b, 0x0d, 0x17] {
            im.name[3] = kind;
            im.name[4..8].copy_from_slice(b"SiSi");
            assert_eq!(resolve_type_name(at as *const u8, 11, 0, std::ptr::null()), None, "kind {kind:#x}");
        }
    }

    #[test]
    fn indirect_protocol_descriptor_from_mp_symbol_resolves_existential() {
        let desc = crate::metadata::named_descriptor_for_symbol("_$s10Foundation15ContiguousBytesMp").expect("Mp descriptor");
        assert!(is_protocol_descriptor(desc));
        #[repr(C, align(8))]
        struct Image {
            got_slot: usize,
            name: [u8; 16],
        }
        // `(any Foundation.ContiguousBytes)?`: `\x02<rel32>_pSg`
        let mut im = Image { got_slot: desc, name: *b"\x02\0\0\0\0_pSg\0\0\0\0\0\0\0" };
        let at = &raw const im.name as usize;
        let rel = (&raw const im.got_slot as isize - (at as isize + 1)) as i32;
        im.name[1..5].copy_from_slice(&rel.to_le_bytes());
        let opt = resolve_type_name(at as *const u8, 9, 0, std::ptr::null()).expect("Optional<any ContiguousBytes>");
        assert_ne!(opt, 0);
        let ex = resolve_type_name(at as *const u8, 7, 0, std::ptr::null()).expect("any ContiguousBytes");
        let info = crate::metadata::lookup_existential_info(ex as *const c_void).unwrap();
        assert_eq!(info.protocols, [desc]);
    }

    #[test]
    fn swift_objc_protocol_resolves_via_objc_runtime_ttp_name() {
        let proto = obuntu_abi_objc::protocol::objc_allocateProtocol(c"_TtP7DemoMod9DemoProto_".as_ptr());
        obuntu_abi_objc::protocol::objc_registerProtocol(proto);
        let ex = resolve(b"7DemoMod9DemoProto_p");
        let info = crate::metadata::lookup_existential_info(ex as *const c_void).unwrap();
        assert_eq!(info.protocols, [proto as usize | OBJC_PROTOCOL_BIT]);
        assert_eq!(crate::metadata::metadata_size(ex as *const c_void), 8);
    }

    #[test]
    fn opaque_type_with_trailing_self_archetype_param_resolves_with_parent_args() {
        // Simulates Swift 5.9+ opaque type descriptor (flags 0x200c4, np=2: parent param `x` +
        // trailing opaque-self param `qd__`) resolved when caller provides only the 1 parent arg.
        #[repr(C, align(8))]
        struct OpaqueImg {
            // Anonymous parent context: flags=0xc2, parent=0, np=1, nr=0, nkey=1, nextra=0, param=[0x80]
            p_flags: u32,
            p_parent: i32,
            p_np: u16,
            p_nr: u16,
            p_nkey: u16,
            p_nextra: u16,
            p_params: [u8; 4],
            // Opaque type descriptor: flags=0x100c4 (num_under=1, generic, unique, kind=4),
            // parent -> p_flags, np=2, nr=0, nkey=2, nextra=0, params=[0x80, 0x80], under[0] -> "xSg"
            o_flags: u32,
            o_parent: i32,
            o_np: u16,
            o_nr: u16,
            o_nkey: u16,
            o_nextra: u16,
            o_params: [u8; 4],
            o_under0: i32,
            under_name: [u8; 8],
        }
        let mut img = Box::new(OpaqueImg {
            p_flags: 0x0000_00c2,
            p_parent: 0,
            p_np: 1,
            p_nr: 0,
            p_nkey: 1,
            p_nextra: 0,
            p_params: [0x80, 0, 0, 0],
            o_flags: 0x0001_00c4,
            o_parent: 0,
            o_np: 2,
            o_nr: 0,
            o_nkey: 2,
            o_nextra: 0,
            o_params: [0x80, 0x80, 0, 0],
            o_under0: 0,
            under_name: *b"xSg\0\0\0\0\0",
        });
        let p = &mut *img as *mut OpaqueImg;
        unsafe {
            (*p).o_parent = ((&raw const (*p).p_flags as isize) - (&raw const (*p).o_parent as isize)) as i32;
            (*p).o_under0 = ((&raw const (*p).under_name[0] as isize) - (&raw const (*p).o_under0 as isize)) as i32;
            let o_desc = &raw const (*p).o_flags as usize;
            let int_ty = crate::rt::known_type("Si") as usize;
            let key = gather_key_args(o_desc, &[int_ty]).expect("gather_key_args with 1 parent arg");
            assert_eq!(key[0], int_ty);
            let res = crate::metadata::opaque_type_metadata(o_desc, &key, 0).expect("resolved Optional<Int>");
            assert_eq!(res, crate::metadata::make_optional_metadata(int_ty as *const c_void) as usize);
        }
        std::mem::forget(img);
    }
}
