//! Swift key paths (`AnyKeyPath` ... `ReferenceWritableKeyPath`): instantiation of
//! compiler-emitted patterns, projection (get / set / read / modify), appending, equality,
//! hashing, and the five generic key path classes.
//!
//! A `KeyPathPattern` (Swift 5 ABI, 32-bit fields, everything position-relative):
//!
//! ```text
//!  +0  once cell     -> writable word caching the shared instance (0: depends on generic arguments)
//!  +4  generic environment descriptor
//!  +8  root type      (low bit set: mangled name, clear: accessor taking the pattern arguments)
//!  +12 leaf type
//!  +16 KVC string
//!  +20 buffer header  (low 24 bits: size of the components)
//!  +24 component [type component [type ...]]
//! ```

#![allow(non_snake_case, dead_code)]

use super::abi::{self, rd16, rd32, rd64, rdi32, rel, rel_indirectable, wr32, wr64};
use super::{demangle, generic, heap, interop, meta_synth, metadata, stdlib};
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::{Mutex, OnceLock};

// ---------------------------------------------------------------- component header bits

const TAG_EXTERNAL: u32 = 0;
const TAG_STRUCT: u32 = 1;
const TAG_COMPUTED: u32 = 2;
const TAG_CLASS: u32 = 3;
const TAG_OPTIONAL: u32 = 4;

const PAYLOAD_MASK: u32 = 0x00ff_ffff;
const STORED_OFFSET_MASK: u32 = 0x007f_ffff;
const STORED_MUTABLE: u32 = 0x0080_0000;
const OFFSET_UNRESOLVED_INDIRECT: u32 = 0x007f_fffd;
const OFFSET_UNRESOLVED_FIELD: u32 = 0x007f_fffe;
const OFFSET_OUT_OF_LINE: u32 = 0x007f_ffff;

const COMPUTED_MUTATING: u32 = 0x0080_0000;
const COMPUTED_SETTABLE: u32 = 0x0040_0000;
const COMPUTED_ID_BY_STORED_PROPERTY: u32 = 0x0020_0000;
const COMPUTED_ID_BY_VTABLE_OFFSET: u32 = 0x0010_0000;
const COMPUTED_HAS_ARGUMENTS: u32 = 0x0008_0000;
const COMPUTED_ID_RESOLUTION_MASK: u32 = 0x0000_000f;
const ID_FUNCTION_CALL: u32 = 1;
const ID_INDIRECT_POINTER: u32 = 2;

const PATTERN_HEADER: u64 = 24;

/// Captured subscript indices and/or generic arguments of a computed component.
struct Args {
    data: u64,
    /// total bytes (captures, then pointer-aligned external generic arguments)
    size: usize,
    align: usize,
    /// bytes described by `witnesses`
    local: usize,
    /// `{destroy, copy, equals, hash}` (0 when there are only external generic arguments)
    witnesses: u64,
}

impl Args {
    fn copy(&self) -> Args {
        let data = if self.size > 0 { heap::swift_slowAlloc(self.size, self.align - 1) } else { 0 };
        if self.local > 0 {
            let cp = if self.witnesses != 0 { rd64(self.witnesses + 8) } else { 0 };
            if cp != 0 {
                abi::call(cp, &[self.data, data, self.local as u64]);
            } else {
                copy_bytes(data, self.data, self.local);
            }
        }
        if self.size > self.local {
            copy_bytes(data + self.local as u64, self.data + self.local as u64, self.size - self.local);
        }
        Args { data, size: self.size, align: self.align, local: self.local, witnesses: self.witnesses }
    }
    fn bytes(&self, from: usize) -> &[u8] {
        if self.size <= from { &[] } else { unsafe { std::slice::from_raw_parts((self.data + from as u64) as *const u8, self.size - from) } }
    }
    fn equals(&self, o: &Args) -> bool {
        if self.size != o.size || self.local != o.local || self.bytes(self.local) != o.bytes(o.local) {
            return false;
        }
        if self.local == 0 {
            return true;
        }
        let eq = if self.witnesses != 0 { rd64(self.witnesses + 16) } else { 0 };
        if eq != 0 {
            abi::call(eq, &[self.data, o.data, self.local as u64]).0 & 1 != 0
        } else {
            self.bytes(0)[..self.local] == o.bytes(0)[..self.local]
        }
    }
    fn hash(&self) -> u64 {
        if self.local == 0 {
            return 0;
        }
        let h = if self.witnesses != 0 { rd64(self.witnesses + 24) } else { 0 };
        if h != 0 { abi::call(h, &[self.data, self.local as u64]).0 } else { stdlib::siphash13(0, &self.bytes(0)[..self.local]) }
    }
}

impl Drop for Args {
    fn drop(&mut self) {
        if self.data == 0 {
            return;
        }
        if self.local > 0 && self.witnesses != 0 {
            let d = rd64(self.witnesses);
            if d != 0 {
                abi::call(d, &[self.data, self.local as u64]);
            }
        }
        heap::swift_slowDealloc(self.data, self.size, self.align - 1);
    }
}

fn copy_bytes(dst: u64, src: u64, n: usize) {
    unsafe { std::ptr::copy_nonoverlapping(src as *const u8, dst as *mut u8, n) };
}

enum Body {
    Stored { class: bool, mutable: bool, offset: usize },
    Computed { id_kind: u32, id: u64, getter: u64, setter: u64, mutating: bool, args: Option<Args> },
    OptionalChain,
    OptionalWrap,
    OptionalForce,
}

struct Component {
    body: Body,
    /// type of the value this component produces
    ty: u64,
}

