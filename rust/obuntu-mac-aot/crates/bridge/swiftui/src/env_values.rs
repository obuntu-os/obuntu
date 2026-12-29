//! `EnvironmentValues`, `@Environment` and `.environment(_:_:)`.
//!
//! Apps name environment values with key paths such as `\.colorScheme`. SwiftUI's
//! properties are resilient, so a key path to one is an *external* component that points
//! at the property's descriptor (`…vpMV`); the descriptor identifies the key. Values come
//! from the desktop (appearance, locale) unless a `.environment(_:_:)` modifier further up
//! the tree overrides them.
//!
//! `Environment<Value>` is frozen as `{ content: Content }` with `enum Content { case
//! keyPath(KeyPath<EnvironmentValues, Value>); case value(Value) }`; before a view's body
//! runs, its environment properties are resolved to `.value`.

use crate::boxes::new_box;
use crate::swift::Value;
use crate::types::{arg, define, generic, meta, object_t, Layout};
use obuntu_abi_swift::metadata::lookup_known_mangled_type;
use obuntu_abi_swift::swiftcc::SwiftFrame;
use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::OnceLock;

pub const ENVIRONMENT: &str = "7SwiftUI11EnvironmentV";
const ENVIRONMENT_CONTENT: &str = "7SwiftUI11EnvironmentV7ContentO";

pub fn define_types() {
    define(ENVIRONMENT_CONTENT, "Content", Layout::GenericEnum(1, |a| vec![object_t(), a[0]], 0));
    define(ENVIRONMENT, "Environment", Layout::Generic(1, |a| vec![generic(ENVIRONMENT_CONTENT, a)]));
    for (key, name, cases) in [
        ("7SwiftUI13TextAlignmentO", "TextAlignment", 3),
        ("7SwiftUI15LayoutDirectionO", "LayoutDirection", 2),
        ("7SwiftUI15DynamicTypeSizeO", "DynamicTypeSize", 12),
        ("7SwiftUI10ScenePhaseO", "ScenePhase", 3),
        ("7SwiftUI22UserInterfaceSizeClassO", "UserInterfaceSizeClass", 2),
        ("7SwiftUI18ControlActiveStateO", "ControlActiveState", 3),
        ("7SwiftUI10VisibilityO", "Visibility", 3),
    ] {
        define(key, name, Layout::Cases(cases));
    }
}

/// One environment value: its key, the type of its value and how to make the default.
struct Key {
    #[allow(dead_code)]
    name: &'static str,
    descriptor_symbol: &'static str,
    value_type: fn() -> usize,
    default: fn(usize),
}

fn known(k: &str) -> usize {
    lookup_known_mangled_type(k).map(|m| m as usize).unwrap_or(0)
}

fn write<T: Copy>(dst: usize, v: T) {
    unsafe { *(dst as *mut T) = v };
}

fn dark_appearance() -> bool {
    use obuntu_abi_objc::runtime::{objc_getClass, objc_msgSend};
    use obuntu_abi_objc::selector::intern_sel;
    let app_cls = objc_getClass(c"NSApplication".as_ptr()) as *mut c_void;
    let app = objc_msgSend(app_cls, intern_sel("sharedApplication"), 0, 0, 0, 0);
    let ap = if app.is_null() { std::ptr::null_mut() } else { objc_msgSend(app, intern_sel("effectiveAppearance"), 0, 0, 0, 0) };
    if ap.is_null() {
        return true;
    }
    let name = objc_msgSend(ap, intern_sel("name"), 0, 0, 0, 0);
    obuntu_abi_foundation::strings::nsstring_to_string(name).map(|n| n.contains("Dark")).unwrap_or(true)
}

fn opt_word_type(k: &'static str) -> usize {
    obuntu_abi_swift::metadata::make_optional_metadata(meta(k) as *const c_void) as usize
}

macro_rules! keys {
    ($($name:literal, $sym:literal, $ty:expr, $default:expr;)*) => {
        &[$(Key { name: $name, descriptor_symbol: $sym, value_type: $ty, default: $default },)*]
    };
}

const KEY_NAMES: &[&str] = &[
    "colorScheme", "controlSize", "appearsActive", "isEnabled", "isSearching", "allowsTightening",
    "accessibilityReduceMotion", "accessibilityShowButtonShapes", "accessibilityVoiceOverEnabled",
    "accessibilityReduceTransparency", "accessibilityDifferentiateWithoutColor",
    "font", "foregroundColor", "accentColor", "tintColor", "tint",
    "lineLimit", "lineSpacing", "minimumScaleFactor", "displayScale", "pixelLength",
    "defaultMinListRowHeight", "multilineTextAlignment", "truncationMode", "layoutDirection",
    "dynamicTypeSize", "scenePhase", "controlActiveState", "horizontalSizeClass",
    "verticalSizeClass", "menuIndicatorVisibility", "textContentType", "openURL", "locale",
    "imageScale", "resetFocus", "undoManager", "sidebarRowSize", "badgeProminence",
    "contentTransition", "_buttonBorderShape", "colorSchemeContrast", "symbolRenderingMode",
    "symbolColorRenderingMode", "dismiss",
];

