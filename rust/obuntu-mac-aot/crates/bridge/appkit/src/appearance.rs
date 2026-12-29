//! `NSAppearance`: light or dark. An app looks as the desktop does unless it says otherwise,
//! for itself, a window or a view, and changes with it while it runs.

use crate::color;
use crate::state::store;
use crate::window::windows;
use obuntu_abi_foundation::payload::pin_immortal;
use obuntu_abi_foundation::props::{self, Kind};
use obuntu_abi_foundation::support::*;
use std::cell::Cell;
use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

const LIGHT: &str = "NSAppearanceNameAqua";
const DARK: &str = "NSAppearanceNameDarkAqua";
const NAMES: [&str; 8] = [
    LIGHT,
    DARK,
    "NSAppearanceNameVibrantLight",
    "NSAppearanceNameVibrantDark",
    "NSAppearanceNameAccessibilityHighContrastAqua",
    "NSAppearanceNameAccessibilityHighContrastDarkAqua",
    "NSAppearanceNameAccessibilityHighContrastVibrantLight",
    "NSAppearanceNameAccessibilityHighContrastVibrantDark",
];

/// The one object for a name; nil for a name that is not known.
fn named(name: &str) -> Id {
    static ALL: OnceLock<Vec<usize>> = OnceLock::new();
    let all = ALL.get_or_init(|| NAMES.iter().map(|n| pin_immortal(obuntu_abi_foundation::payload::alloc_with_payload(class("NSAppearance") as *const _, Mutex::new(n.to_string()))) as usize).collect());
    NAMES.iter().position(|n| *n == name).map_or(NIL, |i| all[i] as Id)
}
fn name_of(o: Id) -> String {
    if o.is_null() { String::new() } else { with::<String, _>(o, |s| s.clone()) }
}

/// What the desktop looks like: not known, light or dark.
static SYSTEM: AtomicU8 = AtomicU8::new(0);
static SOURCE: OnceLock<fn() -> Option<bool>> = OnceLock::new();
/// Names who knows whether the desktop is dark.
pub fn set_source(f: fn() -> Option<bool>) {
    let _ = SOURCE.set(f);
}
fn system() -> Id {
    if SYSTEM.load(Ordering::Acquire) == 0 {
        // Obuntu is dark where nobody says.
        let dark = SOURCE.get().and_then(|f| f()).unwrap_or(true);
        let _ = SYSTEM.compare_exchange(0, 1 + dark as u8, Ordering::AcqRel, Ordering::Acquire);
    }
    named(if SYSTEM.load(Ordering::Acquire) == 2 { DARK } else { LIGHT })
}
static APP: AtomicUsize = AtomicUsize::new(0);
/// How many windows and views have been given one of their own.
static OWN: AtomicUsize = AtomicUsize::new(0);
thread_local! {
    /// What is drawn with now.
    static CURRENT: Cell<usize> = const { Cell::new(0) };
}
fn of_app() -> Id {
    match APP.load(Ordering::Acquire) {
        0 => system(),
        a => a as Id,
    }
}
pub(crate) fn current() -> Id {
    match CURRENT.with(Cell::get) {
        0 => of_app(),
        a => a as Id,
    }
}
pub(crate) fn is_dark() -> bool {
    name_of(current()).contains("Dark")
}
/// Of a window or view: its own, or that of what it is in.
pub(crate) fn of(o: usize) -> Id {
    if OWN.load(Ordering::Acquire) == 0 {
        return of_app();
    }
    let own = |o: usize| props::load(o as Id, "appearance") as Id;
    let (mut at, mut window) = (o, 0);
    while at != 0 {
        let a = own(at);
        if !a.is_null() {
            return a;
        }
        let up = store().lock().unwrap().views.get(&at).map(|v| (v.superview, v.window));
        let Some((up, w)) = up else { break };
        (at, window) = (up, if w != 0 { w } else { window });
    }
    let a = if window != 0 { own(window) } else { NIL };
    if a.is_null() { of_app() } else { a }
}
/// Does something with an appearance as the one to draw with.
pub(crate) fn drawing<R>(a: Id, f: impl FnOnce() -> R) -> R {
    let before = CURRENT.with(|c| c.replace(a as usize));
    let r = f();
    CURRENT.with(|c| c.set(before));
    r
}

