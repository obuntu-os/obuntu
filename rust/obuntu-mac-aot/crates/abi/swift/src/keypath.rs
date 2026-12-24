//! Swift key paths: instantiation of compiler-emitted patterns, reading and writing through
//! them, appending, equality and hashing, and the generic key path classes.
//!
//! A pattern (32-bit fields, all references relative to themselves):
//!
//! ```text
//!  +0  once cell     word caching the shared instance (0: depends on generic arguments)
//!  +4  generic environment descriptor
//!  +8  root type     (low bit set: mangled name; clear: accessor taking the arguments)
//!  +12 leaf type
//!  +16 KVC string
//!  +20 buffer header (low 24 bits: size of the components)
//!  +24 component [type component [type ...]]
//! ```
//!
//! A component is a header — a kind in bits 24..30 and a payload — and what the kind needs.
//! A stored property's payload is its offset, or a code for where to find it, under a flag
//! that says whether the property is a `var`.

use crate::heap::SwiftHeapObject;
use crate::metadata::MetadataResponse;
use crate::rt::*;
use crate::swiftcc::SwiftFrame;
use crate::type_names::GenericEnv;
use crate::{gtype, heap, metadata};
use std::collections::HashMap;
use std::ffi::c_void;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

const TAG_EXTERNAL: u32 = 0;
const TAG_STRUCT: u32 = 1;
const TAG_COMPUTED: u32 = 2;
const TAG_CLASS: u32 = 3;
const TAG_OPTIONAL: u32 = 4;

const PAYLOAD_MASK: u32 = 0x00ff_ffff;
const STORED_MUTABLE: u32 = 0x0080_0000;
const STORED_OFFSET_MASK: u32 = 0x007f_ffff;
/// The offset is in a variable the component points at.
const OFFSET_INDIRECT: u32 = 0x007f_fffd;
/// The offset is in the base type's metadata, at the position that follows.
const OFFSET_IN_METADATA: u32 = 0x007f_fffe;
/// The offset follows as a whole word.
const OFFSET_OUT_OF_LINE: u32 = 0x007f_ffff;

const COMPUTED_MUTATING: u32 = 0x0080_0000;
const COMPUTED_SETTABLE: u32 = 0x0040_0000;
const COMPUTED_ID_BY_STORED_PROPERTY: u32 = 0x0020_0000;
const COMPUTED_ID_BY_VTABLE_OFFSET: u32 = 0x0010_0000;
const COMPUTED_HAS_ARGUMENTS: u32 = 0x0008_0000;
const COMPUTED_ID_RESOLUTION_MASK: u32 = 0xf;
const ID_FUNCTION_CALL: u32 = 1;
const ID_INDIRECT_POINTER: u32 = 2;

const PATTERN_HEADER: u64 = 24;

/// A key path object: the pattern it was made from (null for appended paths), the pattern's
/// generic arguments, and its decoded form.
#[repr(C)]
pub struct SwiftKeyPathObject {
    pub header: SwiftHeapObject,
    pub pattern: *const c_void,
    pub args: *const c_void,
    kvc: u64,
    path: *mut KeyPath,
}

/// Captured subscript indices and generic arguments of a computed component.
struct Args {
    data: u64,
    /// Total bytes: captures, then pointer-aligned generic arguments of an external property.
    size: usize,
    align: usize,
    /// Bytes the witnesses describe.
    local: usize,
    /// `{destroy, copy, equals, hash}`, or 0.
    witnesses: u64,
}

impl Args {
    fn witness(&self, i: u64) -> u64 {
        if self.witnesses != 0 && self.local > 0 { rd64(self.witnesses + 8 * i) } else { 0 }
    }
    fn bytes(&self) -> &[u8] {
        if self.size == 0 { &[] } else { unsafe { std::slice::from_raw_parts(self.data as *const u8, self.size) } }
    }
}

impl Clone for Args {
    fn clone(&self) -> Args {
        let data = if self.size > 0 { alloc(self.size, self.align - 1) } else { 0 };
        let mut plain = 0;
        match self.witness(1) {
            0 => {}
            copy => {
                call(copy, 0, 0, &[self.data, data, self.local as u64]);
                plain = self.local;
            }
        }
        let rest = &self.bytes()[plain..];
        unsafe { std::ptr::copy_nonoverlapping(rest.as_ptr(), (data as usize + plain) as *mut u8, rest.len()) };
        Args { data, ..*self }
    }
}

impl PartialEq for Args {
    fn eq(&self, o: &Args) -> bool {
        if (self.size, self.local) != (o.size, o.local) {
            return false;
        }
        match self.witness(2) {
            0 => self.bytes() == o.bytes(),
            equals => {
                self.bytes()[self.local..] == o.bytes()[o.local..]
                    && call(equals, 0, 0, &[self.data, o.data, self.local as u64]).ints[0] & 1 != 0
            }
        }
    }
}

impl Hash for Args {
    fn hash<H: Hasher>(&self, h: &mut H) {
        match self.witness(3) {
            0 => self.bytes().hash(h),
            f => call(f, 0, 0, &[self.data, self.local as u64]).ints[0].hash(h),
        }
    }
}

impl Drop for Args {
    fn drop(&mut self) {
        if self.data != 0 {
            match self.witness(0) {
                0 => {}
                f => {
                    call(f, 0, 0, &[self.data, self.local as u64]);
                }
            }
            dealloc(self.data);
        }
    }
}

#[derive(Clone)]
enum Body {
    Stored { class: bool, mutable: bool, offset: u64 },
    Computed { id_kind: u32, id: u64, getter: u64, setter: u64, mutating: bool, args: Option<Args> },
    OptionalChain,
    OptionalWrap,
    OptionalForce,
}

#[derive(Clone)]
struct Component {
    body: Body,
    /// Type of the value this component produces.
    ty: u64,
}

impl Component {
    /// Mutation through this component goes to a reference: what precedes it is only read.
    fn mutates_reference(&self) -> bool {
        match self.body {
            Body::Stored { class, mutable, .. } => class && mutable,
            Body::Computed { setter, mutating, .. } => setter != 0 && !mutating,
            _ => false,
        }
    }
}

