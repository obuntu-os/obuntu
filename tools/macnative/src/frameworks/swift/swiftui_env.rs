//! SwiftUI's environment: `EnvironmentValues` as a copy-on-write map of entries, the values
//! views see while their bodies are evaluated, `.environment(_:_:)` / `.transformEnvironment`
//! writes applied to the subtree below them, `@Environment` reads, app-defined
//! `EnvironmentKey`s with their own default values, and the built-in values read from the system.
//!
//! An `EnvironmentValues` value is one word: a counted pointer to an immutable [`Env`]. Writing
//! makes the value unique first, exactly like a copy-on-write struct.

use super::abi::{self, rd64, wr64, Frame};
use super::{conformance, desc, generic, keypath, metadata, protocols, stdlib};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

/// One environment entry: a value of type `ty` stored at `buf`.
struct Entry {
    ty: u64,
    buf: u64,
}

impl Entry {
    fn new(ty: u64, src: u64, take: bool) -> Entry {
        let size = metadata::size_of(ty).max(8);
        let buf = super::heap::swift_slowAlloc(size, metadata::align_mask_of(ty).max(7));
        if take {
            metadata::vwt_init_with_take(ty, buf, src);
        } else {
            metadata::vwt_init_with_copy(ty, buf, src);
        }
        Entry { ty, buf }
    }
}
impl Clone for Entry {
    fn clone(&self) -> Entry {
        Entry::new(self.ty, self.buf, false)
    }
}
impl Drop for Entry {
    fn drop(&mut self) {
        metadata::vwt_destroy(self.ty, self.buf);
        super::heap::swift_slowDealloc(self.buf, 0, 0);
    }
}

#[derive(Clone, Default)]
pub(crate) struct Env {
    entries: HashMap<u64, Entry>,
}
// Entries are only touched under the evaluation that owns them.
unsafe impl Send for Env {}
unsafe impl Sync for Env {}

fn root_env() -> u64 {
    static R: OnceLock<usize> = OnceLock::new();
    *R.get_or_init(|| Arc::into_raw(Arc::new(Env::default())) as usize) as u64
}

fn retain(w: u64) -> u64 {
    if w >= 0x1000 {
        unsafe { Arc::increment_strong_count(w as *const Env) };
    }
    w
}
fn release(w: u64) {
    if w >= 0x1000 {
        unsafe { Arc::decrement_strong_count(w as *const Env) };
    }
}
fn env_of(w: u64) -> &'static Env {
    unsafe { &*((if w >= 0x1000 { w } else { root_env() }) as *const Env) }
}

/// Makes the `EnvironmentValues` at `slot` uniquely owned and returns its map for writing.
fn env_mut(slot: u64) -> &'static mut Env {
    let w = rd64(slot);
    let w = if w >= 0x1000 { w } else { retain(root_env()) };
    let mut arc = unsafe { Arc::from_raw(w as *const Env) };
    Arc::make_mut(&mut arc);
    let p = Arc::into_raw(arc) as u64;
    wr64(slot, p);
    unsafe { &mut *(p as *mut Env) }
}

// ---------------------------------------------------------------- value witnesses

extern "C" fn vw_copy(dst: u64, src: u64, _md: u64) -> u64 {
    wr64(dst, retain(rd64(src)));
    dst
}
extern "C" fn vw_destroy(p: u64, _md: u64) {
    release(rd64(p));
}
extern "C" fn vw_assign_copy(dst: u64, src: u64, _md: u64) -> u64 {
    let old = rd64(dst);
    wr64(dst, retain(rd64(src)));
    release(old);
    dst
}
extern "C" fn vw_take(dst: u64, src: u64, _md: u64) -> u64 {
    wr64(dst, rd64(src));
    dst
}
extern "C" fn vw_assign_take(dst: u64, src: u64, _md: u64) -> u64 {
    let old = rd64(dst);
    wr64(dst, rd64(src));
    release(old);
    dst
}