static CHANGED: Mutex<Vec<fn()>> = Mutex::new(Vec::new());
/// Has `f` called on the main thread when the app looks different.
pub fn on_change(f: fn()) {
    CHANGED.lock().unwrap_or_else(|e| e.into_inner()).push(f);
}
/// The desktop is light or dark now. For the main thread.
pub fn desktop_changed(dark: bool) {
    let new = 1 + dark as u8;
    if SYSTEM.swap(new, Ordering::AcqRel) != new && APP.load(Ordering::Acquire) == 0 {
        everything_changed();
    }
}
fn everything_changed() {
    let shared = class("NSApplication");
    let app = if shared.is_null() { NIL } else { send(shared, "sharedApplication", &[]) };
    let key = text("effectiveAppearance") as usize;
    // Pictures by name may be others now.
    crate::image::forget_named_images();
    let all: Vec<usize> = windows().lock().unwrap().keys().copied().collect();
    send(app, "willChangeValueForKey:", &[key]);
    send(app, "didChangeValueForKey:", &[key]);
    for w in all {
        window_changed(w);
    }
    let hooks = CHANGED.lock().unwrap_or_else(|e| e.into_inner()).clone();
    hooks.iter().for_each(|f| f());
}
fn window_changed(w: usize) {
    let key = text("effectiveAppearance") as usize;
    let Some(root) = windows().lock().unwrap().get(&w).map(|s| s.frame_view) else { return };
    send(w as Id, "willChangeValueForKey:", &[key]);
    send(w as Id, "didChangeValueForKey:", &[key]);
    view_changed(root);
    if let Some(s) = windows().lock().unwrap().get_mut(&w) {
        s.dirty = true;
    }
}
fn view_changed(v: usize) {
    let inside = {
        let mut st = store().lock().unwrap();
        let Some(s) = st.views.get_mut(&v) else { return };
        s.needs_display = true;
        s.subviews.clone()
    };
    drawing(of(v), || send(v as Id, "viewDidChangeEffectiveAppearance", &[]));
    inside.into_iter().for_each(view_changed);
    if store().lock().unwrap().views.get(&v).is_some_and(|s| s.objc_layer != 0) {
        send(v as Id, "setNeedsDisplay:", &[1]);
    }
}

/// Colours a view keeps that are others now: before it is drawn.
pub(crate) fn refresh(v: usize) {
    let from = store().lock().unwrap().views.get(&v).map(|s| (s.text_from, s.bg_from));
    let Some((ink, back)) = from.filter(|f| *f != (0, 0)) else { return };
    let (ink, back) = (color::kept(ink), color::kept(back));
    if let Some(s) = store().lock().unwrap().views.get_mut(&v) {
        s.text_color = ink.unwrap_or(s.text_color);
        s.bg_color = back.unwrap_or(s.bg_color);
    }
}

extern "C-unwind" fn a_named(_: Id, _: Sel, name: Id) -> Id {
    string(name).map_or(NIL, |n| named(&n))
}
extern "C-unwind" fn a_current(_: Id, _: Sel) -> Id {
    current()
}
extern "C-unwind" fn a_set_current(_: Id, _: Sel, a: Id) {
    CURRENT.with(|c| c.set(a as usize));
}
extern "C-unwind" fn a_name(this: Id, _: Sel) -> Id {
    text(&name_of(this))
}
extern "C-unwind" fn a_perform(this: Id, _: Sel, block: Id) {
    drawing(this, || call(block, &[]));
}
extern "C-unwind" fn a_best(this: Id, _: Sel, names: Id) -> Id {
    let (me, all) = (name_of(this), list(names));
    let has = |n: &str| all.iter().copied().find(|&a| string(a).as_deref() == Some(n));
    let dark = me.contains("Dark");
    // Itself, or else what it is a kind of.
    let plain = me.replace("AccessibilityHighContrast", "");
    let base = plain.replace(if dark { "VibrantDark" } else { "VibrantLight" }, if dark { "DarkAqua" } else { "Aqua" });
    has(&me).or_else(|| has(&plain)).or_else(|| has(&base)).or_else(|| if dark { has(LIGHT) } else { None }).unwrap_or(NIL)
}
extern "C-unwind" fn a_vibrant(this: Id, _: Sel) -> bool {
    name_of(this).contains("Vibrant")
}

extern "C-unwind" fn app_own(_: Id, _: Sel) -> Id {
    APP.load(Ordering::Acquire) as Id
}
extern "C-unwind" fn app_set(_: Id, _: Sel, a: Id) {
    let before = of_app();
    APP.store(a as usize, Ordering::Release);
    if before != of_app() {
        everything_changed();
    }
}
extern "C-unwind" fn app_effective(_: Id, _: Sel) -> Id {
    of_app()
}
extern "C-unwind" fn own(this: Id, _: Sel) -> Id {
    props::load(this, "appearance") as Id
}
extern "C-unwind" fn set_own(this: Id, _: Sel, a: Id) {
    let before = of(this as usize);
    if !a.is_null() {
        OWN.fetch_add(1, Ordering::AcqRel);
    }
    props::store(this, "appearance", Kind::Strong, a as u64);
    if before != of(this as usize) {
        if is_a(this, "NSWindow") { window_changed(this as usize) } else { view_changed(this as usize) }
        crate::views::mark_window_of_view_dirty(this as usize);
    }
}
extern "C-unwind" fn effective(this: Id, _: Sel) -> Id {
    of(this as usize)
}
extern "C-unwind" fn nothing(_: Id, _: Sel) {
    // `NSView`'s own: what it has is drawn again as it is.
}

