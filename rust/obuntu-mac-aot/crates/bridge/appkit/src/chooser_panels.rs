//! `NSColorPanel`, `NSColorWell` and `NSFontPanel`: choosing a colour or a font, in panels that
//! look like the rest of the desktop's.

use crate::choices::{fade, redraw, semantic};
use crate::color::{color_rgba_for, make_color};
use crate::controls::view;
use crate::drawing::context;
use crate::views::{make_text_field, make_view_with_frame, set_view_frame, view_add_subview, view_bounds_rect};
use obuntu_abi_foundation::payload::override_method;
use obuntu_abi_foundation::props::{self, properties, property, Kind};
use obuntu_abi_foundation::support::*;
use obuntu_abi_objc::selector::intern_sel;
use obuntu_bridge_cg::{CGPoint, CGRect, CGSize, CTFont, CTLine};
use std::sync::atomic::{AtomicUsize, Ordering};

const TITLED: usize = 1;
const CLOSABLE: usize = 2;
const UTILITY: usize = 16;

fn panel(class_name: &str, title: &str, size: CGSize) -> Id {
    let w = crate::window::create_window_for_class(class(class_name) as *const _, title, CGRect::new(0.0, 0.0, size.width, size.height), TITLED | CLOSABLE | UTILITY);
    // It is one object for as long as the app runs, open or not.
    send(w, "setReleasedWhenClosed:", &[0]);
    send(w, "center", &[]);
    objc_retain(w)
}
fn place(parent: Id, v: Id, r: CGRect) -> Id {
    set_view_frame(v, r);
    view_add_subview(parent, v);
    v
}
fn within(r: CGRect, p: CGPoint) -> bool {
    p.x >= r.origin.x && p.y >= r.origin.y && p.x < r.origin.x + r.size.width && p.y < r.origin.y + r.size.height
}

// ---------------------------------------------------------------- Colours

/// Hue, saturation and brightness of red, green and blue; the hue stays when there is none.
fn to_hsb([r, g, b]: [f64; 3], hue: f64) -> [f64; 3] {
    let (most, least) = (r.max(g).max(b), r.min(g).min(b));
    let d = most - least;
    let h = if d == 0.0 {
        hue
    } else if most == r {
        ((g - b) / d).rem_euclid(6.0) / 6.0
    } else if most == g {
        ((b - r) / d + 2.0) / 6.0
    } else {
        ((r - g) / d + 4.0) / 6.0
    };
    [h, if most == 0.0 { 0.0 } else { d / most }, most]
}
fn from_hsb([h, s, v]: [f64; 3]) -> [f64; 3] {
    let part = |n: f64| {
        let k = (n + h * 6.0).rem_euclid(6.0);
        v - v * s * k.min(4.0 - k).clamp(0.0, 1.0)
    };
    [part(5.0), part(3.0), part(1.0)]
}
fn solid([r, g, b]: [f64; 3], a: f64) -> [f32; 4] {
    [r as f32, g as f32, b as f32, a as f32]
}
fn hex([r, g, b]: [f64; 3]) -> String {
    let [r, g, b] = [r, g, b].map(|c| (c * 255.0).round() as u8);
    format!("#{r:02X}{g:02X}{b:02X}")
}
fn read_hex(s: &str) -> Option<[f64; 3]> {
    let s = s.trim().trim_start_matches('#');
    let digits = if s.len() == 3 { s.chars().flat_map(|c| [c, c]).collect() } else { s.to_owned() };
    let n = u32::from_str_radix(&digits, 16).ok().filter(|_| digits.len() == 6)?;
    Some([n >> 16, n >> 8 & 255, n & 255].map(|c| c as f64 / 255.0))
}

/// What the colour panel shows: hue, saturation, brightness, and how solid.
#[derive(Clone, Copy)]
struct Chosen {
    hsb: [f64; 3],
    alpha: f64,
}
impl Default for Chosen {
    fn default() -> Self {
        Chosen { hsb: [0.0, 0.0, 1.0], alpha: 1.0 }
    }
}
fn chosen<R>(face: Id, f: impl FnOnce(&mut Chosen) -> R) -> R {
    with::<Chosen, _>(face, f)
}
const WIDE: f64 = 260.0;
const TALL: f64 = 312.0;
const FIELD: CGRect = CGRect { origin: CGPoint { x: 12.0, y: 12.0 }, size: CGSize { width: WIDE - 24.0, height: 150.0 } };
const HUES: CGRect = CGRect { origin: CGPoint { x: 12.0, y: 172.0 }, size: CGSize { width: WIDE - 24.0, height: 14.0 } };
const SOLID: CGRect = CGRect { origin: CGPoint { x: 12.0, y: 194.0 }, size: CGSize { width: WIDE - 24.0, height: 14.0 } };
const SHOWN: CGRect = CGRect { origin: CGPoint { x: 12.0, y: 220.0 }, size: CGSize { width: 56.0, height: 28.0 } };
/// Colours to begin with, in two rows.
const READY: [u32; 20] = [
    0x000000, 0x5e5e5e, 0x929292, 0xd6d6d6, 0xffffff, 0xff2600, 0xff9300, 0xfffb00, 0x8efa00, 0x00f900, 0x00fdff, 0x0096ff, 0x0433ff, 0x9437ff, 0xff40ff, 0xff2f92, 0x941100, 0x945200, 0x4f8f00, 0x005493,
];
fn ready(i: usize) -> CGRect {
    let step = (WIDE - 24.0) / 10.0;
    CGRect::new(12.0 + (i % 10) as f64 * step, 258.0 + (i / 10) as f64 * 22.0, step - 4.0, 18.0)
}
/// What a drag that began at a point goes on changing.
const NONE: u64 = 0;
const IN_FIELD: u64 = 1;
const IN_HUES: u64 = 2;
const IN_SOLID: u64 = 3;

