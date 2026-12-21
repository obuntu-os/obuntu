//! Swift 5/6 mangled type name parser for `swift_getTypeByMangledNameInContext*`.
//!
//! Resolves standard substitutions (`Sb`, `Si`, `Su`, `Sf`, `Sd`, `SS`, `Sa`, `SD`, `Sh`, `Sq`,
//! `Sg`, `yp`, `yt`), stdlib and Foundation nominal types (`s5Int32V`, `10Foundation3URLV`, etc.),
//! Swift 5 symbolic references (`0x01` direct relative i32, `0x02` indirect relative i32),
//! generic specializations (`y...G` / `y..._...G`), and generic parameters (`x`, `q_`).

use crate::metadata::{
    alloc_type_metadata_args, default_pod_metadata, lookup_known_mangled_type, metadata_align,
    metadata_size, KIND_CLASS, KIND_ENUM, KIND_OPTIONAL, KIND_STRUCT,
};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{Mutex, OnceLock};

#[derive(Clone, Debug)]
enum Node {
    Module(String),
    Ident(String),
    Meta(*const c_void),
    ContextDesc(*const c_void),
    Nominal {
        kind: usize,
        desc: *const c_void,
    },
    ListStart,
    FirstElemMark,
}

fn is_valid_ptr(addr: usize) -> bool {
    addr >= 0x1000 && addr < 0x0000_8000_0000_0000 && (addr & 0x3) == 0
}

fn resolve_generic_param(generic_args: *const *const c_void, index: usize) -> *const c_void {
    if !generic_args.is_null() {
        let ptr = unsafe { *generic_args.add(index) };
        if is_valid_ptr(ptr as usize) {
            return ptr;
        }
    }
    default_pod_metadata()
}

fn read_rel_i32(base: *const u8, pos: usize) -> isize {
    let mut raw = [0u8; 4];
    for (i, slot) in raw.iter_mut().enumerate() {
        *slot = unsafe { *base.add(pos + i) };
    }
    i32::from_le_bytes(raw) as isize
}

fn resolve_symbolic_ref(base: *const u8, pos: usize, indirect: bool) -> *const c_void {
    let field_addr = unsafe { base.add(pos) } as usize;
    let off = read_rel_i32(base, pos);
    let target = field_addr.wrapping_add_signed(off);
    if !is_valid_ptr(target) {
        return std::ptr::null();
    }
    if indirect {
        let loaded = unsafe { *(target as *const usize) };
        if is_valid_ptr(loaded) {
            loaded as *const c_void
        } else {
            std::ptr::null()
        }
    } else {
        target as *const c_void
    }
}

fn lookup_qualified(module: &str, name: &str) -> Option<*const c_void> {
    let key = match (module, name) {
        ("Swift", "Bool") => "Sb",
        ("Swift", "Int") => "Si",
        ("Swift", "UInt") => "Su",
        ("Swift", "Float") => "Sf",
        ("Swift", "Double") => "Sd",
        ("Swift", "String") => "SS",
        ("Swift", "Array") => "Sa",
        ("Swift", "Dictionary") => "SD",
        ("Swift", "Set") => "Sh",
        ("Swift", "Optional") => "Sq",
        ("Swift", "Int8") => "s4Int8V",
        ("Swift", "UInt8") => "s5UInt8V",
        ("Swift", "Int16") => "s5Int16V",
        ("Swift", "UInt16") => "s6UInt16V",
        ("Swift", "Int32") => "s5Int32V",
        ("Swift", "UInt32") => "s6UInt32V",
        ("Swift", "Int64") => "s5Int64V",
        ("Swift", "UInt64") => "s6UInt64V",
        ("Foundation", "URL") => "10Foundation3URLV",
        ("Foundation", "Data") => "10Foundation4DataV",
        ("Foundation", "Date") => "10Foundation4DateV",
        ("Foundation", "UUID") => "10Foundation4UUIDV",
        ("Foundation", "DateComponents") => "10Foundation14DateComponentsV",
        ("Foundation", "Calendar") => "10Foundation8CalendarV",
        ("Foundation", "TimeZone") => "10Foundation8TimeZoneV",
        ("Foundation", "Locale") => "10Foundation6LocaleV",
        ("Foundation", "IndexPath") => "10Foundation9IndexPathV",
        ("Foundation", "Notification") => "10Foundation12NotificationV",
        ("Foundation", "JSONDecoder") => "10Foundation11JSONDecoderC",
        ("Foundation", "JSONEncoder") => "10Foundation11JSONEncoderC",
        ("Foundation", "PropertyListDecoder") => "10Foundation19PropertyListDecoderC",
        ("Foundation", "Decimal") => "So9NSDecimala",
        _ => return None,
    };
    lookup_known_mangled_type(key)
}