static KEYS: &[Key] = keys! {
    "colorScheme", "_$s7SwiftUI17EnvironmentValuesV11colorSchemeAA05ColorF0OvpMV", || meta("7SwiftUI11ColorSchemeO"), |d| write::<u8>(d, dark_appearance() as u8);
    "controlSize", "_$s7SwiftUI17EnvironmentValuesV11controlSizeAA07ControlF0OvpMV", || meta("7SwiftUI11ControlSizeO"), |d| write::<u8>(d, 2);
    "appearsActive", "_$s7SwiftUI17EnvironmentValuesV13appearsActiveSbvpMV", || known("Sb"), |d| write::<u8>(d, 1);
    "isEnabled", "_$s7SwiftUI17EnvironmentValuesV9isEnabledSbvpMV", || known("Sb"), |d| write::<u8>(d, 1);
    "isSearching", "_$s7SwiftUI17EnvironmentValuesV11isSearchingSbvpMV", || known("Sb"), |d| write::<u8>(d, 0);
    "allowsTightening", "_$s7SwiftUI17EnvironmentValuesV16allowsTighteningSbvpMV", || known("Sb"), |d| write::<u8>(d, 0);
    "accessibilityReduceMotion", "_$s7SwiftUI17EnvironmentValuesV25accessibilityReduceMotionSbvpMV", || known("Sb"), |d| write::<u8>(d, 0);
    "accessibilityShowButtonShapes", "_$s7SwiftUI17EnvironmentValuesV29accessibilityShowButtonShapesSbvpMV", || known("Sb"), |d| write::<u8>(d, 0);
    "accessibilityVoiceOverEnabled", "_$s7SwiftUI17EnvironmentValuesV29accessibilityVoiceOverEnabledSbvpMV", || known("Sb"), |d| write::<u8>(d, 0);
    "accessibilityReduceTransparency", "_$s7SwiftUI17EnvironmentValuesV31accessibilityReduceTransparencySbvpMV", || known("Sb"), |d| write::<u8>(d, 0);
    "accessibilityDifferentiateWithoutColor", "_$s7SwiftUI17EnvironmentValuesV38accessibilityDifferentiateWithoutColorSbvpMV", || known("Sb"), |d| write::<u8>(d, 0);
    "font", "_$s7SwiftUI17EnvironmentValuesV4fontAA4FontVSgvpMV", || opt_word_type(crate::core_types::FONT), |d| write::<u64>(d, 0);
    "foregroundColor", "_$s7SwiftUI17EnvironmentValuesV15foregroundColorAA0F0VSgvpMV", || opt_word_type(crate::core_types::COLOR), |d| write::<u64>(d, 0);
    "accentColor", "_$s7SwiftUI17EnvironmentValuesV11accentColorAA0F0VSgvpMV", || opt_word_type(crate::core_types::COLOR), |d| write::<u64>(d, 0);
    "tintColor", "_$s7SwiftUI17EnvironmentValuesV9tintColorAA0F0VSgvpMV", || opt_word_type(crate::core_types::COLOR), |d| write::<u64>(d, 0);
    "tint", "_$s7SwiftUI17EnvironmentValuesV4tintAA13AnyShapeStyleVSgvpMV", || opt_word_type("7SwiftUI13AnyShapeStyleV"), |d| write::<u64>(d, 0);
    "lineLimit", "_$s7SwiftUI17EnvironmentValuesV9lineLimitSiSgvpMV", || obuntu_abi_swift::metadata::make_optional_metadata(known("Si") as *const c_void) as usize, |d| { write::<u64>(d, 0); write::<u8>(d + 8, 1); };
    "lineSpacing", "_$s7SwiftUI17EnvironmentValuesV11lineSpacing12CoreGraphics7CGFloatVvpMV", crate::types::cgfloat, |d| write::<f64>(d, 0.0);
    "minimumScaleFactor", "_$s7SwiftUI17EnvironmentValuesV18minimumScaleFactor12CoreGraphics7CGFloatVvpMV", crate::types::cgfloat, |d| write::<f64>(d, 1.0);
    "displayScale", "_$s7SwiftUI17EnvironmentValuesV12displayScale12CoreGraphics7CGFloatVvpMV", crate::types::cgfloat, |d| write::<f64>(d, 1.0);
    "pixelLength", "_$s7SwiftUI17EnvironmentValuesV11pixelLength12CoreGraphics7CGFloatVvpMV", crate::types::cgfloat, |d| write::<f64>(d, 1.0);
    "defaultMinListRowHeight", "_$s7SwiftUI17EnvironmentValuesV23defaultMinListRowHeight12CoreGraphics7CGFloatVvpMV", crate::types::cgfloat, |d| write::<f64>(d, 28.0);
    "multilineTextAlignment", "_$s7SwiftUI17EnvironmentValuesV22multilineTextAlignmentAA0fG0OvpMV", || meta("7SwiftUI13TextAlignmentO"), |d| write::<u8>(d, 0);
    "truncationMode", "_$s7SwiftUI17EnvironmentValuesV14truncationModeAA4TextV010TruncationF0OvpMV", || meta("7SwiftUI4TextV14TruncationModeO"), |d| write::<u8>(d, 1);
    "layoutDirection", "_$s7SwiftUI17EnvironmentValuesV15layoutDirectionAA06LayoutF0OvpMV", || meta("7SwiftUI15LayoutDirectionO"), |d| write::<u8>(d, 0);
    "dynamicTypeSize", "_$s7SwiftUI17EnvironmentValuesV15dynamicTypeSizeAA07DynamicfG0OvpMV", || meta("7SwiftUI15DynamicTypeSizeO"), |d| write::<u8>(d, 3);
    "scenePhase", "_$s7SwiftUI17EnvironmentValuesV10scenePhaseAA05SceneF0OvpMV", || meta("7SwiftUI10ScenePhaseO"), |d| write::<u8>(d, 2);
    "controlActiveState", "_$s7SwiftUI17EnvironmentValuesV18controlActiveStateAA07ControlfG0OvpMV", || meta("7SwiftUI18ControlActiveStateO"), |d| write::<u8>(d, 0);
    "horizontalSizeClass", "_$s7SwiftUI17EnvironmentValuesV19horizontalSizeClassAA013UserInterfacefG0OSgvpMV", || opt_word_type("7SwiftUI22UserInterfaceSizeClassO"), |d| write::<u8>(d, 1);
    "verticalSizeClass", "_$s7SwiftUI17EnvironmentValuesV17verticalSizeClassAA013UserInterfacefG0OSgvpMV", || opt_word_type("7SwiftUI22UserInterfaceSizeClassO"), |d| write::<u8>(d, 1);
    "menuIndicatorVisibility", "_$s7SwiftUI17EnvironmentValuesV23menuIndicatorVisibilityAA0G0OvpMV", || meta("7SwiftUI10VisibilityO"), |d| write::<u8>(d, 0);
    "textContentType", "_$s7SwiftUI17EnvironmentValuesV15textContentTypeSSSgvpMV", || obuntu_abi_swift::metadata::make_optional_metadata(known("SS") as *const c_void) as usize, |d| write::<[u64; 2]>(d, [0, 0]);
    "openURL", "_$s7SwiftUI17EnvironmentValuesV7openURLAA13OpenURLActionVvpMV", || meta("7SwiftUI13OpenURLActionV"), |d| write::<u64>(d, new_box(OpenUrl) as u64);
    "locale", "_$s7SwiftUI17EnvironmentValuesV6locale10Foundation6LocaleVvpMV", || known("10Foundation6LocaleV"), |d| write::<u64>(d, current_locale());
    "imageScale", "_$s7SwiftUI17EnvironmentValuesV10imageScaleAA5ImageV0F0OvpMV", || meta("7SwiftUI5ImageV5ScaleO"), |d| write::<u8>(d, 1);
    "resetFocus", "_$s7SwiftUI17EnvironmentValuesV10resetFocusAA05ResetF6ActionVvpMV", || meta("7SwiftUI16ResetFocusActionV"), |d| write::<u64>(d, 0);
    "undoManager", "_$s7SwiftUI17EnvironmentValuesV11undoManagerSo06NSUndoF0CSgvpMV", object_t, |d| write::<u64>(d, 0);
    "sidebarRowSize", "_$s7SwiftUI17EnvironmentValuesV14sidebarRowSizeAA07SidebarfG0OvpMV", || meta("7SwiftUI14SidebarRowSizeO"), |d| write::<u8>(d, 1);
    "badgeProminence", "_$s7SwiftUI17EnvironmentValuesV15badgeProminenceAA05BadgeF0VvpMV", || meta("7SwiftUI15BadgeProminenceV"), |d| write::<u8>(d, 0);
    "contentTransition", "_$s7SwiftUI17EnvironmentValuesV17contentTransitionAA07ContentF0VvpMV", || meta("7SwiftUI17ContentTransitionV"), |d| write::<u64>(d, 0);
    "_buttonBorderShape", "_$s7SwiftUI17EnvironmentValuesV18_buttonBorderShapeAA06ButtonfG0VvpMV", || meta("7SwiftUI17ButtonBorderShapeV"), |d| write::<u8>(d, 0);
    "colorSchemeContrast", "_$s7SwiftUI17EnvironmentValuesV19colorSchemeContrastAA05ColorfG0OvpMV", || meta("7SwiftUI19ColorSchemeContrastO"), |d| write::<u8>(d, 0);
    "symbolRenderingMode", "_$s7SwiftUI17EnvironmentValuesV19symbolRenderingModeAA06SymbolfG0VSgvpMV", || opt_word_type("7SwiftUI19SymbolRenderingModeV"), |d| write::<[u8; 2]>(d, [0, 1]);
    "symbolColorRenderingMode", "_$s7SwiftUI17EnvironmentValuesVAAE24symbolColorRenderingModeAA06SymbolfgH0VSgvpMV", || opt_word_type("7SwiftUI24SymbolColorRenderingModeV"), |d| write::<[u8; 2]>(d, [0, 1]);
    "dismiss", "_$s7SwiftUI17EnvironmentValuesV7dismissAA13DismissActionVvpMV", || meta("7SwiftUI13DismissActionV"), |d| write::<u64>(d, new_box(Dismiss) as u64);
};