fn shared() -> Id {
    static PANEL: AtomicUsize = AtomicUsize::new(0);
    let there = PANEL.load(Ordering::Acquire);
    if there != 0 {
        return there as Id;
    }
    let w = panel("NSColorPanel", "Colours", CGSize { width: WIDE, height: TALL });
    let face = objc_autorelease(send(send(class("_ObuntuColorFace"), "alloc", &[]), "init", &[]));
    place(send(w, "contentView", &[]), face, CGRect::new(0.0, 0.0, WIDE, TALL));
    let words = make_text_field("#FFFFFF", CGRect::default());
    for s in ["setEditable:", "setBezeled:", "setDrawsBackground:"] {
        send(words, s, &[1]);
    }
    send(words, "setTarget:", &[w as usize]);
    send(words, "setAction:", &[intern_sel("_obuntuHex:") as usize]);
    place(face, words, CGRect::new(80.0, 222.0, 96.0, 24.0));
    props::store(w, "face", Kind::Assign, face as u64);
    props::store(w, "words", Kind::Assign, words as u64);
    PANEL.store(w as usize, Ordering::Release);
    w
}
fn face_of(p: Id) -> Id {
    props::load(p, "face") as Id
}
fn has_alpha(p: Id) -> bool {
    props::load(p, "showsAlpha") != 0
}
fn write_words(p: Id) {
    let now = chosen(face_of(p), |c| hex(from_hsb(c.hsb)));
    send(props::load(p, "words") as Id, "setStringValue:", &[text(&now) as usize]);
    redraw(face_of(p));
}
extern "C-unwind" fn shared_colour(_: Id, _: Sel) -> Id {
    shared()
}
extern "C-unwind" fn colour_exists(_: Id, _: Sel) -> bool {
    list(send(crate::app::shared_application(), "windows", &[])).into_iter().any(|w| is_a(w, "NSColorPanel"))
}
extern "C-unwind" fn colour(p: Id, _: Sel) -> Id {
    let c = chosen(face_of(p), |c| *c);
    let [r, g, b, a] = solid(from_hsb(c.hsb), if has_alpha(p) { c.alpha } else { 1.0 });
    objc_autorelease(make_color(r, g, b, a))
}
extern "C-unwind" fn alpha(p: Id, _: Sel) -> f64 {
    if has_alpha(p) { chosen(face_of(p), |c| c.alpha) } else { 1.0 }
}
/// An app may set it, which tells nobody.
extern "C-unwind" fn set_colour(p: Id, _: Sel, c: Id) {
    if c.is_null() {
        return;
    }
    let [r, g, b, a] = color_rgba_for(c).map(f64::from);
    chosen(face_of(p), |c| *c = Chosen { hsb: to_hsb([r, g, b], c.hsb[0]), alpha: a });
    write_words(p);
}
extern "C-unwind" fn set_shows_alpha(p: Id, _: Sel, on: bool) {
    props::store(p, "showsAlpha", Kind::Int, on as u64);
    redraw(face_of(p));
}
/// The person chose: the well that is on, what the panel is for, or whoever can change a colour.
fn tell(p: Id) {
    let now = colour(p, std::ptr::null());
    notify("NSColorPanelColorDidChangeNotification", p, NIL);
    let well = active_well();
    if !well.is_null() {
        set_well(well, now);
        let v = view(well);
        if let Some(v) = v.filter(|v| v.action_sel != 0) {
            crate::bindings::act(well, v.action_sel, v.target);
        } else {
            crate::bindings::changed(well);
        }
        return;
    }
    let (action, target) = (props::load(p, "action") as usize, props::load(p, "target") as usize);
    let action = if action == 0 { intern_sel("changeColor:") as usize } else { action };
    send(crate::app::shared_application(), "sendAction:to:from:", &[action, target, p as usize]);
}
extern "C-unwind" fn hex_entered(p: Id, _: Sel, field: Id) {
    if let Some(rgb) = string(send(field, "stringValue", &[])).and_then(|s| read_hex(&s)) {
        chosen(face_of(p), |c| c.hsb = to_hsb(rgb, c.hsb[0]));
        tell(p);
    }
    write_words(p);
}
extern "C-unwind" fn order_colours(app: Id, _: Sel, _: Id) {
    let _ = app;
    send(shared(), "orderFront:", &[0]);
}

