//! Parts that were only names for long: `NSVisualEffectView`, a window's place in the middle
//! and its shadow, pictures' parts drawn by themselves, what a person needs of the screen, and
//! the mark on an app's icon.
//!
//! Not provided: what is behind an effect view shown through it, blurred.

use crate::drawing::context;
use crate::views::mark_window_of_view_dirty;
use obuntu_abi_foundation::payload::override_method;
use obuntu_abi_foundation::props::{load, load_or, properties, store, Kind};
use obuntu_abi_foundation::support::*;
use obuntu_bridge_cg::{CGImage, CGPoint, CGRect, CGSize};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

fn rect_of(o: Id, m: &str) -> CGRect {
    let s = obuntu_abi_objc::selector::intern_sel(m);
    let f = obuntu_abi_objc::runtime::class_getMethodImplementation(obuntu_abi_objc::runtime::object_getClass(o), s) as usize;
    let [x, y, w, h] = obuntu_abi_darwin::guest_call::call_c_for_four(f, &[o as u64, s as u64]);
    CGRect::new(x, y, w, h)
}

/// A message with numbers that have a fraction.
fn send_real(o: Id, m: &str, v: &[f64]) {
    let mut all = [0.0; 4];
    all[..v.len()].copy_from_slice(v);
    // Some of the engine's own take them from the message, and an app's from the registers.
    let _message = obuntu_abi_objc::dispatch::AppMessage::new(all);
    obuntu_abi_darwin::guest_call::call_c_fp(imp_of(o, m), &[o as u64, sel(m)], v);
}

// ---------------------------------------------------------------- NSVisualEffectView

/// How bright each material is, in light and in dark, as a Mac shows it with "reduce
/// transparency" on: what cannot be seen through.
fn shade(material: u64) -> [f32; 2] {
    const LIGHT: u64 = 1;
    const DARK: u64 = 2;
    match material {
        3 | 10 => [0.93, 0.21],
        5 | 6 => [0.965, 0.16],
        7 => [0.925, 0.155],
        LIGHT | 8 => [0.93, 0.93],
        DARK | 9 | 13 => [0.13, 0.13],
        11 => [0.95, 0.19],
        17 => [0.96, 0.22],
        18 => [1.0, 0.118],
        21 | 22 => [0.85, 0.11],
        _ => [0.925, 0.196],
    }
}
const SELECTION: u64 = 4;
fn effect_colour(v: Id) -> [f32; 4] {
    let material = load(v, "material");
    if material == SELECTION {
        let name = if load(v, "emphasized") != 0 { "selectedContentBackgroundColor" } else { "unemphasizedSelectedContentBackgroundColor" };
        return crate::drawing::colour(send(class("NSColor"), name, &[]));
    }
    let s = shade(material)[crate::color::is_dark_appearance() as usize];
    [s, s, s, 1.0]
}
extern "C-unwind" fn ve_draw(this: Id, _: Sel, _dirty: CGRect) {
    let Some(c) = context() else { return };
    let (all, mask) = (rect_of(this, "bounds"), load(this, "maskImage") as Id);
    let [r, g, b, a] = effect_colour(this);
    c.save_gstate();
    if !mask.is_null() {
        c.begin_layer();
    }
    c.set_rgb_fill_color(r, g, b, a);
    c.fill_rect(all);
    if !mask.is_null() {
        // Only where the mask is.
        const WHERE_THE_NEW_IS: usize = 6;
        crate::drawing::draw_image(mask, all, CGRect::default(), WHERE_THE_NEW_IS, 1.0, true);
        c.end_layer();
    }
    c.restore_gstate();
}
macro_rules! seen {
    ($($name:ident $key:literal $kind:expr;)*) => {
        $(extern "C-unwind" fn $name(this: Id, _: Sel, v: u64) {
            store(this, $key, $kind, v);
            mark_window_of_view_dirty(this as usize);
        })*
    };
}
seen! {
    set_material "material" Kind::Int;
    set_blending "blendingMode" Kind::Int;
    set_state "state" Kind::Int;
    set_mask "maskImage" Kind::Strong;
}
extern "C-unwind" fn set_emphasized(this: Id, _: Sel, yes: bool) {
    store(this, "emphasized", Kind::Int, yes as u64);
    mark_window_of_view_dirty(this as usize);
}
extern "C-unwind" fn is_emphasized(this: Id, _: Sel) -> bool {
    load(this, "emphasized") != 0
}

// ---------------------------------------------------------------- NSGlassEffectView