impl Component {
    fn copy(&self) -> Component {
        let body = match &self.body {
            Body::Stored { class, mutable, offset } => Body::Stored { class: *class, mutable: *mutable, offset: *offset },
            Body::Computed { id_kind, id, getter, setter, mutating, args } => Body::Computed {
                id_kind: *id_kind,
                id: *id,
                getter: *getter,
                setter: *setter,
                mutating: *mutating,
                args: args.as_ref().map(|a| a.copy()),
            },
            Body::OptionalChain => Body::OptionalChain,
            Body::OptionalWrap => Body::OptionalWrap,
            Body::OptionalForce => Body::OptionalForce,
        };
        Component { body, ty: self.ty }
    }
    /// Mutation through this component goes to a reference: what precedes it is only read.
    fn is_reference_mutation(&self) -> bool {
        match &self.body {
            Body::Stored { class, mutable, .. } => *class && *mutable,
            Body::Computed { setter, mutating, .. } => *setter != 0 && !*mutating,
            _ => false,
        }
    }
    fn equals(&self, o: &Component) -> bool {
        if self.ty != o.ty {
            return false;
        }
        match (&self.body, &o.body) {
            (Body::Stored { class: a, offset: x, .. }, Body::Stored { class: b, offset: y, .. }) => a == b && x == y,
            (Body::Computed { id_kind: a, id: x, args: p, .. }, Body::Computed { id_kind: b, id: y, args: q, .. }) => {
                a == b
                    && x == y
                    && match (p, q) {
                        (Some(p), Some(q)) => p.equals(q),
                        (None, None) => true,
                        _ => false,
                    }
            }
            (Body::OptionalChain, Body::OptionalChain)
            | (Body::OptionalWrap, Body::OptionalWrap)
            | (Body::OptionalForce, Body::OptionalForce) => true,
            _ => false,
        }
    }
    fn hash_into(&self, out: &mut Vec<u8>) {
        let (a, b, c) = match &self.body {
            Body::Stored { class, offset, .. } => (*class as u64, *offset as u64, 0),
            Body::Computed { id_kind, id, args, .. } => (2 + *id_kind as u64, *id, args.as_ref().map(|a| a.hash()).unwrap_or(0)),
            Body::OptionalChain => (0x100, 0, 0),
            Body::OptionalWrap => (0x101, 0, 0),
            Body::OptionalForce => (0x102, 0, 0),
        };
        for v in [a, b, c] {
            out.extend_from_slice(&v.to_le_bytes());
        }
    }
}

struct KeyPath {
    root: u64,
    value: u64,
    components: Vec<Component>,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum Class {
    Any = 0,
    Partial = 1,
    ReadOnly = 2,
    Writable = 3,
    ReferenceWritable = 4,
}

// ---------------------------------------------------------------- the key path classes

const ALL: [Class; 5] = [Class::Any, Class::Partial, Class::ReadOnly, Class::Writable, Class::ReferenceWritable];
const HEADER_WORDS: u64 = 10;

impl Class {
    fn stem(self) -> &'static str {
        match self {
            Class::Any => "_$ss10AnyKeyPathC",
            Class::Partial => "_$ss14PartialKeyPathC",
            Class::ReadOnly => "_$ss7KeyPathC",
            Class::Writable => "_$ss15WritableKeyPathC",
            Class::ReferenceWritable => "_$ss24ReferenceWritableKeyPathC",
        }
    }
    fn superclass(self) -> Option<Class> {
        match self {
            Class::Any => None,
            Class::Partial => Some(Class::Any),
            Class::ReadOnly => Some(Class::Partial),
            Class::Writable => Some(Class::ReadOnly),
            Class::ReferenceWritable => Some(Class::Writable),
        }
    }
    fn num_args(self) -> u64 {
        match self {
            Class::Any => 0,
            Class::Partial => 1,
            _ => 2,
        }
    }
    /// Word offset of the class's own generic arguments: each class of the hierarchy stores its
    /// arguments after its superclass's members.
    fn args_word(self) -> u64 {
        match self.superclass() {
            None => HEADER_WORDS,
            Some(s) => s.args_word() + s.num_args(),
        }
    }
    fn positive_words(self) -> u64 {
        self.args_word() + self.num_args()
    }
    fn descriptor(self) -> u64 {
        static D: [OnceLock<u64>; 5] = [const { OnceLock::new() }; 5];
        *D[self as usize].get_or_init(|| meta_synth::synth_type_descriptor(self.stem(), b'C'))
    }
    /// `ClassMetadataBounds { immediateMembersOffset: Int, negativeWords: u32, positiveWords: u32 }`
    fn bounds(self) -> u64 {
        static B: [OnceLock<u64>; 5] = [const { OnceLock::new() }; 5];
        *B[self as usize].get_or_init(|| {
            let b = abi::alloc_permanent(16, 8);
            wr64(b, self.args_word() * 8);
            wr32(b + 8, 2);
            wr32(b + 12, self.positive_words() as u32);
            b
        })
    }
}

const OBJ_SIZE: usize = 32;
const OBJ_KVC: u64 = 16;
const OBJ_DATA: u64 = 24;

extern "C" fn kp_destroy_body(f: &mut abi::Frame) {
    let obj = f.self_;
    let data = rd64(obj + OBJ_DATA) as *mut KeyPath;
    if !data.is_null() {
        drop(unsafe { Box::from_raw(data) });
    }
    heap::swift_deallocObject(obj, OBJ_SIZE, 7);
}
crate::swift_entry!(obuntu_swift_kp_destroy, kp_destroy_body);

/// Metadata of one key path class; `root`/`value` are ignored by the less specific classes.
pub fn class_metadata(class: Class, root: u64, value: u64) -> u64 {
    static C: OnceLock<Mutex<HashMap<(Class, u64, u64), u64>>> = OnceLock::new();
    let key = match class {
        Class::Any => (class, 0, 0),
        Class::Partial => (class, root, 0),
        _ => (class, root, value),
    };
    let cache = C.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(&m) = cache.lock().unwrap().get(&key) {
        return m;
    }
    let superclass = match class.superclass() {
        Some(s) => class_metadata(s, root, value),
        None => interop::swift_object_class(),
    };
    let bytes = 16 + class.positive_words() * 8;
    let md = abi::alloc_permanent(bytes as usize, 16) + 16;
    kp_classes().lock().unwrap().insert(md);
    if let Some(s) = class.superclass() {
        // inherited members: every ancestor's generic arguments
        let from = HEADER_WORDS * 8;
        copy_bytes(md + from, superclass + from, (s.positive_words() * 8 - from) as usize);
    }
    wr64(md - 16, crate::entry_addr!(obuntu_swift_kp_destroy));
    wr64(md - 8, metadata::builtins().native);
    let meta = abi::alloc_permanent(40, 16);
    wr64(meta, interop::swift_object_metaclass());
    wr64(meta + 8, rd64(superclass));
    wr64(md, meta);
    wr64(md + 8, superclass);
    wr64(md + 32, 2);
    wr32(md + 40, metadata::CF_USES_SWIFT_REFCOUNTING);
    wr32(md + 48, OBJ_SIZE as u32);
    abi::wr16(md + 52, 7);
    wr32(md + 56, bytes as u32);
    wr32(md + 60, 16);
    wr64(md + 64, class.descriptor());
    let a = md + class.args_word() * 8;
    if class.num_args() > 0 {
        wr64(a, root);
    }
    if class.num_args() > 1 {
        wr64(a + 8, value);
    }
    interop::register_swift_class_with_objc(md, superclass, &super::desc::qualified_name(class.descriptor()), OBJ_SIZE as u32, true);
    let published = *cache.lock().unwrap().entry(key).or_insert(md);
    if class == Class::Any {
        generic::register_descriptor_metadata(class.descriptor(), published);
    }
    published
}