extern "C-unwind" fn face_draw(f: Id, _: Sel, _: CGRect) {
    let Some(c) = context() else { return };
    let p = send(f, "window", &[]);
    let now = chosen(f, |c| *c);
    let line = semantic("separatorColor");
    let frame = |c: &mut obuntu_bridge_cg::CGContext, r: CGRect| {
        c.gstate.stroke_color = line;
        c.gstate.line_width = 1.0;
        c.stroke_rect(r);
    };
    let ends = |r: CGRect| (CGPoint { x: r.origin.x, y: r.origin.y }, CGPoint { x: r.origin.x + r.size.width, y: r.origin.y });
    let gradient = |c: &mut obuntu_bridge_cg::CGContext, r: CGRect, (from, to): (CGPoint, CGPoint), stops: &[([f32; 4], f64)]| {
        c.save_gstate();
        c.clip_to_rect(r);
        c.draw_linear_stops(from, to, stops, 3);
        c.restore_gstate();
    };
    // Less colour to the left, less light to the foot.
    c.gstate.fill_color = solid(from_hsb([now.hsb[0], 1.0, 1.0]), 1.0);
    c.fill_rect(FIELD);
    gradient(c, FIELD, ends(FIELD), &[([1.0, 1.0, 1.0, 1.0], 0.0), ([1.0, 1.0, 1.0, 0.0], 1.0)]);
    let foot = CGPoint { x: FIELD.origin.x, y: FIELD.origin.y + FIELD.size.height };
    gradient(c, FIELD, (FIELD.origin, foot), &[([0.0, 0.0, 0.0, 0.0], 0.0), ([0.0, 0.0, 0.0, 1.0], 1.0)]);
    frame(c, FIELD);
    let hues: Vec<([f32; 4], f64)> = (0..=6).map(|i| i as f64 / 6.0).map(|h| (solid(from_hsb([h, 1.0, 1.0]), 1.0), h)).collect();
    gradient(c, HUES, ends(HUES), &hues);
    frame(c, HUES);
    let rgb = from_hsb(now.hsb);
    let checks = |c: &mut obuntu_bridge_cg::CGContext, r: CGRect| {
        // Where one can see through it, there are squares behind.
        const SIDE: f64 = 7.0;
        c.save_gstate();
        c.clip_to_rect(r);
        for i in 0..(r.size.width / SIDE).ceil() as i32 {
            for k in 0..(r.size.height / SIDE).ceil() as i32 {
                c.gstate.fill_color = if (i + k) % 2 == 0 { [0.8, 0.8, 0.8, 1.0] } else { [1.0; 4] };
                c.fill_rect(CGRect::new(r.origin.x + i as f64 * SIDE, r.origin.y + k as f64 * SIDE, SIDE, SIDE));
            }
        }
        c.restore_gstate();
    };
    let alpha = has_alpha(p);
    if alpha {
        checks(c, SOLID);
        gradient(c, SOLID, ends(SOLID), &[(solid(rgb, 0.0), 0.0), (solid(rgb, 1.0), 1.0)]);
        frame(c, SOLID);
        checks(c, SHOWN);
    }
    c.gstate.fill_color = solid(rgb, if alpha { now.alpha } else { 1.0 });
    c.fill_rect(SHOWN);
    frame(c, SHOWN);
    for (i, n) in READY.iter().enumerate() {
        let r = ready(i);
        c.gstate.fill_color = solid([n >> 16, n >> 8 & 255, n & 255].map(|c| c as f64 / 255.0), 1.0);
        c.fill_rounded_rect(r, 4.0);
    }
    // Where each is now: light, with a dark edge, to be seen on any colour.
    let knob = |c: &mut obuntu_bridge_cg::CGContext, x: f64, y: f64, w: f64, h: f64| {
        c.gstate.fill_color = [0.0, 0.0, 0.0, 0.6];
        c.fill_rounded_rect(CGRect::new(x - w * 0.5 - 1.0, y - h * 0.5 - 1.0, w + 2.0, h + 2.0), (w + 2.0) * 0.5);
        c.gstate.fill_color = [1.0; 4];
        c.fill_rounded_rect(CGRect::new(x - w * 0.5, y - h * 0.5, w, h), w * 0.5);
    };
    let along = |r: CGRect, t: f64| r.origin.x + r.size.width * t.clamp(0.0, 1.0);
    let y = FIELD.origin.y + FIELD.size.height * (1.0 - now.hsb[2]);
    knob(c, along(FIELD, now.hsb[1]), y, 10.0, 10.0);
    c.gstate.fill_color = solid(rgb, 1.0);
    let x = along(FIELD, now.hsb[1]);
    c.fill_rounded_rect(CGRect::new(x - 3.0, y - 3.0, 6.0, 6.0), 3.0);
    knob(c, along(HUES, now.hsb[0]), HUES.origin.y + 7.0, 5.0, 18.0);
    if alpha {
        knob(c, along(SOLID, now.alpha), SOLID.origin.y + 7.0, 5.0, 18.0);
    }
}
fn face_moved(f: Id, event: Id) {
    let at = crate::indicators::pointer(f, event);
    let part = |r: CGRect| ((at.x - r.origin.x) / r.size.width).clamp(0.0, 1.0);
    match props::load(f, "drags") {
        IN_FIELD => chosen(f, |c| {
            c.hsb[1] = part(FIELD);
            c.hsb[2] = 1.0 - ((at.y - FIELD.origin.y) / FIELD.size.height).clamp(0.0, 1.0);
        }),
        IN_HUES => chosen(f, |c| c.hsb[0] = part(HUES)),
        IN_SOLID => chosen(f, |c| c.alpha = part(SOLID)),
        _ => return,
    }
    let p = send(f, "window", &[]);
    write_words(p);
    if props::load_or(p, "continuous", 1) != 0 {
        tell(p);
    }
}
extern "C-unwind" fn face_down(f: Id, _: Sel, event: Id) {
    let at = crate::indicators::pointer(f, event);
    let p = send(f, "window", &[]);
    let near = |r: CGRect| within(CGRect::new(r.origin.x - 4.0, r.origin.y - 4.0, r.size.width + 8.0, r.size.height + 8.0), at);
    if let Some(i) = (0..READY.len()).find(|&i| within(ready(i), at)) {
        let rgb = [READY[i] >> 16, READY[i] >> 8 & 255, READY[i] & 255].map(|c| c as f64 / 255.0);
        chosen(f, |c| c.hsb = to_hsb(rgb, c.hsb[0]));
        write_words(p);
        return tell(p);
    }
    let what = if within(FIELD, at) { IN_FIELD } else if near(HUES) { IN_HUES } else if has_alpha(p) && near(SOLID) { IN_SOLID } else { NONE };
    props::store(f, "drags", Kind::Int, what);
    face_moved(f, event);
}
extern "C-unwind" fn face_drag(f: Id, _: Sel, event: Id) {
    face_moved(f, event);
}
extern "C-unwind" fn face_up(f: Id, _: Sel, _: Id) {
    let was = props::load(f, "drags");
    props::store(f, "drags", Kind::Int, NONE);
    let p = send(f, "window", &[]);
    if was != NONE && props::load_or(p, "continuous", 1) == 0 {
        tell(p);
    }
}
extern "C-unwind" fn flipped(_: Id, _: Sel) -> bool {
    true
}