/// Value witnesses of `EnvironmentValues`.
pub fn env_vwt() -> u64 {
    static V: OnceLock<u64> = OnceLock::new();
    *V.get_or_init(|| {
        let mut s = metadata::pod_spec(8, 7);
        s.copy = vw_copy as usize as u64;
        s.destroy = vw_destroy as usize as u64;
        s.assign_copy = vw_assign_copy as usize as u64;
        s.take = vw_take as usize as u64;
        s.assign_take = vw_assign_take as usize as u64;
        s.flags_extra = metadata::F_NON_POD;
        metadata::make_vwt(s)
    })
}

// ---------------------------------------------------------------- the environment during evaluation

thread_local! {
    static STACK: RefCell<Vec<u64>> = const { RefCell::new(Vec::new()) };
}

/// The environment the views being evaluated see (+0).
pub fn current() -> u64 {
    STACK.with(|s| s.borrow().last().copied()).unwrap_or_else(root_env)
}

/// Evaluates `f` with `env` (taken, +1) as the current environment.
pub fn with_env<R>(env: u64, f: impl FnOnce() -> R) -> R {
    STACK.with(|s| s.borrow_mut().push(env));
    let r = f();
    let e = STACK.with(|s| s.borrow_mut().pop());
    if let Some(e) = e {
        release(e);
    }
    r
}

/// A copy (+1) of the current environment with `kp` set to the value at `value` (copied).
pub fn writing(kp: u64, value: u64) -> u64 {
    let mut slot = retain(current());
    if std::env::var_os("OBUNTU_MAC_DEBUG").is_some() {
        eprintln!("obuntu-mac: [env] write {}", generic::type_name(keypath::value_metadata(kp), true));
    }
    let ty = keypath::value_metadata(kp);
    if ty >= 0x1000 {
        let v = Entry::new(ty, value, false);
        keypath::set(&mut slot as *mut u64 as u64, kp, v.buf);
        // `set` consumed the value; release only the buffer.
        super::heap::swift_slowDealloc(v.buf, 0, 0);
        std::mem::forget(v);
    }
    slot
}

/// A copy (+1) of the current environment after `transform(&mut value)` for `kp`.
pub fn transforming(kp: u64, func: u64, ctx: u64) -> u64 {
    let mut slot = retain(current());
    let ty = keypath::value_metadata(kp);
    if ty >= 0x1000 && func >= 0x1000 {
        let size = metadata::size_of(ty).max(8);
        let buf = super::heap::swift_slowAlloc(size, metadata::align_mask_of(ty).max(7));
        keypath::get(buf, &mut slot as *mut u64 as u64, kp);
        let mut c = abi::SwiftCall { func, self_: ctx, ..Default::default() };
        c.gpr[0] = buf;
        abi::invoke(&mut c);
        keypath::set(&mut slot as *mut u64 as u64, kp, buf);
        super::heap::swift_slowDealloc(buf, 0, 0);
    }
    slot
}

// ---------------------------------------------------------------- EnvironmentKey subscript

fn proto_environment_key() -> u64 {
    super::meta_synth::protocol_for_stem("_$s7SwiftUI14EnvironmentKey")
}

/// `K.Value` and `K.defaultValue` written to `out`.
fn key_default(k: u64, k_wt: u64, out: u64) -> u64 {
    let p = proto_environment_key();
    let base = desc::protocol_requirements_base(p);
    let value_ty = protocols::requirement("_$s5Value7SwiftUI14EnvironmentKeyPTl")
        .map(|r| conformance::swift_getAssociatedTypeWitness(0, k_wt, k, base, r).value)
        .unwrap_or(0);
    let get = super::sequence::witness(k_wt, p, "_$s7SwiftUI14EnvironmentKeyP12defaultValue0D0QzvgZTq");
    if get >= 0x1000 && out >= 0x1000 {
        let mut c = abi::SwiftCall { func: get, self_: k, indirect: out, ..Default::default() };
        c.gpr[..2].copy_from_slice(&[k, k_wt]);
        abi::invoke(&mut c);
    }
    value_ty
}