impl PartialEq for Component {
    fn eq(&self, o: &Component) -> bool {
        self.ty == o.ty
            && match (&self.body, &o.body) {
                (Body::Stored { class: a, offset: x, .. }, Body::Stored { class: b, offset: y, .. }) => (a, x) == (b, y),
                (Body::Computed { id_kind: a, id: x, args: p, .. }, Body::Computed { id_kind: b, id: y, args: q, .. }) => {
                    (a, x, p) == (b, y, q)
                }
                (a, b) => std::mem::discriminant(a) == std::mem::discriminant(b),
            }
    }
}

impl Hash for Component {
    fn hash<H: Hasher>(&self, h: &mut H) {
        std::mem::discriminant(&self.body).hash(h);
        match &self.body {
            Body::Stored { offset, .. } => offset.hash(h),
            Body::Computed { id_kind, id, args, .. } => (id_kind, id, args).hash(h),
            _ => {}
        }
    }
}

struct KeyPath {
    root: u64,
    value: u64,
    class: Class,
    components: Vec<Component>,
}

// --- The key path classes ---

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Class {
    Any,
    Partial,
    ReadOnly,
    Writable,
    ReferenceWritable,
}

const CLASSES: [(Class, &str, u16); 5] = [
    (Class::Any, "AnyKeyPath", 0),
    (Class::Partial, "PartialKeyPath", 1),
    (Class::ReadOnly, "KeyPath", 2),
    (Class::Writable, "WritableKeyPath", 2),
    (Class::ReferenceWritable, "ReferenceWritableKeyPath", 2),
];

fn class_descriptors() -> &'static [u64; 5] {
    static D: OnceLock<[u64; 5]> = OnceLock::new();
    D.get_or_init(|| {
        let swift = gtype::module_descriptor("Swift");
        CLASSES.map(|(_, name, params)| {
            let d = gtype::class_descriptor(swift, name, params, &[], class_metadata_for);
            let key = format!("s{}{name}C", name.len());
            metadata::register_host_generic_name(&key, d as *const c_void);
            if params == 0 {
                metadata::register_mangled_type(&key, gtype::instantiate(d, &[]) as *const c_void);
            }
            d
        })
    })
}

/// Metadata of one key path class, below the class it derives from.
fn class_metadata_for(desc: *const c_void, args: &[usize]) -> *const c_void {
    let args: Vec<*const c_void> = args.iter().map(|&a| a as *const c_void).collect();
    let md = crate::generic_class::allocate(desc as usize, args.as_ptr(), args.len(), 0, 0);
    unsafe { *((md + 0x30) as *mut u32) = std::mem::size_of::<SwiftKeyPathObject>() as u32 };
    heap::register_heap_destroyer(md as *const c_void, |obj| {
        let kp = obj as *mut SwiftKeyPathObject;
        unsafe {
            drop(Box::from_raw((*kp).path));
            (*kp).path = std::ptr::null_mut();
        }
    });
    key_path_classes().lock().unwrap().insert(md as u64);
    md as *const c_void
}

fn key_path_classes() -> &'static Mutex<std::collections::HashSet<u64>> {
    static S: OnceLock<Mutex<std::collections::HashSet<u64>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(std::collections::HashSet::new()))
}

fn class_metadata(class: Class, root: u64, value: u64) -> u64 {
    let i = CLASSES.iter().position(|c| c.0 == class).unwrap();
    let md = gtype::instantiate(class_descriptors()[i], &[root, value][..CLASSES[i].2 as usize]);
    if i > 0 && rd64(md + 8) == 0 {
        wr64(md + 8, class_metadata(CLASSES[i - 1].0, root, value));
    }
    md
}

fn is_host_key_path(p: u64) -> bool {
    p >= 0x10000 && heap::is_swift_allocated_object(p as *const c_void) && key_path_classes().lock().unwrap().contains(&rd64(p))
}

fn is_external_key_path(p: u64) -> bool {
    if p < 0x10000 || p >= 0x0000_8000_0000_0000 || (p & 7) != 0 {
        return false;
    }
    let ext = crate::stdlib::external_stdlib();
    if ext.keypath_descs[0] == 0 {
        return false;
    }
    let mut cls = rd64(p);
    for _ in 0..8 {
        if cls < 0x10000 || cls >= 0x0000_8000_0000_0000 || (cls & 7) != 0 {
            return false;
        }
        let d = descriptor_of(cls);
        if d != 0 && ext.keypath_descs.contains(&d) {
            return true;
        }
        let sup = rd64(cls + 8);
        if sup == 0 || sup == cls {
            break;
        }
        cls = sup;
    }
    false
}

/// Whether `p` is a key path object (either host-built or created by Apple's `libswiftCore.dylib`).
pub fn is_key_path(p: u64) -> bool {
    is_host_key_path(p) || is_external_key_path(p)
}

fn object<'a>(kp: u64) -> &'a SwiftKeyPathObject {
    if !is_host_key_path(kp) {
        fatal(&format!("{kp:#x} is not a key path"));
    }
    unsafe { &*(kp as *const SwiftKeyPathObject) }
}
fn path<'a>(kp: u64) -> &'a KeyPath {
    unsafe { &*object(kp).path }
}

fn external_root_and_value(kp: u64) -> Option<(u64, u64)> {
    if !is_external_key_path(kp) {
        return None;
    }
    let f = crate::stdlib::external_stdlib().keypath_root_and_value;
    if f == 0 {
        return None;
    }
    let r = call(f, rd64(kp), 0, &[]);
    Some((r.ints[0], r.ints[1]))
}