// ---------------------------------------------------------------- Wells

static ACTIVE: std::sync::Mutex<Option<Weak>> = std::sync::Mutex::new(None);
fn active_well() -> Id {
    let w = ACTIVE.lock().unwrap().clone();
    w.map_or(NIL, |w| w.get())
}
fn set_well(w: Id, c: Id) {
    props::store(w, "color", Kind::Strong, c as u64);
    redraw(w);
}
extern "C-unwind" fn well_colour(w: Id, _: Sel) -> Id {
    match props::load(w, "color") as Id {
        c if c.is_null() => send(class("NSColor"), "whiteColor", &[]),
        c => c,
    }
}
extern "C-unwind" fn well_set(w: Id, _: Sel, c: Id) {
    set_well(w, c);
    if active_well() == w {
        send(shared(), "setColor:", &[c as usize]);
    }
}
extern "C-unwind" fn well_take(w: Id, s: Sel, from: Id) {
    well_set(w, s, send(from, "color", &[]));
}
extern "C-unwind" fn well_is_active(w: Id, _: Sel) -> bool {
    active_well() == w
}
extern "C-unwind" fn well_activate(w: Id, s: Sel, _exclusive: bool) {
    let before = ACTIVE.lock().unwrap().replace(Weak::new(w));
    if let Some(b) = before {
        redraw(b.get());
    }
    let p = shared();
    if props::load(w, "supportsAlpha") != 0 {
        set_shows_alpha(p, s, true);
    }
    send(p, "setColor:", &[well_colour(w, s) as usize]);
    send(p, "orderFront:", &[0]);
    redraw(w);
}
extern "C-unwind" fn well_deactivate(w: Id, _: Sel) {
    if active_well() == w {
        *ACTIVE.lock().unwrap() = None;
        redraw(w);
    }
}
extern "C-unwind" fn well_down(w: Id, s: Sel, _: Id) {
    if view(w).is_some_and(|v| v.enabled) {
        if active_well() == w { well_deactivate(w, s) } else { well_activate(w, s, true) }
    }
}
extern "C-unwind" fn well_draw(w: Id, _: Sel, _: CGRect) {
    let (Some(c), Some(v)) = (context(), view(w)) else { return };
    let r = view_bounds_rect(w as usize);
    let edge = if active_well() == w { semantic("controlAccentColor") } else { semantic("controlColor") };
    if props::load_or(w, "bordered", 1) != 0 {
        c.gstate.fill_color = fade(edge, v.enabled);
        c.fill_rounded_rect(r, 6.0);
    }
    let inside = CGRect::new(4.0, 4.0, (r.size.width - 8.0).max(1.0), (r.size.height - 8.0).max(1.0));
    c.gstate.fill_color = fade(color_rgba_for(well_colour(w, std::ptr::null())), v.enabled);
    c.fill_rounded_rect(inside, 3.0);
}
extern "C-unwind" fn well_size(_: Id, _: Sel) -> CGSize {
    CGSize { width: 44.0, height: 24.0 }
}
extern "C-unwind" fn well_styled(c: Id, _: Sel, style: usize) -> Id {
    let w = objc_autorelease(send(send(c, "alloc", &[]), "init", &[]));
    props::store(w, "colorWellStyle", Kind::Int, style as u64);
    send(w, "sizeToFit", &[]);
    w
}
/// Colours of wells in interface files.
pub(crate) fn from_nib(archive: &crate::nib::NibArchive<'_>, known: &std::collections::HashMap<usize, Id>) {
    for (&i, &w) in known.iter().filter(|(_, w)| is_a(**w, "NSColorWell")) {
        let c = archive.resolve_obj_field(i, "NSColor").map_or(NIL, |o| crate::cells::color_in(archive, known, o));
        if !c.is_null() {
            set_well(w, c);
        }
        if let Some(b) = archive.resolve_bool_field(i, "NSIsBordered") {
            props::store(w, "bordered", Kind::Int, b as u64);
        }
    }
}