/// What is behind glass is not blurred here, so it has the colour that a Mac gives it when it is
/// not to be seen through. The clear kind lets half of what is behind it through.
extern "C-unwind" fn glass_draw(this: Id, _: Sel, _dirty: CGRect) {
    const PANEL: u64 = 17;
    const CLEAR: u64 = 1;
    let Some(c) = context() else { return };
    let s = shade(PANEL)[crate::color::is_dark_appearance() as usize];
    let tint = load(this, "tintColor") as Id;
    let mut color = [s, s, s, 1.0];
    if !tint.is_null() {
        let t = crate::drawing::colour(tint);
        color = std::array::from_fn(|i| if i < 3 { color[i] + (t[i] - color[i]) * t[3] } else { 1.0 });
    }
    if load(this, "style") == CLEAR {
        color[3] = 0.5;
    }
    c.save_gstate();
    c.set_rgb_fill_color(color[0], color[1], color[2], color[3]);
    c.fill_rounded_rect(rect_of(this, "bounds"), f64::from_bits(load(this, "cornerRadius")).max(0.0));
    c.restore_gstate();
}
/// Glass, and the group of several, keep one view that is as large as they are.
extern "C-unwind" fn glass_set_content(this: Id, _: Sel, new: Id) {
    let old = load(this, "contentView") as Id;
    if old == new {
        return;
    }
    if !old.is_null() {
        send(old, "removeFromSuperview", &[]);
    }
    store(this, "contentView", Kind::Strong, new as u64);
    if new.is_null() {
        return;
    }
    let all = rect_of(this, "bounds");
    send_real(new, "setFrame:", &[all.origin.x, all.origin.y, all.size.width, all.size.height]);
    const WITH_ITS_SIZE: usize = 2 | 16;
    send(new, "setAutoresizingMask:", &[WITH_ITS_SIZE]);
    send(this, "addSubview:", &[new as usize]);
}
seen! {
    glass_set_style "style" Kind::Int;
    glass_set_tint "tintColor" Kind::Strong;
}
extern "C-unwind" fn glass_set_radius(this: Id, _: Sel, r: f64) {
    store(this, "cornerRadius", Kind::Real, r.to_bits());
    mark_window_of_view_dirty(this as usize);
}

// ---------------------------------------------------------------- Windows

extern "C-unwind" fn w_center(this: Id, _: Sel) {
    let own = send(this, "screen", &[]);
    let screen = if own.is_null() { send(class("NSScreen"), "mainScreen", &[]) } else { own };
    if screen.is_null() {
        return;
    }
    let (all, f) = (rect_of(screen, "visibleFrame"), rect_of(this, "frame"));
    // Twice as much room is under it as over it, but for one that has little of either.
    let over = (all.size.height - f.size.height).max(0.0) / 3.0;
    let at = [all.origin.x + ((all.size.width - f.size.width) * 0.5).round(), all.origin.y + (all.size.height - f.size.height - over).round()];
    send_real(this, "setFrameOrigin:", &at);
}
/// The desktop draws the shadows of windows; what the app wants of its own is kept for it.
extern "C-unwind" fn w_shadow(this: Id, _: Sel) -> bool {
    load_or(this, "hasShadow", 1) != 0
}
extern "C-unwind" fn w_set_shadow(this: Id, _: Sel, yes: bool) {
    store(this, "hasShadow", Kind::Int, yes as u64);
}
/// `CGSSetWindowAlpha`: by a window's number.
pub extern "C" fn cgs_set_alpha(_connection: u32, window: u32, alpha: f32) -> i32 {
    const NO_SUCH: i32 = 1000;
    let app = crate::app::application_if_any();
    let w = if app.is_null() { NIL } else { send(app, "windowWithWindowNumber:", &[window as usize]) };
    if w.is_null() {
        return NO_SUCH;
    }
    send_real(w, "setAlphaValue:", &[alpha as f64]);
    0
}

// ---------------------------------------------------------------- A picture's own part