/// `Root` of a `KeyPath<Root, Value>` object. Functions generic over the types of a key path
/// argument get them from the object: callers do not pass them.
pub fn root_type(kp: u64) -> u64 {
    if let Some((root, _)) = external_root_and_value(kp) {
        return root;
    }
    path(kp).root
}
/// `Value` of a `KeyPath<Root, Value>` object.
pub fn value_type(kp: u64) -> u64 {
    if let Some((_, value)) = external_root_and_value(kp) {
        return value;
    }
    path(kp).value
}
/// `value_type` for callers that may have been given something else, or nothing resolvable.
pub fn leaf_type(kp: usize) -> Option<usize> {
    is_key_path(kp as u64).then(|| value_type(kp as u64) as usize).filter(|&t| t != 0)
}
/// The Objective-C name of a key path to `@objc` properties.
pub fn kvc_string(kp: u64) -> Option<String> {
    if is_external_key_path(kp) {
        let f = crate::stdlib::external_stdlib().keypath_kvc_string;
        if f != 0 {
            let r = call(f, kp, 0, &[]);
            if r.ints[1] != 0 {
                let s = crate::stdlib::SwiftString {
                    count_and_flags: r.ints[0],
                    object: r.ints[1],
                };
                let text = s.to_utf8_string();
                crate::heap::swift_bridgeObjectRelease(r.ints[1] as *mut c_void);
                return Some(text);
            }
        }
        return None;
    }
    let s = object(kp).kvc;
    (s != 0).then(|| unsafe { std::ffi::CStr::from_ptr(s as *const std::ffi::c_char) }.to_string_lossy().into_owned())
}

fn new_object(pattern: u64, args: u64, kvc: u64, p: KeyPath) -> u64 {
    let obj = alloc_object(class_metadata(p.class, p.root, p.value), std::mem::size_of::<SwiftKeyPathObject>());
    let o = obj as *mut SwiftKeyPathObject;
    unsafe {
        (*o).pattern = pattern as *const c_void;
        (*o).args = args as *const c_void;
        (*o).kvc = kvc;
        (*o).path = Box::into_raw(Box::new(p));
    }
    obj
}

// --- Instantiating a pattern ---

struct Reader {
    cur: u64,
    end: u64,
}
impl Reader {
    /// Address of the next 32-bit field, which is consumed.
    fn field(&mut self) -> u64 {
        if self.cur + 4 > self.end {
            fatal("malformed key path pattern");
        }
        self.cur += 4;
        self.cur - 4
    }
    fn u32(&mut self) -> u32 {
        rd32(self.field())
    }
}

struct Env {
    generic: GenericEnv,
    arguments: u64,
}
impl Env {
    /// The type a reference field names (0, reported, when it cannot be resolved).
    fn type_at(&self, field: u64) -> u64 {
        let target = rel(field);
        if target == 0 {
            return 0;
        }
        if target & 1 == 0 {
            return call(target, 0, 0, &[self.arguments]).ints[0];
        }
        let name = target & !1;
        // 0xff marks a name that starts with a symbolic reference.
        let name = if rd8(name) == 0xff { name + 1 } else { name };
        crate::type_names::resolve_in(name as usize, &self.generic) as u64
    }
}

/// How a computed component's captures are laid out and initialized.
struct ArgsPattern {
    layout: u64,
    witnesses: u64,
    initializer: u64,
}
struct ComputedPattern {
    header: u32,
    id_field: u64,
    getter: u64,
    setter: u64,
    args: Option<ArgsPattern>,
}

fn read_computed(header: u32, r: &mut Reader) -> ComputedPattern {
    let id_field = r.field();
    let getter = rel(r.field());
    let setter = if header & COMPUTED_SETTABLE != 0 { rel(r.field()) } else { 0 };
    let args = (header & COMPUTED_HAS_ARGUMENTS != 0).then(|| ArgsPattern {
        layout: rel(r.field()),
        witnesses: rel_indirectable(r.field()),
        initializer: rel(r.field()),
    });
    ComputedPattern { header, id_field, getter, setter, args }
}

fn stored(header: u32, class: bool, r: &mut Reader, base: u64) -> Body {
    let offset = match header & STORED_OFFSET_MASK {
        OFFSET_OUT_OF_LINE => r.u32() as u64,
        OFFSET_IN_METADATA => {
            if base == 0 {
                fatal("a key path needs the layout of a type that could not be resolved");
            }
            let at = base + r.u32() as u64;
            if class { rd64(at) } else { rd32(at) as u64 }
        }
        OFFSET_INDIRECT => match rel_indirectable(r.field()) {
            0 => fatal("a key path refers to a missing field offset variable"),
            // The variable is a word for a class and 32 bits for a struct.
            p => rd32(p) as u64,
        },
        o => o as u64,
    };
    Body::Stored { class, mutable: header & STORED_MUTABLE != 0, offset }
}

fn computed(p: ComputedPattern, external: &[u64], env: &Env) -> Body {
    let id_kind = p.header & (COMPUTED_ID_BY_STORED_PROPERTY | COMPUTED_ID_BY_VTABLE_OFFSET);
    let id = if id_kind != 0 {
        rd32(p.id_field) as u64
    } else {
        let target = rel(p.id_field);
        match p.header & COMPUTED_ID_RESOLUTION_MASK {
            ID_INDIRECT_POINTER => rd64(target),
            ID_FUNCTION_CALL => call(target, 0, 0, &[env.arguments]).ints[0],
            _ => target,
        }
    };
    let args = (p.args.is_some() || !external.is_empty()).then(|| {
        let (mut local, mut mask, mut witnesses) = (0usize, 7usize, 0);
        if let Some(a) = p.args.as_ref().filter(|a| a.layout != 0) {
            let l = call(a.layout, 0, 0, &[env.arguments]).ints;
            local = (l[0] as usize + l[1] as usize) & !(l[1] as usize);
            mask |= l[1] as usize;
            witnesses = a.witnesses;
        }
        let types_at = local.next_multiple_of(8);
        let size = if external.is_empty() { local } else { types_at + 8 * external.len() };
        let data = if size > 0 { alloc(size, mask) } else { 0 };
        unsafe { std::ptr::write_bytes(data as *mut u8, 0, size) };
        if let Some(a) = p.args.as_ref().filter(|a| a.initializer != 0 && local > 0) {
            call(a.initializer, 0, 0, &[env.arguments, data]);
        }
        for (i, &e) in external.iter().enumerate() {
            wr64(data + (types_at + 8 * i) as u64, e);
        }
        Args { data, size, align: mask + 1, local, witnesses }
    });
    Body::Computed { id_kind, id, getter: p.getter, setter: p.setter, mutating: p.header & COMPUTED_MUTATING != 0, args }
}