// ---------------------------------------------------------------- Fonts

/// The families, the styles of the one chosen with their fonts' names, and which are chosen.
#[derive(Default, Clone)]
struct Fonts {
    families: Vec<String>,
    styles: Vec<(String, String)>,
    family: usize,
    style: usize,
}
fn fonts<R>(p: Id, f: impl FnOnce(&mut Fonts) -> R) -> R {
    let holder = props::load(p, "holder") as Id;
    with::<Fonts, _>(holder, f)
}
fn manager() -> Id {
    send(class("NSFontManager"), "sharedFontManager", &[])
}
fn styles_of(family: &str) -> Vec<(String, String)> {
    let all = list(send(manager(), "availableMembersOfFontFamily:", &[text(family) as usize]));
    all.into_iter().filter_map(|m| Some((string(*list(m).get(1)?)?, string(*list(m).first()?)?))).collect()
}
fn table(owner: Id, parent: Id, r: CGRect) -> Id {
    let scroll = objc_autorelease(send(send(class("NSScrollView"), "alloc", &[]), "init", &[]));
    let t = objc_autorelease(send(send(class("NSTableView"), "alloc", &[]), "init", &[]));
    let column = objc_autorelease(send(send(class("NSTableColumn"), "alloc", &[]), "initWithIdentifier:", &[text("name") as usize]));
    {
        let sel = intern_sel("setWidth:");
        let f = obuntu_abi_objc::runtime::class_getMethodImplementation(obuntu_abi_objc::runtime::object_getClass(column), sel) as usize;
        obuntu_abi_darwin::guest_call::call_c_fp(f, &[column as u64, sel as u64], &[r.size.width - 18.0]);
    }
    send(column, "setEditable:", &[0]);
    send(t, "addTableColumn:", &[column as usize]);
    send(t, "setHeaderView:", &[0]);
    send(t, "setDataSource:", &[owner as usize]);
    send(t, "setDelegate:", &[owner as usize]);
    send(scroll, "setHasVerticalScroller:", &[1]);
    place(parent, scroll, r);
    send(scroll, "setDocumentView:", &[t as usize]);
    t
}
fn shared_fonts() -> Id {
    static PANEL: AtomicUsize = AtomicUsize::new(0);
    let there = PANEL.load(Ordering::Acquire);
    if there != 0 {
        return there as Id;
    }
    let w = panel("NSFontPanel", "Fonts", CGSize { width: 460.0, height: 300.0 });
    let content = send(w, "contentView", &[]);
    let holder = make(class("_ObuntuFontHolder"), Fonts::default());
    props::store(w, "holder", Kind::Strong, holder as u64);
    props::store(holder, "panel", Kind::Assign, w as u64);
    let back = make_view_with_frame(CGRect::new(0.0, 0.0, 460.0, 300.0));
    view_add_subview(content, back);
    let families = table(holder, back, CGRect::new(12.0, 60.0, 230.0, 228.0));
    let styles = table(holder, back, CGRect::new(252.0, 60.0, 130.0, 228.0));
    let size = make_text_field("13", CGRect::default());
    for s in ["setEditable:", "setBezeled:", "setDrawsBackground:"] {
        send(size, s, &[1]);
    }
    send(size, "setTarget:", &[holder as usize]);
    send(size, "setAction:", &[intern_sel("_obuntuSize:") as usize]);
    place(back, size, CGRect::new(392.0, 262.0, 56.0, 26.0));
    let sample = objc_autorelease(send(send(class("_ObuntuFontSample"), "alloc", &[]), "init", &[]));
    place(back, sample, CGRect::new(12.0, 8.0, 436.0, 44.0));
    for (k, v) in [("families", families), ("styles", styles), ("size", size), ("sample", sample)] {
        props::store(w, k, Kind::Assign, v as u64);
    }
    PANEL.store(w as usize, Ordering::Release);
    reload_families(w, std::ptr::null());
    let usual = send(manager(), "selectedFont", &[]);
    set_panel_font(w, std::ptr::null(), if usual.is_null() { crate::font::usual() } else { usual }, false);
    w
}
extern "C-unwind" fn reload_families(p: Id, _: Sel) {
    let mut all: Vec<String> = list(send(manager(), "availableFontFamilies", &[])).into_iter().filter_map(string).collect();
    all.sort_by_key(|n| n.to_lowercase());
    fonts(p, |f| f.families = all);
    send(props::load(p, "families") as Id, "reloadData", &[]);
}
extern "C-unwind" fn shared_font_panel(_: Id, _: Sel) -> Id {
    shared_fonts()
}
extern "C-unwind" fn font_panel_exists(_: Id, _: Sel) -> bool {
    list(send(crate::app::shared_application(), "windows", &[])).into_iter().any(|w| is_a(w, "NSFontPanel"))
}
fn size_shown(p: Id) -> f64 {
    let t = string(send(props::load(p, "size") as Id, "stringValue", &[])).unwrap_or_default();
    t.trim().parse().ok().filter(|s| (1.0..=2000.0).contains(s)).unwrap_or(13.0)
}
fn font_at(name: &str, size: f64) -> Id {
    let sel = intern_sel("fontWithName:size:");
    let c = class("NSFont");
    let f = obuntu_abi_objc::runtime::class_getMethodImplementation(obuntu_abi_objc::runtime::object_getClass(c), sel) as usize;
    obuntu_abi_darwin::guest_call::call_c_fp(f, &[c as u64, sel as u64, text(name) as u64], &[size]) as Id
}
fn font_chosen(p: Id) -> Option<Id> {
    let name = fonts(p, |f| f.styles.get(f.style).map(|s| s.1.clone()))?;
    Some(font_at(&name, size_shown(p))).filter(|f| !f.is_null())
}
fn select_row(t: Id, row: usize) {
    send(t, "selectRowIndexes:byExtendingSelection:", &[send(class("NSIndexSet"), "indexSetWithIndex:", &[row]) as usize, 0]);
    send(t, "scrollRowToVisible:", &[row]);
}
/// Shows a font without telling anybody.
extern "C-unwind" fn set_panel_font(p: Id, _: Sel, f: Id, _many: bool) {
    if f.is_null() {
        return;
    }
    let (family, name) = (string(send(f, "familyName", &[])).unwrap_or_default(), string(send(f, "fontName", &[])).unwrap_or_default());
    let styles = styles_of(&family);
    let (row, style) = fonts(p, |x| {
        x.family = x.families.iter().position(|n| *n == family).unwrap_or(x.family);
        // By its own name, or by the style that ends it.
        let ending = name.rsplit_once('-').map_or("Regular", |n| n.1);
        let by_style = || styles.iter().position(|s| s.0.replace(' ', "").eq_ignore_ascii_case(ending));
        x.style = styles.iter().position(|s| s.1 == name).or_else(by_style).unwrap_or(0);
        x.styles = styles;
        (x.family, x.style)
    });
    let size = asks_real(f, "pointSize");
    props::store(p, "quiet", Kind::Int, 1);
    send(props::load(p, "size") as Id, "setStringValue:", &[text(&format!("{}", (size * 100.0).round() / 100.0)) as usize]);
    send(props::load(p, "styles") as Id, "reloadData", &[]);
    select_row(props::load(p, "families") as Id, row);
    select_row(props::load(p, "styles") as Id, style);
    props::store(p, "quiet", Kind::Int, 0);
    redraw(props::load(p, "sample") as Id);
}
/// What another font becomes: the one chosen here.
extern "C-unwind" fn panel_convert(p: Id, _: Sel, f: Id) -> Id {
    font_chosen(p).unwrap_or(f)
}
/// The person chose: the font manager has whoever is asked change what they have.
fn font_told(p: Id) {
    redraw(props::load(p, "sample") as Id);
    if props::load(p, "quiet") != 0 {
        return;
    }
    if let Some(f) = font_chosen(p) {
        send(manager(), "setSelectedFont:isMultiple:", &[f as usize, 0]);
        send(manager(), "_obuntuViaPanel", &[]);
    }
}
fn panel_of(holder: Id) -> Id {
    props::load(holder, "panel") as Id
}
extern "C-unwind" fn rows(h: Id, _: Sel, t: Id) -> isize {
    let p = panel_of(h);
    let families = t == props::load(p, "families") as Id;
    with::<Fonts, _>(h, |f| if families { f.families.len() } else { f.styles.len() }) as isize
}
extern "C-unwind" fn value(h: Id, _: Sel, t: Id, _column: Id, row: isize) -> Id {
    let families = t == props::load(panel_of(h), "families") as Id;
    let s = with::<Fonts, _>(h, |f| if families { f.families.get(row as usize).cloned() } else { f.styles.get(row as usize).map(|s| s.0.clone()) });
    text(&s.unwrap_or_default())
}
extern "C-unwind" fn selected(h: Id, _: Sel, n: Id) {
    let (p, t) = (panel_of(h), send(n, "object", &[]));
    let row = send(t, "selectedRow", &[]) as isize;
    if row < 0 || props::load(p, "quiet") != 0 {
        return;
    }
    if t == props::load(p, "families") as Id {
        let family = with::<Fonts, _>(h, |f| f.families.get(row as usize).cloned()).unwrap_or_default();
        let styles = styles_of(&family);
        with::<Fonts, _>(h, |f| {
            // The same style, or the plain one.
            let before = f.styles.get(f.style).map(|s| s.0.clone());
            let find = |n: &str| styles.iter().position(|s| s.0 == n);
            f.style = before.and_then(|b| find(&b)).or_else(|| find("Regular")).unwrap_or(0);
            (f.family, f.styles) = (row as usize, styles);
        });
        props::store(p, "quiet", Kind::Int, 1);
        let styles = props::load(p, "styles") as Id;
        send(styles, "reloadData", &[]);
        select_row(styles, with::<Fonts, _>(h, |f| f.style));
        props::store(p, "quiet", Kind::Int, 0);
    } else {
        with::<Fonts, _>(h, |f| f.style = row as usize);
    }
    font_told(p);
}
extern "C-unwind" fn size_entered(h: Id, _: Sel, _: Id) {
    font_told(panel_of(h));
}
extern "C-unwind" fn sample_draw(s: Id, _: Sel, _: CGRect) {
    let Some(c) = context() else { return };
    let p = send(s, "window", &[]);
    let r = view_bounds_rect(s as usize);
    let Some((family, style)) = fonts(p, |f| Some((f.families.get(f.family)?.clone(), f.styles.get(f.style)?.clone()))) else { return };
    let size = size_shown(p).min(26.0);
    let heavy = style.0.contains("Bold") || style.0.contains("Black") || style.0.contains("Heavy");
    let words = format!("{family} {}", style.0);
    CTLine::new(&words, CTFont::styled(&family, size, heavy), Some(semantic("labelColor"))).draw_at(c, 4.0, r.size.height * 0.5 + size * 0.35);
}
extern "C-unwind" fn order_fonts(m: Id, _: Sel, _: Id) {
    let _ = m;
    send(shared_fonts(), "orderFront:", &[0]);
}
/// `-fontPanel:`: the panel, made if that is asked for.
extern "C-unwind" fn manager_panel(m: Id, s: Sel, make_it: bool) -> Id {
    if make_it || font_panel_exists(m, s) { shared_fonts() } else { NIL }
}