/// The action behind `OpenURLAction`.
pub struct OpenUrl;

/// The action behind `DismissAction`.
pub struct Dismiss;

fn current_locale() -> u64 {
    use obuntu_abi_objc::runtime::{objc_getClass, objc_msgSend, objc_retain};
    use obuntu_abi_objc::selector::intern_sel;
    let cls = objc_getClass(c"NSLocale".as_ptr()) as *mut c_void;
    let l = objc_msgSend(cls, intern_sel("currentLocale"), 0, 0, 0, 0);
    objc_retain(l);
    l as u64
}

/// Property descriptors (`…vpMV`) by address → key index.
fn descriptors() -> &'static HashMap<usize, usize> {
    static M: OnceLock<HashMap<usize, usize>> = OnceLock::new();
    M.get_or_init(|| {
        KEYS.iter()
            .enumerate()
            .map(|(i, _)| (Box::leak(Box::new([0u32, 0, 0, 0])).as_ptr() as usize, i))
            .collect()
    })
}

fn descriptor_of(index: usize) -> usize {
    descriptors().iter().find(|(_, &i)| i == index).map(|(&d, _)| d).unwrap_or(0)
}

/// A runtime-boxed key-path stand-in for built-in `EnvironmentValues` keys produced by
/// frozen modifiers (`foregroundColor`, `font`, `disabled`, `lineLimit`, ...).
struct BuiltinEnvKey(usize);

/// Returns a cached, valid Swift heap object identifying built-in environment key `name`.
/// Callers storing it into a Swift struct field must retain it (`crate::swift::retain_object`).
pub fn builtin_keypath(name: &str) -> usize {
    static CACHE: OnceLock<std::sync::Mutex<HashMap<&'static str, usize>>> = OnceLock::new();
    let idx = key_index(name);
    let canonical = KEYS[idx].name;
    let mut m = CACHE.get_or_init(|| std::sync::Mutex::new(HashMap::new())).lock().unwrap();
    *m.entry(canonical).or_insert_with(|| new_box(BuiltinEnvKey(idx)))
}

/// Name of built-in environment key `index`.
pub fn key_name(index: usize) -> &'static str {
    KEYS.get(index).map(|k| k.name).unwrap_or("")
}

/// Index of the `\.isEnabled` built-in environment key.
pub fn is_enabled_key() -> usize {
    key_index("isEnabled")
}

/// The environment key a `KeyPath<EnvironmentValues, _>` object names: either a runtime
/// `BuiltinEnvKey` box or a Swift key path whose pattern's first component is external
/// (header discriminator 0) and points at a property descriptor.
pub fn key_of_keypath(kp: usize) -> Option<usize> {
    if kp < 0x1000 {
        return None;
    }
    if let Some(b) = crate::boxes::get::<BuiltinEnvKey>(kp) {
        return Some(b.0);
    }
    let pattern = unsafe { (*(kp as *const obuntu_abi_swift::cast::SwiftKeyPathObject)).pattern } as usize;
    if pattern < 0x1000 {
        return None;
    }
    let header = unsafe { *((pattern + 24) as *const u32) };
    if (header >> 24) & 0x7f != 0 {
        return None;
    }
    let slot = pattern + 28;
    let rel = unsafe { std::ptr::read_unaligned(slot as *const i32) };
    let target = slot.wrapping_add_signed((rel & !1) as isize);
    let desc = if rel & 1 != 0 { unsafe { *(target as *const usize) } } else { target };
    descriptors().get(&desc).copied()
}

thread_local! {
    /// Values set by `.environment(_:_:)` modifiers enclosing the view being evaluated.
    static OVERRIDES: RefCell<Vec<(usize, std::rc::Rc<Value>)>> = const { RefCell::new(Vec::new()) };
}

/// Evaluates `f` with `key` set to `value`.
pub fn with_override<R>(key: usize, value: std::rc::Rc<Value>, f: impl FnOnce() -> R) -> R {
    OVERRIDES.with(|o| o.borrow_mut().push((key, value)));
    let r = f();
    OVERRIDES.with(|o| o.borrow_mut().pop());
    r
}

