//! More of colours, fonts and pointers: other ways to say a colour, keeping both in files and
//! settings the way macOS does, and what a font manager remembers.

use crate::color::{color_rgba_for, make_color};
use obuntu_abi_foundation::payload::override_method;
use obuntu_abi_foundation::props::{self, properties, property, Kind};
use obuntu_abi_foundation::support::*;
use obuntu_abi_objc::selector::intern_sel;
use obuntu_bridge_cg::CGPoint;

fn new(r: f64, g: f64, b: f64, a: f64) -> Id {
    objc_autorelease(make_color(r as f32, g as f32, b as f32, a as f32))
}
fn parts(c: Id) -> [f64; 4] {
    color_rgba_for(c).map(f64::from)
}
fn put(to: [*mut f64; 5], v: [f64; 5]) {
    for (to, v) in to.into_iter().zip(v).filter(|t| !t.0.is_null()) {
        // SAFETY: a place of the caller's.
        unsafe { *to = v };
    }
}

// ---------------------------------------------------------------- Hue and ink

fn hue([r, g, b, a]: [f64; 4]) -> [f64; 4] {
    let (high, low) = (r.max(g).max(b), r.min(g).min(b));
    let d = high - low;
    let h = if d == 0.0 {
        0.0
    } else if high == r {
        ((g - b) / d).rem_euclid(6.0)
    } else if high == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    [h / 6.0, if high == 0.0 { 0.0 } else { d / high }, high, a]
}
fn ink([r, g, b, a]: [f64; 4]) -> [f64; 5] {
    let k = 1.0 - r.max(g).max(b);
    let of = |v: f64| if k >= 1.0 { 0.0 } else { (1.0 - v - k) / (1.0 - k) };
    [of(r), of(g), of(b), k, a]
}
extern "C-unwind" fn get_hue(c: Id, _: Sel, h: *mut f64, s: *mut f64, b: *mut f64, a: *mut f64) {
    let [x, y, z, w] = hue(parts(c));
    put([h, s, b, a, std::ptr::null_mut()], [x, y, z, w, 0.0]);
}
extern "C-unwind" fn get_ink(o: Id, _: Sel, c: *mut f64, m: *mut f64, y: *mut f64, k: *mut f64, a: *mut f64) {
    put([c, m, y, k, a], ink(parts(o)));
}
extern "C-unwind" fn of_ink(_: Id, _: Sel, c: f64, m: f64, y: f64, k: f64, a: f64) -> Id {
    let of = |v: f64| (1.0 - v.clamp(0.0, 1.0)) * (1.0 - k.clamp(0.0, 1.0));
    new(of(c), of(m), of(y), a)
}
macro_rules! part {
    ($($sel:literal $f:ident $i:literal),*) => {&[$(($sel, { extern "C-unwind" fn f(c: Id, _: Sel) -> f64 { $f(parts(c))[$i] } f as P })),*]};
}
fn has_grey_space(c: Id) -> bool {
    string(send(c, "colorSpaceName", &[])).is_some_and(|n| n.contains("White"))
}
extern "C-unwind" fn count(c: Id, _: Sel) -> isize {
    if has_grey_space(c) { 2 } else { 4 }
}
extern "C-unwind" fn components(c: Id, s: Sel, to: *mut f64) {
    let [r, g, b, a] = parts(c);
    let all: &[f64] = &if count(c, s) == 2 { vec![r, a] } else { vec![r, g, b, a] };
    // SAFETY: the caller has room for as many as `numberOfComponents` says.
    unsafe { std::ptr::copy_nonoverlapping(all.as_ptr(), to, all.len()) };
}
extern "C-unwind" fn of_components(_: Id, _: Sel, space: Id, from: *const f64, n: isize) -> Id {
    if from.is_null() || n < 1 {
        return NIL;
    }
    // SAFETY: the caller's components.
    let v = unsafe { std::slice::from_raw_parts(from, n as usize) };
    let _ = space;
    match *v {
        [w, a] => new(w, w, w, a),
        [r, g, b, a] => new(r, g, b, a),
        [c, m, y, k, a] => of_ink(NIL, std::ptr::null(), c, m, y, k, a),
        _ => NIL,
    }
}
/// `NSColorType`: said by its parts, for all there are here.
/// The picture a colour is made of, if it is.
pub(crate) fn pattern_of(c: Id) -> Id {
    props::load(c, "patternImage") as Id
}
/// The name a colour of the system's has, if it is one.
fn system_name(c: Id) -> Id {
    props::load(c, "systemName") as Id
}
extern "C-unwind" fn kind(c: Id, _: Sel) -> isize {
    const PLAIN: isize = 0;
    const PATTERN: isize = 1;
    const CATALOG: isize = 2;
    if !pattern_of(c).is_null() { PATTERN } else if !system_name(c).is_null() { CATALOG } else { PLAIN }
}
extern "C-unwind" fn of_pattern(_: Id, _: Sel, image: Id) -> Id {
    if image.is_null() {
        return NIL;
    }
    // What it looks like from afar, for those that ask a pattern for a colour.
    let (mut sum, mut n) = ([0f64; 4], 0f64);
    if let Some((_, p, ..)) = crate::dragging::pixels_of(image) {
        for p in p.chunks_exact(4) {
            let a = p[3] as f64 / 255.0;
            (0..3).for_each(|i| sum[i] += p[i] as f64 / 255.0 * a);
            (sum[3], n) = (sum[3] + a, n + 1.0);
        }
    }
    let a = sum[3].max(1e-9);
    let c = new(sum[0] / a, sum[1] / a, sum[2] / a, sum[3] / n.max(1.0));
    props::store(c, "patternImage", Kind::Strong, image as u64);
    c
}
extern "C-unwind" fn pattern_image(c: Id, _: Sel) -> Id {
    pattern_of(c)
}
extern "C-unwind" fn catalog(c: Id, _: Sel) -> Id {
    if system_name(c).is_null() { NIL } else { text("System") }
}
extern "C-unwind" fn catalog_name(c: Id, _: Sel) -> Id {
    system_name(c)
}
extern "C-unwind" fn space_name(c: Id, s: Sel) -> Id {
    text(match kind(c, s) {
        1 => "NSPatternColorSpace",
        2 => "NSNamedColorSpace",
        _ => "NSCalibratedRGBColorSpace",
    })
}
/// The colour as one of another kind, or nil where there is no such.
extern "C-unwind" fn as_kind(c: Id, s: Sel, wanted: isize) -> Id {
    match (wanted, kind(c, s)) {
        (w, k) if w == k => c,
        (0, _) => {
            let [r, g, b, a] = parts(c);
            new(r, g, b, a)
        }
        _ => NIL,
    }
}
extern "C-unwind" fn in_space_named(c: Id, s: Sel, name: Id) -> Id {
    match string(name).as_deref() {
        Some("NSPatternColorSpace") => as_kind(c, s, 1),
        Some("NSNamedColorSpace") => as_kind(c, s, 2),
        // Without a name it is that of what is drawn on.
        _ => as_kind(c, s, 0),
    }
}
extern "C-unwind" fn in_space_named_on(c: Id, s: Sel, name: Id, _device: Id) -> Id {
    in_space_named(c, s, name)
}
/// The colours a Mac's system catalogue has. Each is known by the message that gives it.
const SYSTEM: &str = "disabledControlTextColor controlTextColor selectedControlTextColor alternateSelectedControlTextColor selectedTextColor selectedTextBackgroundColor selectedContentBackgroundColor unemphasizedSelectedContentBackgroundColor unemphasizedSelectedTextBackgroundColor unemphasizedSelectedTextColor controlAccentColor keyboardFocusIndicatorColor controlBackgroundColor controlColor controlShadowColor controlDarkShadowColor controlLightHighlightColor controlHighlightColor selectedControlColor windowBackgroundColor windowFrameColor windowFrameTextColor underPageBackgroundColor textBackgroundColor textColor placeholderTextColor labelColor secondaryLabelColor tertiaryLabelColor quaternaryLabelColor linkColor separatorColor gridColor headerTextColor headerColor findHighlightColor selectedMenuItemTextColor selectedMenuItemColor shadowColor highlightColor systemRedColor systemGreenColor systemBlueColor systemOrangeColor systemYellowColor systemBrownColor systemPinkColor systemPurpleColor systemTealColor systemIndigoColor systemMintColor systemCyanColor systemGrayColor";
/// What gave each before it was given a name.
static MADE_BY: std::sync::OnceLock<std::collections::HashMap<usize, (usize, &'static str)>> = std::sync::OnceLock::new();
extern "C-unwind" fn system_colour(cls: Id, s: Sel) -> Id {
    let Some(&(f, name)) = MADE_BY.get().and_then(|m| m.get(&(s as usize))) else { return NIL };
    // One that changes with the theme is the same each time, and may be shared by several names:
    // each name has one of its own.
    static OWN: std::sync::Mutex<Option<std::collections::HashMap<usize, usize>>> = std::sync::Mutex::new(None);
    if let Some(&c) = OWN.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|o| o.get(&(s as usize))) {
        return c as Id;
    }
    let c = obuntu_abi_darwin::guest_call::call_c(f, &[cls as u64, s as u64]) as Id;
    if let Some(twin) = crate::color::twin(c as usize) {
        props::store(twin, "systemName", Kind::Strong, text(name) as u64);
        return *OWN.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_default().entry(s as usize).or_insert(twin as usize) as Id;
    }
    if !c.is_null() {
        props::store(c, "systemName", Kind::Strong, text(name) as u64);
    }
    c
}
fn name_system_colours(c: Id) {
    use obuntu_abi_objc::runtime::{class_getMethodImplementation, object_getClass};
    let meta = object_getClass(c);
    let before = SYSTEM.split(' ').map(|n| (intern_sel(n) as usize, (class_getMethodImplementation(meta, intern_sel(n)) as usize, n))).filter(|e| e.1.0 != 0 && e.1.0 != system_colour as *const () as usize).collect();
    if MADE_BY.set(before).is_ok() {
        for n in SYSTEM.split(' ') {
            override_method(meta as *mut _, n, system_colour as P);
        }
    }
}
extern "C-unwind" fn effect(c: Id, _: Sel, how: isize) -> Id {
    let [r, g, b, a] = parts(c);
    let towards = |to: f64, by: f64| new(r + (to - r) * by, g + (to - g) * by, b + (to - b) * by, a);
    match how {
        // Pressed, deeply pressed, disabled, under the pointer.
        1 => towards(0.0, 0.18),
        2 => towards(0.0, 0.3),
        3 => new(r, g, b, a * 0.4),
        4 => towards(0.0, 0.08),
        _ => c,
    }
}
extern "C-unwind" fn equal(c: Id, _: Sel, o: Id) -> bool {
    c == o || is_a(o, "NSColor") && parts(c).iter().zip(parts(o)).all(|(a, b)| (a - b).abs() < 1e-4)
}
extern "C-unwind" fn hash(c: Id, _: Sel) -> usize {
    parts(c).iter().fold(0, |h, v| h * 257 + (v * 255.0).round() as usize)
}
/// As macOS writes it: the kind of space, and its numbers as text.
extern "C-unwind" fn encode(c: Id, _: Sel, to: Id) {
    let [r, g, b, a] = parts(c);
    let grey = has_grey_space(c);
    let said = if grey { format!("{r} {a}\0") } else if a == 1.0 { format!("{r} {g} {b}\0") } else { format!("{r} {g} {b} {a}\0") };
    let d = send(class("NSData"), "dataWithBytes:length:", &[said.as_ptr() as usize, said.len()]);
    let key = |k: &str| text(k) as usize;
    send(to, "encodeInteger:forKey:", &[if grey { 3 } else { 1 }, key("NSColorSpace")]);
    let name = if grey { "NSWhite" } else { "NSRGB" };
    send(to, "encodeBytes:length:forKey:", &[send(d, "bytes", &[]) as usize, said.len(), key(name)]);
}
extern "C-unwind" fn decode(_: Id, _: Sel, from: Id) -> Id {
    let key = |k: &str| text(k) as usize;
    let has = |k: &str| asks(from, "containsValueForKey:", &[key(k)]);
    if has("NSColorName") {
        let name = string(send(from, "decodeObjectForKey:", &[key("NSColorName")])).unwrap_or_default();
        if responds(class("NSColor"), &name) {
            return objc_retain(send(class("NSColor"), &name, &[]));
        }
    }
    let said = |k: &str| -> Vec<f64> {
        if !has(k) {
            return Vec::new();
        }
        let mut n = 0usize;
        let at = send(from, "decodeBytesForKey:returnedLength:", &[key(k), &raw mut n as usize]) as *const u8;
        // SAFETY: bytes the coder keeps, as many as it says.
        let b = if n == 0 { &[] } else { unsafe { std::slice::from_raw_parts(at, n) } };
        String::from_utf8_lossy(b).trim_end_matches('\0').split_whitespace().filter_map(|w| w.parse().ok()).collect()
    };
    let c = match (said("NSRGB").as_slice(), said("NSWhite").as_slice(), said("NSCMYK").as_slice()) {
        ([r, g, b, rest @ ..], ..) => make_color(*r as f32, *g as f32, *b as f32, rest.first().map_or(1.0, |a| *a as f32)),
        (_, [w, rest @ ..], _) => make_color(*w as f32, *w as f32, *w as f32, rest.first().map_or(1.0, |a| *a as f32)),
        (_, _, [c, m, y, k, rest @ ..]) => objc_retain(of_ink(NIL, std::ptr::null(), *c, *m, *y, *k, rest.first().copied().unwrap_or(1.0))),
        _ => return NIL,
    };
    c
}
const PASTED: &str = "com.apple.cocoa.pasteboard.color";
extern "C-unwind" fn to_pasteboard(c: Id, _: Sel, p: Id) {
    let d = send(class("NSKeyedArchiver"), "archivedDataWithRootObject:", &[c as usize]);
    send(p, "setData:forType:", &[d as usize, text(PASTED) as usize]);
}
extern "C-unwind" fn from_pasteboard(_: Id, _: Sel, p: Id) -> Id {
    let d = send(p, "dataForType:", &[text(PASTED) as usize]);
    if d.is_null() { NIL } else { send(class("NSKeyedUnarchiver"), "unarchiveObjectWithData:", &[d as usize]) }
}