/// Generic metadata request for one of the key path classes (called by `swift_getGenericMetadata`).
pub fn metadata_for_descriptor(description: u64, arguments: u64) -> Option<u64> {
    let class = *ALL.iter().find(|c| c.descriptor() == description)?;
    let arg = |i: u64| if arguments >= 0x10000 && i < class.num_args() { rd64(arguments + 8 * i) } else { 0 };
    Some(class_metadata(class, arg(0), arg(1)))
}

fn class_of(kp: u64) -> Class {
    let d = metadata::class_description(rd64(kp));
    *ALL.iter().find(|c| c.descriptor() == d).unwrap_or(&Class::ReadOnly)
}

fn data<'a>(kp: u64) -> &'a KeyPath {
    unsafe { &*(rd64(kp + OBJ_DATA) as *const KeyPath) }
}

/// Whether `p` is one of the runtime's key path objects.
pub fn is_key_path(p: u64) -> bool {
    if p < 0x10000 || p & 7 != 0 || p >= 0x0000_8000_0000_0000 {
        return false;
    }
    let isa = rd64(p);
    if isa < 0x10000 || isa & 7 != 0 {
        return false;
    }
    kp_classes().lock().unwrap().contains(&isa)
}

/// Every key path class metadata the runtime has made.
fn kp_classes() -> &'static Mutex<std::collections::HashSet<u64>> {
    static S: OnceLock<Mutex<std::collections::HashSet<u64>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(std::collections::HashSet::new()))
}

/// `Root` of a `KeyPath<Root, Value>` object.
/// The Objective-C key path string (`_kvcKeyPathString`) of a key path to an `@objc` property.
pub fn kvc_string(kp: u64) -> Option<String> {
    if !is_key_path(kp) {
        return None;
    }
    let s = rd64(kp + OBJ_KVC);
    if s < 0x1000 {
        return None;
    }
    Some(unsafe { std::ffi::CStr::from_ptr(s as *const std::ffi::c_char) }.to_string_lossy().into_owned())
}

pub fn root_metadata(kp: u64) -> u64 {
    data(kp).root
}

/// `Value` of a `KeyPath<Root, Value>` object.
pub fn value_metadata(kp: u64) -> u64 {
    data(kp).value
}

fn new_object(class: Class, kvc: u64, kp: KeyPath) -> u64 {
    let obj = heap::swift_allocObject(class_metadata(class, kp.root, kp.value), OBJ_SIZE, 7);
    wr64(obj + OBJ_KVC, kvc);
    wr64(obj + OBJ_DATA, Box::into_raw(Box::new(kp)) as u64);
    obj
}

// ---------------------------------------------------------------- pattern instantiation

struct Reader {
    cur: u64,
    end: u64,
}

impl Reader {
    fn u32(&mut self) -> u32 {
        if self.cur + 4 > self.end {
            abi::fatal("malformed key path pattern");
        }
        let v = rd32(self.cur);
        self.cur += 4;
        v
    }
    /// Address of the next 32-bit field, which is consumed.
    fn field(&mut self) -> u64 {
        let a = self.cur;
        self.u32();
        a
    }
    fn done(&self) -> bool {
        self.cur >= self.end
    }
}

struct Env {
    environment: u64,
    arguments: u64,
}

impl Env {
    fn type_ref(&self, field: u64) -> u64 {
        let off = rdi32(field);
        if off == 0 {
            return 0;
        }
        let target = field.wrapping_add(off as i64 as u64);
        if target & 1 == 0 {
            // Accessor taking the pattern's generic arguments.
            return abi::call(target, &[self.arguments]).0;
        }
        demangle::resolve_mangled_type_in_environment(target & !1, self.environment, self.arguments)
    }
}

/// The pattern-side description of a computed component's captures.
struct PatternArgs {
    get_layout: u64,
    witnesses: u64,
    initializer: u64,
}

struct ComputedPattern {
    header: u32,
    id_field: u64,
    getter: u64,
    setter: u64,
    args: Option<PatternArgs>,
}

/// Body of a computed component or property descriptor after its header.
fn read_computed(header: u32, r: &mut Reader) -> ComputedPattern {
    let id_field = r.field();
    let getter = rel(r.field());
    let setter = if header & COMPUTED_SETTABLE != 0 { rel(r.field()) } else { 0 };
    let args = if header & COMPUTED_HAS_ARGUMENTS != 0 {
        let get_layout = rel(r.field());
        let witnesses = rel_indirectable(r.field());
        let initializer = rel(r.field());
        Some(PatternArgs { get_layout, witnesses, initializer })
    } else {
        None
    };
    ComputedPattern { header, id_field, getter, setter, args }
}

fn stored_component(header: u32, class: bool, r: &mut Reader, base_ty: u64) -> Body {
    let offset = match header & STORED_OFFSET_MASK {
        OFFSET_OUT_OF_LINE => r.u32() as usize,
        OFFSET_UNRESOLVED_FIELD => {
            // Byte position of the field offset inside the base type's metadata.
            let at = base_ty + r.u32() as u64;
            if class { rd64(at) as u32 as usize } else { rd32(at) as usize }
        }
        OFFSET_UNRESOLVED_INDIRECT => {
            // Word holding the offset (a Swift field offset global, possibly through the GOT).
            let p = rel_indirectable(r.field());
            if p == 0 {
                abi::fatal("key path: unbound field offset variable");
            }
            rd32(p) as usize
        }
        o => o as usize,
    };
    Body::Stored { class, mutable: header & STORED_MUTABLE != 0, offset }
}