fn read_component(r: &mut Reader, base: u64, env: &Env) -> Body {
    let header = r.u32();
    match (header >> 24) & 0x7f {
        TAG_STRUCT => stored(header, false, r, base),
        TAG_CLASS => stored(header, true, r, base),
        TAG_COMPUTED => computed(read_computed(header, r), &[], env),
        TAG_OPTIONAL => match header & PAYLOAD_MASK {
            0 => Body::OptionalChain,
            1 => Body::OptionalWrap,
            2 => Body::OptionalForce,
            k => fatal(&format!("unknown optional key path component {k}")),
        },
        TAG_EXTERNAL => external(header, r, base, env),
        k => fatal(&format!("unknown key path component kind {k}")),
    }
}

/// The property descriptor (`…vpMV`) of a property whose module adds nothing to what its users
/// compiled: they reach it through its accessors.
pub static PLAIN_PROPERTY: u32 = 0;

/// A property of another module. Its property descriptor says how to reach it; when there is
/// none, or it leaves that to the user, the component compiled into the pattern does.
fn external(header: u32, r: &mut Reader, base: u64, env: &Env) -> Body {
    let descriptor = rel_indirectable(r.field());
    let arguments: Vec<u64> = (0..header & PAYLOAD_MASK).map(|_| r.field()).collect();
    let described = if descriptor != 0 { rd32(descriptor) } else { 0 };
    let kind = (described >> 24) & 0x7f;
    if !matches!(kind, TAG_STRUCT | TAG_CLASS | TAG_COMPUTED) {
        return read_component(r, base, env);
    }
    let local_header = r.u32();
    let local = match (local_header >> 24) & 0x7f {
        TAG_COMPUTED => read_computed(local_header, r).args,
        TAG_STRUCT | TAG_CLASS => {
            if local_header & STORED_OFFSET_MASK >= OFFSET_INDIRECT {
                r.field();
            }
            None
        }
        _ => None,
    };
    let mut d = Reader { cur: descriptor + 4, end: descriptor + 32 };
    match kind {
        TAG_COMPUTED => {
            let mut c = read_computed(described, &mut d);
            // The user's module knows the captures; the property's knows the accessors.
            c.args = local.or(c.args);
            let types: Vec<u64> = arguments.iter().map(|&f| env.type_at(f)).collect();
            computed(c, &types, env)
        }
        _ => stored(described, kind == TAG_CLASS, &mut d, base),
    }
}

fn class_for(components: &[Component]) -> Class {
    components.iter().fold(Class::Writable, |c, x| match x.body {
        Body::Stored { class: true, mutable: true, .. } => Class::ReferenceWritable,
        Body::Stored { mutable: true, .. } | Body::OptionalForce => c,
        Body::Computed { setter, mutating, .. } if setter != 0 => {
            if mutating { c } else { Class::ReferenceWritable }
        }
        _ => Class::ReadOnly,
    })
}

fn instantiate(pattern: u64, arguments: u64) -> u64 {
    let generic = GenericEnv::from_environment(rel(pattern + 4) as usize, arguments as *const *const c_void);
    let env = Env { generic, arguments };
    let (root, value) = (env.type_at(pattern + 8), env.type_at(pattern + 12));
    let start = pattern + PATTERN_HEADER;
    let mut r = Reader { cur: start, end: start + (rd32(pattern + 20) & PAYLOAD_MASK) as u64 };
    let mut components = Vec::new();
    let mut base = root;
    while r.cur < r.end {
        let body = read_component(&mut r, base, &env);
        let ty = if r.cur < r.end { env.type_at(r.field()) } else { value };
        components.push(Component { body, ty });
        base = ty;
    }
    let class = class_for(&components);
    new_object(pattern, arguments, rel(pattern + 16), KeyPath { root, value, class, components })
}

/// `swift_getKeyPath(pattern, arguments) -> AnyKeyPath` (+1).
pub extern "C" fn swift_getKeyPath(pattern: *const c_void, arguments: *const c_void) -> *mut SwiftHeapObject {
    let pattern = pattern as u64;
    let once = rel(pattern);
    if once == 0 {
        return instantiate(pattern, arguments as u64) as *mut SwiftHeapObject;
    }
    // One shared instance; callers leave `arguments` undefined.
    let cell = unsafe { &*(once as *const AtomicU64) };
    let mut kp = cell.load(Ordering::Acquire);
    if kp == 0 {
        let new = instantiate(pattern, 0);
        kp = match cell.compare_exchange(0, new, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => new,
            Err(winner) => {
                release(new);
                winner
            }
        };
    }
    retain(kp) as *mut SwiftHeapObject
}

// --- Projection ---

/// A value a computed component produced on the way.
struct Temp {
    p: u64,
    ty: u64,
}
impl Temp {
    fn new(ty: u64) -> Temp {
        if ty == 0 {
            fatal("a key path goes through a type that could not be resolved");
        }
        Temp { p: alloc(size_of(ty).max(8), align_mask_of(ty)), ty }
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        destroy(self.ty, self.p);
        dealloc(self.p);
    }
}

fn call_getter(getter: u64, args: &Option<Args>, base: u64, out: u64) {
    let (a, n) = args.as_ref().map(|a| (a.data, a.size as u64)).unwrap_or((0, 0));
    call(getter, 0, out, &[base, a, n]);
}
fn call_setter(setter: u64, args: &Option<Args>, base: u64, new: u64) {
    let (a, n) = args.as_ref().map(|a| (a.data, a.size as u64)).unwrap_or((0, 0));
    call(setter, 0, 0, &[new, base, a, n]);
}