pub(crate) fn register() {
    let replace = |c: Id, all: &[(&str, P)]| all.iter().for_each(|&(s, f)| override_method(c as *mut _, s, f));
    let p = define::<()>("NSColorPanel", "NSPanel");
    class_methods(p, &[("sharedColorPanel", shared_colour as P), ("sharedColorPanelExists", colour_exists as P)]);
    methods(p, &[
        ("color", colour as P), ("setColor:", set_colour as P), ("alpha", alpha as P), ("setShowsAlpha:", set_shows_alpha as P), ("_obuntuHex:", hex_entered as P),
    ]);
    property(p as *mut _, "showsAlpha", Kind::Int, None, 0);
    property(p as *mut _, "continuous", Kind::Int, Some("isContinuous"), 1);
    properties(p as *mut _, Kind::Int, &["mode", "action"]);
    properties(p as *mut _, Kind::Assign, &["target"]);
    properties(p as *mut _, Kind::Strong, &["accessoryView"]);
    let f = define::<Chosen>("_ObuntuColorFace", "NSView");
    replace(f, &[("drawRect:", face_draw as P), ("isFlipped", flipped as P), ("mouseDown:", face_down as P), ("mouseDragged:", face_drag as P), ("mouseUp:", face_up as P)]);

    let w = define::<()>("NSColorWell", "NSControl");
    class_methods(w, &[("colorWellWithStyle:", well_styled as P)]);
    property(w as *mut _, "bordered", Kind::Int, Some("isBordered"), 1);
    properties(w as *mut _, Kind::Int, &["colorWellStyle", "supportsAlpha"]);
    replace(w, &[
        ("color", well_colour as P), ("setColor:", well_set as P), ("takeColorFrom:", well_take as P), ("isActive", well_is_active as P), ("activate:", well_activate as P), ("deactivate", well_deactivate as P),
        ("drawRect:", well_draw as P), ("mouseDown:", well_down as P), ("performClick:", well_down as P), ("intrinsicContentSize", well_size as P),
    ]);

    let p = define::<()>("NSFontPanel", "NSPanel");
    class_methods(p, &[("sharedFontPanel", shared_font_panel as P), ("sharedFontPanelExists", font_panel_exists as P)]);
    methods(p, &[("setPanelFont:isMultiple:", set_panel_font as P), ("panelConvertFont:", panel_convert as P), ("reloadDefaultFontFamilies", reload_families as P)]);
    property(p as *mut _, "enabled", Kind::Int, Some("isEnabled"), 1);
    properties(p as *mut _, Kind::Strong, &["accessoryView"]);
    let h = define::<Fonts>("_ObuntuFontHolder", "NSObject");
    methods(h, &[
        ("numberOfRowsInTableView:", rows as P), ("tableView:objectValueForTableColumn:row:", value as P), ("tableViewSelectionDidChange:", selected as P), ("_obuntuSize:", size_entered as P),
    ]);
    let s = define::<()>("_ObuntuFontSample", "NSView");
    replace(s, &[("drawRect:", sample_draw as P), ("isFlipped", flipped as P)]);
    methods(class("NSFontManager"), &[("orderFrontFontPanel:", order_fonts as P), ("fontPanel:", manager_panel as P)]);
    methods(class("NSApplication"), &[("orderFrontColorPanel:", order_colours as P), ("orderFrontFontPanel:", order_fonts as P)]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_go_to_hue_and_back() {
        for rgb in [[1.0, 0.0, 0.0], [0.2, 0.6, 0.4], [0.0, 0.0, 0.0], [1.0, 1.0, 1.0], [0.3, 0.1, 0.9]] {
            let back = from_hsb(to_hsb(rgb, 0.4));
            assert!(rgb.iter().zip(back).all(|(a, b)| (a - b).abs() < 1e-9), "{rgb:?} {back:?}");
        }
        assert_eq!(to_hsb([0.5; 3], 0.4)[0], 0.4, "grey keeps the hue there was");
        assert_eq!((read_hex("#0f8"), read_hex("12345"), hex([1.0, 0.5, 0.0])), (Some([0.0, 1.0, 136.0 / 255.0]), None, "#FF8000".into()));
    }

    #[test]
    fn a_well_that_is_on_gets_what_is_chosen() {
        crate::init_appkit_classes();
        let _l = crate::KEY_WINDOW.lock().unwrap_or_else(|e| e.into_inner());
        pooled(|| {
            let w = objc_autorelease(send(send(class("NSColorWell"), "alloc", &[]), "init", &[]));
            let red = objc_autorelease(make_color(1.0, 0.0, 0.0, 1.0));
            send(w, "setColor:", &[red as usize]);
            assert!(!asks(w, "isActive", &[]));
            send(w, "activate:", &[1]);
            let p = shared();
            assert!(asks(w, "isActive", &[]) && color_rgba_for(colour(p, std::ptr::null())) == [1.0, 0.0, 0.0, 1.0]);
            send(props::load(p, "words") as Id, "setStringValue:", &[text("#00FF00") as usize]);
            hex_entered(p, std::ptr::null(), props::load(p, "words") as Id);
            assert_eq!(color_rgba_for(send(w, "color", &[])), [0.0, 1.0, 0.0, 1.0]);
            send(w, "deactivate", &[]);
            assert!(!asks(w, "isActive", &[]));
            send(p, "orderOut:", &[0]);
        });
    }

    #[test]
    fn a_font_is_changed_to_the_one_chosen() {
        crate::init_appkit_classes();
        let _l = crate::KEY_WINDOW.lock().unwrap_or_else(|e| e.into_inner());
        pooled(|| {
            let p = shared_fonts();
            let n = fonts(p, |f| f.families.len());
            if n == 0 {
                return;
            }
            let h = props::load(p, "holder") as Id;
            assert_eq!(rows(h, std::ptr::null(), props::load(p, "families") as Id), n as isize);
            let family = fonts(p, |f| f.families[n / 2].clone());
            select_row(props::load(p, "families") as Id, n / 2);
            send(props::load(p, "size") as Id, "setStringValue:", &[text("21") as usize]);
            let f = send(p, "panelConvertFont:", &[crate::font::usual() as usize]);
            assert_eq!((string(send(f, "familyName", &[])), asks_real(f, "pointSize")), (Some(family), 21.0));
            send(p, "orderOut:", &[0]);
        });
    }
}