fn computed_component(p: ComputedPattern, external: &[u64], env: &Env) -> Body {
    let id_kind = p.header & (COMPUTED_ID_BY_STORED_PROPERTY | COMPUTED_ID_BY_VTABLE_OFFSET);
    let id = if id_kind != 0 {
        rd32(p.id_field) as u64
    } else {
        let target = p.id_field.wrapping_add(rdi32(p.id_field) as i64 as u64);
        match p.header & COMPUTED_ID_RESOLUTION_MASK {
            ID_INDIRECT_POINTER => rd64(target),
            ID_FUNCTION_CALL => abi::call(target, &[env.arguments]).0,
            _ => target,
        }
    };
    let args = if p.args.is_some() || !external.is_empty() {
        let (mut local, mut align, mut witnesses) = (0usize, 8usize, 0);
        if let Some(a) = &p.args {
            let (size, mask) = if a.get_layout != 0 { abi::call(a.get_layout, &[env.arguments]) } else { (0, 0) };
            align = align.max(mask as usize + 1);
            local = (size as usize + mask as usize) & !(mask as usize);
            witnesses = a.witnesses;
        }
        let padded = if external.is_empty() { local } else { (local + 7) & !7 };
        let size = padded + 8 * external.len();
        let data = if size > 0 { heap::swift_slowAlloc(size, align - 1) } else { 0 };
        if let Some(a) = &p.args {
            if a.initializer != 0 && local > 0 {
                abi::call(a.initializer, &[env.arguments, data]);
            }
        }
        for b in local..padded {
            abi::wr8(data + b as u64, 0);
        }
        for (i, &e) in external.iter().enumerate() {
            wr64(data + padded as u64 + 8 * i as u64, e);
        }
        Some(Args { data, size, align, local, witnesses })
    } else {
        None
    };
    Body::Computed { id_kind, id, getter: p.getter, setter: p.setter, mutating: p.header & COMPUTED_MUTATING != 0, args }
}

fn optional_component(header: u32) -> Body {
    match header & PAYLOAD_MASK {
        0 => Body::OptionalChain,
        1 => Body::OptionalWrap,
        2 => Body::OptionalForce,
        _ => abi::fatal("key path: unknown optional component"),
    }
}

fn read_component(r: &mut Reader, base_ty: u64, env: &Env) -> Body {
    let header = r.u32();
    match (header >> 24) & 0x7f {
        TAG_STRUCT => stored_component(header, false, r, base_ty),
        TAG_CLASS => stored_component(header, true, r, base_ty),
        TAG_COMPUTED => computed_component(read_computed(header, r), &[], env),
        TAG_OPTIONAL => optional_component(header),
        TAG_EXTERNAL => {
            // Property of another module: its property descriptor says how to reach it, unless it
            // is trivial, in which case the local candidate that follows is used.
            let nargs = (header & PAYLOAD_MASK) as usize;
            let descriptor = rel_indirectable(r.field());
            let arg_fields: Vec<u64> = (0..nargs).map(|_| r.field()).collect();
            let dh = if descriptor != 0 { rd32(descriptor) } else { 0 };
            if dh == 0 {
                return read_component(r, base_ty, env);
            }
            let local_header = r.u32();
            let local = match (local_header >> 24) & 0x7f {
                TAG_COMPUTED => Some(read_computed(local_header, r)),
                TAG_STRUCT | TAG_CLASS => {
                    if local_header & STORED_OFFSET_MASK >= OFFSET_UNRESOLVED_INDIRECT {
                        r.u32();
                    }
                    None
                }
                _ => None,
            };
            let mut d = Reader { cur: descriptor + 4, end: descriptor + 64 };
            match (dh >> 24) & 0x7f {
                TAG_STRUCT => stored_component(dh, false, &mut d, base_ty),
                TAG_CLASS => stored_component(dh, true, &mut d, base_ty),
                TAG_COMPUTED => {
                    let mut c = read_computed(dh, &mut d);
                    // Captures are described by the local candidate, identity and accessors by the
                    // property's own module.
                    if let Some(a) = local.and_then(|l| l.args) {
                        c.args = Some(a);
                    }
                    let external: Vec<u64> = arg_fields.iter().map(|&f| env.type_ref(f)).collect();
                    computed_component(c, &external, env)
                }
                _ => abi::fatal("key path: unknown property descriptor kind"),
            }
        }
        _ => abi::fatal("key path: unknown component kind"),
    }
}

fn class_for(components: &[Component]) -> Class {
    let mut c = Class::Writable;
    for x in components {
        match &x.body {
            Body::Stored { class: true, mutable, .. } => c = if *mutable { Class::ReferenceWritable } else { Class::ReadOnly },
            Body::Stored { class: false, mutable, .. } => {
                if !mutable {
                    c = Class::ReadOnly
                }
            }
            Body::Computed { setter, mutating, .. } => {
                if *setter == 0 {
                    c = Class::ReadOnly
                } else if !mutating {
                    c = Class::ReferenceWritable
                }
            }
            Body::OptionalChain | Body::OptionalWrap => c = Class::ReadOnly,
            Body::OptionalForce => {}
        }
    }
    c
}

fn instantiate(pattern: u64, arguments: u64) -> u64 {
    let env = Env { environment: rel(pattern + 4), arguments };
    let root = env.type_ref(pattern + 8);
    let value = env.type_ref(pattern + 12);
    let kvc = rel(pattern + 16);
    if root == 0 || value == 0 {
        abi::fatal(&format!(
            "key path pattern {} has an unresolved {} type",
            crate::loader::describe_mac_only(pattern),
            if root == 0 { "root" } else { "value" }
        ));
    }
    let start = pattern + PATTERN_HEADER;
    let mut r = Reader { cur: start, end: start + (rd32(pattern + 20) & PAYLOAD_MASK) as u64 };
    let mut components = Vec::new();
    let mut base_ty = root;
    while !r.done() {
        let body = read_component(&mut r, base_ty, &env);
        let ty = if r.done() { value } else { env.type_ref(r.field()) };
        components.push(Component { body, ty });
        base_ty = ty;
    }
    let class = class_for(&components);
    new_object(class, kvc, KeyPath { root, value, components })
}

/// `swift_getKeyPath(pattern, arguments) -> AnyKeyPath` (+1)
pub extern "C" fn swift_getKeyPath(pattern: u64, arguments: u64) -> u64 {
    let once = rel(pattern);
    if once == 0 {
        return instantiate(pattern, arguments);
    }
    // No generic arguments: one shared, immortal instance (callers leave `arguments` undefined).
    let cell = abi::atomic64(once);
    let existing = cell.load(Ordering::Acquire);
    if existing != 0 {
        return heap::swift_retain(existing);
    }
    let kp = instantiate(pattern, 0);
    match cell.compare_exchange(0, kp, Ordering::AcqRel, Ordering::Acquire) {
        Ok(_) => heap::swift_retain(kp),
        Err(winner) => {
            heap::swift_release(kp);
            heap::swift_retain(winner)
        }
    }
}

// ---------------------------------------------------------------- projection

/// A value produced while walking a key path, destroyed (or written back, then destroyed) later.
struct Temp {
    ptr: u64,
    ty: u64,
}