/// Follows one component from the value at `cur` (of type `ty`); `None` when optional
/// chaining stops at nil.
fn step(c: &Component, cur: u64, ty: u64, temps: &mut Vec<Temp>) -> Option<u64> {
    match &c.body {
        Body::Stored { class: false, offset, .. } => Some(cur + offset),
        Body::Stored { class: true, offset, .. } => Some(rd64(cur) + offset),
        Body::Computed { getter, args, .. } => {
            let t = Temp::new(c.ty);
            call_getter(*getter, args, cur, t.p);
            temps.push(t);
            temps.last().map(|t| t.p)
        }
        Body::OptionalChain | Body::OptionalForce => {
            if !is_nil(generic_arg(ty, 0), cur) {
                return Some(cur);
            }
            if matches!(c.body, Body::OptionalForce) {
                fatal("unexpectedly found nil while unwrapping an Optional value");
            }
            None
        }
        Body::OptionalWrap => {
            let (t, wrapped) = (Temp::new(c.ty), generic_arg(c.ty, 0));
            init_copy(wrapped, t.p, cur);
            store_nil(wrapped, t.p, false);
            temps.push(t);
            temps.last().map(|t| t.p)
        }
    }
}

fn walk(root: u64, k: &KeyPath, temps: &mut Vec<Temp>) -> Option<u64> {
    let (mut cur, mut ty) = (root, k.root);
    for c in &k.components {
        cur = step(c, cur, ty, temps)?;
        ty = c.ty;
    }
    Some(cur)
}

/// Initializes `out` with `root[keyPath: kp]`; `root` is the address of the root value.
pub fn get(out: u64, root: u64, kp: u64) {
    if is_external_key_path(kp) {
        let f = crate::stdlib::external_stdlib().get_at_keypath;
        if f != 0 {
            call(f, 0, out, &[root, kp]);
            return;
        }
    }
    let k = path(kp);
    // A single computed component writes straight into the result.
    if let [Component { body: Body::Computed { getter, args, .. }, .. }] = k.components.as_slice() {
        return call_getter(*getter, args, root, out);
    }
    if k.value == 0 {
        fatal("a key path's value type could not be resolved");
    }
    let mut temps = Vec::new();
    match walk(root, k, &mut temps) {
        Some(p) => init_copy(k.value, out, p),
        // Only a path through `?` can stop early, and its value is optional.
        None => store_nil(generic_arg(k.value, 0), out, true),
    }
    while temps.pop().is_some() {}
}

/// An open mutation: temporaries hold the values of computed components until `finish`.
struct Access {
    addr: u64,
    /// The temporary, and for one to write back its component and base address.
    steps: Vec<(Temp, Option<(usize, u64)>)>,
    kp: u64,
}
impl Access {
    fn open(root: u64, kp: u64, upto: usize) -> Access {
        let k = path(kp);
        let first_mutable = k.components.iter().rposition(Component::mutates_reference).unwrap_or(0);
        let (mut cur, mut ty) = (root, k.root);
        let mut steps = Vec::new();
        for (i, c) in k.components[..upto].iter().enumerate() {
            let mut temps = Vec::new();
            let Some(p) = step(c, cur, ty, &mut temps) else { fatal("an optional chain cannot be written through") };
            for t in temps {
                let back = i >= first_mutable && matches!(c.body, Body::Computed { setter, .. } if setter != 0);
                steps.push((t, back.then_some((i, cur))));
            }
            (cur, ty) = (p, c.ty);
        }
        Access { addr: cur, steps, kp }
    }
    fn finish(mut self) {
        let k = path(self.kp);
        while let Some((t, back)) = self.steps.pop() {
            if let Some((i, base)) = back {
                if let Body::Computed { setter, args, .. } = &k.components[i].body {
                    // The setter takes the value over.
                    call_setter(*setter, args, base, t.p);
                    dealloc(t.p);
                    std::mem::forget(t);
                }
            }
        }
    }
}

/// `root[keyPath: kp] = value`, consuming the value at `new`.
pub fn set(root: u64, kp: u64, new: u64) {
    if is_external_key_path(kp) {
        let ext = crate::stdlib::external_stdlib();
        let d = descriptor_of(rd64(kp));
        let f = if d == ext.keypath_descs[4] && ext.set_at_ref_writable_keypath != 0 {
            ext.set_at_ref_writable_keypath
        } else {
            ext.set_at_writable_keypath
        };
        if f != 0 {
            call(f, 0, 0, &[root, kp, new]);
            return;
        }
    }
    let k = path(kp);
    if let Some(Component { body: Body::Computed { setter, args, .. }, .. }) = k.components.last() {
        let a = Access::open(root, kp, k.components.len() - 1);
        call_setter(*setter, args, a.addr, new);
        return a.finish();
    }
    let a = Access::open(root, kp, k.components.len());
    destroy(k.value, a.addr);
    init_take(k.value, a.addr, new);
    a.finish();
}

/// Reads the value at `kp` from the root value at `root` into uninitialized `dst`; false when
/// `kp` is not a key path.
pub fn read(kp: usize, root: usize, _root_is_object: bool, dst: usize, _value_type: usize) -> bool {
    let ok = is_key_path(kp as u64);
    if ok {
        get(dst as u64, root as u64, kp as u64);
    }
    ok
}

/// Writes the value at `src` through `kp`. The value is consumed when the write succeeds (it
/// stays the caller's otherwise: `kp` is not a writable key path).
pub fn write(kp: usize, root: usize, _root_is_object: bool, src: usize, _value_type: usize) -> bool {
    let ok = if is_host_key_path(kp as u64) {
        matches!(path(kp as u64).class, Class::Writable | Class::ReferenceWritable)
    } else if is_external_key_path(kp as u64) {
        let ext = crate::stdlib::external_stdlib();
        let d = descriptor_of(rd64(kp as u64));
        d == ext.keypath_descs[3] || d == ext.keypath_descs[4]
    } else {
        false
    };
    if ok {
        set(root as u64, kp as u64, src as u64);
    }
    ok
}