/// Evaluates `f` with the environment value named by key path `kp` (a
/// `WritableKeyPath<EnvironmentValues, V>`) set to the `V` at `src`.
///
/// Built-in keys are set directly. App-defined keys go through the key path's setter
/// (which calls `subscript(_: K.Type)`) on an `EnvironmentValues` reflecting the current
/// environment; everything set on it then applies to `f`.
pub fn with_keypath_value<R>(kp: usize, value_type: usize, src: usize, f: impl FnOnce() -> R) -> R {
    if let Some(key) = key_of_keypath(kp) {
        return with_override(key, std::rc::Rc::new(Value::copy_from(value_type, src)), f);
    }
    let env = [current_values()];
    let mut tmp = Value::copy_from(value_type, src);
    let written = obuntu_abi_swift::keypath::write(kp, env.as_ptr() as usize, false, tmp.ptr(), value_type);
    if written {
        // The setter took the value.
        tmp.discard();
    }
    let (builtin, custom): (Vec<_>, Vec<_>) = match env_box(env.as_ptr() as usize) {
        Some(b) if written => (
            b.builtin.borrow().iter().map(|(k, v)| (*k, v.clone())).collect(),
            b.custom.borrow().iter().map(|(k, v)| (*k, v.clone())).collect(),
        ),
        _ => (Vec::new(), Vec::new()),
    };
    crate::swift::release_object(env[0]);
    if !written && crate::trace() {
        let pattern = if kp < 0x1000 { 0 } else { unsafe { (*(kp as *const obuntu_abi_swift::cast::SwiftKeyPathObject)).pattern as usize } };
        // A key path made at run time has no pattern to show.
        let words: Vec<String> = (0..if pattern < 0x1000 { 0 } else { 10 }).map(|i| format!("{:08x}", unsafe { *((pattern + i * 4) as *const u32) })).collect();
        eprintln!("[swiftui] environment key path {kp:#x} to a {} could not be written (pattern {pattern:#x}: {})", obuntu_abi_swift::rt::type_name(value_type as u64), words.join(" "));
    }
    let (nb, nc) = (builtin.len(), custom.len());
    OVERRIDES.with(|o| o.borrow_mut().extend(builtin));
    CUSTOM_OVERRIDES.with(|o| o.borrow_mut().extend(custom));
    let r = f();
    OVERRIDES.with(|o| {
        let mut o = o.borrow_mut();
        let n = o.len() - nb;
        o.truncate(n);
    });
    CUSTOM_OVERRIDES.with(|o| {
        let mut o = o.borrow_mut();
        let n = o.len() - nc;
        o.truncate(n);
    });
    r
}

/// Evaluates `f` with the environment value at `kp` replaced by the result of running
/// `transform` (`(inout V) -> ()`) on its current value.
pub fn with_transformed_value<R>(kp: usize, value_type: usize, transform: Option<crate::swift::Closure>, f: impl FnOnce() -> R) -> R {
    let mut current = Value::init_with(value_type, |_| {});
    let have = match key_of_keypath(kp) {
        Some(key) => {
            read_key(key, current.ptr());
            true
        }
        None => read_keypath(kp, current.ptr(), value_type),
    };
    if !have {
        current.discard();
        return f();
    }
    if let Some(t) = transform {
        t.call(0, &[current.ptr() as u64], &[]);
    }
    with_keypath_value(kp, value_type, current.ptr(), f)
}

/// The current value of environment key `index`, written into uninitialized `dst`.
pub fn read_key(index: usize, dst: usize) {
    let over = OVERRIDES.with(|o| o.borrow().iter().rev().find(|(k, _)| *k == index).map(|(_, v)| v.clone()));
    match over {
        Some(v) => v.copy_to(dst),
        None => (KEYS[index].default)(dst),
    }
}

pub fn key_value_type(index: usize) -> usize {
    (KEYS[index].value_type)()
}

/// Reads any key path to a value of the environment, from an `EnvironmentValues` that has
/// what is around now: one to an app's own property, which asks `subscript(_: K.Type)`, or one
/// that goes on from there and was put together as the app ran.
fn read_keypath(kp: usize, dst: usize, value_type: usize) -> bool {
    if kp < 0x1000 || !obuntu_abi_swift::keypath::is_key_path(kp as u64) {
        return false;
    }
    let env = [current_values()];
    let there = obuntu_abi_swift::keypath::read(kp, env.as_ptr() as usize, false, dst, value_type);
    crate::swift::release_object(env[0]);
    there
}

/// Marker boxed inside `Environment<T>` (case 0) when initialized via `Environment(T.self)`
/// for an `@Observable` object type `T`.
struct ObservableEnvKey(usize);

thread_local! {
    static OBSERVABLE_OVERRIDES: std::cell::RefCell<Vec<(usize, usize)>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn last_observable_map() -> &'static std::sync::Mutex<HashMap<usize, usize>> {
    static M: std::sync::OnceLock<std::sync::Mutex<HashMap<usize, usize>>> = std::sync::OnceLock::new();
    M.get_or_init(|| std::sync::Mutex::new(HashMap::new()))
}

/// Evaluates `f` with `@Observable` object `obj` (nullable) bound in the environment for `ty`.
pub fn with_observable<R>(ty: usize, obj: usize, f: impl FnOnce() -> R) -> R {
    if obj >= 0x1000 {
        crate::swift::retain_object(obj);
        if let Some(prev) = last_observable_map().lock().unwrap().insert(ty, obj) {
            if prev >= 0x1000 {
                crate::swift::release_object(prev);
            }
        }
    }
    OBSERVABLE_OVERRIDES.with(|v| v.borrow_mut().push((ty, obj)));
    let res = f();
    OBSERVABLE_OVERRIDES.with(|v| {
        v.borrow_mut().pop();
    });
    res
}

fn lookup_observable(ty: usize) -> usize {
    if let Some(obj) = OBSERVABLE_OVERRIDES.with(|v| {
        v.borrow()
            .iter()
            .rev()
            .find(|(k, _)| *k == ty)
            .map(|(_, o)| *o)
    }) {
        return obj;
    }
    last_observable_map().lock().unwrap().get(&ty).copied().unwrap_or(0)
}