impl Temp {
    fn new(ty: u64) -> Temp {
        let ptr = heap::swift_slowAlloc(metadata::size_of(ty).max(8), metadata::align_mask_of(ty).max(15));
        Temp { ptr, ty }
    }
    fn destroy(self) {
        metadata::vwt_destroy(self.ty, self.ptr);
        heap::swift_slowDealloc(self.ptr, metadata::size_of(self.ty).max(8), metadata::align_mask_of(self.ty).max(15));
    }
}

fn call_getter(getter: u64, args: &Option<Args>, base: u64, out: u64) {
    let mut c = abi::SwiftCall { func: getter, indirect: out, ..Default::default() };
    c.gpr[0] = base;
    if let Some(a) = args {
        c.gpr[1] = a.data;
        c.gpr[2] = a.size as u64;
    }
    abi::invoke(&mut c);
}

fn call_setter(setter: u64, args: &Option<Args>, base: u64, new_value: u64) {
    let (a, n) = args.as_ref().map(|a| (a.data, a.size as u64)).unwrap_or((0, 0));
    abi::call(setter, &[new_value, base, a, n]);
}

/// `Wrapped` of an `Optional<Wrapped>` metadata.
fn wrapped_of(optional: u64) -> u64 {
    rd64(generic::generic_args_ptr(optional))
}

enum Projected {
    At(u64),
    /// Optional chaining stopped at nil.
    Nil,
}

/// One read-only step from the value at `cur` (of type `cur_ty`).
fn step(c: &Component, cur: u64, cur_ty: u64, temps: &mut Vec<Temp>) -> Projected {
    match &c.body {
        Body::Stored { class: false, offset, .. } => {
            if cur < 0x1000 {
                return Projected::Nil;
            }
            Projected::At(cur + *offset as u64)
        }
        Body::Stored { class: true, offset, .. } => {
            if cur < 0x1000 {
                return Projected::Nil;
            }
            let obj = rd64(cur);
            if obj < 0x1000 {
                return Projected::Nil;
            }
            Projected::At(obj + *offset as u64)
        }
        Body::Computed { getter, args, .. } => {
            let t = Temp::new(c.ty);
            call_getter(*getter, args, cur, t.ptr);
            let p = t.ptr;
            temps.push(t);
            Projected::At(p)
        }
        Body::OptionalChain | Body::OptionalForce => {
            let w = wrapped_of(cur_ty);
            if metadata::vwt_get_tag_sp(w, cur, 1) != 0 {
                if matches!(c.body, Body::OptionalForce) {
                    abi::fatal("Unexpectedly found nil while unwrapping an Optional value");
                }
                return Projected::Nil;
            }
            Projected::At(cur)
        }
        Body::OptionalWrap => {
            let t = Temp::new(c.ty);
            let w = wrapped_of(c.ty);
            metadata::vwt_init_with_copy(w, t.ptr, cur);
            metadata::vwt_store_tag_sp(w, t.ptr, 0, 1);
            let p = t.ptr;
            temps.push(t);
            Projected::At(p)
        }
    }
}

fn read_only<R>(root: u64, kp: &KeyPath, use_: impl FnOnce(Projected) -> R) -> R {
    let mut temps = Vec::new();
    let r = use_(walk(root, kp, &mut temps));
    while let Some(t) = temps.pop() {
        t.destroy();
    }
    r
}

fn walk(root: u64, kp: &KeyPath, temps: &mut Vec<Temp>) -> Projected {
    let (mut cur, mut ty) = (root, kp.root);
    for c in &kp.components {
        match step(c, cur, ty, temps) {
            Projected::At(p) => cur = p,
            Projected::Nil => return Projected::Nil,
        }
        ty = c.ty;
    }
    Projected::At(cur)
}

/// Initialize `out` with `root[keyPath: kp]`.
pub fn get(out: u64, root: u64, kp: u64) {
    if kp < 0x1000 {
        if out >= 0x1000 {
            wr64(out, 0);
        }
        return;
    }
    let d = data(kp);
    if std::env::var_os("OBUNTU_MAC_SWIFT_TRACE").is_some() {
        eprintln!(
            "keypath::get out={out:#x} root={root:#x} (*root={:#x}) kp={kp:#x} root_ty={} val_ty={} ncomp={}",
            if root >= 0x1000 { rd64(root) } else { 0 },
            generic::full_type_name(d.root),
            generic::full_type_name(d.value),
            d.components.len()
        );
        for (i, c) in d.components.iter().enumerate() {
            let desc_s = match &c.body {
                Body::Stored { class, mutable, offset } => format!("Stored(class={class} mut={mutable} off={offset:#x})"),
                Body::Computed { getter, setter, mutating, args, .. } => {
                    format!("Computed(get={getter:#x} set={setter:#x} mut={mutating} has_args={})", args.is_some())
                }
                Body::OptionalChain => "OptChain".into(),
                Body::OptionalWrap => "OptWrap".into(),
                Body::OptionalForce => "OptForce".into(),
            };
            eprintln!("  comp[{i}]: {desc_s} -> {}", generic::type_name(c.ty, true));
        }
    }
    // A computed leaf writes straight into the result.
    if let [Component { body: Body::Computed { getter, args, .. }, .. }] = d.components.as_slice() {
        call_getter(*getter, args, root, out);
        return;
    }
    read_only(root, d, |p| match p {
        Projected::At(p) => {
            metadata::vwt_init_with_copy(d.value, out, p);
        }
        Projected::Nil => {
            if metadata::kind(d.value) == metadata::K_OPTIONAL {
                metadata::vwt_store_tag_sp(wrapped_of(d.value), out, 1, 1);
            } else if out >= 0x1000 {
                let sz = metadata::size_of(d.value).min(4096);
                if sz > 0 {
                    unsafe { std::ptr::write_bytes(out as *mut u8, 0, sz) };
                }
            }
        }
    });
}

/// `swift_getAtKeyPath(root, keyPath) -> @out Value`
extern "C" fn body_get_at(f: &mut abi::Frame) {
    get(f.indirect, f.arg(0), f.arg(1));
}
crate::swift_entry!(obuntu_swift_kp_get, body_get_at);

/// `swift_getAtPartialKeyPath(root, keyPath) -> @out Any`
extern "C" fn body_get_at_partial(f: &mut abi::Frame) {
    let (out, kp) = (f.indirect, f.arg(1));
    let ty = data(kp).value;
    let buf = metadata::allocate_buffer(ty, out);
    get(buf, f.arg(0), kp);
    wr64(out + 24, ty);
}
crate::swift_entry!(obuntu_swift_kp_get_partial, body_get_at_partial);