// EnvironmentValues.subscript<K: EnvironmentKey>(key: K.Type) -> K.Value  get
// (K metatype, K, K: EnvironmentKey) self=&EnvironmentValues -> indirect K.Value
extern "C" fn body_subscript_get(f: &mut Frame) {
    let (k, k_wt) = (f.arg(0), f.arg(2));
    let env = if f.self_ >= 0x1000 { rd64(f.self_) } else { 0 };
    if let Some(e) = env_of(env).entries.get(&k) {
        metadata::vwt_init_with_copy(e.ty, f.indirect, e.buf);
        return;
    }
    key_default(k, k_wt, f.indirect);
}
crate::swift_entry!(obuntu_env_subscript_get, body_subscript_get);

// EnvironmentValues.subscript<K: EnvironmentKey>(key: K.Type) -> K.Value  set
// (&newValue owned, K metatype, K, K: EnvironmentKey) self=&EnvironmentValues
extern "C" fn body_subscript_set(f: &mut Frame) {
    let (v, k, k_wt) = (f.arg(0), f.arg(1), f.arg(3));
    let probe = super::heap::swift_slowAlloc(8, 7);
    let value_ty = {
        let p = proto_environment_key();
        let base = desc::protocol_requirements_base(p);
        protocols::requirement("_$s5Value7SwiftUI14EnvironmentKeyPTl")
            .map(|r| conformance::swift_getAssociatedTypeWitness(0, k_wt, k, base, r).value)
            .unwrap_or(0)
    };
    super::heap::swift_slowDealloc(probe, 0, 0);
    if value_ty < 0x1000 {
        return;
    }
    env_mut(f.self_).entries.insert(k, Entry::new(value_ty, v, true));
}
crate::swift_entry!(obuntu_env_subscript_set, body_subscript_set);

// EnvironmentValues.init()
extern "C" fn body_env_init_empty(f: &mut Frame) {
    let w = retain(root_env());
    if f.indirect >= 0x1000 {
        wr64(f.indirect, w);
    }
    f.ret1(w);
}
crate::swift_entry!(obuntu_env_init_empty, body_env_init_empty);

// Environment<Value>.wrappedValue get   (Value) self=&Environment
// The wrapper holds the key path it was declared with (or, for `@Environment(T.self)`, the
// observable type); the value comes from the environment of the view being evaluated.
extern "C" fn body_environment_get(f: &mut Frame) {
    // passed Environment<Value> (its value is indirect), or Value itself
    let md = f.arg(0);
    let value_ty = if generic::descriptor_of(md) == super::swiftui::desc_environment() { rd64(generic::generic_args_ptr(md)) } else { md };
    if super::abi::rd8(f.self_ + metadata::size_of(value_ty).max(8) as u64) == 1 {
        // `.value`: already resolved
        metadata::vwt_init_with_copy(value_ty, f.indirect, f.self_);
        return;
    }
    let what = rd64(f.self_);
    let what = super::swiftui_ext::box_payload(what).unwrap_or(what);
    let mut env = retain(current());
    let root = &mut env as *mut u64 as u64;
    if std::env::var_os("OBUNTU_MAC_DEBUG").is_some() {
        eprintln!(
            "obuntu-mac: [env] read {} kp={} entries={}",
            generic::type_name(value_ty, true),
            keypath::is_key_path(what),
            env_of(env).entries.len()
        );
    }
    if keypath::is_key_path(what) {
        keypath::get(f.indirect, root, what);
    } else if let Some(e) = env_of(env).entries.get(&what) {
        metadata::vwt_init_with_copy(e.ty, f.indirect, e.buf);
    } else if value_ty >= 0x1000 {
        // An observable object nobody put in the environment: SwiftUI stops here too.
        abi::fatal(&format!("No Observable object of type {} found in the environment", generic::type_name(what, true)));
    }
    release(env);
}
crate::swift_entry!(obuntu_env_wrapped_get, body_environment_get);

/// `.environment(object)` for an `@Observable` object: stored under its dynamic type.
pub fn writing_object(obj_ty: u64, value: u64) -> u64 {
    let mut slot = retain(current());
    env_mut(&mut slot as *mut u64 as u64).entries.insert(obj_ty, Entry::new(obj_ty, value, false));
    slot
}

// ---------------------------------------------------------------- built-in values