/// Resolves the `Environment` property at `ptr` (type `meta`) to `.value(current)`.
pub fn link_environment(ptr: usize, meta_env: usize) {
    let value_type = arg(meta_env, 0);
    let content_meta = generic(ENVIRONMENT_CONTENT, &[value_type]);
    let case = obuntu_abi_swift::tuple_meta::host_enum_case(ptr as *const c_void, content_meta as *const c_void);
    if case != 0 {
        return;
    }
    let kp = unsafe { *(ptr as *const usize) };
    if let Some(obs_key) = crate::boxes::get::<ObservableEnvKey>(kp) {
        let obj = lookup_observable(obs_key.0);
        if obj >= 0x1000 {
            crate::swift::retain_object(obj);
            crate::swift::release_object(kp);
            unsafe { *(ptr as *mut usize) = obj };
            let size = obuntu_abi_swift::metadata::metadata_size(content_meta as *const c_void);
            unsafe { *((ptr + size - 1) as *mut u8) = 1 };
        }
        return;
    }
    match key_of_keypath(kp) {
        Some(key) => {
            crate::swift::release_object(kp);
            read_key(key, ptr);
        }
        None => {
            let mut tmp = Value::init_with(value_type, |_| {});
            if !read_keypath(kp, tmp.ptr(), value_type) {
                if crate::trace() {
                    eprintln!("[swiftui] environment key path {kp:#x} names no known environment value");
                }
                tmp.discard();
                return;
            }
            crate::swift::release_object(kp);
            obuntu_abi_swift::metadata::value_take(value_type as *const c_void, ptr as *mut u8, tmp.ptr() as *mut u8);
            tmp.discard();
        }
    }
    let size = obuntu_abi_swift::metadata::metadata_size(content_meta as *const c_void);
    unsafe { *((ptr + size - 1) as *mut u8) = 1 };
}

/// `Environment(_ keyPath:)`: key path (owned) → `.keyPath(kp)`.
/// `Value` is carried by `KeyPath`'s class metadata, so Swift omits `Value.Type`.
extern "C" fn environment_init(f: &mut SwiftFrame) {
    let kp = f.arg(0) as usize;
    let value_type = obuntu_abi_swift::keypath::leaf_type(kp).unwrap_or_else(|| f.arg(1) as usize);
    let content_meta = generic(ENVIRONMENT_CONTENT, &[value_type]);
    let size = obuntu_abi_swift::metadata::metadata_size(content_meta as *const c_void);
    unsafe {
        *(f.indirect as *mut u64) = f.arg(0);
        *((f.indirect as usize + size - 1) as *mut u8) = 0;
    }
}

/// `Environment(_ objectType: T.Type)` where `T: Observable` (iOS 17 / macOS 14).
/// Since `T: AnyObject`, `Environment<T>` is frozen at 9 bytes and returned in `(rax, rdx)`.
extern "C" fn environment_init_observable(f: &mut SwiftFrame) {
    let value_type = if f.arg(1) >= 0x1000 { f.arg(1) as usize } else { f.arg(0) as usize };
    let key_box = crate::boxes::new_box(ObservableEnvKey(value_type)) as u64;
    f.ret2(key_box, 0);
}

/// `Environment.wrappedValue`: self by address, `Self`.
extern "C" fn environment_get(f: &mut SwiftFrame) {
    let env_meta = f.arg(0) as usize;
    let value_type = arg(env_meta, 0);
    let content_meta = generic(ENVIRONMENT_CONTENT, &[value_type]);
    let case = obuntu_abi_swift::tuple_meta::host_enum_case(f.self_ as *const c_void, content_meta as *const c_void);
    if case == 1 {
        obuntu_abi_swift::metadata::value_copy(value_type as *const c_void, f.indirect as *mut u8, f.self_ as *const u8);
        return;
    }
    let kp = unsafe { *(f.self_ as *const usize) };
    if let Some(obs_key) = crate::boxes::get::<ObservableEnvKey>(kp) {
        let obj = lookup_observable(obs_key.0);
        if obj >= 0x1000 {
            crate::swift::retain_object(obj);
        }
        unsafe { *(f.indirect as *mut usize) = obj };
        return;
    }
    match key_of_keypath(kp) {
        Some(key) => read_key(key, f.indirect as usize),
        None => {
            read_keypath(kp, f.indirect as usize, 0);
        }
    }
}

/// `OpenURLAction.callAsFunction(_ url: URL)`: the desktop opens it.
extern "C" fn open_url_call(f: &mut SwiftFrame) {
    let url = crate::environment::read_url([f.arg(0)].as_ptr() as usize);
    crate::environment::open_url(&url);
}

mod wrapper {
    use super::*;
crate::swift_fns! {
    "_$s7SwiftUI11EnvironmentVyACyxGs7KeyPathCyAA0C6ValuesVxGcfC" => obuntu_sui_env_init: environment_init,
    "_$s7SwiftUI11EnvironmentVyACyxGxmcRlzC11Observation10ObservableRzlufC" => obuntu_sui_env_init_obs: environment_init_observable,
    "_$s7SwiftUI11EnvironmentV12wrappedValuexvg" => obuntu_sui_env_get: environment_get,
    "_$s7SwiftUI13OpenURLActionV14callAsFunctionyy10Foundation3URLVF" => obuntu_sui_open_url: open_url_call,
}
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    wrapper::register_swift_fns(syms);
    register_swift_fns(syms);
    register_builtin_accessors(syms);
    for (i, k) in KEYS.iter().enumerate() {
        syms.insert(k.descriptor_symbol, descriptor_of(i));
    }
}

// --- EnvironmentValues instances ---
//
// An `EnvironmentValues` value is one reference to a runtime object holding the values set
// on it: built-in keys by index, custom `EnvironmentKey`s by the key type's metadata.

#[derive(Default)]
pub struct EnvBox {
    builtin: RefCell<HashMap<usize, std::rc::Rc<Value>>>,
    custom: RefCell<HashMap<usize, std::rc::Rc<Value>>>,
}

fn env_box(ptr: usize) -> Option<&'static EnvBox> {
    if ptr < 0x1000 {
        return None;
    }
    crate::boxes::get::<EnvBox>(unsafe { *(ptr as *const usize) })
}

/// A new `EnvironmentValues` reflecting the current environment, as a one-word value.
pub fn current_values() -> usize {
    let b = EnvBox::default();
    OVERRIDES.with(|o| {
        for (k, v) in o.borrow().iter() {
            b.builtin.borrow_mut().insert(*k, v.clone());
        }
    });
    CUSTOM_OVERRIDES.with(|o| {
        for (k, v) in o.borrow().iter() {
            b.custom.borrow_mut().insert(*k, v.clone());
        }
    });
    new_box(b)
}