/// An open mutable access: temporaries hold the values of computed components until `finish`.
struct Access {
    addr: u64,
    /// `(temporary, Some((component index, base address)))` when it must be written back
    steps: Vec<(Temp, Option<(usize, u64)>)>,
    kp: u64,
}

impl Access {
    fn finish(mut self) {
        let d = data(self.kp);
        while let Some((t, back)) = self.steps.pop() {
            if let Some((i, base)) = back {
                if let Body::Computed { setter, args, .. } = &d.components[i].body {
                    call_setter(*setter, args, base, t.ptr);
                }
            }
            t.destroy();
        }
    }
}

/// Address of the storage reached by the first `upto` components, for mutation.
fn project_mutable(root: u64, kp: u64, upto: usize) -> Access {
    let d = data(kp);
    // Everything before the last component that mutates through a reference is only read.
    let first_mutable = d.components.iter().rposition(|c| c.is_reference_mutation()).unwrap_or(0);
    let (mut cur, mut ty) = (root, d.root);
    let mut steps = Vec::new();
    for (i, c) in d.components[..upto].iter().enumerate() {
        let mut temps = Vec::new();
        let Projected::At(p) = step(c, cur, ty, &mut temps) else { abi::fatal("key path: optional chain is not writable") };
        for t in temps {
            let back = (i >= first_mutable && matches!(c.body, Body::Computed { .. })).then_some((i, cur));
            steps.push((t, back));
        }
        cur = p;
        ty = c.ty;
    }
    Access { addr: cur, steps, kp }
}

/// `root[keyPath: kp] = value`, consuming the value at `new_value`.
pub fn set(root: u64, kp: u64, new_value: u64) {
    if kp < 0x1000 {
        return;
    }
    let d = data(kp);
    match d.components.last() {
        Some(Component { body: Body::Computed { setter, args, .. }, .. }) => {
            let a = project_mutable(root, kp, d.components.len() - 1);
            call_setter(*setter, args, a.addr, new_value);
            a.finish();
            metadata::vwt_destroy(d.value, new_value);
        }
        _ => {
            let a = project_mutable(root, kp, d.components.len());
            metadata::vwt_assign_with_take(d.value, a.addr, new_value);
            a.finish();
        }
    }
}

/// `swift_setAtWritableKeyPath(&root, keyPath, value)` / `swift_setAtReferenceWritableKeyPath(root, keyPath, value)`
pub extern "C" fn swift_setAtWritableKeyPath(root: u64, kp: u64, new_value: u64) {
    set(root, kp, new_value);
}

#[repr(C)]
pub struct KeyPathYield {
    pub resume_fn: u64,
    pub value_ptr: u64,
}

struct ReadAccess {
    temps: Vec<Temp>,
}

extern "C" fn read_resume(buf: u64, _abort: u64) {
    let mut a = unsafe { Box::from_raw(rd64(buf) as *mut ReadAccess) };
    while let Some(t) = a.temps.pop() {
        t.destroy();
    }
}

/// `swift_readAtKeyPath(buffer, root, keyPath)`: yields a borrowed value.
pub extern "C" fn swift_readAtKeyPath(buf: u64, root: u64, kp: u64) -> KeyPathYield {
    let d = data(kp);
    let mut temps = Vec::new();
    let value_ptr = match walk(root, d, &mut temps) {
        Projected::At(p) => p,
        Projected::Nil => {
            let t = Temp::new(d.value);
            metadata::vwt_store_tag_sp(wrapped_of(d.value), t.ptr, 1, 1);
            let p = t.ptr;
            temps.push(t);
            p
        }
    };
    wr64(buf, Box::into_raw(Box::new(ReadAccess { temps })) as u64);
    KeyPathYield { resume_fn: read_resume as *const () as u64, value_ptr }
}

extern "C" fn modify_resume(buf: u64, _abort: u64) {
    unsafe { Box::from_raw(rd64(buf) as *mut Access) }.finish();
}

/// `swift_modifyAtWritableKeyPath(buffer, &root, keyPath)`: yields mutable storage.
pub extern "C" fn swift_modifyAtWritableKeyPath(buf: u64, root: u64, kp: u64) -> KeyPathYield {
    let a = project_mutable(root, kp, data(kp).components.len());
    let value_ptr = a.addr;
    wr64(buf, Box::into_raw(Box::new(a)) as u64);
    KeyPathYield { resume_fn: modify_resume as *const () as u64, value_ptr }
}

// ---------------------------------------------------------------- appending, equality, hashing

fn append(root: u64, leaf: u64) -> u64 {
    let (a, b) = (data(root), data(leaf));
    let class = match (class_of(root), class_of(leaf)) {
        (_, Class::ReferenceWritable) => Class::ReferenceWritable,
        (Class::ReadOnly, _) | (_, Class::ReadOnly) => Class::ReadOnly,
        (r, _) => r,
    };
    let components: Vec<Component> = a.components.iter().chain(&b.components).map(|c| c.copy()).collect();
    let (ka, kb) = (abi::cstr(rd64(root + OBJ_KVC)), abi::cstr(rd64(leaf + OBJ_KVC)));
    let kvc = match (a.components.is_empty(), b.components.is_empty()) {
        (true, _) => rd64(leaf + OBJ_KVC),
        (_, true) => rd64(root + OBJ_KVC),
        _ if !ka.is_empty() && !kb.is_empty() => interned_cstr(format!("{ka}.{kb}")),
        _ => 0,
    };
    new_object(class, kvc, KeyPath { root: a.root, value: b.value, components })
}

/// KVC strings of appended key paths live as long as any key path: keep one copy of each.
fn interned_cstr(s: String) -> u64 {
    static T: OnceLock<Mutex<HashMap<String, u64>>> = OnceLock::new();
    let mut t = T.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap();
    if let Some(&p) = t.get(&s) {
        return p;
    }
    let p = abi::leak_cstr(&s);
    t.insert(s, p);
    p
}

// _AppendKeyPath.appending(path:) where Self: KeyPath<Root, Value>
extern "C" fn body_append(f: &mut abi::Frame) {
    let r = append(f.self_, f.arg(0));
    f.ret1(r);
}
crate::swift_entry!(obuntu_swift_kp_append, body_append);

pub fn equals(a: u64, b: u64) -> bool {
    if a == b {
        return true;
    }
    if a == 0 || b == 0 || rd64(a) != rd64(b) {
        return false;
    }
    let (x, y) = (&data(a).components, &data(b).components);
    x.len() == y.len() && x.iter().zip(y).all(|(p, q)| p.equals(q))
}