// --- Runtime entry points ---

/// `swift_getAtKeyPath(&root, keyPath) -> @out Value`
extern "C" fn get_at(f: &mut SwiftFrame) {
    get(f.indirect, f.arg(0), f.arg(1));
}
crate::swift_entry!(obuntu_aot_kp_get, get_at);

/// `swift_getAtPartialKeyPath(&root, keyPath) -> @out Any`
extern "C" fn get_at_partial(f: &mut SwiftFrame) {
    let (out, kp) = (f.indirect, f.arg(1));
    let ty = value_type(kp);
    if metadata::metadata_is_non_inline(ty as *const c_void) {
        let b = crate::stdlib::swift_allocBox(ty as *const c_void);
        wr64(out, b.object as u64);
        get(b.buffer as u64, f.arg(0), kp);
    } else {
        get(out, f.arg(0), kp);
    }
    wr64(out + 24, ty);
}
crate::swift_entry!(obuntu_aot_kp_get_partial, get_at_partial);

extern "C" fn set_at(root: u64, kp: u64, new: u64) {
    set(root, kp, new);
}

/// What an accessor coroutine returns: where to resume it, and the yielded address.
#[repr(C)]
struct Yield {
    resume: u64,
    address: u64,
}

extern "C" fn read_resume(buffer: u64, _abort: u64) {
    let mut temps = unsafe { Box::from_raw(rd64(buffer) as *mut Vec<Temp>) };
    while temps.pop().is_some() {}
}
/// `swift_readAtKeyPath(buffer, &root, keyPath)`: yields the address of the value.
extern "C" fn read_at(buffer: u64, root: u64, kp: u64) -> Yield {
    let k = path(kp);
    let mut temps = Vec::new();
    let address = walk(root, k, &mut temps).unwrap_or_else(|| {
        let t = Temp::new(k.value);
        store_nil(generic_arg(k.value, 0), t.p, true);
        temps.push(t);
        temps[temps.len() - 1].p
    });
    wr64(buffer, Box::into_raw(Box::new(temps)) as u64);
    Yield { resume: read_resume as *const () as u64, address }
}

extern "C" fn modify_resume(buffer: u64, _abort: u64) {
    unsafe { Box::from_raw(rd64(buffer) as *mut Access) }.finish();
}
/// `swift_modifyAtWritableKeyPath(buffer, &root, keyPath)`: yields mutable storage.
extern "C" fn modify_at(buffer: u64, root: u64, kp: u64) -> Yield {
    let a = Access::open(root, kp, path(kp).components.len());
    let address = a.addr;
    wr64(buffer, Box::into_raw(Box::new(a)) as u64);
    Yield { resume: modify_resume as *const () as u64, address }
}

// --- Appending, equality, hashing ---

fn append(root: u64, leaf: u64) -> u64 {
    let (a, b) = (path(root), path(leaf));
    let class = match (a.class, b.class) {
        (_, Class::ReferenceWritable) => Class::ReferenceWritable,
        (Class::ReadOnly, _) | (_, Class::ReadOnly) => Class::ReadOnly,
        (c, _) => c,
    };
    let components = a.components.iter().chain(&b.components).cloned().collect();
    let kvc = match (kvc_string(root), kvc_string(leaf)) {
        (Some(x), Some(y)) => interned_name(format!("{x}.{y}")),
        (None, Some(_)) if a.components.is_empty() => object(leaf).kvc,
        (Some(_), None) if b.components.is_empty() => object(root).kvc,
        _ => 0,
    };
    new_object(0, 0, kvc, KeyPath { root: a.root, value: b.value, class, components })
}

fn interned_name(s: String) -> u64 {
    static T: OnceLock<Mutex<HashMap<String, u64>>> = OnceLock::new();
    let mut t = T.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap();
    *t.entry(s.clone()).or_insert_with(|| std::ffi::CString::new(s).map(|c| c.into_raw() as u64).unwrap_or(0))
}

/// `_AppendKeyPath.appending(path:)` where `Self: KeyPath`: the constraint makes `Self` a
/// class, so self is the root path itself; arg0 = the leaf path.
extern "C" fn appending(f: &mut SwiftFrame) {
    f.ret1(append(f.self_, f.arg(0)));
}
crate::swift_entry!(obuntu_aot_kp_append, appending);

pub fn equals(a: u64, b: u64) -> bool {
    a == b || (a != 0 && b != 0 && rd64(a) == rd64(b) && path(a).components == path(b).components)
}

fn hash_of(kp: u64) -> u64 {
    let mut h = DefaultHasher::new();
    (path(kp).root, path(kp).value, &path(kp).components).hash(&mut h);
    h.finish()
}

/// One number per distinct key path: equal key paths made from different patterns share it.
pub fn identity(kp: u64) -> u64 {
    static T: OnceLock<Mutex<HashMap<u64, Vec<u64>>>> = OnceLock::new();
    let hash = hash_of(kp);
    let mut t = T.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap();
    let bucket = t.entry(hash).or_default();
    if let Some(&k) = bucket.iter().find(|&&k| equals(k, kp)) {
        return k;
    }
    // Kept, so its address stays its own.
    bucket.push(retain(kp));
    kp
}

/// `AnyKeyPath.==`
extern "C" fn key_path_eq(f: &mut SwiftFrame) {
    f.ret1(equals(f.arg(0), f.arg(1)) as u64);
}
crate::swift_entry!(obuntu_aot_kp_eq, key_path_eq);
/// Witnesses take the operands and `self` by address.
extern "C" fn eq_witness(f: &mut SwiftFrame) {
    f.ret1(equals(rd64(f.arg(0)), rd64(f.arg(1))) as u64);
}
crate::swift_entry!(obuntu_aot_kp_eq_w, eq_witness);
extern "C" fn hash_into_witness(f: &mut SwiftFrame) {
    crate::hasher::hasher_mix_u64(f.arg(0) as *mut _, hash_of(rd64(f.self_)));
}
crate::swift_entry!(obuntu_aot_kp_hash_into_w, hash_into_witness);
extern "C" fn hash_value_witness(f: &mut SwiftFrame) {
    f.ret1(crate::hasher::hash_u64(0, hash_of(rd64(f.self_))));
}
crate::swift_entry!(obuntu_aot_kp_hash_value_w, hash_value_witness);
extern "C" fn raw_hash_witness(f: &mut SwiftFrame) {
    f.ret1(crate::hasher::hash_u64(f.arg(0), hash_of(rd64(f.self_))));
}
crate::swift_entry!(obuntu_aot_kp_raw_hash_w, raw_hash_witness);