thread_local! {
    /// Custom keys set by enclosing `.environment(_:_:)` modifiers (key type → value).
    static CUSTOM_OVERRIDES: RefCell<Vec<(usize, std::rc::Rc<Value>)>> = const { RefCell::new(Vec::new()) };
}

/// `EnvironmentValues()`.
extern "C" fn values_init(f: &mut SwiftFrame) {
    unsafe { *(f.indirect as *mut usize) = new_box(EnvBox::default()) };
}

/// Reads built-in key `index` of the `EnvironmentValues` at `ptr` into `dst`.
fn read_builtin(ptr: usize, index: usize, dst: usize) {
    match env_box(ptr).and_then(|b| b.builtin.borrow().get(&index).cloned()) {
        Some(v) => v.copy_to(dst),
        None => read_key(index, dst),
    }
}

fn write_builtin(ptr: usize, index: usize, src: usize) {
    let v = std::rc::Rc::new(Value::take_from(key_value_type(index), src));
    if let Some(b) = env_box(ptr) {
        b.builtin.borrow_mut().insert(index, v);
    }
}

/// How a built-in key's value crosses the call boundary.
#[derive(Clone, Copy)]
enum Lowering {
    /// One or two integer registers (`Bool`, `Color?`, `Font?`, `String?`, `Int?`).
    Direct(usize),
    /// One `Double`.
    Float,
    /// Through memory (resilient types).
    Indirect,
}

fn lowering(name: &str) -> Lowering {
    match name {
        "appearsActive"
        | "isEnabled"
        | "isSearching"
        | "accessibilityReduceMotion"
        | "accessibilityDifferentiateWithoutColor"
        | "multilineTextAlignment"
        | "menuIndicatorVisibility"
        | "undoManager"
        | "font"
        | "foregroundColor"
        | "tintColor"
        | "tint"
        | "accentColor" => Lowering::Direct(1),
        "textContentType" | "lineLimit" => Lowering::Direct(2),
        "lineSpacing" | "minimumScaleFactor" | "displayScale" | "pixelLength" | "defaultMinListRowHeight" => Lowering::Float,
        _ => Lowering::Indirect,
    }
}

fn key_index(name: &str) -> usize {
    KEYS.iter().position(|k| k.name == name).expect("environment key")
}

/// Evaluates `f` with `\\.isEnabled` false.
pub fn with_disabled<R>(f: impl FnOnce() -> R) -> R {
    let off = Value::init_with(crate::types::bool_t(), |p| unsafe { *(p as *mut u8) = 0 });
    with_override(key_index("isEnabled"), std::rc::Rc::new(off), f)
}

/// Getter of built-in key `K` (self by address).
extern "C" fn builtin_get<const K: usize>(f: &mut SwiftFrame) {
    let name = KEYS[K].name;
    let mut buf = [0u64; 4];
    match lowering(name) {
        Lowering::Indirect => read_builtin(f.self_ as usize, K, f.indirect as usize),
        Lowering::Float => {
            read_builtin(f.self_ as usize, K, buf.as_mut_ptr() as usize);
            f.ret_f64(&[f64::from_bits(buf[0])]);
        }
        Lowering::Direct(n) => {
            read_builtin(f.self_ as usize, K, buf.as_mut_ptr() as usize);
            if n == 1 {
                f.ret1(buf[0]);
            } else {
                f.ret2(buf[0], buf[1]);
            }
        }
    }
}

/// Setter of built-in key `K`: new value (owned) then self by address.
extern "C" fn builtin_set<const K: usize>(f: &mut SwiftFrame) {
    let name = KEYS[K].name;
    match lowering(name) {
        Lowering::Indirect => write_builtin(f.self_ as usize, K, f.arg(0) as usize),
        Lowering::Float => {
            let buf = [f.xmm[0]];
            write_builtin(f.self_ as usize, K, buf.as_ptr() as usize);
        }
        Lowering::Direct(_) => {
            let buf = [f.arg(0), f.arg(1)];
            write_builtin(f.self_ as usize, K, buf.as_ptr() as usize);
        }
    }
}

/// `subscript<K: EnvironmentKey>(key: K.Type) -> K.Value` getter: indirect result, the key
/// type (metatype) and `K`, wt; self by address. Unset keys read `K.defaultValue`.
extern "C" fn custom_get(f: &mut SwiftFrame) {
    let (key_type, wt) = (f.arg(1) as usize, f.arg(2) as usize);
    let set = env_box(f.self_ as usize).and_then(|b| b.custom.borrow().get(&key_type).cloned());
    let over = CUSTOM_OVERRIDES.with(|o| o.borrow().iter().rev().find(|(k, _)| *k == key_type).map(|(_, v)| v.clone()));
    match set.or(over) {
        Some(v) => v.copy_to(f.indirect as usize),
        None => default_value(key_type, wt, f.indirect as usize),
    }
}

/// Calls `K.defaultValue` (a static requirement of `EnvironmentKey`).
fn default_value(key_type: usize, wt: usize, dst: usize) {
    let p = crate::protocols::protocols();
    let Some(slot) = p.slot("_$s7SwiftUI14EnvironmentKeyP12defaultValue0F0QzvgZTq") else { return };
    let witness = unsafe { *((wt as *const usize).add(slot)) };
    crate::swift::call(witness, key_type, dst, &[key_type as u64, wt as u64]);
}

/// `subscript<K: EnvironmentKey>(key:)` setter: new value (owned), key type, `K`, wt.
extern "C" fn custom_set(f: &mut SwiftFrame) {
    let key_type = f.arg(2) as usize;
    let value_type = value_type_of_key(key_type, f.arg(3) as usize);
    let v = std::rc::Rc::new(Value::take_from(value_type, f.arg(0) as usize));
    if let Some(b) = env_box(f.self_ as usize) {
        b.custom.borrow_mut().insert(key_type, v);
    }
}

/// `K.Value` for an `EnvironmentKey` conformance.
fn value_type_of_key(key_type: usize, wt: usize) -> usize {
    let p = crate::protocols::protocols();
    let proto = p.get("7SwiftUI14EnvironmentKeyP");
    obuntu_abi_swift::metadata::swift_getAssociatedTypeWitness(
        0,
        wt as *const c_void,
        key_type as *const c_void,
        p.base(proto) as *const c_void,
        p.requirement("_$s5Value7SwiftUI14EnvironmentKeyPTl") as *const c_void,
    )
    .value as usize
}