fn hash_bytes(kp: u64) -> Vec<u8> {
    let mut v = rd64(kp).to_le_bytes().to_vec();
    for c in &data(kp).components {
        c.hash_into(&mut v);
    }
    v
}

/// One number per distinct key path value (equal key paths built from different patterns share it).
pub fn identity(kp: u64) -> u64 {
    static T: OnceLock<Mutex<HashMap<Vec<u8>, Vec<u64>>>> = OnceLock::new();
    let mut t = T.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap();
    let bucket = t.entry(hash_bytes(kp)).or_default();
    if let Some(&k) = bucket.iter().find(|&&k| equals(k, kp)) {
        return k;
    }
    heap::swift_retain(kp);
    bucket.push(kp);
    kp
}

extern "C" fn body_eq(f: &mut abi::Frame) {
    let r = equals(f.arg(0), f.arg(1));
    f.ret1(r as u64);
}
crate::swift_entry!(obuntu_swift_kp_eq, body_eq);

// Equatable / Hashable witnesses take `self` (and the operands of ==) indirectly.
extern "C" fn body_eq_wit(f: &mut abi::Frame) {
    let r = equals(rd64(f.arg(0)), rd64(f.arg(1)));
    f.ret1(r as u64);
}
crate::swift_entry!(obuntu_swift_kp_eq_wit, body_eq_wit);

extern "C" fn body_hash_into_wit(f: &mut abi::Frame) {
    stdlib::hasher_combine_bytes(f.arg(0), &hash_bytes(rd64(f.self_)));
}
crate::swift_entry!(obuntu_swift_kp_hash_into_wit, body_hash_into_wit);

fn seeded_hash(kp: u64, seed: u64) -> u64 {
    let mut h = [0u64; 12];
    let p = h.as_mut_ptr() as u64;
    stdlib::hasher_init(p, seed);
    stdlib::hasher_combine_bytes(p, &hash_bytes(kp));
    stdlib::hasher_finalize(p)
}

extern "C" fn body_hash_value_wit(f: &mut abi::Frame) {
    let h = seeded_hash(rd64(f.self_), 0);
    f.ret1(h);
}
crate::swift_entry!(obuntu_swift_kp_hash_value_wit, body_hash_value_wit);

extern "C" fn body_raw_hash_wit(f: &mut abi::Frame) {
    let h = seeded_hash(rd64(f.self_), f.arg(0));
    f.ret1(h);
}
crate::swift_entry!(obuntu_swift_kp_raw_hash_wit, body_raw_hash_wit);

fn equatable_wt() -> u64 {
    static W: OnceLock<u64> = OnceLock::new();
    *W.get_or_init(|| {
        stdlib::make_witness_table(stdlib::proto_equatable(), Class::Any.descriptor(), &[crate::entry_addr!(obuntu_swift_kp_eq_wit)])
    })
}

fn hashable_wt() -> u64 {
    static W: OnceLock<u64> = OnceLock::new();
    *W.get_or_init(|| {
        stdlib::make_witness_table(
            stdlib::proto_hashable(),
            Class::Any.descriptor(),
            &[
                equatable_wt(),
                crate::entry_addr!(obuntu_swift_kp_hash_value_wit),
                crate::entry_addr!(obuntu_swift_kp_hash_into_wit),
                crate::entry_addr!(obuntu_swift_kp_raw_hash_wit),
            ],
        )
    })
}

// ---------------------------------------------------------------- symbols

extern "C" fn ma_any_key_path(_req: u64) -> metadata::MetadataResponse {
    metadata::MetadataResponse { value: class_metadata(Class::Any, 0, 0), state: metadata::STATE_COMPLETE }
}

pub fn resolve(name: &str) -> Option<u64> {
    Some(match name {
        "_swift_getKeyPath" => swift_getKeyPath as *const () as u64,
        "_swift_getAtKeyPath" => crate::entry_addr!(obuntu_swift_kp_get),
        "_swift_getAtPartialKeyPath" => crate::entry_addr!(obuntu_swift_kp_get_partial),
        "_swift_setAtWritableKeyPath" | "_swift_setAtReferenceWritableKeyPath" => swift_setAtWritableKeyPath as *const () as u64,
        "_swift_readAtKeyPath" => swift_readAtKeyPath as *const () as u64,
        "_swift_modifyAtWritableKeyPath" | "_swift_modifyAtReferenceWritableKeyPath" => {
            swift_modifyAtWritableKeyPath as *const () as u64
        }
        "_$ss10AnyKeyPathC2eeoiySbAB_ABtFZ" => crate::entry_addr!(obuntu_swift_kp_eq),
        "_$ss10AnyKeyPathCSQsWP" => equatable_wt(),
        "_$ss10AnyKeyPathCSHsWP" => hashable_wt(),
        "_$ss10AnyKeyPathCSQsMc" => rd64(equatable_wt()),
        "_$ss10AnyKeyPathCSHsMc" => rd64(hashable_wt()),
        "_$ss10AnyKeyPathCMa" => ma_any_key_path as *const () as u64,
        "_$ss10AnyKeyPathCN" => class_metadata(Class::Any, 0, 0),
        "_$ss14_AppendKeyPathPsE9appending4paths0bC0Cyqd__qd_1_GAFyqd_0_qd_1_G_tAFyqd__qd_0_GRbzr1_lF" => {
            crate::entry_addr!(obuntu_swift_kp_append)
        }
        _ => {
            let stem = name.strip_suffix("Mo")?;
            return ALL.iter().find(|c| c.stem() == stem).map(|c| c.bounds());
        }
    })
}

#[cfg(test)]
mod tests {
    use super::super::arena;
    use super::*;

    /// Mangled names in patterns are tagged with the low bit.
    fn type_ref(field: u64, mangled: &[u8]) {
        let p = arena::alloc(mangled.len() + 1, 8);
        unsafe { std::ptr::copy_nonoverlapping(mangled.as_ptr(), p as *mut u8, mangled.len()) };
        arena::set_rel(field, p + 1);
    }

    fn pattern(root: &[u8], leaf: &[u8], words: &[u32]) -> u64 {
        let once = arena::alloc(8, 8);
        let p = arena::alloc(24 + words.len() * 4, 8);
        arena::set_rel(p, once);
        type_ref(p + 8, root);
        type_ref(p + 12, leaf);
        wr32(p + 20, 0x8000_0000 | (words.len() * 4) as u32);
        for (i, w) in words.iter().enumerate() {
            wr32(p + 24 + 4 * i as u64, *w);
        }
        p
    }