extern "C" fn any_key_path_accessor(_request: usize) -> MetadataResponse {
    MetadataResponse { value: class_metadata(Class::Any, 0, 0) as *const c_void, state: 0 }
}
extern "C" fn class_accessor<const I: usize>(_request: usize, root: u64, value: u64) -> MetadataResponse {
    MetadataResponse { value: class_metadata(CLASSES[I].0, root, value) as *const c_void, state: 0 }
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    let d = class_descriptors();
    // `…Mo`: where a class's own members (its generic arguments) start, and its extents.
    static MEMBERS: [usize; 3] = [crate::generic_class::HEADER_BYTES, 2, 12];
    let bounds = MEMBERS.as_ptr() as usize;
    let eq: &'static [usize; 2] = Box::leak(Box::new([0, crate::swift_entry_addr!(obuntu_aot_kp_eq_w)]));
    let hash: &'static [usize; 5] = Box::leak(Box::new([
        0,
        eq.as_ptr() as usize,
        crate::swift_entry_addr!(obuntu_aot_kp_hash_value_w),
        crate::swift_entry_addr!(obuntu_aot_kp_hash_into_w),
        crate::swift_entry_addr!(obuntu_aot_kp_raw_hash_w),
    ]));
    syms.extend([
        ("_swift_getKeyPath", swift_getKeyPath as *const () as usize),
        ("_swift_getAtKeyPath", crate::swift_entry_addr!(obuntu_aot_kp_get)),
        ("_swift_getAtPartialKeyPath", crate::swift_entry_addr!(obuntu_aot_kp_get_partial)),
        ("_swift_setAtWritableKeyPath", set_at as *const () as usize),
        ("_swift_setAtReferenceWritableKeyPath", set_at as *const () as usize),
        ("_swift_readAtKeyPath", read_at as *const () as usize),
        ("_swift_modifyAtWritableKeyPath", modify_at as *const () as usize),
        ("_swift_modifyAtReferenceWritableKeyPath", modify_at as *const () as usize),
        ("_$ss10AnyKeyPathC2eeoiySbAB_ABtFZ", crate::swift_entry_addr!(obuntu_aot_kp_eq)),
        ("_$ss10AnyKeyPathCSQsWP", eq.as_ptr() as usize),
        ("_$ss10AnyKeyPathCSHsWP", hash.as_ptr() as usize),
        (
            "_$ss14_AppendKeyPathPsE9appending4paths0bC0Cyqd__qd_1_GAFyqd_0_qd_1_G_tAFyqd__qd_0_GRbzr1_lF",
            crate::swift_entry_addr!(obuntu_aot_kp_append),
        ),
        ("_$ss10AnyKeyPathCMn", d[0] as usize),
        ("_$ss10AnyKeyPathCMa", any_key_path_accessor as *const () as usize),
        ("_$ss14PartialKeyPathCMn", d[1] as usize),
        ("_$ss14PartialKeyPathCMo", bounds),
        ("_$ss14PartialKeyPathCMa", class_accessor::<1> as *const () as usize),
        ("_$ss7KeyPathCMn", d[2] as usize),
        ("_$ss7KeyPathCMo", bounds),
        ("_$ss7KeyPathCMa", class_accessor::<2> as *const () as usize),
        ("_$ss15WritableKeyPathCMn", d[3] as usize),
        ("_$ss15WritableKeyPathCMo", bounds),
        ("_$ss15WritableKeyPathCMa", class_accessor::<3> as *const () as usize),
        ("_$ss24ReferenceWritableKeyPathCMn", d[4] as usize),
        ("_$ss24ReferenceWritableKeyPathCMo", bounds),
        ("_$ss24ReferenceWritableKeyPathCMa", class_accessor::<4> as *const () as usize),
    ]);
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::arena;

    /// A key path pattern from its type names and component words. A component word that
    /// refers to something is given as `Err(address)`, relative to itself.
    pub(crate) fn pattern(root: &str, value: &str, components: &[Result<u32, u64>]) -> *const c_void {
        let name = |s: &str| {
            let p = arena::alloc(s.len() + 1, 2);
            unsafe { std::ptr::copy_nonoverlapping(s.as_ptr(), p as *mut u8, s.len()) };
            p | 1
        };
        let p = arena::alloc(24 + 4 * components.len(), 8);
        arena::set_rel(p + 8, name(root));
        arena::set_rel(p + 12, name(value));
        wr32(p + 20, 4 * components.len() as u32);
        for (i, c) in components.iter().enumerate() {
            let at = p + 24 + 4 * i as u64;
            match *c {
                Ok(w) => wr32(at, w),
                Err(target) => arena::set_rel(at, target),
            }
        }
        p as *const c_void
    }
    fn make(root: &str, value: &str, components: &[Result<u32, u64>]) -> u64 {
        swift_getKeyPath(pattern(root, value, components), std::ptr::null()) as u64
    }
    const STRUCT: u32 = TAG_STRUCT << 24;
    const CLASS: u32 = TAG_CLASS << 24;

    #[test]
    fn a_var_is_at_its_offset_whatever_its_flags() {
        let mut object = [0u64, 0, 11, 22, 33, 44];
        let root = [object.as_mut_ptr() as u64];
        // `let` and `var` at +32: the mutability flag is not part of the offset.
        for flags in [0, STORED_MUTABLE] {
            let kp = make("10Foundation4DateV", "Si", &[Ok(CLASS | flags | 32)]);
            let mut out = 0u64;
            get(&mut out as *mut u64 as u64, root.as_ptr() as u64, kp);
            assert_eq!(out, 33);
            assert_eq!((root_type(kp), value_type(kp)), (known_type("10Foundation4DateV"), known_type("Si")));
        }
        let kp = make("10Foundation4DateV", "Si", &[Ok(CLASS | STORED_MUTABLE | 32)]);
        let mut new = 99u64;
        assert!(write(kp as usize, root.as_ptr() as usize, true, &mut new as *mut u64 as usize, 0));
        assert_eq!(object, [0, 0, 11, 22, 99, 44], "nothing else changes");
        let read_only = make("10Foundation4DateV", "Si", &[Ok(CLASS | 32)]);
        assert!(!write(read_only as usize, root.as_ptr() as usize, true, &mut new as *mut u64 as usize, 0));
    }

    #[test]
    fn offsets_kept_elsewhere_are_followed() {
        let object = [0u64, 0, 11, 22, 33, 44];
        let root = [object.as_ptr() as u64];
        let value = |components: &[Result<u32, u64>]| {
            let mut out = 0u64;
            get(&mut out as *mut u64 as u64, root.as_ptr() as u64, make("Si", "Si", components));
            out
        };
        assert_eq!(value(&[Ok(CLASS | OFFSET_OUT_OF_LINE), Ok(24)]), 22);
        let variable = arena::alloc(8, 8);
        wr64(variable, 40);
        assert_eq!(value(&[Ok(CLASS | OFFSET_INDIRECT | STORED_MUTABLE), Err(variable)]), 44);
    }

    #[test]
    fn steps_through_references_structs_and_optionals() {
        // outer object +16 -> inner object? ; inner +24 -> (Int, Int) ; second element
        let inner = [0u64, 0, 0, 5, 6];
        let mut outer = [0u64, 0, inner.as_ptr() as u64];
        let root = [outer.as_mut_ptr() as u64];
        let ty = |s: &str| {
            let p = arena::alloc(s.len() + 1, 2);
            unsafe { std::ptr::copy_nonoverlapping(s.as_ptr(), p as *mut u8, s.len()) };
            Err(p | 1)
        };
        let object = "s10AnyKeyPathC";
        let _ = class_descriptors();
        let kp = make(object, "SiSg", &[
            Ok(CLASS | STORED_MUTABLE | 16),
            ty("s10AnyKeyPathCSg"),
            Ok(TAG_OPTIONAL << 24),
            ty(object),
            Ok(CLASS | STORED_MUTABLE | 24),
            ty("Si_Sit"),
            Ok(STRUCT | STORED_MUTABLE | 8),
            ty("Si"),
            Ok(TAG_OPTIONAL << 24 | 1),
        ]);
        let mut out = [9u64; 2];
        get(out.as_mut_ptr() as u64, root.as_ptr() as u64, kp);
        assert_eq!((out[0], out[1] as u8), (6, 0));
        wr64(outer.as_mut_ptr() as u64 + 16, 0);
        get(out.as_mut_ptr() as u64, root.as_ptr() as u64, kp);
        assert_eq!(out[1] as u8, 1, "nil");
    }

    extern "C" fn getter(f: &mut SwiftFrame) {
        wr64(f.indirect, rd64(f.arg(0)) * 2);
    }
    crate::swift_entry!(obuntu_aot_kp_test_getter, getter);
    extern "C" fn setter(f: &mut SwiftFrame) {
        wr64(f.arg(1), rd64(f.arg(0)) / 2);
    }
    crate::swift_entry!(obuntu_aot_kp_test_setter, setter);

    #[test]
    fn computed_properties_call_their_accessors_and_equal_paths_share_an_identity() {
        let (g, s) = (crate::swift_entry_addr!(obuntu_aot_kp_test_getter), crate::swift_entry_addr!(obuntu_aot_kp_test_setter));
        let build = || {
            make("Si", "Si", &[
                Ok(TAG_COMPUTED << 24 | COMPUTED_SETTABLE | COMPUTED_MUTATING),
                Err(g as u64),
                Err(g as u64),
                Err(s as u64),
            ])
        };
        let (a, b) = (build(), build());
        assert_ne!(a, b);
        assert!(equals(a, b));
        assert_eq!(identity(a), identity(b));
        assert_ne!(identity(a), identity(make("Si", "Si", &[Ok(STRUCT)])));
        let (mut root, mut out, mut new) = (21u64, 0u64, 10u64);
        get(&mut out as *mut u64 as u64, &root as *const u64 as u64, a);
        assert_eq!(out, 42);
        set(&mut root as *mut u64 as u64, a, &mut new as *mut u64 as u64);
        assert_eq!(root, 5);
        // Appending composes: `\.self.first`-style struct field, then the computed property.
        let field = make("Si_Sit", "Si", &[Ok(STRUCT | STORED_MUTABLE | 8)]);
        let both = append(field, a);
        let pair = [1u64, 4];
        get(&mut out as *mut u64 as u64, pair.as_ptr() as u64, both);
        assert_eq!(out, 8);
        assert_eq!(path(both).class, Class::Writable);
        assert_eq!((root_type(both), value_type(both)), (root_type(field), known_type("Si")));
        heap::swift_release(both as *mut SwiftHeapObject);
    }

    #[test]
    fn key_path_classes_carry_their_types_and_inherit() {
        let kp = make("Si", "SS", &[Ok(CLASS | STORED_MUTABLE | 16)]);
        let md = rd64(kp);
        assert_eq!((generic_arg(md, 0), generic_arg(md, 1)), (known_type("Si"), known_type("SS")));
        let mut names = Vec::new();
        let mut m = md;
        while m != 0 {
            names.push(crate::type_names::descriptor_name(descriptor_of(m) as usize).unwrap());
            m = rd64(m + 8);
        }
        assert_eq!(names, ["ReferenceWritableKeyPath", "WritableKeyPath", "KeyPath", "PartialKeyPath", "AnyKeyPath"]);
    }
}