// ---------------------------------------------------------------- Fonts

extern "C-unwind" fn font_encode(f: Id, _: Sel, to: Id) {
    let key = |k: &str| text(k) as usize;
    send(to, "encodeObject:forKey:", &[send(f, "fontName", &[]) as usize, key("NSName")]);
    let sel = intern_sel("encodeDouble:forKey:");
    let imp = obuntu_abi_objc::runtime::class_getMethodImplementation(obuntu_abi_objc::runtime::object_getClass(to), sel);
    obuntu_abi_foundation::invocation::call_typed(to, sel, imp, b"v@:d@", &[asks_real(f, "pointSize").to_le_bytes().to_vec(), (key("NSSize") as u64).to_le_bytes().to_vec()]);
    send(to, "encodeInteger:forKey:", &[16, key("NSfFlags")]);
}
fn number_for(from: Id, k: &str) -> f64 {
    let sel = intern_sel("decodeDoubleForKey:");
    let imp = obuntu_abi_objc::runtime::class_getMethodImplementation(obuntu_abi_objc::runtime::object_getClass(from), sel);
    let b = obuntu_abi_foundation::invocation::call_typed(from, sel, imp, b"d@:@", &[(text(k) as u64).to_le_bytes().to_vec()]);
    f64::from_le_bytes(b.try_into().unwrap_or_default())
}
fn sized(m: &str, name: Id, size: f64) -> Id {
    let f = class("NSFont");
    let sel = intern_sel(m);
    let imp = obuntu_abi_objc::runtime::class_getMethodImplementation(obuntu_abi_objc::runtime::object_getClass(f), sel);
    let mut given = Vec::new();
    if !name.is_null() {
        given.push((name as u64).to_le_bytes().to_vec());
    }
    given.push(size.to_le_bytes().to_vec());
    let b = obuntu_abi_foundation::invocation::call_typed(f, sel, imp, if name.is_null() { b"@@:d" } else { b"@@:@d" }, &given);
    u64::from_le_bytes(b.try_into().unwrap_or_default()) as Id
}
extern "C-unwind" fn font_decode(_: Id, _: Sel, from: Id) -> Id {
    let name = send(from, "decodeObjectForKey:", &[text("NSName") as usize]);
    let size = number_for(from, "NSSize");
    let f = if name.is_null() { NIL } else { sized("fontWithName:size:", name, size) };
    let f = if f.is_null() { sized("systemFontOfSize:", NIL, size) } else { f };
    objc_retain(f)
}
extern "C-unwind" fn with_size(f: Id, _: Sel, size: f64) -> Id {
    let made = sized("fontWithName:size:", send(f, "fontName", &[]), size);
    if made.is_null() { sized("systemFontOfSize:", NIL, size) } else { made }
}
extern "C-unwind" fn itself(f: Id, _: Sel) -> Id {
    f
}
/// Regular, small, mini, large, extra large.
extern "C-unwind" fn control_size(_: Id, _: Sel, kind: usize) -> f64 {
    match kind {
        1 => 11.0,
        2 => 9.0,
        3 | 4 => 15.0,
        _ => 13.0,
    }
}
extern "C-unwind" fn menu_bar_font(_: Id, _: Sel, size: f64) -> Id {
    sized("menuFontOfSize:", NIL, size)
}
extern "C-unwind" fn set_font_current(_: Id, _: Sel) {
    // What is drawn after takes it from its attributes; old code sets it for plain drawing.
    let g = send(class("NSGraphicsContext"), "currentContext", &[]);
    if !g.is_null() {
        props::store(g, "currentFont", Kind::Strong, 0);
    }
}
extern "C-unwind" fn line_height(f: Id, _: Sel) -> f64 {
    (asks_real(f, "ascender") - asks_real(f, "descender") + asks_real(f, "leading")).ceil()
}
extern "C-unwind" fn width_of(f: Id, _: Sel, t: Id) -> f64 {
    let d = send(class("NSDictionary"), "dictionaryWithObject:forKey:", &[f as usize, text("NSFont") as usize]);
    let sel = intern_sel("sizeWithAttributes:");
    let imp = obuntu_abi_objc::runtime::class_getMethodImplementation(obuntu_abi_objc::runtime::object_getClass(t), sel);
    let b = obuntu_abi_foundation::invocation::call_typed(t, sel, imp, b"{CGSize=dd}@:@", &[(d as u64).to_le_bytes().to_vec()]);
    f64::from_le_bytes(b[..8].try_into().unwrap())
}
extern "C-unwind" fn descriptor_encode(d: Id, _: Sel, to: Id) {
    let a = send(d, "fontAttributes", &[]);
    let keep = send(class("NSMutableDictionary"), "dictionary", &[]);
    for k in list(send(a, "allKeys", &[])) {
        let v = send(a, "objectForKey:", &[k as usize]);
        // Only what can be written.
        if responds(v, "encodeWithCoder:") {
            send(keep, "setObject:forKey:", &[v as usize, k as usize]);
        }
    }
    send(to, "encodeObject:forKey:", &[keep as usize, text("NSFontDescriptorAttributes") as usize]);
}
extern "C-unwind" fn descriptor_decode(d: Id, _: Sel, from: Id) -> Id {
    let a = send(from, "decodeObjectForKey:", &[text("NSFontDescriptorAttributes") as usize]);
    send(d, "initWithFontAttributes:", &[if a.is_null() { send(class("NSDictionary"), "dictionary", &[]) } else { a } as usize])
}
/// The kinds of a family that an interface asks for by design: serif, monospaced, rounded.
extern "C-unwind" fn with_design(d: Id, _: Sel, design: Id) -> Id {
    let family = match string(design).as_deref() {
        Some(n) if n.contains("Mono") => "Menlo",
        Some(n) if n.contains("Serif") => "Times New Roman",
        _ => return d,
    };
    send(d, "fontDescriptorWithFamily:", &[text(family) as usize])
}
extern "C-unwind" fn manager_itself(m: Id, _: Sel) -> Id {
    m
}
extern "C-unwind" fn selected_font(m: Id, _: Sel) -> Id {
    props::load(m, "selectedFont") as Id
}
extern "C-unwind" fn select_font(m: Id, _: Sel, f: Id, many: bool) {
    props::store(m, "selectedFont", Kind::Strong, f as u64);
    props::store(m, "multiple", Kind::Int, many as u64);
}
extern "C-unwind" fn is_many(m: Id, _: Sel) -> bool {
    props::load(m, "multiple") != 0
}
/// What the last command to change fonts does to one: that of who sent it, by its tag.
extern "C-unwind" fn convert(m: Id, _: Sel, f: Id) -> Id {
    const ADD: u64 = 2;
    const TAKE: u64 = 7;
    const LARGER: u64 = 5;
    let (what, how) = (props::load(m, "change"), props::load(m, "changeBy") as usize);
    match what {
        ADD => send(m, "convertFont:toHaveTrait:", &[f as usize, how]),
        TAKE => send(m, "convertFont:toNotHaveTrait:", &[f as usize, how]),
        LARGER => with_size(f, std::ptr::null(), (asks_real(f, "pointSize") + how as isize as f64).max(1.0)),
        _ => {
            let s = selected_font(m, std::ptr::null());
            if s.is_null() { f } else { s }
        }
    }
}
fn change(m: Id, what: u64, how: usize) {
    props::store(m, "change", Kind::Int, what);
    props::store(m, "changeBy", Kind::Int, how as u64);
    send_action(m, std::ptr::null());
}
extern "C-unwind" fn add_trait(m: Id, _: Sel, sender: Id) {
    change(m, 2, send(sender, "tag", &[]) as usize);
}
extern "C-unwind" fn remove_trait(m: Id, _: Sel, sender: Id) {
    change(m, 7, send(sender, "tag", &[]) as usize);
}
/// `NSFontAction`s as tags: a larger or a smaller size.
extern "C-unwind" fn modify(m: Id, _: Sel, sender: Id) {
    match send(sender, "tag", &[]) as usize {
        3 => change(m, 5, 1),
        4 => change(m, 5, usize::MAX),
        _ => {}
    }
}
/// The font panel's choice, which is a font of its own and no step from the last.
extern "C-unwind" fn via_panel(m: Id, _: Sel) {
    change(m, 0, 0);
}
extern "C-unwind" fn send_action(m: Id, _: Sel) -> bool {
    let a = props::load(m, "action") as usize;
    let a = if a == 0 { intern_sel("changeFont:") as usize } else { a };
    asks(crate::app::shared_application(), "sendAction:to:from:", &[a, props::load(m, "target") as usize, m as usize])
}
extern "C-unwind" fn family_name(_: Id, _: Sel, family: Id, face: Id) -> Id {
    match string(face).filter(|f| !f.is_empty()) {
        Some(f) => text(&format!("{} {f}", string(family).unwrap_or_default())),
        None => family,
    }
}
extern "C-unwind" fn with_traits(m: Id, _: Sel, traits: usize) -> Id {
    let all = list(send(m, "availableFonts", &[]));
    array(all.into_iter().filter(|&n| send(m, "traitsOfFont:", &[sized("fontWithName:size:", n, 12.0) as usize]) as usize & traits == traits).collect())
}
extern "C-unwind" fn has_traits(m: Id, _: Sel, name: Id, traits: usize) -> bool {
    send(m, "traitsOfFont:", &[sized("fontWithName:size:", name, 12.0) as usize]) as usize & traits == traits
}