#[derive(Clone, Copy)]
enum Kind {
    /// One-byte enum or Bool, in the first return register.
    Byte,
    /// CGFloat, in xmm0.
    Float,
    /// One word (a reference or an optional reference, 0 = nil).
    Word,
    /// `Int?`: (value, is_none).
    OptInt,
}

struct Builtin {
    name: &'static str,
    kind: Kind,
    default: fn() -> u64,
}

fn gsettings_bool(schema: &str, key: &str) -> Option<bool> {
    let out = std::process::Command::new("gsettings").args(["get", schema, key]).output().ok()?;
    match String::from_utf8_lossy(&out.stdout).trim() {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}
fn cached(cell: &'static OnceLock<bool>, f: impl FnOnce() -> bool) -> bool {
    *cell.get_or_init(f)
}
fn reduce_motion() -> u64 {
    static C: OnceLock<bool> = OnceLock::new();
    cached(&C, || gsettings_bool("org.gnome.desktop.interface", "enable-animations").map(|on| !on).unwrap_or(false)) as u64
}
fn screen_reader() -> u64 {
    static C: OnceLock<bool> = OnceLock::new();
    cached(&C, || gsettings_bool("org.gnome.desktop.a11y.applications", "screen-reader-enabled").unwrap_or(false)) as u64
}
fn rtl() -> u64 {
    let lang = std::env::var("LC_ALL").or_else(|_| std::env::var("LC_MESSAGES")).or_else(|_| std::env::var("LANG")).unwrap_or_default();
    ["ar", "he", "fa", "ur", "ps", "yi", "dv", "ckb", "sd", "ug"].iter().any(|p| lang.starts_with(p) && lang[p.len()..].chars().next().is_none_or(|c| !c.is_ascii_lowercase())) as u64
}
fn display_scale() -> u64 {
    crate::frameworks::appkit::main_backing_scale().to_bits()
}

fn md_two_words() -> u64 {
    static T: OnceLock<u64> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_value_type("SwiftUI", "_EnvironmentWords", false, metadata::make_vwt(metadata::pod_spec(16, 7))).1)
}
fn locale_current() -> u64 {
    super::foundation_types::current_locale_handle()
}

const BUILTINS: &[Builtin] = &[
    Builtin { name: "colorScheme", kind: Kind::Byte, default: || crate::frameworks::appkit::appearance::is_dark() as u64 },
    Builtin { name: "controlSize", kind: Kind::Byte, default: || 2 },
    Builtin { name: "isEnabled", kind: Kind::Byte, default: || 1 },
    Builtin { name: "appearsActive", kind: Kind::Byte, default: || (crate::frameworks::appkit::scene_phase() == 2) as u64 },
    Builtin { name: "layoutDirection", kind: Kind::Byte, default: rtl },
    Builtin { name: "dynamicTypeSize", kind: Kind::Byte, default: || 3 },
    Builtin { name: "imageScale", kind: Kind::Byte, default: || 1 },
    Builtin { name: "multilineTextAlignment", kind: Kind::Byte, default: || 0 },
    Builtin { name: "truncationMode", kind: Kind::Byte, default: || 1 },
    Builtin { name: "controlActiveState", kind: Kind::Byte, default: || if crate::frameworks::appkit::scene_phase() == 2 { 0 } else { 2 } },
    Builtin { name: "menuIndicatorVisibility", kind: Kind::Byte, default: || 0 },
    Builtin { name: "allowsTightening", kind: Kind::Byte, default: || 0 },
    Builtin { name: "isSearching", kind: Kind::Byte, default: || 0 },
    Builtin { name: "accessibilityReduceMotion", kind: Kind::Byte, default: reduce_motion },
    Builtin { name: "accessibilityVoiceOverEnabled", kind: Kind::Byte, default: screen_reader },
    Builtin { name: "accessibilityReduceTransparency", kind: Kind::Byte, default: || 0 },
    Builtin { name: "accessibilityShowButtonShapes", kind: Kind::Byte, default: || 0 },
    Builtin { name: "lineSpacing", kind: Kind::Float, default: || 0f64.to_bits() },
    Builtin { name: "minimumScaleFactor", kind: Kind::Float, default: || 1f64.to_bits() },
    Builtin { name: "displayScale", kind: Kind::Float, default: display_scale },
    Builtin { name: "defaultMinListRowHeight", kind: Kind::Float, default: || 24f64.to_bits() },
    Builtin { name: "lineLimit", kind: Kind::OptInt, default: || u64::MAX },
    Builtin { name: "font", kind: Kind::Word, default: || 0 },
    Builtin { name: "foregroundColor", kind: Kind::Word, default: || 0 },
    Builtin { name: "accentColor", kind: Kind::Word, default: || 0 },
    Builtin { name: "tintColor", kind: Kind::Word, default: || 0 },
    Builtin { name: "locale", kind: Kind::Word, default: locale_current },
];