macro_rules! builtin_accessors {
    ($($name:literal: $get:literal => $gl:ident, $set:literal => $sl:ident;)*) => {
        $(
            obuntu_abi_swift::swift_entry!($gl, builtin_get::<{ key_const($name) }>);
            obuntu_abi_swift::swift_entry!($sl, builtin_set::<{ key_const($name) }>);
        )*
        fn register_builtin_accessors(syms: &mut HashMap<&'static str, usize>) {
            $(
                debug_assert_eq!(key_index($name), key_const($name));
                syms.insert($get, obuntu_abi_swift::swift_entry_addr!($gl));
                syms.insert($set, obuntu_abi_swift::swift_entry_addr!($sl));
            )*
        }
    };
}

/// Index of a built-in key, at compile time.
const fn key_const(name: &str) -> usize {
    let names = KEY_NAMES;
    let mut i = 0;
    while i < names.len() {
        if str_eq(names[i], name) {
            return i;
        }
        i += 1;
    }
    panic!("unknown environment key")
}

const fn str_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0;
    while i < a.len() {
        if a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}

builtin_accessors! {
    "colorScheme": "_$s7SwiftUI17EnvironmentValuesV11colorSchemeAA05ColorF0Ovg" => obuntu_sui_ev_cs_get, "_$s7SwiftUI17EnvironmentValuesV11colorSchemeAA05ColorF0Ovs" => obuntu_sui_ev_cs_set;
    "controlSize": "_$s7SwiftUI17EnvironmentValuesV11controlSizeAA07ControlF0Ovg" => obuntu_sui_ev_csz_get, "_$s7SwiftUI17EnvironmentValuesV11controlSizeAA07ControlF0Ovs" => obuntu_sui_ev_csz_set;
    "appearsActive": "_$s7SwiftUI17EnvironmentValuesV13appearsActiveSbvg" => obuntu_sui_ev_aa_get, "_$s7SwiftUI17EnvironmentValuesV13appearsActiveSbvs" => obuntu_sui_ev_aa_set;
    "truncationMode": "_$s7SwiftUI17EnvironmentValuesV14truncationModeAA4TextV010TruncationF0Ovg" => obuntu_sui_ev_tm_get, "_$s7SwiftUI17EnvironmentValuesV14truncationModeAA4TextV010TruncationF0Ovs" => obuntu_sui_ev_tm_set;
    "foregroundColor": "_$s7SwiftUI17EnvironmentValuesV15foregroundColorAA0F0VSgvg" => obuntu_sui_ev_fc_get, "_$s7SwiftUI17EnvironmentValuesV15foregroundColorAA0F0VSgvs" => obuntu_sui_ev_fc_set;
    "textContentType": "_$s7SwiftUI17EnvironmentValuesV15textContentTypeSSSgvg" => obuntu_sui_ev_tct_get, "_$s7SwiftUI17EnvironmentValuesV15textContentTypeSSSgvs" => obuntu_sui_ev_tct_set;
    "multilineTextAlignment": "_$s7SwiftUI17EnvironmentValuesV22multilineTextAlignmentAA0fG0Ovg" => obuntu_sui_ev_mta_get, "_$s7SwiftUI17EnvironmentValuesV22multilineTextAlignmentAA0fG0Ovs" => obuntu_sui_ev_mta_set;
    "font": "_$s7SwiftUI17EnvironmentValuesV4fontAA4FontVSgvg" => obuntu_sui_ev_font_get, "_$s7SwiftUI17EnvironmentValuesV4fontAA4FontVSgvs" => obuntu_sui_ev_font_set;
    "tint": "_$s7SwiftUI17EnvironmentValuesV4tintAA13AnyShapeStyleVSgvg" => obuntu_sui_ev_tint_get, "_$s7SwiftUI17EnvironmentValuesV4tintAA13AnyShapeStyleVSgvs" => obuntu_sui_ev_tint_set;
    "openURL": "_$s7SwiftUI17EnvironmentValuesV7openURLAA13OpenURLActionVvg" => obuntu_sui_ev_ou_get, "_$s7SwiftUI17EnvironmentValuesV7openURLAA13OpenURLActionVvs" => obuntu_sui_ev_ou_set;
    "isEnabled": "_$s7SwiftUI17EnvironmentValuesV9isEnabledSbvg" => obuntu_sui_ev_ie_get, "_$s7SwiftUI17EnvironmentValuesV9isEnabledSbvs" => obuntu_sui_ev_ie_set;
    "lineLimit": "_$s7SwiftUI17EnvironmentValuesV9lineLimitSiSgvg" => obuntu_sui_ev_ll_get, "_$s7SwiftUI17EnvironmentValuesV9lineLimitSiSgvs" => obuntu_sui_ev_ll_set;
    "tintColor": "_$s7SwiftUI17EnvironmentValuesV9tintColorAA0F0VSgvg" => obuntu_sui_ev_tc_get, "_$s7SwiftUI17EnvironmentValuesV9tintColorAA0F0VSgvs" => obuntu_sui_ev_tc_set;
    "lineSpacing": "_$s7SwiftUI17EnvironmentValuesV11lineSpacing12CoreGraphics7CGFloatVvg" => obuntu_sui_ev_ls_get, "_$s7SwiftUI17EnvironmentValuesV11lineSpacing12CoreGraphics7CGFloatVvs" => obuntu_sui_ev_ls_set;
    "displayScale": "_$s7SwiftUI17EnvironmentValuesV12displayScale12CoreGraphics7CGFloatVvg" => obuntu_sui_ev_ds_get, "_$s7SwiftUI17EnvironmentValuesV12displayScale12CoreGraphics7CGFloatVvs" => obuntu_sui_ev_ds_set;
    "layoutDirection": "_$s7SwiftUI17EnvironmentValuesV15layoutDirectionAA06LayoutF0Ovg" => obuntu_sui_ev_ld_get, "_$s7SwiftUI17EnvironmentValuesV15layoutDirectionAA06LayoutF0Ovs" => obuntu_sui_ev_ld_set;
    "scenePhase": "_$s7SwiftUI17EnvironmentValuesV10scenePhaseAA05SceneF0Ovg" => obuntu_sui_ev_sp_get, "_$s7SwiftUI17EnvironmentValuesV10scenePhaseAA05SceneF0Ovs" => obuntu_sui_ev_sp_set;
    "locale": "_$s7SwiftUI17EnvironmentValuesV6locale10Foundation6LocaleVvg" => obuntu_sui_ev_loc_get, "_$s7SwiftUI17EnvironmentValuesV6locale10Foundation6LocaleVvs" => obuntu_sui_ev_loc_set;
    "menuIndicatorVisibility": "_$s7SwiftUI17EnvironmentValuesV23menuIndicatorVisibilityAA0G0Ovg" => obuntu_sui_ev_miv_get, "_$s7SwiftUI17EnvironmentValuesV23menuIndicatorVisibilityAA0G0Ovs" => obuntu_sui_ev_miv_set;
    "defaultMinListRowHeight": "_$s7SwiftUI17EnvironmentValuesV23defaultMinListRowHeight12CoreGraphics7CGFloatVvg" => obuntu_sui_ev_dmlrh_get, "_$s7SwiftUI17EnvironmentValuesV23defaultMinListRowHeight12CoreGraphics7CGFloatVvs" => obuntu_sui_ev_dmlrh_set;
    "accessibilityReduceMotion": "_$s7SwiftUI17EnvironmentValuesV25accessibilityReduceMotionSbvg" => obuntu_sui_ev_arm_get, "_$s7SwiftUI17EnvironmentValuesV25accessibilityReduceMotionSbvs" => obuntu_sui_ev_arm_set;
    "accessibilityDifferentiateWithoutColor": "_$s7SwiftUI17EnvironmentValuesV38accessibilityDifferentiateWithoutColorSbvg" => obuntu_sui_ev_adwc_get, "_$s7SwiftUI17EnvironmentValuesV38accessibilityDifferentiateWithoutColorSbvs" => obuntu_sui_ev_adwc_set;
    "imageScale": "_$s7SwiftUI17EnvironmentValuesV10imageScaleAA5ImageV0F0Ovg" => obuntu_sui_ev_isc_get, "_$s7SwiftUI17EnvironmentValuesV10imageScaleAA5ImageV0F0Ovs" => obuntu_sui_ev_isc_set;
    "resetFocus": "_$s7SwiftUI17EnvironmentValuesV10resetFocusAA05ResetF6ActionVvg" => obuntu_sui_ev_rf_get, "_$s7SwiftUI17EnvironmentValuesV10resetFocusAA05ResetF6ActionVvs" => obuntu_sui_ev_rf_set;
    "undoManager": "_$s7SwiftUI17EnvironmentValuesV11undoManagerSo06NSUndoF0CSgvg" => obuntu_sui_ev_um_get, "_$s7SwiftUI17EnvironmentValuesV11undoManagerSo06NSUndoF0CSgvs" => obuntu_sui_ev_um_set;
    "sidebarRowSize": "_$s7SwiftUI17EnvironmentValuesV14sidebarRowSizeAA07SidebarfG0Ovg" => obuntu_sui_ev_srs_get, "_$s7SwiftUI17EnvironmentValuesV14sidebarRowSizeAA07SidebarfG0Ovs" => obuntu_sui_ev_srs_set;
    "badgeProminence": "_$s7SwiftUI17EnvironmentValuesV15badgeProminenceAA05BadgeF0Vvg" => obuntu_sui_ev_bp_get, "_$s7SwiftUI17EnvironmentValuesV15badgeProminenceAA05BadgeF0Vvs" => obuntu_sui_ev_bp_set;
    "contentTransition": "_$s7SwiftUI17EnvironmentValuesV17contentTransitionAA07ContentF0Vvg" => obuntu_sui_ev_ct_get, "_$s7SwiftUI17EnvironmentValuesV17contentTransitionAA07ContentF0Vvs" => obuntu_sui_ev_ct_set;
    "_buttonBorderShape": "_$s7SwiftUI17EnvironmentValuesV18_buttonBorderShapeAA06ButtonfG0Vvg" => obuntu_sui_ev_bbs_get, "_$s7SwiftUI17EnvironmentValuesV18_buttonBorderShapeAA06ButtonfG0Vvs" => obuntu_sui_ev_bbs_set;
    "colorSchemeContrast": "_$s7SwiftUI17EnvironmentValuesV19colorSchemeContrastAA05ColorfG0Ovg" => obuntu_sui_ev_csc_get, "_$s7SwiftUI17EnvironmentValuesV19colorSchemeContrastAA05ColorfG0Ovs" => obuntu_sui_ev_csc_set;
    "symbolRenderingMode": "_$s7SwiftUI17EnvironmentValuesV19symbolRenderingModeAA06SymbolfG0VSgvg" => obuntu_sui_ev_srm_get, "_$s7SwiftUI17EnvironmentValuesV19symbolRenderingModeAA06SymbolfG0VSgvs" => obuntu_sui_ev_srm_set;
    "symbolColorRenderingMode": "_$s7SwiftUI17EnvironmentValuesVAAE24symbolColorRenderingModeAA06SymbolfgH0VSgvg" => obuntu_sui_ev_scrm_get, "_$s7SwiftUI17EnvironmentValuesVAAE24symbolColorRenderingModeAA06SymbolfgH0VSgvs" => obuntu_sui_ev_scrm_set;
    "dismiss": "_$s7SwiftUI17EnvironmentValuesV7dismissAA13DismissActionVvg" => obuntu_sui_ev_dis_get, "_$s7SwiftUI17EnvironmentValuesV7dismissAA13DismissActionVvs" => obuntu_sui_ev_dis_set;
}