fn node_to_metadata(node: &Node, fallback: *const c_void) -> *const c_void {
    match *node {
        Node::Meta(m) if !m.is_null() => m,
        Node::ContextDesc(d) => {
            if let Some(real) = crate::metadata::resolve_descriptor_metadata(d) {
                return real;
            }
            if !d.is_null() && is_valid_ptr(d as usize) && ((unsafe { *(d as *const u32) } & 0x1f) == 16) {
                return crate::metadata::swift_allocateGenericClassMetadata(
                    d,
                    std::ptr::null(),
                    std::ptr::null(),
                ) as *const c_void;
            }
            alloc_type_metadata_args(KIND_STRUCT, 16, 8, d, [fallback as usize; 4])
        }
        Node::Nominal { kind, desc } => {
            if let Some(real) = crate::metadata::resolve_descriptor_metadata(desc) {
                return real;
            }
            if kind == KIND_CLASS
                || (!desc.is_null()
                    && is_valid_ptr(desc as usize)
                    && ((unsafe { *(desc as *const u32) } & 0x1f) == 16))
            {
                return crate::metadata::swift_allocateGenericClassMetadata(
                    desc,
                    std::ptr::null(),
                    std::ptr::null(),
                ) as *const c_void;
            }
            alloc_type_metadata_args(kind, 16, 8, desc, [fallback as usize; 4])
        }
        _ => fallback,
    }
}

fn instantiate_optional(inner: *const c_void, fallback: *const c_void) -> *const c_void {
    let elem = if inner.is_null() { fallback } else { inner };
    crate::metadata::make_optional_metadata(elem)
}

struct Parser {
    base: *const u8,
    bytes: Vec<u8>,
    pos: usize,
    generic_args: *const *const c_void,
    stack: Vec<Node>,
    subs: Vec<Node>,
    fallback: *const c_void,
}