/// Draws one representation of a picture as the whole picture would be.
fn draw_rep(rep: Id, to: CGRect, from: CGRect, operation: usize, opacity: f64, upright: bool) -> bool {
    let bitmap = if responds(rep, "CGImage") { send(rep, "CGImage", &[]) } else { NIL };
    let Some(picture) = (unsafe { (bitmap as *const CGImage).as_ref() }) else { return false };
    let size = size_of(rep).unwrap_or(CGSize { width: picture.width as f64, height: picture.height as f64 });
    let image = Held::owned(crate::image::init_image_from_rgba(send(class("NSImage"), "alloc", &[]), picture.width, picture.height, picture.rgba.clone(), size));
    if image.get().is_null() || context().is_none() {
        return false;
    }
    crate::drawing::draw_image(image.get(), to, from, operation, opacity, upright);
    true
}
fn sel(m: &str) -> u64 {
    obuntu_abi_objc::selector::intern_sel(m) as u64
}
fn imp_of(o: Id, m: &str) -> usize {
    obuntu_abi_objc::runtime::class_getMethodImplementation(obuntu_abi_objc::runtime::object_getClass(o), sel(m) as Sel) as usize
}
fn size_of(rep: Id) -> Option<CGSize> {
    let (w, h) = obuntu_abi_darwin::guest_call::call_c_for_pair(imp_of(rep, "size"), &[rep as u64, sel("size")], &[]);
    (w > 0.0 && h > 0.0).then_some(CGSize { width: w, height: h })
}
const COPY: usize = 1;
extern "C-unwind" fn r_draw_all(this: Id, _: Sel, to: CGRect, from: CGRect, operation: usize, opacity: f64, respect: bool, _hints: Id) -> bool {
    draw_rep(this, to, from, operation, opacity, respect)
}
extern "C-unwind" fn r_draw_in(this: Id, _: Sel, to: CGRect) -> bool {
    draw_rep(this, to, CGRect::default(), COPY, 1.0, true)
}
extern "C-unwind" fn r_draw_at(this: Id, _: Sel, at: CGPoint) -> bool {
    let size = size_of(this).unwrap_or_default();
    draw_rep(this, CGRect { origin: at, size }, CGRect::default(), COPY, 1.0, true)
}
extern "C-unwind" fn r_draw(this: Id, s: Sel) -> bool {
    r_draw_at(this, s, CGPoint::default())
}

// ---------------------------------------------------------------- What a person needs

/// A setting of the desktop's, asked for now and then.
fn setting(of: &'static str, key: &'static str) -> Option<String> {
    type Known = HashMap<&'static str, (Instant, Option<String>)>;
    static KNOWN: Mutex<Option<Known>> = Mutex::new(None);
    const A_WHILE: Duration = Duration::from_secs(5);
    let mut known = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    let known = known.get_or_insert_with(HashMap::new);
    if let Some((_, v)) = known.get(key).filter(|k| k.0.elapsed() < A_WHILE) {
        return v.clone();
    }
    let said = std::process::Command::new("gsettings").args(["get", of, key]).stderr(std::process::Stdio::null()).output().ok().filter(|o| o.status.success());
    let v = said.map(|o| String::from_utf8_lossy(&o.stdout).trim().trim_matches('\'').to_owned());
    known.insert(key, (Instant::now(), v.clone()));
    v
}
extern "C-unwind" fn less_motion(_: Id, _: Sel) -> bool {
    setting("org.gnome.desktop.interface", "enable-animations").as_deref() == Some("false")
}
extern "C-unwind" fn more_contrast(_: Id, _: Sel) -> bool {
    setting("org.gnome.desktop.a11y.interface", "high-contrast").as_deref() == Some("true")
}
/// Nothing here is seen through already, so an app need not do what is hard to see through.
extern "C-unwind" fn less_transparency(this: Id, s: Sel) -> bool {
    more_contrast(this, s)
}
extern "C-unwind" fn turned_colours(_: Id, _: Sel) -> bool {
    setting("org.gnome.desktop.a11y.magnifier", "invert-lightness").as_deref() == Some("true") && setting("org.gnome.desktop.a11y.applications", "screen-magnifier-enabled").as_deref() == Some("true")
}
extern "C-unwind" fn shapes_too(_: Id, _: Sel) -> bool {
    // GNOME's "on/off shapes": what a switch says is not only its colour.
    setting("org.gnome.desktop.a11y.interface", "show-status-shapes").as_deref() == Some("true")
}
extern "C-unwind" fn screen_reader(_: Id, _: Sel) -> bool {
    setting("org.gnome.desktop.a11y.applications", "screen-reader-enabled").as_deref() == Some("true")
}

// ---------------------------------------------------------------- The mark on an icon

type Marker = fn(&str);
static MARKER: std::sync::OnceLock<Marker> = std::sync::OnceLock::new();
/// The part that talks to the desktop says how an icon is marked.
pub fn set_marker(m: Marker) {
    let _ = MARKER.set(m);
}
pub(crate) fn mark_icon(words: &str) {
    if let Some(m) = MARKER.get() {
        m(words);
    }
}