// ---------------------------------------------------------------- Pointers

/// A pointer an app draws itself.
extern "C-unwind" fn cursor_image(c: Id, _: Sel, i: Id, hot: CGPoint) -> Id {
    props::store(c, "image", Kind::Strong, i as u64);
    props::store(c, "hotX", Kind::Real, hot.x.to_bits());
    props::store(c, "hotY", Kind::Real, hot.y.to_bits());
    crate::cursor::own_picture(c, i, hot);
    c
}
extern "C-unwind" fn cursor_image_hints(c: Id, s: Sel, i: Id, _: Id, _: Id, hot: CGPoint) -> Id {
    cursor_image(c, s, i, hot)
}
extern "C-unwind" fn hot_spot(c: Id, _: Sel) -> CGPoint {
    CGPoint { x: f64::from_bits(props::load(c, "hotX")), y: f64::from_bits(props::load(c, "hotY")) }
}

pub fn register() {
    let replace = |c: Id, all: &[(&str, P)]| all.iter().for_each(|&(s, f)| override_method(c as *mut _, s, f));
    let c = class("NSColor");
    replace(c, &[("isEqual:", equal as P), ("hash", hash as P), ("colorSpaceName", space_name as P), ("colorUsingType:", as_kind as P), ("colorUsingColorSpaceName:", in_space_named as P)]);
    methods(c, &[("colorUsingColorSpaceName:device:", in_space_named_on as P), ("patternImage", pattern_image as P), ("catalogNameComponent", catalog as P), ("colorNameComponent", catalog_name as P), ("localizedCatalogNameComponent", catalog as P), ("localizedColorNameComponent", catalog_name as P)]);
    class_methods(c, &[("colorWithPatternImage:", of_pattern as P)]);
    name_system_colours(c);
    methods(c, part!("hueComponent" hue 0, "saturationComponent" hue 1, "brightnessComponent" hue 2, "cyanComponent" ink 0, "magentaComponent" ink 1, "yellowComponent" ink 2, "blackComponent" ink 3));
    methods(c, &[
        ("getHue:saturation:brightness:alpha:", get_hue as P), ("getCyan:magenta:yellow:black:alpha:", get_ink as P), ("numberOfComponents", count as P), ("getComponents:", components as P), ("type", kind as P),
        ("colorWithSystemEffect:", effect as P), ("encodeWithCoder:", encode as P), ("initWithCoder:", decode as P), ("writeToPasteboard:", to_pasteboard as P),
    ]);
    class_methods(c, &[
        ("colorWithDeviceCyan:magenta:yellow:black:alpha:", of_ink as P), ("colorWithColorSpace:components:count:", of_components as P), ("colorFromPasteboard:", from_pasteboard as P),
    ]);
    {
        extern "C-unwind" fn yes(_: Id, _: Sel) -> bool {
            true
        }
        for n in ["NSColor", "NSFont", "NSFontDescriptor"] {
            class_methods(class(n), &[("supportsSecureCoding", yes as P)]);
        }
    }
    let f = class("NSFont");
    methods(f, &[
        ("encodeWithCoder:", font_encode as P), ("initWithCoder:", font_decode as P), ("fontWithSize:", with_size as P), ("screenFont", itself as P), ("printerFont", itself as P), ("verticalFont", itself as P), ("set", set_font_current as P),
        ("defaultLineHeightForFont", line_height as P), ("widthOfString:", width_of as P),
    ]);
    class_methods(f, &[("systemFontSizeForControlSize:", control_size as P), ("menuBarFontOfSize:", menu_bar_font as P), ("paletteFontOfSize:", menu_bar_font as P)]);
    methods(class("NSFontDescriptor"), &[("encodeWithCoder:", descriptor_encode as P), ("initWithCoder:", descriptor_decode as P), ("fontDescriptorWithDesign:", with_design as P)]);
    let m = class("NSFontManager");
    methods(m, &[
        ("sharedFontManager", manager_itself as P), ("selectedFont", selected_font as P), ("setSelectedFont:isMultiple:", select_font as P), ("isMultiple", is_many as P), ("convertFont:", convert as P), ("addFontTrait:", add_trait as P),
        ("removeFontTrait:", remove_trait as P), ("modifyFont:", modify as P), ("sendAction", send_action as P), ("_obuntuViaPanel", via_panel as P), ("localizedNameForFamily:face:", family_name as P), ("availableFontNamesWithTraits:", with_traits as P), ("fontNamed:hasTraits:", has_traits as P),
    ]);
    properties(m as *mut _, Kind::Assign, &["target", "delegate"]);
    properties(m as *mut _, Kind::Int, &["action"]);
    property(m as *mut _, "enabled", Kind::Int, Some("isEnabled"), 1);
    properties(m as *mut _, Kind::Strong, &["fontMenu"]);

    let k = class("NSCursor");
    methods(k, &[("initWithImage:hotSpot:", cursor_image as P), ("initWithImage:foregroundColorHint:backgroundColorHint:hotSpot:", cursor_image_hints as P), ("hotSpot", hot_spot as P)]);
    properties(k as *mut _, Kind::Strong, &["image"]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_and_fonts_come_back_from_settings() {
        crate::init_appkit_classes();
        let c = new(0.2, 0.6, 0.4, 0.5);
        let (h, k) = (hue(parts(c)), ink(parts(c)));
        assert!((h[0] - 0.4167).abs() < 1e-3 && (h[1] - 0.6667).abs() < 1e-3 && (k[3] - 0.4).abs() < 1e-3, "{h:?} {k:?}");
        assert!(equal(of_ink(NIL, std::ptr::null(), k[0], k[1], k[2], k[3], 0.5), std::ptr::null(), c));
        let f = sized("fontWithName:size:", text("Menlo-Bold"), 17.0);
        let d = send(f, "fontDescriptor", &[]);
        for o in [c, f, d] {
            let data = send(class("NSKeyedArchiver"), "archivedDataWithRootObject:", &[o as usize]);
            let back = send(class("NSKeyedUnarchiver"), "unarchiveObjectWithData:", &[data as usize]);
            if o == c {
                assert!(equal(back, std::ptr::null(), c));
            } else {
                assert_eq!(asks_real(back, "pointSize"), 17.0);
                let name = if o == f { "fontName" } else { "postscriptName" };
                assert_eq!(string(send(back, name, &[])), string(send(o, name, &[])));
            }
        }
    }
}