crate::swift_fns! {
    "_$s7SwiftUI17EnvironmentValuesVACycfC" => obuntu_sui_ev_init: values_init,
    "_$s7SwiftUI17EnvironmentValuesVy5ValueQzxmcAA0C3KeyRzluig" => obuntu_sui_ev_custom_get: custom_get,
    "_$s7SwiftUI17EnvironmentValuesVy5ValueQzxmcAA0C3KeyRzluis" => obuntu_sui_ev_custom_set: custom_set,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dismiss_action_default_is_valid_copyable_box() {
        crate::init();
        let idx = key_index("dismiss");
        let ty = key_value_type(idx);
        assert!(ty >= 0x1000);
        // Pre-fill with a non-null bogus address to ensure read_key overwrites it with a valid box.
        let mut slot: u64 = 0xdead_beef_cafe_0000;
        read_key(idx, &mut slot as *mut u64 as usize);
        assert_ne!(slot, 0xdead_beef_cafe_0000);
        assert!(crate::boxes::get::<Dismiss>(slot as usize).is_some());
        // Copying and destroying through Swift's VWT must not crash.
        let copy = Value::copy_from(ty, &slot as *const u64 as usize);
        assert_eq!(unsafe { *(copy.addr() as *const u64) }, slot);
        drop(copy);
        obuntu_abi_swift::metadata::value_destroy(ty as *const c_void, &mut slot as *mut u64 as *mut u8);
    }
}