pub fn register() {
    let c = define::<String>("NSAppearance", "NSObject");
    class_methods(c, &[
        ("appearanceNamed:", a_named as P),
        ("currentAppearance", a_current as P),
        ("setCurrentAppearance:", a_set_current as P),
        ("currentDrawingAppearance", a_current as P),
    ]);
    methods(c, &[
        ("name", a_name as P),
        ("performAsCurrentDrawingAppearance:", a_perform as P),
        ("bestMatchFromAppearancesWithNames:", a_best as P),
        ("allowsVibrancy", a_vibrant as P),
        ("copyWithZone:", same as P),
    ]);
}
/// What windows, views and the app have of it.
pub fn register_owners() {
    methods(class("NSApplication"), &[("appearance", app_own as P), ("setAppearance:", app_set as P), ("effectiveAppearance", app_effective as P)]);
    for c in ["NSWindow", "NSView"] {
        methods(class(c), &[("appearance", own as P), ("setAppearance:", set_own as P), ("effectiveAppearance", effective as P)]);
    }
    methods(class("NSView"), &[("viewDidChangeEffectiveAppearance", nothing as P)]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_app_looks_as_the_desktop_does_or_as_it_says() {
        let _key = crate::KEY_WINDOW.lock().unwrap_or_else(|e| e.into_inner());
        crate::init_appkit_classes();
        desktop_changed(true);
        let app = send(class("NSApplication"), "sharedApplication", &[]);
        let look = |o: Id| string(send(send(o, "effectiveAppearance", &[]), "name", &[])).unwrap();
        let label = send(class("NSColor"), "labelColor", &[]);
        let (field, w) = (send(class("NSTextField"), "new", &[]), send(class("NSWindow"), "new", &[]));
        send(field, "setTextColor:", &[label as usize]);
        send(send(w, "contentView", &[]), "addSubview:", &[field as usize]);
        let ink = || {
            drawing(of(field as usize), || refresh(field as usize));
            store().lock().unwrap().views[&(field as usize)].text_color[0]
        };
        assert_eq!((look(app).as_str(), look(field).as_str(), color::rgba(label as usize).unwrap()[0] > 0.5, ink() > 0.5), (DARK, DARK, true, true));
        desktop_changed(false);
        assert_eq!((look(app).as_str(), look(field).as_str(), color::rgba(label as usize).unwrap()[0] > 0.5, ink() > 0.5), (LIGHT, LIGHT, false, false));
        // A window of its own, and a view in it.
        send(w, "setAppearance:", &[named(DARK) as usize]);
        assert_eq!((look(app).as_str(), look(field).as_str(), ink() > 0.5), (LIGHT, DARK, true));
        send(field, "setAppearance:", &[named(LIGHT) as usize]);
        assert_eq!((look(w).as_str(), look(field).as_str(), ink() > 0.5), (DARK, LIGHT, false));
        // A colour an app makes as it is asked for.
        extern "C" fn make(_: Id, a: Id) -> Id {
            let dark = string(send(a, "name", &[])).unwrap() == DARK;
            crate::color::make_color(dark as u8 as f32, 0.0, 0.0, 1.0)
        }
        // A block that is there for good: what it is, that, where its code is, and its size.
        const GLOBAL: usize = 1 << 28;
        let about = Box::leak(Box::new([0usize, 32]));
        let b = Box::leak(Box::new([obuntu_abi_objc::blocks::_NSConcreteGlobalBlock.as_ptr() as usize, GLOBAL, make as *const () as usize, about.as_ptr() as usize])).as_ptr();
        let own = send(class("NSColor"), "colorWithName:dynamicProvider:", &[0, b as usize]);
        assert_eq!((color::rgba(own as usize).unwrap()[0], drawing(named(DARK), || color::rgba(own as usize).unwrap()[0])), (0.0, 1.0));
        let best = |a: &str, of: [&str; 2]| string(send(named(a), "bestMatchFromAppearancesWithNames:", &[array(of.map(text).to_vec()) as usize]));
        assert_eq!((best(NAMES[3], [LIGHT, DARK]).as_deref(), best(DARK, [NAMES[2], LIGHT]).as_deref()), (Some(DARK), Some(LIGHT)));
        desktop_changed(true);
        windows().lock().unwrap().remove(&(w as usize));
    }
}
