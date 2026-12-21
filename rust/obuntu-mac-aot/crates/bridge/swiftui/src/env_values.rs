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
};

/// The action behind `OpenURLAction`.
pub struct OpenUrl;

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

/// The environment key a `KeyPath<EnvironmentValues, _>` object names: its pattern's first
/// component is external (header discriminator 0) and points at a property descriptor.
pub fn key_of_keypath(kp: usize) -> Option<usize> {
    if kp < 0x1000 {
        return None;
    }
    let pattern = unsafe { (*(kp as *const obuntu_abi_swift::cast::SwiftKeyPathObject)).pattern } as usize;
    if pattern < 0x1000 {
        return None;
    }
    let header = unsafe { *((pattern + 20) as *const u32) };
    if (header >> 24) & 0x7f != 0 {
        return None;
    }
    let slot = pattern + 24;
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

/// Resolves the `Environment` property at `ptr` (type `meta`) to `.value(current)`.
pub fn link_environment(ptr: usize, meta_env: usize) {
    let value_type = arg(meta_env, 0);
    let content_meta = generic(ENVIRONMENT_CONTENT, &[value_type]);
    let case = obuntu_abi_swift::tuple_meta::host_enum_case(ptr as *const c_void, content_meta as *const c_void);
    if case != 0 {
        return;
    }
    let kp = unsafe { *(ptr as *const usize) };
    let Some(key) = key_of_keypath(kp) else {
        if crate::trace() {
            eprintln!("[swiftui] environment key path {kp:#x} names no known environment value");
        }
        return;
    };
    crate::swift::release_object(kp);
    read_key(key, ptr);
    let size = obuntu_abi_swift::metadata::metadata_size(content_meta as *const c_void);
    unsafe { *((ptr + size - 1) as *mut u8) = 1 };
}

/// `Environment(_ keyPath:)`: key path (owned), `Value` → `.keyPath(kp)`.
extern "C" fn environment_init(f: &mut SwiftFrame) {
    let value_type = f.arg(1) as usize;
    let content_meta = generic(ENVIRONMENT_CONTENT, &[value_type]);
    let size = obuntu_abi_swift::metadata::metadata_size(content_meta as *const c_void);
    unsafe {
        *(f.indirect as *mut u64) = f.arg(0);
        *((f.indirect as usize + size - 1) as *mut u8) = 0;
    }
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
    match key_of_keypath(kp) {
        Some(key) => read_key(key, f.indirect as usize),
        None => unsafe { std::ptr::write_bytes(f.indirect as *mut u8, 0, obuntu_abi_swift::metadata::metadata_size(value_type as *const c_void)) },
    }
}

/// `OpenURLAction.callAsFunction(_ url: URL)`: the desktop opens it.
extern "C" fn open_url_call(f: &mut SwiftFrame) {
    let url = crate::environment::read_url([f.arg(0)].as_ptr() as usize);
    crate::environment::open_url(&url);
}

crate::swift_fns! {
    "_$s7SwiftUI11EnvironmentVyACyxGs7KeyPathCyAA0C6ValuesVxGcfC" => obuntu_sui_env_init: environment_init,
    "_$s7SwiftUI11EnvironmentV12wrappedValuexvg" => obuntu_sui_env_get: environment_get,
    "_$s7SwiftUI13OpenURLActionV14callAsFunctionyy10Foundation3URLVF" => obuntu_sui_open_url: open_url_call,
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    register_swift_fns(syms);
    for (i, k) in KEYS.iter().enumerate() {
        syms.insert(k.descriptor_symbol, descriptor_of(i));
    }
}