impl Parser {
    fn new(
        base: *const u8,
        bytes: Vec<u8>,
        generic_args: *const *const c_void,
        fallback: *const c_void,
    ) -> Self {
        Self {
            base,
            bytes,
            pos: 0,
            generic_args,
            stack: Vec::new(),
            subs: Vec::new(),
            fallback,
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn next_byte(&mut self) -> Option<u8> {
        let b = self.peek()?;
        self.pos += 1;
        Some(b)
    }

    fn read_nat(&mut self) -> Option<usize> {
        let start = self.pos;
        let mut n = 0usize;
        while let Some(b) = self.peek() {
            if b.is_ascii_digit() {
                n = n.saturating_mul(10).saturating_add((b - b'0') as usize);
                self.pos += 1;
            } else {
                break;
            }
        }
        if self.pos > start { Some(n) } else { None }
    }

    fn parse(mut self) -> Option<*const c_void> {
        // Strip optional `_$s` / `$s` / `$S` prefix
        if self.bytes.get(self.pos..self.pos + 3) == Some(b"_$s") {
            self.pos += 3;
        } else if matches!(
            self.bytes.get(self.pos..self.pos + 2),
            Some(b"$s") | Some(b"$S")
        ) {
            self.pos += 2;
        }

        while self.pos < self.bytes.len() {
            let b = self.next_byte()?;
            match b {
                // Swift 5 symbolic references: 0x01 direct rel32, 0x02 indirect rel32
                0x01 | 0x02 => {
                    if self.pos + 4 <= self.bytes.len() {
                        let desc = resolve_symbolic_ref(self.base, self.pos, b == 0x02);
                        self.pos += 4;
                        let n = Node::ContextDesc(desc);
                        self.subs.push(n.clone());
                        self.stack.push(n);
                    } else {
                        break;
                    }
                }
                // Other 5-byte symbolic references (0x03..=0x17)
                0x03..=0x17 => {
                    if self.pos + 4 <= self.bytes.len() {
                        let target = resolve_symbolic_ref(self.base, self.pos, (b & 1) == 0);
                        self.pos += 4;
                        self.stack.push(Node::ContextDesc(target));
                    } else {
                        break;
                    }
                }
                // 9-byte absolute symbolic references (0x18..=0x1f)
                0x18..=0x1f => {
                    if self.pos + 8 <= self.bytes.len() {
                        self.pos += 8;
                        self.stack.push(Node::ContextDesc(std::ptr::null()));
                    } else {
                        break;
                    }
                }
                // Length-prefixed identifier (`10Foundation`, `3URL`, `11UserDefault`)
                b'1'..=b'9' => {
                    self.pos -= 1;
                    if let Some(len) = self.read_nat() {
                        if self.pos + len <= self.bytes.len() {
                            let s = String::from_utf8_lossy(&self.bytes[self.pos..self.pos + len])
                                .into_owned();
                            self.pos += len;
                            let n = Node::Ident(s);
                            self.subs.push(n.clone());
                            self.stack.push(n);
                        } else {
                            break;
                        }
                    }
                }
                // `s` = Swift module
                b's' => {
                    self.stack.push(Node::Module("Swift".to_owned()));
                }
                // `S<ch>` or `S<count><ch>` = Standard substitutions (e.g. `SS`, `S2S`, `S2i`, `SE_p`, `ScT`)
                b'S' => {
                    let count = if self.peek().is_some_and(|c| c.is_ascii_digit()) {
                        self.read_nat().unwrap_or(1).clamp(1, 32)
                    } else {
                        1
                    };
                    if let Some(ch) = self.next_byte() {
                        for _ in 0..count {
                            self.push_standard_sub(ch);
                        }
                    }
                }
                // Builtin types (`Bi1_`, `Bi8_`, `Bi32_`, `Bi64_`, `Bf32_`, `Bf64_`)
                b'B' => {
                    if let Some(ch) = self.next_byte() {
                        match ch {
                            b'i' => {
                                let bits = self.read_nat().unwrap_or(64);
                                if self.peek() == Some(b'_') {
                                    self.pos += 1;
                                }
                                let key = match bits {
                                    1 => "Sb",
                                    8 => "s5UInt8V",
                                    16 => "s6UInt16V",
                                    32 => "s5Int32V",
                                    _ => "Si",
                                };
                                self.push_known(key);
                            }
                            b'f' => {
                                let bits = self.read_nat().unwrap_or(64);
                                if self.peek() == Some(b'_') {
                                    self.pos += 1;
                                }
                                let key = if bits == 32 { "Sf" } else { "Sd" };
                                self.push_known(key);
                            }
                            _ => self.push_known("Si"),
                        }
                    }
                }
                // Back-reference substitutions (`AA`, `AaB`, `A2A`, `A0_`, ...)
                b'A' => {
                    for _ in 0..32 {
                        let Some(ch) = self.next_byte() else { break };
                        match ch {
                            b'a'..=b'z' => {
                                if let Some(node) = self.subs.get((ch - b'a') as usize).cloned() {
                                    self.stack.push(node);
                                }
                            }
                            b'A'..=b'Z' => {
                                if let Some(node) = self.subs.get((ch - b'A') as usize).cloned() {
                                    self.stack.push(node);
                                }
                                break;
                            }
                            b'0'..=b'9' => {
                                self.pos -= 1;
                                let n = self.read_nat().unwrap_or(0);
                                match self.peek() {
                                    Some(b'_') => {
                                        self.pos += 1;
                                        if let Some(node) = self.subs.get(n).cloned() {
                                            self.stack.push(node);
                                        }
                                        break;
                                    }
                                    Some(c @ b'a'..=b'z') => {
                                        self.pos += 1;
                                        if let Some(node) = self.subs.get((c - b'a') as usize).cloned() {
                                            for _ in 0..n.clamp(1, 32) {
                                                self.stack.push(node.clone());
                                            }
                                        }
                                    }
                                    Some(c @ b'A'..=b'Z') => {
                                        self.pos += 1;
                                        if let Some(node) = self.subs.get((c - b'A') as usize).cloned() {
                                            for _ in 0..n.clamp(1, 32) {
                                                self.stack.push(node.clone());
                                            }
                                        }
                                        break;
                                    }
                                    _ => break,
                                }
                            }
                            _ => break,
                        }
                    }
                }
                // Nominal type suffixes: V (struct), C (class), O (enum), P (protocol)
                b'V' | b'C' | b'O' | b'P' => {
                    let name = match self.stack.pop() {
                        Some(Node::Ident(s)) => s,
                        _ => String::new(),
                    };
                    let parent_mod = match self.stack.pop() {
                        Some(Node::Module(m)) | Some(Node::Ident(m)) => m,
                        Some(other) => {
                            // Nested type under a parent context/nominal
                            self.stack.push(other);
                            String::new()
                        }
                        None => String::new(),
                    };
                    let kind = match b {
                        b'C' => KIND_CLASS,
                        b'O' => KIND_ENUM,
                        _ => KIND_STRUCT,
                    };
                    let node = if let Some(m) = lookup_qualified(&parent_mod, &name) {
                        Node::Meta(m)
                    } else {
                        Node::Nominal {
                            kind,
                            desc: std::ptr::null(),
                        }
                    };
                    self.subs.push(node.clone());
                    self.stack.push(node);
                }
                // `y`: empty list / `yp` (Any) / `yt` (Void) / `yXl` (AnyObject) / generic arg list start
                b'y' => match self.peek() {
                    Some(b'p') => {
                        self.pos += 1;
                        self.push_known("yp");
                    }
                    Some(b't') => {
                        self.pos += 1;
                        self.push_known("yt");
                    }
                    Some(b'X') if self.bytes.get(self.pos + 1) == Some(&b'l') => {
                        self.pos += 2;
                        let any_obj = crate::metadata::swift_getExistentialTypeMetadata(
                            0,
                            std::ptr::null(),
                            0,
                            std::ptr::null(),
                        );
                        self.stack.push(Node::Meta(any_obj));
                    }
                    _ => self.stack.push(Node::ListStart),
                },
                // Generic argument list close (`G`): bind arguments to base nominal/descriptor
                b'G' => {
                    let mut raw_args = Vec::new();
                    while let Some(top) = self.stack.pop() {
                        match top {
                            Node::ListStart => break,
                            Node::FirstElemMark => continue,
                            other => raw_args.push(node_to_metadata(&other, self.fallback)),
                        }
                    }
                    raw_args.reverse();

                    let base_node = self.stack.pop();
                    let (kind, desc, size, align) = match base_node {
                        Some(Node::ContextDesc(d)) => (KIND_STRUCT, d, 16, 8),
                        Some(Node::Nominal { kind, desc }) => (kind, desc, 16, 8),
                        Some(Node::Meta(m)) => {
                            let k = crate::metadata::metadata_kind(m);
                            let d = crate::metadata::swift_getTypeContextDescriptor(m);
                            let sz = if k == KIND_OPTIONAL {
                                raw_args
                                    .first()
                                    .map(|&a| metadata_size(a) + 1)
                                    .unwrap_or(16)
                            } else {
                                metadata_size(m)
                            };
                            let al = metadata_align(m).max(1);
                            (k, d, sz, al)
                        }
                        _ => (KIND_STRUCT, std::ptr::null(), 16, 8),
                    };

                    let desc_flags = if !desc.is_null() && is_valid_ptr(desc as usize) {
                        unsafe { *(desc as *const u32) }
                    } else {
                        0
                    };
                    let bound = if kind == KIND_OPTIONAL {
                        let inner = raw_args.first().copied().unwrap_or(self.fallback);
                        instantiate_optional(inner, self.fallback)
                    } else if (desc_flags != 0 && (desc_flags & 0x80) != 0)
                        || crate::metadata::is_host_generic_type(desc)
                    {
                        let mut ptrs: Vec<*const c_void> = raw_args
                            .iter()
                            .map(|&a| if a.is_null() { self.fallback } else { a })
                            .collect();
                        if ptrs.is_empty() {
                            ptrs.push(self.fallback);
                        }
                        let raw: Vec<usize> = ptrs.iter().map(|&p| p as usize).collect();
                        if let Some(key) = crate::metadata::host_generic_key_args(desc, &raw) {
                            ptrs = key.iter().map(|&a| a as *const c_void).collect();
                        }
                        crate::metadata::swift_getGenericMetadata(0, ptrs.as_ptr(), desc).value
                    } else if kind == KIND_CLASS || (desc_flags & 0x1f) == 16 {
                        let mut ptrs: Vec<*const c_void> = raw_args
                            .iter()
                            .map(|&a| if a.is_null() { self.fallback } else { a })
                            .collect();
                        if ptrs.is_empty() {
                            ptrs.push(self.fallback);
                        }
                        while ptrs.len() < 2 {
                            ptrs.push(std::ptr::null());
                        }
                        crate::metadata::swift_allocateGenericClassMetadata(
                            desc,
                            ptrs.as_ptr(),
                            std::ptr::null(),
                        ) as *const c_void
                    } else {
                        let mut arg_slots = [self.fallback as usize; 4];
                        for (slot, &arg_meta) in arg_slots.iter_mut().zip(raw_args.iter()) {
                            if !arg_meta.is_null() {
                                *slot = arg_meta as usize;
                            }
                        }
                        alloc_type_metadata_args(kind, size, align, desc, arg_slots)
                    };
                    let node = Node::Meta(bound);
                    self.subs.push(node.clone());
                    self.stack.push(node);
                }
                // Generic type parameter references (`x`, `q_`, `q<n>_`, `qd...`)
                b'x' => {
                    let m = resolve_generic_param(self.generic_args, 0);
                    self.stack.push(Node::Meta(m));
                }
                b'q' => {
                    let idx = match self.peek() {
                        Some(b'_') => {
                            self.pos += 1;
                            1
                        }
                        Some(b'd') => {
                            self.pos += 1;
                            let _ = self.read_nat();
                            while self.peek() == Some(b'_') {
                                self.pos += 1;
                            }
                            0
                        }
                        Some(b'0'..=b'9') => {
                            let n = self.read_nat().unwrap_or(0);
                            if self.peek() == Some(b'_') {
                                self.pos += 1;
                            }
                            n + 1
                        }
                        _ => 0,
                    };
                    let m = resolve_generic_param(self.generic_args, idx);
                    self.stack.push(Node::Meta(m));
                }
                // Protocol existential type (`_p` / `p`: `any Proto`, `any P1 & P2`)
                b'p' => {
                    while matches!(self.stack.last(), Some(Node::FirstElemMark)) {
                        self.stack.pop();
                    }
                    let mut protos: Vec<*const c_void> = Vec::new();
                    while let Some(top) = self.stack.last() {
                        match top {
                            Node::ContextDesc(d) => {
                                let d = *d;
                                let is_proto = is_valid_ptr(d as usize)
                                    && ((unsafe { *(d as *const u32) } & 0x1f) == 3);
                                if is_proto || protos.is_empty() {
                                    self.stack.pop();
                                    if !d.is_null() {
                                        protos.push(d);
                                    }
                                    if !is_proto {
                                        break;
                                    }
                                } else {
                                    break;
                                }
                            }
                            Node::Nominal { desc, .. } if protos.is_empty() => {
                                let d = *desc;
                                self.stack.pop();
                                if !d.is_null() {
                                    protos.push(d);
                                }
                                break;
                            }
                            _ => break,
                        }
                    }
                    protos.reverse();
                    let mut class_constraint: i32 = 1; // ProtocolClassConstraint::Any
                    for &p in &protos {
                        if is_valid_ptr(p as usize) {
                            let flags = unsafe { *(p as *const u32) };
                            if (flags & 0x1f) == 3 && ((flags >> 16) & 1) == 0 {
                                class_constraint = 0; // ProtocolClassConstraint::Class
                            }
                        }
                    }
                    let meta = crate::metadata::swift_getExistentialTypeMetadata(
                        class_constraint,
                        std::ptr::null(),
                        protos.len(),
                        protos.as_ptr(),
                    );
                    let node = Node::Meta(meta);
                    self.subs.push(node.clone());
                    self.stack.push(node);
                }
                // Tuple type (`t`): pops elements back through `FirstElemMark` (or `ListStart`)
                b't' => {
                    let mut elems: Vec<*const c_void> = Vec::new();
                    while let Some(top) = self.stack.pop() {
                        match top {
                            Node::Ident(_) => continue, // tuple element label
                            Node::FirstElemMark => {
                                // Pop the first tuple element (and its optional label) immediately before `_`
                                while matches!(self.stack.last(), Some(Node::Ident(_))) {
                                    self.stack.pop();
                                }
                                if let Some(first) = self.stack.pop() {
                                    if !matches!(first, Node::ListStart | Node::FirstElemMark) {
                                        elems.push(node_to_metadata(&first, self.fallback));
                                    } else {
                                        self.stack.push(first);
                                    }
                                }
                                break;
                            }
                            Node::ListStart => break,
                            other => {
                                elems.push(node_to_metadata(&other, self.fallback));
                                if elems.len() >= 16 {
                                    break;
                                }
                            }
                        }
                    }
                    elems.reverse();
                    let meta = if elems.is_empty() {
                        lookup_known_mangled_type("yt").unwrap_or(self.fallback)
                    } else {
                        crate::metadata::swift_getTupleTypeMetadata(
                            0,
                            elems.len(),
                            elems.as_ptr(),
                            std::ptr::null(),
                            std::ptr::null(),
                        )
                        .value
                    };
                    let node = Node::Meta(meta);
                    self.subs.push(node.clone());
                    self.stack.push(node);
                }
                // Escaping function/closure type (`c`): 16-byte thick function `(fn_ptr, ctx_ptr)`
                b'c' => {
                    // Pop return & parameter nodes cleanly (skipping empty list markers)
                    for _ in 0..2 {
                        while matches!(self.stack.last(), Some(Node::FirstElemMark)) {
                            self.stack.pop();
                        }
                        if self.stack.last().is_some() {
                            self.stack.pop();
                        }
                    }
                    let fn_meta = lookup_known_mangled_type("__thick_fn").unwrap_or(self.fallback);
                    let node = Node::Meta(fn_meta);
                    self.subs.push(node.clone());
                    self.stack.push(node);
                }
                // FirstElementMarker `_` (marks end of first tuple/existential element)
                b'_' => {
                    self.stack.push(Node::FirstElemMark);
                }
                // Parameter/ownership modifiers
                b'z' | b'h' | b'n' | b'u' | b'r' => {}
                _ => {}
            }
        }

        let top = self.stack.pop()?;
        match top {
            Node::Meta(m) if !m.is_null() => Some(m),
            Node::ContextDesc(_) | Node::Nominal { .. } => {
                Some(node_to_metadata(&top, self.fallback))
            }
            _ => None,
        }
    }

    fn push_known(&mut self, key: &str) {
        let m = lookup_known_mangled_type(key).unwrap_or(self.fallback);
        self.stack.push(Node::Meta(m));
    }

    fn push_standard_sub(&mut self, ch: u8) {
        match ch {
            b'b' => self.push_known("Sb"),
            b'i' => self.push_known("Si"),
            b'u' => self.push_known("Su"),
            b'f' => self.push_known("Sf"),
            b'd' => self.push_known("Sd"),
            b'S' => self.push_known("SS"),
            b's' => self.push_known("Ss"),
            b'a' => self.push_known("Sa"),
            b'D' => self.push_known("SD"),
            b'h' => self.push_known("Sh"),
            b'q' => self.push_known("Sq"),
            b'P' | b'p' | b'V' | b'v' => self.push_known("Si"),
            b'R' | b'r' | b'W' | b'w' | b'X' => self.push_known("SS"),
            b'E' => {
                let d = crate::stdlib::stdlib_types().p_encodable as *const c_void;
                self.stack.push(Node::ContextDesc(d));
            }
            b'e' => {
                let d = crate::stdlib::stdlib_types().p_decodable as *const c_void;
                self.stack.push(Node::ContextDesc(d));
            }
            b'H' | b'T' => {
                let d = crate::stdlib::stdlib_types().p_hashable as *const c_void;
                self.stack.push(Node::ContextDesc(d));
            }
            b'Q' => {
                let d = crate::stdlib::stdlib_types().p_equatable as *const c_void;
                self.stack.push(Node::ContextDesc(d));
            }
            b'L' => {
                let d = crate::stdlib::stdlib_types().p_comparable as *const c_void;
                self.stack.push(Node::ContextDesc(d));
            }
            b'y' => {
                let d = crate::stdlib::stdlib_types().p_custom_string as *const c_void;
                self.stack.push(Node::ContextDesc(d));
            }
            b'o' => self.stack.push(Node::Module("__C".to_owned())),
            b'c' => match self.peek() {
                Some(b'T') => {
                    self.pos += 1;
                    self.push_known("ScT");
                }
                Some(b'P') => {
                    self.pos += 1;
                    self.push_known("ScP");
                }
                Some(b'M') => {
                    self.pos += 1;
                    self.push_known("ScM");
                }
                _ => self.stack.push(Node::Module("_Concurrency".to_owned())),
            },
            b'g' => {
                let inner = self
                    .stack
                    .pop()
                    .map(|n| node_to_metadata(&n, self.fallback))
                    .unwrap_or(self.fallback);
                let opt = instantiate_optional(inner, self.fallback);
                self.stack.push(Node::Meta(opt));
            }
            _ => {}
        }
    }
}

static MANGLED_CACHE: OnceLock<Mutex<HashMap<(Vec<u8>, usize), usize>>> = OnceLock::new();

fn mangled_cache() -> &'static Mutex<HashMap<(Vec<u8>, usize), usize>> {
    MANGLED_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Resolve a Swift 5/6 mangled type name (possibly containing binary symbolic references)
/// into valid `TypeMetadata` with populated generic argument slots and valid VWTs.
pub fn resolve_mangled_type(
    name: *const u8,
    name_len: usize,
    context: *const c_void,
    generic_args: *const *const c_void,
) -> *const c_void {
    if name.is_null() || name_len == 0 {
        return std::ptr::null();
    }
    if let Some(m) = crate::type_names::resolve_type_name(name, name_len, context as usize, generic_args) {
        return m as *const c_void;
    }
    if std::env::var_os("OBUNTU_MAC_TRACE_TYPES").is_some() {
        let bytes = unsafe { std::slice::from_raw_parts(name, name_len) };
        eprintln!("[types] heuristic fallback for {:?}", String::from_utf8_lossy(bytes));
    }
    let slice = unsafe { std::slice::from_raw_parts(name, name_len) };

    // Fast path for exact known ASCII names without generic args
    if slice.iter().all(|&b| b >= 0x20) {
        if let Ok(s) = std::str::from_utf8(slice) {
            let trimmed = s
                .strip_prefix("_$s")
                .or_else(|| s.strip_prefix("$s"))
                .or_else(|| s.strip_prefix("$S"))
                .unwrap_or(s);
            if let Some(m) = lookup_known_mangled_type(trimmed) {
                return m;
            }
        }
    }

    let first_arg = if generic_args.is_null() {
        0
    } else {
        let p = unsafe { *generic_args as usize };
        if is_valid_ptr(p) { p } else { 0 }
    };
    let has_symbolic_ref = slice.iter().any(|&b| b < 0x20);
    // Include base address in cache key when symbolic references exist (relative offsets depend on address!)
    let mut key_bytes = Vec::with_capacity(slice.len() + if has_symbolic_ref { 8 } else { 0 });
    key_bytes.extend_from_slice(slice);
    if has_symbolic_ref {
        key_bytes.extend_from_slice(&(name as usize).to_le_bytes());
    }
    let cache_key = (key_bytes, first_arg);

    if let Some(&cached) = mangled_cache().lock().unwrap().get(&cache_key) {
        return cached as *const c_void;
    }

    let fallback = default_pod_metadata();
    let resolved = Parser::new(name, slice.to_vec(), generic_args, fallback)
        .parse()
        .unwrap_or_else(|| {
            let a0 = if first_arg != 0 {
                first_arg
            } else {
                fallback as usize
            };
            let fb = fallback as usize;
            alloc_type_metadata_args(KIND_STRUCT, 16, 8, std::ptr::null(), [a0, fb, fb, fb])
        });

    mangled_cache()
        .lock()
        .unwrap()
        .insert(cache_key, resolved as usize);
    resolved
}