    fn read(kp: u64, root: u64) -> i64 {
        let mut out = 0i64;
        get(&mut out as *mut i64 as u64, root, kp);
        out
    }

    #[test]
    fn mutable_struct_field_uses_flag_not_offset() {
        super::super::ensure();
        // var at +8: bit 23 is the mutable flag, not part of the offset
        let pat = pattern(b"Si_Sit", b"Si", &[(TAG_STRUCT << 24) | STORED_MUTABLE | 8]);
        let kp = swift_getKeyPath(pat, 0xdead_beef);
        assert_eq!(swift_getKeyPath(pat, 0), kp, "shared instance");
        assert_eq!(class_of(kp), Class::Writable);
        let mut pair = [1i64, 2];
        assert_eq!(read(kp, pair.as_ptr() as u64), 2);
        let mut v = 7i64;
        set(pair.as_mut_ptr() as u64, kp, &mut v as *mut i64 as u64);
        assert_eq!(pair, [1, 7]);
        // generic arguments are where `KeyPathCMo` says they are, in every ancestor
        let isa = rd64(kp);
        for c in [Class::ReadOnly, Class::Writable] {
            assert_eq!(rd64(isa + rd64(c.bounds())), stdlib_tuple(), "{c:?} Root");
            assert_eq!(rd64(isa + rd64(c.bounds()) + 8), stdlib::md_int(), "{c:?} Value");
        }
        assert_eq!(generic::generic_args_ptr(isa), isa + rd64(Class::Writable.bounds()));
        assert!(interop::is_subclass_of(isa, class_metadata(Class::ReadOnly, stdlib_tuple(), stdlib::md_int())));
    }

    fn stdlib_tuple() -> u64 {
        metadata::tuple_metadata(&[stdlib::md_int(), stdlib::md_int()], 0)
    }

    #[test]
    fn immutable_and_class_components_pick_the_class() {
        super::super::ensure();
        let ro = swift_getKeyPath(pattern(b"Si_Sit", b"Si", &[TAG_STRUCT << 24]), 0);
        assert_eq!(class_of(ro), Class::ReadOnly);
        // Object with an Int at +16, reached through an indirect field offset variable
        let off = arena::alloc(8, 8);
        wr64(off, 16);
        let pat = pattern(b"yXl", b"Si", &[(TAG_CLASS << 24) | STORED_MUTABLE | OFFSET_UNRESOLVED_INDIRECT, 0]);
        arena::set_rel(pat + 28, off);
        let kp = swift_getKeyPath(pat, 0);
        assert_eq!(class_of(kp), Class::ReferenceWritable);
        let obj = [0u64, 0, 55];
        let root = obj.as_ptr() as u64;
        assert_eq!(read(kp, &root as *const u64 as u64), 55);
    }

    extern "C" fn body_test_get(f: &mut abi::Frame) {
        wr64(f.indirect, rd64(f.arg(0)) * 10);
    }
    crate::swift_entry!(obuntu_test_kp_get, body_test_get);
    extern "C" fn body_test_set(f: &mut abi::Frame) {
        wr64(f.arg(1), rd64(f.arg(0)) / 10);
    }
    crate::swift_entry!(obuntu_test_kp_set, body_test_set);

    fn computed_pattern() -> u64 {
        let pat = pattern(b"Si", b"Si", &[(TAG_COMPUTED << 24) | COMPUTED_SETTABLE | COMPUTED_MUTATING, 0, 0, 0]);
        arena::set_rel(pat + 28, arena::alloc(8, 8));
        arena::set_rel(pat + 32, crate::entry_addr!(obuntu_test_kp_get));
        arena::set_rel(pat + 36, crate::entry_addr!(obuntu_test_kp_set));
        pat
    }

    #[test]
    fn computed_get_set_modify_and_append() {
        super::super::ensure();
        let tens = swift_getKeyPath(computed_pattern(), 0);
        let mut v = 4i64;
        let root = &mut v as *mut i64 as u64;
        assert_eq!(read(tens, root), 40);
        let mut n = 70i64;
        set(root, tens, &mut n as *mut i64 as u64);
        assert_eq!(v, 7);
        // modify writes back through the setter when the access ends
        let mut buf = [0u64; 4];
        let y = swift_modifyAtWritableKeyPath(buf.as_mut_ptr() as u64, root, tens);
        assert_eq!(rd64(y.value_ptr), 70);
        wr64(y.value_ptr, 120);
        assert_eq!(v, 7);
        modify_resume(buf.as_ptr() as u64, 0);
        assert_eq!(v, 12);
        // \.1 then tens, on a pair
        let second = swift_getKeyPath(pattern(b"Si_Sit", b"Si", &[(TAG_STRUCT << 24) | STORED_MUTABLE | 8]), 0);
        let both = append(second, tens);
        assert_eq!(class_of(both), Class::Writable);
        let mut pair = [1i64, 3];
        assert_eq!(read(both, pair.as_ptr() as u64), 30);
        let mut n = 90i64;
        set(pair.as_mut_ptr() as u64, both, &mut n as *mut i64 as u64);
        assert_eq!(pair, [1, 9]);
        heap::swift_release(both);
    }

    #[test]
    fn optional_chain_wrap_and_equality() {
        super::super::ensure();
        // \Optional<Int>.?  wrapped again: Int? -> Int -> Int?
        let words = [(TAG_OPTIONAL << 24), 0, (TAG_OPTIONAL << 24) | 1];
        let pat = pattern(b"SiSg", b"SiSg", &words);
        type_ref(pat + 28, b"Si");
        let kp = swift_getKeyPath(pat, 0);
        let mut v = [5u64, 0]; // .some(5)
        let mut out = [9u64, 9];
        get(out.as_mut_ptr() as u64, v.as_ptr() as u64, kp);
        assert_eq!((out[0], out[1] & 0xff), (5, 0));
        v[1] = 1; // .none
        get(out.as_mut_ptr() as u64, v.as_ptr() as u64, kp);
        assert_eq!(out[1] & 0xff, 1);

        let mk = |off| swift_getKeyPath(pattern(b"Si_Sit", b"Si", &[(TAG_STRUCT << 24) | STORED_MUTABLE | off]), 0);
        let (a, b, c) = (mk(8), mk(8), mk(0));
        assert_ne!(a, b);
        assert!(equals(a, b) && !equals(a, c));
        assert_eq!(identity(a), identity(b));
        assert_ne!(identity(a), identity(c));
    }
}