/// Key of a built-in value in the map (no type metadata lives this low).
fn builtin_key(i: usize) -> u64 {
    0x100 + i as u64
}

fn builtin_get(i: usize, env: u64) -> (u64, u64) {
    let b = &BUILTINS[i];
    if let Some(e) = env_of(env).entries.get(&builtin_key(i)) {
        return (rd64(e.buf), rd64(e.buf + 8));
    }
    match b.kind {
        Kind::OptInt => (0, 1),
        _ => ((b.default)(), 0),
    }
}

fn builtin_set(i: usize, slot: u64, w0: u64, w1: u64) {
    let raw = [w0, w1];
    let pod = md_two_words();
    env_mut(slot).entries.insert(builtin_key(i), Entry::new(pod, raw.as_ptr() as u64, false));
}

// `EnvironmentValues` is resilient, so callers hand it over by address in the self register.
fn getter<const I: usize>(f: &mut Frame) {
    let env = if f.self_ >= 0x1000 { rd64(f.self_) } else { 0 };
    let (w0, w1) = builtin_get(I, env);
    match BUILTINS[I].kind {
        Kind::Float => {
            f.fret[0] = w0;
            f.xmm[0] = w0;
            f.ret1(w0);
        }
        Kind::OptInt => f.ret2(w0, w1),
        _ => f.ret1(w0),
    }
}
fn setter<const I: usize>(f: &mut Frame) {
    let (w0, w1) = match BUILTINS[I].kind {
        Kind::Float => (f.xmm[0], 0),
        Kind::OptInt => (f.arg(0), f.arg(1) & 1),
        Kind::Byte => (f.arg(0) & 0xff, 0),
        Kind::Word => (f.arg(0), 0),
    };
    builtin_set(I, f.self_, w0, w1);
}

macro_rules! builtins {
    ($($i:literal $gb:ident $g:ident $sb:ident $s:ident;)*) => {
        $(
            extern "C" fn $gb(f: &mut Frame) { getter::<$i>(f) }
            crate::swift_entry!($g, $gb);
            extern "C" fn $sb(f: &mut Frame) { setter::<$i>(f) }
            crate::swift_entry!($s, $sb);
        )*
        fn builtin_entry(i: usize, set: bool) -> u64 {
            match (i, set) {
                $(
                    ($i, false) => crate::entry_addr!($g),
                    ($i, true) => crate::entry_addr!($s),
                )*
                _ => 0,
            }
        }
    };
}
builtins! {
    0 bg0 obuntu_envb_get0 bs0 obuntu_envb_set0; 1 bg1 obuntu_envb_get1 bs1 obuntu_envb_set1;
    2 bg2 obuntu_envb_get2 bs2 obuntu_envb_set2; 3 bg3 obuntu_envb_get3 bs3 obuntu_envb_set3;
    4 bg4 obuntu_envb_get4 bs4 obuntu_envb_set4; 5 bg5 obuntu_envb_get5 bs5 obuntu_envb_set5;
    6 bg6 obuntu_envb_get6 bs6 obuntu_envb_set6; 7 bg7 obuntu_envb_get7 bs7 obuntu_envb_set7;
    8 bg8 obuntu_envb_get8 bs8 obuntu_envb_set8; 9 bg9 obuntu_envb_get9 bs9 obuntu_envb_set9;
    10 bg10 obuntu_envb_get10 bs10 obuntu_envb_set10; 11 bg11 obuntu_envb_get11 bs11 obuntu_envb_set11;
    12 bg12 obuntu_envb_get12 bs12 obuntu_envb_set12; 13 bg13 obuntu_envb_get13 bs13 obuntu_envb_set13;
    14 bg14 obuntu_envb_get14 bs14 obuntu_envb_set14; 15 bg15 obuntu_envb_get15 bs15 obuntu_envb_set15;
    16 bg16 obuntu_envb_get16 bs16 obuntu_envb_set16; 17 bg17 obuntu_envb_get17 bs17 obuntu_envb_set17;
    18 bg18 obuntu_envb_get18 bs18 obuntu_envb_set18; 19 bg19 obuntu_envb_get19 bs19 obuntu_envb_set19;
    20 bg20 obuntu_envb_get20 bs20 obuntu_envb_set20; 21 bg21 obuntu_envb_get21 bs21 obuntu_envb_set21;
    22 bg22 obuntu_envb_get22 bs22 obuntu_envb_set22; 23 bg23 obuntu_envb_get23 bs23 obuntu_envb_set23;
    24 bg24 obuntu_envb_get24 bs24 obuntu_envb_set24; 25 bg25 obuntu_envb_get25 bs25 obuntu_envb_set25;
    26 bg26 obuntu_envb_get26 bs26 obuntu_envb_set26;
}