pub fn register() {
    let v = class("NSVisualEffectView") as *mut _;
    properties(v, Kind::Strong, &["maskImage"]);
    properties(v, Kind::Int, &["material", "blendingMode", "state"]);
    for (s, f) in [
        ("setMaterial:", set_material as P),
        ("setBlendingMode:", set_blending as P),
        ("setState:", set_state as P),
        ("setMaskImage:", set_mask as P),
        ("setEmphasized:", set_emphasized as P),
        ("isEmphasized", is_emphasized as P),
        ("drawRect:", ve_draw as P),
    ] {
        override_method(v, s, f);
    }
    let group = obuntu_abi_foundation::payload::subclass("NSGlassEffectContainerView", "NSView");
    properties(group as *mut _, Kind::Strong, &["contentView"]);
    properties(group as *mut _, Kind::Real, &["spacing"]);
    override_method(group as *mut _, "setContentView:", glass_set_content as P);
    let g = class("NSGlassEffectView") as *mut _;
    for (s, f) in [("setContentView:", glass_set_content as P), ("setTintColor:", glass_set_tint as P), ("setStyle:", glass_set_style as P), ("setCornerRadius:", glass_set_radius as P), ("drawRect:", glass_draw as P)] {
        override_method(g, s, f);
    }
    let w = class("NSWindow") as *mut _;
    for (s, f) in [("center", w_center as P), ("hasShadow", w_shadow as P), ("setHasShadow:", w_set_shadow as P)] {
        override_method(w, s, f);
    }
    let r = class("NSBitmapImageRep") as *mut _;
    for (s, f) in [("drawInRect:fromRect:operation:fraction:respectFlipped:hints:", r_draw_all as P), ("drawInRect:", r_draw_in as P), ("drawAtPoint:", r_draw_at as P), ("draw", r_draw as P)] {
        override_method(r, s, f);
    }
    let k = class("NSWorkspace") as *mut _;
    for (s, f) in [
        ("accessibilityDisplayShouldReduceMotion", less_motion as P),
        ("accessibilityDisplayShouldIncreaseContrast", more_contrast as P),
        ("accessibilityDisplayShouldReduceTransparency", less_transparency as P),
        ("accessibilityDisplayShouldInvertColors", turned_colours as P),
        ("accessibilityDisplayShouldDifferentiateWithoutColor", shapes_too as P),
        ("isVoiceOverEnabled", screen_reader as P),
    ] {
        override_method(k, s, f);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_goes_to_the_middle_and_keeps_its_shadow() {
        crate::init_appkit_classes();
        let w = crate::window::create_window("middle", 400, 300);
        send(w, "center", &[]);
        let (f, all) = (rect_of(w, "frame"), rect_of(send(class("NSScreen"), "mainScreen", &[]), "visibleFrame"));
        assert!(((f.origin.x - all.origin.x) - (all.size.width - f.size.width) * 0.5).abs() <= 1.0, "{f:?} in {all:?}");
        let (under, over) = (f.origin.y - all.origin.y, all.origin.y + all.size.height - f.origin.y - f.size.height);
        assert!((under - over * 2.0).abs() <= 2.0, "{under} under and {over} over");
        assert!(asks(w, "hasShadow", &[]));
        send(w, "setHasShadow:", &[0]);
        assert!(!asks(w, "hasShadow", &[]));
    }
    #[test]
    fn a_pictures_part_is_drawn_and_an_effect_has_its_colour() {
        crate::init_appkit_classes();
        pooled(|| {
            let new = |n: u32, colour: [u8; 4]| {
                let size = CGSize { width: n as f64, height: n as f64 };
                let i = crate::image::init_image_from_rgba(send(class("NSImage"), "alloc", &[]), n, n, colour.repeat((n * n) as usize), size);
                list(send(i, "representations", &[]))[0]
            };
            let (from, to) = (new(4, [255, 0, 0, 255]), new(10, [0; 4]));
            let bytes = |r: Id| unsafe { std::slice::from_raw_parts(send(r, "bitmapData", &[]) as *const u8, send(r, "bytesPerRow", &[]) as usize * send(r, "pixelsHigh", &[]) as usize) };
            let gfx = class("NSGraphicsContext");
            let own = send(gfx, "graphicsContextWithBitmapImageRep:", &[to as usize]);
            let before = send(gfx, "currentContext", &[]);
            send(gfx, "setCurrentContext:", &[own as usize]);
            assert!(draw_rep(from, CGRect::new(2.0, 2.0, 4.0, 4.0), CGRect::default(), COPY, 1.0, false));
            send(gfx, "setCurrentContext:", &[before as usize]);
            let red = bytes(to).chunks_exact(4).filter(|p| p[0] > 200 && p[3] > 200).count();
            assert_eq!(red, 16);
            let v = send(send(class("NSVisualEffectView"), "alloc", &[]), "init", &[]);
            send(v, "setMaterial:", &[13]);
            assert_eq!((send(v, "material", &[]) as usize, effect_colour(v)), (13, [0.13, 0.13, 0.13, 1.0]));
        });
    }
}