/// The built-in property an `EnvironmentValues` accessor symbol names, and whether it is the setter.
fn builtin_for(name: &str) -> Option<(usize, bool)> {
    let rest = name.strip_prefix("_$s7SwiftUI17EnvironmentValuesV")?;
    let set = if rest.ends_with("vs") {
        true
    } else if rest.ends_with("vg") {
        false
    } else {
        return None;
    };
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    let n: usize = digits.parse().ok()?;
    let prop = rest.get(digits.len()..digits.len() + n)?;
    BUILTINS.iter().position(|b| b.name == prop).map(|i| (i, set))
}

/// Metadata of a strong native reference field (a key path).
pub fn md_native_ref() -> u64 {
    static T: OnceLock<u64> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_value_type("SwiftUI", "_KeyPathReference", false, metadata::builtins().native).1)
}

/// The environment (+1) the content of a modifier sees, when the modifier writes to it:
/// `_EnvironmentKeyWritingModifier { keyPath, value }` and
/// `_EnvironmentKeyTransformModifier { keyPath, transform }`.
pub fn environment_for_modifier(mod_ty: u64, p: u64) -> Option<u64> {
    let name = generic::type_name(mod_ty, false);
    if name.ends_with("_EnvironmentKeyWritingModifier") {
        let kp = rd64(p);
        if !keypath::is_key_path(kp) {
            return None;
        }
        let value_off = abi::rd32(mod_ty + 24 + 4) as u64;
        return Some(writing(kp, p + value_off));
    }
    if name.ends_with("_EnvironmentKeyTransformModifier") {
        let kp = rd64(p);
        if !keypath::is_key_path(kp) {
            return None;
        }
        return Some(transforming(kp, rd64(p + 8), rd64(p + 16)));
    }
    None
}

pub fn resolve(name: &str) -> Option<u64> {
    if let Some((i, set)) = builtin_for(name) {
        return Some(builtin_entry(i, set));
    }
    Some(match name {
        "_$s7SwiftUI17EnvironmentValuesVy5ValueQzxmcAA0C3KeyRzluig" => crate::entry_addr!(obuntu_env_subscript_get),
        "_$s7SwiftUI17EnvironmentValuesVy5ValueQzxmcAA0C3KeyRzluis" => crate::entry_addr!(obuntu_env_subscript_set),
        "_$s7SwiftUI17EnvironmentValuesVACycfC" => crate::entry_addr!(obuntu_env_init_empty),
        "_$s7SwiftUI11EnvironmentV12wrappedValuexvg" => crate::entry_addr!(obuntu_env_wrapped_get),
        _ => return None,
    })
}
